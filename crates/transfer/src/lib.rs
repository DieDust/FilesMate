//! FilesMate Cross-Device LAN / LocalSend v2.1 / FM-Link QUIC / WebDAV / SFTP / Web Drop engine.

pub mod cert;
pub mod cred;
pub mod fmlink;
pub mod http_srv;
pub mod localsend;
mod outbound;
pub mod qr;
pub mod sanitize;
pub mod service;
pub mod sftp;
pub mod types;
pub mod webdav;
pub mod webdrop;

pub use cert::DeviceIdentity;
pub use cred::{protect_secret, unprotect_secret};
pub use qr::{QrMatrix, encode_str as encode_qr};
pub use sanitize::{
    detect_lan_ipv4, enumerate_local_drives, is_blacklisted, is_path_permitted,
    resolve_remote_target, resolve_visible_roots, sanitize_relative_path, validate_single_name,
};
pub use service::{RemoteSource, TransferHandle};
pub use types::*;

#[cfg(test)]
mod upload_tests;

#[cfg(test)]
mod integration_tests {
    use super::*;
    use std::{fs, io::{Read, Write}, net::{IpAddr, TcpStream}, time::Duration};

    fn fetch_qr(url: &str) -> String {
        let url = url::Url::parse(url).unwrap();
        let mut stream = TcpStream::connect(("127.0.0.1", url.port().unwrap())).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        write!(stream, "GET {} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n", url.path()).unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).unwrap();
        reply
    }

    #[test]
    fn qr_link_persists_across_stops_directory_changes_and_service_restarts_until_rotated() {
        let base = std::env::temp_dir().join(format!("fm-qr-link-{}", uuid::Uuid::new_v4().simple()));
        let identity = base.join("identity");
        let config = TransferConfig {
            device_alias: "QR link test".into(),
            localsend_port: 0,
            fmlink_port: 0,
            default_receive_dir: base.join("receive"),
            bind_ip: Some(IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)),
            enable_multicast: false,
            ..TransferConfig::default()
        };
        let start = || TransferHandle::start(config.clone(), identity.clone(), None).unwrap();
        let open = |service: &TransferHandle, directory| {
            service.start_web_drop(Vec::new(), directory).blocking_recv().unwrap().unwrap()
        };
        let first = start();
        let original = open(&first, None);
        assert!(fetch_qr(&original.url).starts_with("HTTP/1.1 200"));
        let changed = open(&first, Some(base.join("alternate destination")));
        assert_eq!(changed.url, original.url);
        assert_ne!(changed.upload_target_dir, original.upload_target_dir);

        first.stop_web_drop();
        assert!(first.snapshot().web_drop.is_none());
        assert_eq!(open(&first, None).url, original.url);
        first.stop_web_drop();
        drop(first);

        let second = start();
        assert_eq!(open(&second, None).url, original.url);
        let rotated = second.rotate_web_drop_token(Vec::new()).blocking_recv().unwrap().unwrap();
        assert_ne!(rotated.token, original.token);
        assert_eq!(url::Url::parse(&rotated.url).unwrap().port(), url::Url::parse(&original.url).unwrap().port());
        assert!(fetch_qr(&original.url).starts_with("HTTP/1.1 404"));
        assert!(fetch_qr(&rotated.url).starts_with("HTTP/1.1 200"));

        second.stop_web_drop();
        drop(second);
        let restarted = start();
        assert_eq!(open(&restarted, None).url, rotated.url);
        assert!(fetch_qr(&original.url).starts_with("HTTP/1.1 404"));
        restarted.stop_web_drop();
        drop(restarted);
        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn dual_peer_localsend_and_fmlink_and_webdrop_end_to_end() {
        let base = std::env::temp_dir().join(format!("fm-transfer-e2e-{}", uuid::Uuid::new_v4().simple()));
        let a_id = base.join("a-id");
        let b_id = base.join("b-id");
        let a_src = base.join("a-src");
        let a_dl = base.join("a-dl");
        let b_inbox = base.join("b-inbox");
        let b_shared = base.join("b-shared");
        let b_blocked = base.join("b-blocked");
        for d in [&a_id, &b_id, &a_src, &a_dl, &b_inbox, &b_shared, &b_blocked] {
            fs::create_dir_all(d).unwrap();
        }
        fs::write(a_src.join("hello.txt"), b"Hello from FilesMate Peer A!").unwrap();
        fs::create_dir_all(a_src.join("Nested")).unwrap();
        fs::write(a_src.join("Nested").join("track.bin"), vec![0x5Au8; 128 * 1024]).unwrap();
        fs::write(b_shared.join("remote-doc.md"), b"# Remote Doc\nStreaming preview works!").unwrap();
        fs::write(b_blocked.join("top-secret.txt"), b"NEVER_EXPOSE").unwrap();

        let cfg_a = TransferConfig {
            device_alias: "Peer-A".into(),
            localsend_port: 0,
            fmlink_port: 0,
            default_receive_dir: a_dl.clone(),
            bind_ip: Some(IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)),
            enable_multicast: false,
            ..TransferConfig::default()
        };
        let cfg_b = TransferConfig {
            device_alias: "Peer-B".into(),
            localsend_port: 0,
            fmlink_port: 0,
            default_receive_dir: b_inbox.clone(),
            access_mode: ShareAccessMode::Blacklist,
            blacklist_paths: vec![b_blocked.clone()],
            bind_ip: Some(IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)),
            enable_multicast: false,
            ..TransferConfig::default()
        };

        let peer_a = TransferHandle::start(cfg_a, a_id, None).expect("start A");
        let (tx, arrivals) = std::sync::mpsc::channel();
        let peer_b = TransferHandle::start_with_receiver(
            cfg_b,
            b_id,
            None,
            Some(std::sync::Arc::new(move |root, file| {
                tx.send((root.to_owned(), file.to_owned(), file.is_file())).unwrap();
            })),
        ).expect("start B");
        let (b_ls_port, _b_fm_port) = peer_b.actual_ports();

        // 1. Peer A manually discovers Peer B via LocalSend v2.1 HTTPS register
        let discovered = peer_a
            .probe_manual_peer(format!("127.0.0.1:{b_ls_port}"))
            .blocking_recv()
            .unwrap()
            .expect("probe B");
        assert_eq!(discovered.alias, "Peer-B");
        assert!(discovered.supports_fmlink());
        assert!(discovered.quick_targets.iter().all(|root| root.display_path.is_none()));

        // Cancel before approval, then let the peer accept to verify that no payload follows.
        let unapproved = a_src.join("cancel-before-approval.txt");
        fs::write(&unapproved, b"test cancellation").unwrap();
        let cancelled_task = peer_a
            .send_files(discovered.id.clone(), vec![unapproved], None, None)
            .unwrap();
        let mut pending = None;
        for _ in 0..80 {
            pending = peer_b.snapshot().incoming_transfers.first().map(|prompt| prompt.session_id.clone());
            if pending.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        peer_a.cancel_task(&cancelled_task);
        peer_b.respond_incoming_transfer(&pending.expect("pending cancellation fixture"), true, Some(b_inbox.clone()), false);
        assert!(peer_a.snapshot().tasks.iter().any(|task|
            task.id == cancelled_task && task.status == TransferStatus::Cancelled));

        // 2. Peer A sends file + nested folder to Peer B via LocalSend v2.1 HTTPS;
        //    Peer B receives incoming prompt & accepts + trusts Peer A!
        let _task_id = peer_a
            .send_files(
                discovered.id.clone(),
                vec![a_src.join("hello.txt"), a_src.join("Nested")],
                None,
                None,
            )
            .expect("send_files");

        // Wait for Peer B to receive the incoming prompt
        let mut prompt_sid = None;
        for _ in 0..80 {
            if let Some(p) = peer_b.snapshot().incoming_transfers.first() {
                prompt_sid = Some(p.session_id.clone());
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let sid = prompt_sid.expect("Peer B should show incoming prompt");
        peer_b.respond_incoming_transfer(&sid, true, Some(b_inbox.clone()), true);

        // Wait for transfer completion on Peer A
        let mut completed = false;
        for _ in 0..100 {
            if peer_a
                .snapshot()
                .tasks
                .first()
                .is_some_and(|t| t.status == TransferStatus::Completed)
            {
                completed = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(completed, "LocalSend transfer should complete");
        let receipt = peer_a.snapshot().tasks.into_iter().find(|t| t.id == _task_id).unwrap();
        assert_eq!(receipt.remote_destination.as_deref(), b_inbox.to_str());
        assert!(receipt.destination_dir.is_none());
        assert!(!b_inbox.join("cancel-before-approval.txt").exists());
        assert_eq!(
            fs::read(b_inbox.join("hello.txt")).unwrap(),
            b"Hello from FilesMate Peer A!"
        );
        assert_eq!(
            fs::read(b_inbox.join("Nested").join("track.bin")).unwrap().len(),
            128 * 1024
        );

        let mut delivered: Vec<_> = arrivals.try_iter().collect();
        delivered.sort();
        let mut expected = ["hello.txt", "Nested/track.bin"].map(|name| {
            (b_inbox.clone(), b_inbox.join(name), true)
        });
        expected.sort();
        assert_eq!(delivered, expected, "only published files, never the cancelled transfer");

        // 3. Peer A requests FM-Link pairing (Peer B already trusted A on step 2 -> instant pair!)
        let (_code, granted) = peer_a
            .request_pairing(discovered.id.clone(), RemotePermission::ReadWrite)
            .blocking_recv()
            .unwrap()
            .expect("FM-Link pair");
        assert!(granted.can_write());

        // 4. Peer A lists Peer B's roots over QUIC FM-Link & verifies Blacklist mode works!
        let src_b = RemoteSource::FmLink {
            peer_id: discovered.id.clone(),
        };
        let (roots, perm) = peer_a
            .remote_list_roots(src_b.clone())
            .blocking_recv()
            .unwrap()
            .expect("list roots");
        assert!(perm.can_write());
        assert_eq!(roots.iter().find(|r| r.id == "inbox").unwrap().display_path.as_deref(),
            b_inbox.to_str());

        // 5. Peer A lists Peer B's inbox, creates a folder, renames it, pushes a file, reads preview, pulls it back!
        let inbox_items = peer_a
            .remote_list_dir(src_b.clone(), "inbox".into(), String::new())
            .blocking_recv()
            .unwrap()
            .expect("list inbox");
        assert!(inbox_items.iter().any(|e| e.name == "hello.txt"));

        peer_a
            .remote_mkdir(src_b.clone(), "inbox".into(), String::new(), "CreatedRemote".into())
            .blocking_recv()
            .unwrap()
            .expect("mkdir");
        assert!(b_inbox.join("CreatedRemote").is_dir());

        peer_a
            .remote_rename(
                src_b.clone(),
                "inbox".into(),
                "CreatedRemote".into(),
                "RenamedRemote".into(),
            )
            .blocking_recv()
            .unwrap()
            .expect("rename");
        assert!(b_inbox.join("RenamedRemote").is_dir());

        let batch = ["report.txt", "notes.md", "sample.bin"];
        let paths = batch.map(|name| {
            let path = a_src.join(name);
            fs::write(&path, name.as_bytes()).unwrap();
            path
        });
        peer_a.remote_upload_files(src_b.clone(), "inbox".into(), "RenamedRemote".into(), paths.to_vec())
            .blocking_recv().unwrap().expect("upload batch to remote directory");
        let pushed = peer_a.snapshot().tasks.into_iter().find(|t| t.direction == TransferDirection::Send).unwrap();
        assert_eq!(pushed.remote_destination.as_deref(), b_inbox.join("RenamedRemote").to_str());
        assert!(pushed.destination_dir.is_none());
        let listed = peer_a.remote_list_dir(src_b.clone(), "inbox".into(), "RenamedRemote".into())
            .blocking_recv().unwrap().expect("list completed batch");
        for (name, source) in batch.iter().zip(&paths) {
            assert!(listed.iter().any(|entry| entry.name == *name));
            assert_eq!(fs::read(b_inbox.join("RenamedRemote").join(name)).unwrap(), fs::read(source).unwrap());
            assert!(!b_inbox.join(name).exists());
        }

        let target = b_inbox.join("RenamedRemote");
        let mut delivered: Vec<_> = arrivals.try_iter().collect();
        delivered.sort();
        let mut expected = batch.map(|name| (target.clone(), target.join(name), true));
        expected.sort();
        assert_eq!(delivered, expected);

        peer_a.remote_upload_files(src_b.clone(), "inbox".into(), "RenamedRemote".into(), vec![paths[0].clone()])
            .blocking_recv().unwrap().expect("upload a duplicate");
        assert_eq!(arrivals.try_recv().unwrap(), (target.clone(), target.join("report (1).txt"), true));
        assert!(arrivals.try_recv().is_err());

        let preview_bytes = peer_a
            .remote_read_preview(src_b.clone(), "inbox".into(), "hello.txt".into(), 1024)
            .blocking_recv()
            .unwrap()
            .expect("streaming preview");
        assert_eq!(preview_bytes, b"Hello from FilesMate Peer A!");

        let pulled = peer_a
            .remote_download_files(
                src_b.clone(),
                "inbox".into(),
                vec!["hello.txt".into()],
                a_dl.clone(),
            )
            .blocking_recv()
            .unwrap()
            .expect("pull file");
        assert_eq!(pulled.len(), 1);
        assert_eq!(fs::read(&pulled[0]).unwrap(), b"Hello from FilesMate Peer A!");

        #[cfg(windows)]
        {
            let destination = a_dl.join("exact drop target");
            fs::create_dir(&destination).unwrap();
            let target = fm_platform_windows::locate(&destination).unwrap();
            let selected = peer_a.remote_list_dir(src_b.clone(), "inbox".into(), String::new())
                .blocking_recv().unwrap().unwrap().into_iter()
                .filter(|item| matches!(item.name.as_str(), "RenamedRemote" | "hello.txt"))
                .collect::<Vec<_>>();
            let output = peer_a.remote_download_entries(src_b.clone(), "inbox".into(), selected.clone(), target.clone())
                .blocking_recv().unwrap().expect("copy a remote directory and file");
            assert_eq!(output.len(), 2);
            assert_eq!(fs::read(destination.join("hello.txt")).unwrap(), b"Hello from FilesMate Peer A!");
            for name in batch {
                assert_eq!(fs::read(destination.join("RenamedRemote").join(name)).unwrap(), name.as_bytes());
                assert!(!a_dl.join(name).exists());
            }
            fs::rename(&destination, a_dl.join("moved drop target")).unwrap();
            fs::create_dir(&destination).unwrap();
            assert!(peer_a.remote_download_entries(src_b.clone(), "inbox".into(), selected, target)
                .blocking_recv().unwrap().is_err());
            assert_eq!(fs::read_dir(destination).unwrap().count(), 0);
        }

        // 6. Test Web Drop QR server starts cleanly and generates a valid QR matrix
        let wd = peer_a
            .start_web_drop(vec![a_src.join("hello.txt")], Some(a_dl.clone()))
            .blocking_recv()
            .unwrap()
            .expect("start web drop");
        assert!(wd.url.starts_with("http://127.0.0.1:"));
        let qr = encode_qr(&wd.url).expect("QR matrix");
        assert!(qr.size >= 25);
        peer_a.stop_web_drop();

        drop(peer_a);
        drop(peer_b);
        let _ = fs::remove_dir_all(&base);
    }
}

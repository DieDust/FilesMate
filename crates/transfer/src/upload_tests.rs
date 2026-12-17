use super::*;
use std::{
    fs,
    net::{IpAddr, Ipv4Addr},
    path::PathBuf,
    time::Duration,
};

fn local() -> TransferConfig {
    TransferConfig {
        bind_ip: Some(IpAddr::V4(Ipv4Addr::LOCALHOST)),
        enable_multicast: false,
        localsend_port: 0,
        fmlink_port: 0,
        ..TransferConfig::default()
    }
}

#[test]
fn nested_and_overlapping_sources_keep_unique_names() {
    let tmp = tempfile::tempdir().unwrap();
    let mut dirs = Vec::new();
    for name in ["a", "b"] {
        let root = tmp.path().join(name).join("同名");
        fs::create_dir_all(root.join("子目录")).unwrap();
        fs::write(root.join("子目录/a.txt"), name).unwrap();
        dirs.push(root);
    }
    let a = dirs[0].join("子目录/a.txt");
    let b = dirs[1].join("子目录/a.txt");
    let files = localsend::collect_outbound_files(&[
        a.clone(),
        dirs[0].clone(),
        dirs[1].clone(),
        b.clone(),
    ])
    .unwrap();
    assert_eq!(files[0].rel_name, "同名/子目录/a.txt");
    assert_eq!(files[1].rel_name, "同名 (2)/子目录/a.txt");
    assert_eq!(files.len(), 2);
    let direct = localsend::collect_outbound_files(&[a.clone(), b.clone(), a.clone()]).unwrap();
    assert_eq!(direct[1].rel_name, "a (2).txt");
    assert_eq!(direct.len(), 2);
    fs::remove_file(&a).unwrap();
    assert!(localsend::collect_outbound_files(&[a, b]).is_err());
}

#[test]
fn qr_above_old_limits_and_failed_edit_does_not_replace_share() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("qr");
    fs::create_dir_all(&folder).unwrap();
    for n in 0..2001 {
        fs::write(folder.join(n.to_string()), []).unwrap();
    }
    let deep = folder.join("d/".repeat(18));
    fs::create_dir_all(&deep).unwrap();
    fs::write(deep.join("last.txt"), b"tail").unwrap();
    let config = TransferConfig {
        default_receive_dir: tmp.path().join("receive"),
        ..local()
    };
    let svc = TransferHandle::start(config, tmp.path().join("identity"), None).unwrap();
    let snap = svc
        .start_web_drop(vec![folder.clone()], None)
        .blocking_recv()
        .unwrap()
        .unwrap();
    assert_eq!(snap.shared_files.len(), 2002);
    assert_eq!(snap.shared_bytes, 4);
    assert!(
        snap.shared_files
            .iter()
            .any(|f| f.name.ends_with("/last.txt"))
    );
    let result = svc
        .start_web_drop(vec![deep, folder.join("missing")], None)
        .blocking_recv()
        .unwrap();
    assert!(result.is_err());
    assert_eq!(svc.snapshot().web_drop.unwrap(), snap);
    svc.stop_web_drop();
}

// Optional full-service test against two loopback servers with throwaway storage.
// No external hosts, user keys, Discovery, or Windows installation are required.
#[test]
#[ignore = "requires isolated WebDAV and SFTP loopback fixtures"]
fn upload_loopback_fixture() {
    let tmp = PathBuf::from(std::env::var_os("FM_TEST_LOOPBACK_ROOT").unwrap());
    let port = |name| std::env::var(name).unwrap().parse::<u16>().unwrap();
    let config = TransferConfig {
        default_receive_dir: tmp.join("receive"),
        webdav_servers: vec![WebDavEndpoint {
            id: "dav".into(),
            label: "DAV".into(),
            url: format!("http://127.0.0.1:{}/dav", port("FM_TEST_DAV_PORT")),
            username: String::new(),
            encrypted_password: String::new(),
            allow_insecure_http: true,
            allow_self_signed_tls: false,
        }],
        sftp_servers: vec![SftpEndpoint {
            id: "ssh".into(),
            label: "SSH".into(),
            host: "127.0.0.1".into(),
            port: port("FM_TEST_SFTP_PORT"),
            username: "qa".into(),
            identity_file: Some(tmp.join("qa_key")),
            default_remote_dir: "/base".into(),
        }],
        ..local()
    };
    let svc = TransferHandle::start(config, tmp.join("identity"), None).unwrap();
    for source in [
        RemoteSource::WebDav {
            server_id: "dav".into(),
        },
        RemoteSource::Sftp {
            server_id: "ssh".into(),
        },
    ] {
        let send = |target: &str, paths| {
            svc.remote_upload_files(source.clone(), "root".into(), target.into(), paths)
                .blocking_recv()
                .unwrap()
        };
        let batch = || {
            vec![
                tmp.join("source/课程 [A]"),
                tmp.join("source/甲/试卷.txt"),
                tmp.join("source/乙/试卷.txt"),
            ]
        };
        assert!(send("../escape", batch()).is_err());
        send("归档 100%", batch()).unwrap();
        let task = svc.snapshot().tasks[0].clone();
        assert_eq!(task.status, TransferStatus::Completed);
        assert_eq!(task.completed_files, 5);
        assert_eq!(task.transferred_bytes, task.total_bytes);
        send("归档 100%", batch()).unwrap();
        send("", vec![tmp.join("source/甲/试卷.txt")]).unwrap();
        assert!(send("blocked", vec![tmp.join("source/课程 [A]")]).is_err());
        let task = svc.snapshot().tasks[0].clone();
        assert_eq!(task.status, TransferStatus::Failed);
        assert_eq!(task.completed_files, 0);
        println!("{source:?} passed");
    }
    use fm_settings::localization::{Language, set_current};
    let snap = svc
        .start_web_drop(vec![tmp.join("分享")], None)
        .blocking_recv()
        .unwrap()
        .unwrap();
    assert_eq!(snap.shared_files.len(), 10001);
    for lang in Language::ALL {
        set_current(lang);
        fs::write(tmp.join(lang.tag()), &snap.url).unwrap();
        for _ in 0..1800 {
            if tmp.join(format!("{}.done", lang.tag())).is_file() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(tmp.join(format!("{}.done", lang.tag())).is_file());
    }
    svc.stop_web_drop();
}

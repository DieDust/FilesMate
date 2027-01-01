//! Isolated Windows regression. Run once per process with an empty
//! FM_RECEIVE_TEST_ROOT and FM_RECEIVE_LANG. Neither peer uses LAN discovery.
use super::{SHARED_SERVICE, TransferConfig, TransferHandle, start_service};
use crate::*;
use ::core::prelude::v1::test;
use std::{cell::Cell, fs, net::Ipv4Addr, rc::Rc};

#[test]
#[ignore = "Needs a fresh isolated profile and a Windows GPUI desktop"]
fn received_file_appears_in_open_folder_without_navigation() {
    let base = PathBuf::from(std::env::var_os("FM_RECEIVE_TEST_ROOT").unwrap());
    let lang = std::env::var("FM_RECEIVE_LANG").unwrap();
    let language = fm_settings::localization::Language::ALL
        .into_iter()
        .find(|l| l.tag() == lang)
        .unwrap();
    assert!(base.is_absolute() && fs::read_dir(&base).unwrap().next().is_none());
    for dir in ["inbox", "source", "target", "settings", "data"] {
        fs::create_dir(base.join(dir)).unwrap();
    }
    fm_application::configure_index_read_scope(fm_application::ReadScope::ordinary()).unwrap();
    fm_application::configure_data_directory(&base.join("data")).unwrap();
    let index =
        fm_application::compact_product_owner::Client::start_external_search_only().unwrap();
    fm_application::configure_product_index(index.clone()).unwrap();
    let inbox = base.join("inbox");
    let initial = fm_platform_windows::locate(&inbox).unwrap();
    let directories = DirectoryRuntime::new().unwrap();
    let (store, mut loaded) = fm_settings::Store::open(base.join("settings"), None).unwrap();
    let prefs = &mut loaded.snapshot.preferences;
    prefs.navigation.initialized = true;
    prefs.navigation.restore = false;
    prefs.use_system_file_icons = false;
    prefs.language = Some(language);
    prefs.transfer.enabled = true;
    prefs.transfer.default_receive_dir = Some(inbox.clone());
    fm_settings::localization::set_current(language);

    let peer = |alias: &str| TransferConfig {
        device_alias: alias.to_owned(),
        default_receive_dir: inbox.clone(),
        bind_ip: Some(Ipv4Addr::LOCALHOST.into()),
        localsend_port: 0,
        fmlink_port: 0,
        enable_multicast: false,
        ..Default::default()
    };
    let receiver = start_service(peer("Receiver"), base.join("rx"), None).unwrap();
    let sender = TransferHandle::start(peer("Sender"), base.join("tx"), None).unwrap();
    let remote = sender
        .probe_manual_peer(format!("127.0.0.1:{}", receiver.actual_ports().0))
        .blocking_recv()
        .unwrap()
        .unwrap();
    *SHARED_SERVICE.get_or_init(Default::default).lock().unwrap() = Some(receiver.clone());
    let name = "收到的文件 1.txt";
    let source = base.join("source").join(name);
    fs::write(&source, b"loopback").unwrap();
    let observed = Rc::new(Cell::new(false));
    let done = observed.clone();
    // Optional visual inspection has no effect on the normal hidden regression.
    let visual = std::env::var_os("FM_RECEIVE_VISUAL").is_some();
    Application::new().with_assets(ui_icons::Assets).run(move |cx| {
        let theme = cx.new(|_| loaded.snapshot.preferences.theme(loaded.snapshot.revision));
        let prefs = cx.new(|_| settings::State::new(store, loaded, theme.clone()));
        cx.set_global(settings::Shared(prefs));
        let ops = cx.new(|cx| OperationHub::new(vec![inbox.clone()], false, cx));
        let host = cx.new(|cx| Browser::for_tab_gpui_fixture(
            inbox.clone(), base.clone(), base.join("target"), theme, ops, None, true,
            None, Some(directories), Some(initial), cx,
        ));
        let root = host.clone();
        let window = cx.open_window(WindowOptions {
            show: visual, focus: false, kind: WindowKind::Normal,
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(px(40.), px(40.)), size(px(1050.), px(660.)),
            ))),
            ..Default::default()
        }, move |_, _| root).unwrap();
        cx.spawn(async move |cx| {
            let start = Instant::now();
            let mut ticket = None;
            let mut prompt_since = None;
            let mut accepted = None;
            let mut published = None;
            while start.elapsed() < Duration::from_secs(20) {
                Timer::after(Duration::from_millis(25)).await;
                if accepted.is_some() && published.is_none() && inbox.join(name).exists() {
                    published = Some(Instant::now());
                }
                let finished = cx.update(|cx| {
                    let s = host.read(cx);
                    let tab = &s.tabs[s.active];
                    if ticket.is_none() {
                        if tab.view.is_none() || s.transfer_ui.service.is_none() {
                            return false;
                        }
                        assert_eq!(s.count(), 0);
                        ticket = Some(tab.directory_ticket.unwrap());
                        sender.send_files(remote.id.clone(), vec![source.clone()], None, None).unwrap();
                    } else if accepted.is_none() {
                        let Some(prompt) = s.transfer_ui.snapshot.incoming_transfers.first() else {
                            return false;
                        };
                        if visual && prompt_since.get_or_insert_with(Instant::now).elapsed() < Duration::from_secs(5) {
                            return false;
                        }
                        let label = fm_settings::localization::format(
                            "{} 请求发送文件", &[("0", prompt.sender_alias.clone())],
                        );
                        eprintln!("{lang} waiting={label} rows={}", s.count());
                        assert_eq!(s.count(), 0);
                        let id = prompt.session_id.clone();
                        AnyWindowHandle::from(window).update(cx, |_, w, cx| w.draw(cx).clear()).unwrap();
                        receiver.respond_incoming_transfer(&id, true, Some(inbox.clone()), false);
                        accepted = Some(Instant::now());
                    } else if let Some(row) = s.row(0).filter(|row| row.entry.name == name) {
                        assert_eq!(tab.directory_ticket, ticket, "no reopen or navigation");
                        assert_eq!(s.count(), 1);
                        assert_eq!(fs::read(&row.entry.file.path).unwrap(), b"loopback");
                        let Some(post) = s.history_panel.read(cx).transfer_notifications(true, true)
                            .find(|n| n.complete) else { return false; };
                        let (title, detail) = match lang.as_str() {
                            "en-US" => ("Receive files", "Received"),
                            "ja-JP" => ("ファイルを受信", "受信済み"),
                            "zh-TW" => ("接收檔案", "已接收"),
                            "zh-CN" => ("接收文件", "已接收"),
                            _ => unreachable!(),
                        };
                        assert_eq!(post.title, title);
                        assert!(post.detail.contains(detail));
                        eprintln!("{lang} {} {} row={name} after_accept={:?} after_observed_publish={:?}",
                            post.title, post.detail, accepted.unwrap().elapsed(), published.map(|t| t.elapsed()));
                        AnyWindowHandle::from(window).update(cx, |_, w, cx| w.draw(cx).clear()).unwrap();
                        return true;
                    }
                    false
                }).unwrap();
                if finished {
                    done.set(true);
                    if visual {
                        Timer::after(Duration::from_secs(5)).await;
                    }
                    break;
                }
            }
            let _ = cx.update(|cx| {
                let _ = AnyWindowHandle::from(window).update(cx, |_, w, _| w.remove_window());
                cx.quit();
            });
        }).detach();
    });
    super::shutdown_shared_service();
    fm_application::shutdown_index_background();
    index.shutdown(Duration::from_secs(30)).unwrap();
    assert!(
        observed.get(),
        "the original view and completion notice must both update"
    );
}

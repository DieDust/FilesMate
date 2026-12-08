use crate::{Browser, app_lifecycle::DrivesChanged, transfer_ui::l10n};
use fm_platform_windows::shell_commands::features::home::network;
use gpui::{App, WeakEntity};

pub(crate) fn map_label() -> &'static str {
    l10n(
        "映射网络驱动器…",
        "連線網路磁碟機…",
        "Map network drive…",
        "ネットワーク ドライブの割り当て…",
    )
}

pub(crate) fn open_map_dialog(owner: isize, host: WeakEntity<Browser>, cx: &mut App) {
    let outcome = cx
        .background_executor()
        .spawn(async move { network::map_drive_dialog(owner) });
    cx.spawn(async move |cx| {
        let result = outcome.await;
        let _ = cx.update(|cx| match result {
            Ok(true) => {
                crate::native_search_runtime::refresh_network_drives();
                cx.set_global(DrivesChanged);
            }
            Ok(false) => {}
            Err(error) => {
                let _ = host.update(cx, |host, cx| {
                    host.operation_error(format!("{} {error}", map_label()), cx);
                });
            }
        });
    })
    .detach();
}

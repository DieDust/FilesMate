use crate::{Browser, file_dialog};
use fm_application::profile_backup::{self as backup, Backup, ImportReport, Paths};
use fm_operations::coordinator::history::HistoryEntry;
use fm_settings::{
    SCHEMA, Snapshot,
    localization::{format, tr},
};
use gpui::{prelude::*, *};
use std::path::{Path, PathBuf};

// Reopen the same profile without replaying a Shell action, file path or worker flags.
fn restart_command(exe: &Path, request: &fm_settings::profile_paths::Request) -> std::process::Command {
    use fm_settings::profile_paths::RequestedMode;
    let mut command = std::process::Command::new(exe);
    match request.mode {
        RequestedMode::Auto => {}
        RequestedMode::Installed => { command.arg("--installed"); }
        RequestedMode::Portable => { command.arg("--portable"); }
    }
    if let Some(path) = &request.data_override {
        command.arg("--data-dir").arg(path);
    }
    if let Some(path) = &request.settings_override {
        command.arg("--settings-dir").arg(path);
    }
    command.arg("--wait-pid").arg(std::process::id().to_string());
    command
}

pub(super) fn restart(exe: &Path, request: &fm_settings::profile_paths::Request) {
    if let Err(error) = restart_command(exe, request).spawn() {
        crate::startup_error::report(
            "FilesMate",
            &format("profile.backup.restart_failed", &[("error", error.to_string())]),
        );
    }
}

#[cfg(test)]
mod restart_tests {
    use super::*;
    use fm_settings::profile_paths::{Request, RequestedMode};
    use std::prelude::v1::test;

    #[test]
    fn restart_waits_for_this_process_and_preserves_profile_arguments() {
        let exe = Path::new(r"C:\FilesMate Test\filesmate-rust.exe");
        for (mode, flag) in [
            (RequestedMode::Auto, None),
            (RequestedMode::Portable, Some("--portable")),
            (RequestedMode::Installed, Some("--installed")),
        ] {
            let request = Request {
                mode,
                data_override: None,
                settings_override: None,
                local_app_data: None,
            };
            let command = restart_command(exe, &request);
            assert_eq!(command.get_program(), exe);
            let pid = std::process::id().to_string();
            let expected = flag.into_iter().chain(["--wait-pid", &pid]).collect::<Vec<_>>();
            assert_eq!(command.get_args().collect::<Vec<_>>(), expected);
        }
        let explicit = Request {
            mode: RequestedMode::Auto,
            data_override: Some(r"D:\My Data".into()),
            settings_override: Some(r"C:\设置 1".into()),
            local_app_data: None,
        };
        let command = restart_command(exe, &explicit);
        assert_eq!(command.get_args().take(4).collect::<Vec<_>>(),
            ["--data-dir", r"D:\My Data", "--settings-dir", r"C:\设置 1"]);
    }
}

const HISTORY_PAGE: usize = 20;

enum Transfer {
    Ready,
    Busy,
    Confirm(PathBuf, Box<Backup>),
    Queued,
}

enum Notice {
    Exported(PathBuf),
    Restored(ImportReport),
    Failed(String),
}

struct State {
    paths: Paths,
    transfer: Transfer,
    notice: Option<Notice>,
    activity: Option<Vec<HistoryEntry>>,
    activity_visible: bool,
    activity_page: usize,
}

impl Global for State {}

pub(crate) fn install(paths: Paths, result: Result<Option<ImportReport>, String>, cx: &mut App) {
    let transfer = if backup::pending(&paths).unwrap_or(false) {
        Transfer::Queued
    } else {
        Transfer::Ready
    };
    let notice = match result {
        Ok(report) => report.map(Notice::Restored),
        Err(error) => Some(Notice::Failed(error)),
    };
    cx.set_global(State {
        paths,
        transfer,
        notice,
        activity: None,
        activity_visible: false,
        activity_page: 0,
    });
}

fn begin(cx: &mut App) -> Option<Paths> {
    let state = cx.global_mut::<State>();
    if !matches!(state.transfer, Transfer::Ready) {
        return None;
    }
    state.transfer = Transfer::Busy;
    state.notice = None;
    let paths = state.paths.clone();
    cx.refresh_windows();
    Some(paths)
}

fn complete(cx: &mut App, result: Result<Transfer, String>) {
    let state = cx.global_mut::<State>();
    match result {
        Ok(transfer) => state.transfer = transfer,
        Err(error) => {
            state.transfer = Transfer::Ready;
            state.notice = Some(Notice::Failed(error));
        }
    }
    cx.refresh_windows();
}

impl Browser {
    fn export_configuration(&mut self, cx: &mut Context<Self>) {
        let Some(paths) = begin(cx) else {
            return;
        };
        self.persist_workspace(cx);
        let prefs = self.preferences.read(cx);
        let snapshot = Snapshot {
            schema: SCHEMA,
            revision: prefs.revision,
            preferences: prefs.prefs.clone(),
        };
        let sessions = prefs.sessions.clone();
        let file_history = self
            .operations
            .read(cx)
            .history
            .as_ref()
            .map(|history| history.recent.clone())
            .unwrap_or_default();
        let folder_history = crate::command_palette::export_frecency(cx);
        let pdf_positions = crate::preview_window::pdf_navigation::export_positions(cx);
        let directory = std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .map(|path| path.join("Documents"))
            .filter(|path| path.is_dir())
            .unwrap_or_else(|| paths.settings.clone());
        let picker = file_dialog::prompt_for_new_path(&directory, Some("FilesMate.fmbackup"), cx);
        cx.spawn(async move |_, cx| {
            let result = async {
                let Some(path) = picker.await.map_err(|error| error.to_string())?? else {
                    return Ok(None);
                };
                if path
                    .extension()
                    .is_none_or(|ext| !ext.eq_ignore_ascii_case("fmbackup"))
                {
                    return Err(tr("profile.backup.extension").into());
                }
                cx.background_executor()
                    .spawn(async move {
                        let activity = backup::Activity {
                            file_history: &file_history,
                            folder_history,
                            pdf_positions,
                        };
                        Backup::capture(&paths, snapshot, &sessions, activity)?.save(&path)?;
                        Ok(Some(path))
                    })
                    .await
            }
            .await;
            let _ = cx.update(|cx| {
                let state = cx.global_mut::<State>();
                state.transfer = Transfer::Ready;
                state.notice = match result {
                    Ok(path) => path.map(Notice::Exported),
                    Err(error) => Some(Notice::Failed(error)),
                };
                cx.refresh_windows();
            });
        })
        .detach();
    }

    fn import_configuration(&mut self, cx: &mut Context<Self>) {
        if !self.preferences.read(cx).sidebar_writable() || begin(cx).is_none() {
            return;
        }
        let picker = file_dialog::prompt_for_paths(
            PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some(tr("profile.backup.import").into()),
            },
            cx,
        );
        cx.spawn(async move |_, cx| {
            let result = async {
                let Some(path) = picker
                    .await
                    .map_err(|error| error.to_string())??
                    .and_then(|mut paths| paths.pop())
                else {
                    return Ok(Transfer::Ready);
                };
                cx.background_executor()
                    .spawn(async move {
                        let backup = Backup::read(&path)?;
                        Ok(Transfer::Confirm(path, Box::new(backup)))
                    })
                    .await
            }
            .await;
            let _ = cx.update(|cx| complete(cx, result));
        })
        .detach();
    }

    fn queue_configuration(&mut self, cx: &mut Context<Self>) {
        if !self.preferences.read(cx).sidebar_writable() {
            return;
        }
        let state = cx.global_mut::<State>();
        if !matches!(state.transfer, Transfer::Confirm(..)) {
            return;
        }
        let Transfer::Confirm(_, archive) = std::mem::replace(&mut state.transfer, Transfer::Busy)
        else {
            return;
        };
        let paths = state.paths.clone();
        cx.refresh_windows();
        let task = cx.background_executor().spawn(async move {
            backup::queue_import(&paths, &archive).map(|()| Transfer::Queued)
        });
        cx.spawn(async move |_, cx| {
            let result = task.await;
            let _ = cx.update(|cx| complete(cx, result));
        })
        .detach();
    }

    fn cancel_configuration(&mut self, cx: &mut Context<Self>) {
        let state = cx.global_mut::<State>();
        match &state.transfer {
            Transfer::Confirm(..) => complete(cx, Ok(Transfer::Ready)),
            Transfer::Queued => {
                state.transfer = Transfer::Busy;
                let paths = state.paths.clone();
                cx.refresh_windows();
                let task = cx
                    .background_executor()
                    .spawn(async move { backup::cancel_pending(&paths) });
                cx.spawn(async move |_, cx| {
                    let result = task.await;
                    let _ = cx.update(|cx| {
                        let state = cx.global_mut::<State>();
                        state.transfer = if result.is_ok() {
                            Transfer::Ready
                        } else {
                            Transfer::Queued
                        };
                        state.notice = result.err().map(Notice::Failed);
                        cx.refresh_windows();
                    });
                })
                .detach();
            }
            _ => {}
        }
    }

    pub(crate) fn configuration_backup_controls(&self, include_export: bool, cx: &mut Context<Self>) -> Option<Div> {
        let state = cx.try_global::<State>()?;
        let ready = matches!(state.transfer, Transfer::Ready);
        let busy = matches!(state.transfer, Transfer::Busy);
        let queued = matches!(state.transfer, Transfer::Queued);
        let confirm = match &state.transfer {
            Transfer::Confirm(path, _) => Some(path.clone()),
            _ => None,
        };
        let notice = state.notice.as_ref().map(|notice| match notice {
            Notice::Exported(path) => path_message("profile.backup.exported", path),
            Notice::Restored(report) => {
                path_message("profile.backup.restored", &report.previous_backup)
            }
            Notice::Failed(error) => format("profile.backup.failed", &[("error", error.clone())]),
        });
        let missing = match &state.notice {
            Some(Notice::Restored(report)) if report.missing_locations > 0 => Some(format(
                "profile.backup.missing",
                &[("count", report.missing_locations.to_string())],
            )),
            _ => None,
        };
        let can_import = ready && self.preferences.read(cx).sidebar_writable();
        let gap = px(self.settings_design(cx).card_gap / 2.);
        let buttons = || div().w_full().min_w_0().flex().flex_wrap().gap(gap);
        let mut body = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(gap)
            .when(!include_export && !ready, |body| body.child(self.settings_subtitle(tr("profile.backup.import"), cx)))
            .when(ready, |body| body.child(
                buttons()
                    .when(!include_export, |buttons| buttons.flex_col())
                    .when(include_export, |buttons| buttons.child(self.settings_button(
                        913_220,
                        tr("profile.backup.export"),
                        ready,
                        Self::export_configuration,
                        cx,
                    )))
                    .child(self.settings_button(
                        913_221,
                        tr("profile.backup.import"),
                        can_import,
                        Self::import_configuration,
                        cx,
                    )),
            ));
        if let Some(path) = confirm {
            body = body
                .child(self.settings_note(&path_message("profile.backup.selected", &path), cx))
                .child(self.settings_note(tr("profile.backup.confirm"), cx))
                .child(
                    buttons()
                        .child(self.settings_primary_button(
                            913_222,
                            tr("profile.backup.apply"),
                            true,
                            Self::queue_configuration,
                            cx,
                        ))
                        .child(self.settings_button(
                            913_223,
                            tr("取消"),
                            true,
                            Self::cancel_configuration,
                            cx,
                        )),
                );
        }
        if queued {
            let enabled = !crate::app_lifecycle::exiting();
            body = body.child(
                    buttons()
                        .child(self.settings_primary_button(
                            913_224,
                            tr("profile.backup.restart"),
                            enabled,
                            |_, cx| cx.defer(|cx| {
                                if matches!(cx.global::<State>().transfer, Transfer::Queued) {
                                    crate::app_lifecycle::request_import_restart(cx);
                                }
                            }),
                            cx,
                        ))
                        .child(self.settings_button(
                            913_225,
                            tr("profile.backup.cancel_pending"),
                            enabled,
                            Self::cancel_configuration,
                            cx,
                        )),
                );
        }
        if busy {
            body = body.child(self.settings_note(tr("profile.backup.working"), cx));
        }
        if let Some(notice) = notice {
            body = body.child(self.settings_note(&notice, cx));
        }
        if let Some(missing) = missing {
            body = body.child(self.settings_note(&missing, cx));
        }
        Some(body)
    }

    pub(crate) fn imported_activity_controls(&self, cx: &mut Context<Self>) -> Option<Div> {
        let state = cx.try_global::<State>()?;
        let visible = state.activity_visible;
        let page = state.activity_page;
        let gap = px(self.settings_design(cx).card_gap / 2.);
        let mut panel =
            div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(gap)
                .child(self.settings_disclosure(
                    913_226,
                    tr("profile.backup.history"),
                    "",
                    visible,
                    |_, cx| toggle_activity(cx),
                    cx,
                ));
        if !visible {
            return Some(panel);
        }
        let state = cx.global::<State>();
        let Some(entries) = state.activity.as_ref() else {
            return Some(panel.child(self.settings_note(tr("读取中…"), cx)));
        };
        if entries.is_empty() {
            return Some(panel.child(self.settings_note(tr("profile.backup.history_empty"), cx)));
        }
        let count = entries.len().div_ceil(HISTORY_PAGE);
        for entry in entries.iter().skip(page * HISTORY_PAGE).take(HISTORY_PAGE) {
            let mut description = crate::operation_history::compact_summary(entry);
            if let Some(timestamp) = entry.recorded_at_ms {
                description = format!(
                    "{} · {}",
                    crate::columns::local_date::format_date(timestamp),
                    description
                );
            }
            panel = panel.child(self.settings_note(&description, cx));
        }
        if count > 1 {
            panel = panel.child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(gap)
                    .child(self.settings_button(
                        913_227,
                        tr("上一页"),
                        page > 0,
                        move |_, cx| set_activity_page(cx, page.saturating_sub(1)),
                        cx,
                    ))
                    .child(self.settings_note(
                        &format(
                            "profile.backup.history_page",
                            &[
                                ("page", (page + 1).to_string()),
                                ("total", count.to_string()),
                            ],
                        ),
                        cx,
                    ))
                    .child(self.settings_button(
                        913_228,
                        tr("下一页"),
                        page + 1 < count,
                        move |_, cx| set_activity_page(cx, page + 1),
                        cx,
                    )),
            );
        }
        Some(panel)
    }
}

fn path_message(key: &'static str, path: &Path) -> String {
    format(key, &[("path", path.display().to_string())])
}

fn set_activity_page(cx: &mut App, page: usize) {
    cx.global_mut::<State>().activity_page = page;
    cx.refresh_windows();
}

fn toggle_activity(cx: &mut Context<Browser>) {
    let state = cx.global_mut::<State>();
    state.activity_visible = !state.activity_visible;
    if !state.activity_visible || state.activity.is_some() {
        cx.refresh_windows();
        return;
    }
    let paths = state.paths.clone();
    cx.refresh_windows();
    let task = cx
        .background_executor()
        .spawn(async move { backup::read_activity(&paths) });
    cx.spawn(async move |_, cx| {
        let result = task.await;
        let _ = cx.update(|cx| {
            let state = cx.global_mut::<State>();
            match result {
                Ok(entries) => state.activity = Some(entries),
                Err(error) => {
                    state.activity_visible = false;
                    state.notice = Some(Notice::Failed(error));
                }
            }
            cx.refresh_windows();
        });
    })
    .detach();
}

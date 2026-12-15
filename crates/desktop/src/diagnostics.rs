//! Local, bounded support files and explicit clipboard/location actions.
use crate::{Browser, ui_catalog::Glyph, ui_style};
use fm_contracts::{CommandOrigin, SystemCommand, SystemRequest, SYSTEM_COMMAND_SCHEMA};
use gpui::{prelude::*, *};
use std::{fs, io::Write, path::{Path, PathBuf}, sync::{Mutex, OnceLock}, time::{SystemTime, UNIX_EPOCH}};

pub(crate) const VERSION: &str = match option_env!("FILESMATE_RELEASE_VERSION") {
    Some(version) => version,
    None => env!("CARGO_PKG_VERSION"),
};

static PROFILE: OnceLock<PathBuf> = OnceLock::new();
static FILE_WRITE: Mutex<()> = Mutex::new(());
const LIMIT: u64 = 256 * 1024;

#[derive(Clone, Copy)]
pub(crate) enum Log { Crash, Startup, Runtime, Index }

impl Log {
    fn file(self) -> &'static str {
        match self { Self::Crash => "crash.log", Self::Startup => "startup.log",
            Self::Runtime => "errors.log", Self::Index => "index.log" }
    }
    fn label(self) -> &'static str {
        match self { Self::Crash => "崩溃记录", Self::Startup => "启动错误",
            Self::Runtime => "运行错误", Self::Index => "磁盘索引" }
    }
}

fn fallback() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).filter(|p| p.is_absolute())
        .map(|p| p.join("FilesMate").join("diagnostics"))
}

pub(crate) fn set_profile(data: &Path) {
    let _ = PROFILE.set(data.join("diagnostics"));
}

pub(crate) fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        append(Log::Crash, &panic.to_string());
        previous(panic);
    }));
}

fn safe_directory(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| {
        if !metadata.is_dir() || metadata.is_symlink() { return false; }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if metadata.file_attributes() & 0x400 != 0 { return false; }
        }
        true
    })
}

fn plain_file(path: &Path) -> Option<fs::Metadata> {
    let metadata = fs::symlink_metadata(path).ok()?;
    if !metadata.is_file() || metadata.is_symlink() { return None; }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 { return None; }
    }
    Some(metadata)
}

pub(crate) fn append(kind: Log, detail: &str) {
    let Some(dir) = PROFILE.get().cloned().or_else(fallback) else { return; };
    let Ok(_lock) = FILE_WRITE.try_lock() else { return; };
    if fs::create_dir_all(&dir).is_err() || !safe_directory(&dir) { return; }
    let path = dir.join(kind.file());
    let previous = path.with_extension("previous.log");
    if plain_file(&path).is_some_and(|meta| meta.len() >= LIMIT) {
        if plain_file(&previous).is_some() { let _ = fs::remove_file(&previous); }
        if fs::rename(&path, &previous).is_err() { return; }
    }
    if fs::symlink_metadata(&path).is_ok() && plain_file(&path).is_none() { return; }
    let mut options = fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x00200000); // Do not open through a file reparse point.
    }
    if let Ok(mut file) = options.open(path) {
        let elapsed = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        let copy = detail.chars().filter(|c| *c == '\n' || *c == '\r' || !c.is_control()).take(1800).collect::<String>();
        let _ = writeln!(file, "{}  {}  {}\n{}", crate::columns::local_date::format_seconds(elapsed.as_millis() as u64),
            VERSION, kind.label(), copy);
    }
}

struct Report {
    path: PathBuf,
    label: &'static str,
    size: u64,
    modified: Option<SystemTime>,
}

fn all_reports() -> Vec<Report> {
    let mut rows = Vec::new();
    let mut roots = PROFILE.get().cloned().into_iter().collect::<Vec<_>>();
    if let Some(root) = fallback().filter(|path| roots.first() != Some(path)) { roots.push(root); }
    for root in roots.into_iter().filter(|path| safe_directory(path)) {
        for kind in [Log::Crash, Log::Startup, Log::Runtime, Log::Index] {
            let path = root.join(kind.file());
            for path in [path.clone(), path.with_extension("previous.log")] {
                if let Some(meta) = plain_file(&path) {
                    rows.push(Report { path, label: kind.label(), size: meta.len(), modified: meta.modified().ok() });
                }
            }
        }
    }
    #[cfg(windows)]
    if let Some(dumps) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).map(|p| p.join("CrashDumps"))
        .filter(|p| p.is_absolute() && safe_directory(p)) {
        if let Ok(entries) = fs::read_dir(dumps) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
                if name.ends_with(".dmp") && (name.starts_with("filesmate-rust.exe.") || name.starts_with("filesmate.lertaro.livehost.exe.")) {
                    let path = entry.path();
                    if let Some(meta) = plain_file(&path) {
                        rows.push(Report { path, label: "Windows 崩溃转储", size: meta.len(), modified: meta.modified().ok() });
                    }
                }
            }
        }
    }
    rows.sort_by_key(|report| std::cmp::Reverse(report.modified));
    rows
}

fn reports() -> Vec<Report> {
    let mut rows=all_reports();
    rows.truncate(18);
    rows
}

const RETENTION:&str="filesmate.diagnostics_retention";
#[derive(Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Retention { days:u64, mib:u64 }

impl Retention {
    fn read(prefs:&fm_settings::Preferences)->Self {
        prefs.extensions.get(RETENTION).and_then(|value|serde_json::from_value::<Self>(value.clone()).ok())
            .filter(|value|matches!(value.days,0|3|7|30)&&matches!(value.mib,0|16|64|256)).unwrap_or_default()
    }
    fn enabled(self)->bool { self.days!=0||self.mib!=0 }
}

pub(crate) fn schedule_cleanup(prefs:&fm_settings::Preferences) {
    let policy=Retention::read(prefs);
    if policy.enabled() {
        let _=std::thread::Builder::new().name("filesmate-diagnostics-retention".into())
            .spawn(move||prune(policy));
    }
}

fn prune(policy:Retention) {
    let Ok(_guard)=FILE_WRITE.lock() else { return; };
    let rows=all_reports();
    let mut total=rows.iter().fold(0u64,|total, row|total.saturating_add(row.size));
    let age=std::time::Duration::from_secs(policy.days*86_400);
    let now=SystemTime::now();
    for row in rows.into_iter().rev() {
        let expired=policy.days!=0&&row.modified.and_then(|time|now.duration_since(time).ok()).is_some_and(|v|v>=age);
        let over_size=policy.mib!=0&&total>policy.mib*1024*1024;
        if !(expired||over_size) { continue; }
        if !row.path.parent().is_some_and(|p|p.ancestors().all(safe_directory)) { continue; }
        if plain_file(&row.path).is_some_and(|meta|meta.len()==row.size&&meta.modified().ok()==row.modified)
            && fs::remove_file(&row.path).is_ok() {
            total=total.saturating_sub(row.size);
        }
    }
}


impl Browser {
    pub(crate) fn render_diagnostics(
        &self, width: f32, page: Entity<crate::settings_tab::appearance::SettingsUi>,
        frame: &crate::semantic::Frame, cx: &mut Context<Self>,
    ) -> AnyElement {
        use fm_settings::localization::tr;
        let design = self.settings_design(cx);
        let inner = design.panel(width).content;
        let action_width = (144. * design.text_scale).min(inner);
        let history = self.settings_button((1u64 << 44) + 53901, tr("操作记录"), true, |host, cx| {
            if !host.show_history { host.toggle_operation_details(cx); }
            host.history_panel.update(cx, |panel, cx| panel.open_review_tools(cx));
            host.operations.update(cx, |hub, cx| hub.review_history(cx));
        }, cx);
        let index = self.settings_button(86785, tr("查看索引状态"), true, |host, cx| {
            host.settings_jump(crate::settings_tab::category::Category::SearchIndex.index(), cx);
        }, cx);
        let issues = div().w_full().min_w_0().flex().flex_col().gap(px(design.card_gap / 2.))
            .child(self.render_history_diagnostics(frame, inner, cx))
            .child(self.settings_divider(cx))
            .child(self.settings_content_row(tr("文件操作中断"), "",
                inner, action_width, history, cx))
            .child(self.settings_divider(cx))
            .child(self.settings_content_row(tr("搜索找不到新文件"), "",
                inner, action_width, index, cx));

        let logs_open = page.read(cx).diagnostic_logs_open;
        let logs_page = page.clone();
        let logs = self.settings_button(86766, tr(if logs_open { "收起日志" } else { "查看日志" }), true, move |_, cx| {
            logs_page.update(cx, |ui, cx| {
                ui.diagnostic_logs_open = !ui.diagnostic_logs_open;
                ui.dismiss_picker(false);
                cx.notify();
            });
        }, cx);
        let integration_open = page.read(cx).advanced_integration_open;
        let integration_page = page.clone();
        let disclosure = self.settings_button((1u64 << 44) + 74009,
            tr(if integration_open { "收起状态" } else { "查看状态" }), true, move |host, cx| {
                integration_page.update(cx, |ui, cx| {
                    ui.advanced_integration_open = !ui.advanced_integration_open;
                    cx.notify();
                });
                if !integration_open { host.refresh_system_integration(cx); }
            }, cx);
        let tools = div().w_full().min_w_0().flex().flex_col().gap(px(design.card_gap / 2.))
            .child(self.settings_content_row(tr("诊断日志"), "",
                inner, action_width, logs, cx))
            .when(logs_open, |body| body.child(self.render_diagnostic_files(inner, page, cx)))
            .child(self.settings_divider(cx))
            .child(self.settings_content_row(tr("Windows 集成"), "",
                inner, action_width, disclosure, cx))
            .when(integration_open, |body| {
                body.child(self.render_system_integration(inner, cx))
                    .when_some(self.functionality.system_toggles.failure.as_ref(), |body, error| {
                        let detail = fm_platform_windows::system_integration::toggle_controls::failure_detail(error, tr);
                        body.child(self.settings_note(&detail, cx))
                    })
            });
        self.settings_stack(cx)
            .children(self.configuration_backup_controls(true, cx).map(|controls| {
                self.settings_card("diagnostics-backup", tr("profile.backup.title"), width, controls, cx)
            }))
            .child(self.settings_card("diagnostics-recovery", tr("常见问题"), width, issues, cx))
            .child(self.settings_card("diagnostics-support", tr("支持工具"), width, tools, cx))
            .into_any_element()
    }

    fn render_diagnostic_files(&self, width: f32, page: Entity<crate::settings_tab::appearance::SettingsUi>,
        cx: &mut Context<Self>) -> AnyElement {
        use fm_settings::localization::tr;
        let d = self.settings_design(cx);
        let t = self.theme.read(cx).clone();
        let reports = reports();
        let feedback = page.read(cx).diagnostic_feedback.clone();
        let policy=Retention::read(&self.preferences.read(cx).prefs);
        let mut controls = div().w_full().min_w_0().flex().flex_col().gap(px(d.card_gap / 2.));
        for (position,(current,limits,title)) in [
            (policy.days,[0,3,7,30],"日志保留时间"),
            (policy.mib,[0,16,64,256],"日志大小上限")
        ].into_iter().enumerate() {
            let label=|number: u64|if number==0 {tr("不限").to_owned()}
                else if position==0 {fm_settings::localization::format("{number} 天", &[("number", number.to_string())])} else {format!("{number} MiB")};
            let opts=limits.into_iter().enumerate().map(|(index,value)| {
                let page=page.clone();
                crate::settings_tab::SettingsPickerOption {
                    id:86770+index as u64+position as u64*5,title:label(value),selected:current==value,
                    enabled:self.preferences.read(cx).sidebar_writable(),run:std::rc::Rc::new(move |host,cx| {
                        let written=host.preferences.update(cx,|state,cx| {
                            let mut choice=Retention::read(&state.prefs);
                            if position==0 {choice.days=value;}else{choice.mib=value;}
                            state.change(|prefs|{prefs.extensions.insert(RETENTION.into(),serde_json::json!(choice));},cx);
                            let accepted=Retention::read(&state.prefs);
                            if position==0 {accepted.days==value}else{accepted.mib==value}
                        });
                        page.update(cx,|ui,cx|{
                            ui.diagnostic_feedback=Some(tr(if written {"清理设置已保存，下次启动时生效"} else {"清理设置未保存"}).into());
                            cx.notify();
                        });
                    })
                }
            }).collect();
            let picker = self.settings_picker(86763 + position as u64, tr(title),
                &label(current), opts, page.clone(), cx);
            controls = controls.when(position > 0, |rows| rows.child(self.settings_divider(cx)))
                .child(self.settings_content_row(tr(title), "", width, 142. * d.text_scale, picker, cx));
        }

        let refresh = self.settings_button(86700, tr("刷新日志"), true, |_, cx| cx.notify(), cx);
        let empty = if reports.is_empty() { tr("暂无诊断文件") } else { "" };
        let mut body = div().w(px(width)).max_w_full().min_w_0().flex().flex_col()
            .gap(px(d.card_gap / 2.))
            .child(self.settings_content_row(&format!("FilesMate {VERSION}"), empty,
                width, 144. * d.text_scale, refresh, cx))
            .when_some(feedback, |body, text| body.child(self.settings_note(&text, cx)));
        let layout = d.content_row(width, 194. * d.text_scale);
        for (index, report) in reports.into_iter().enumerate() {
            let id = 86710 + 2 * index as u64;
            let name = report.path.file_name().unwrap_or(report.path.as_os_str()).to_string_lossy().into_owned();
            let path = report.path.clone();
            let copy_page = page.clone();
            let copy = self.settings_button(id, tr("复制文件"), true, move |host, cx| {
                host.diagnostic_file_action(&path, &copy_page, true, cx);
            }, cx);
            let reveal_path = report.path.clone();
            let reveal_page = page.clone();
            let reveal = self.settings_button(id + 1, tr("定位"), true, move |host, cx| {
                host.diagnostic_file_action(&reveal_path, &reveal_page, false, cx);
            }, cx);
            let detail = format!("{} · {}", tr(report.label), crate::columns::format_size(report.size));
            let filename = crate::ui_elided_label::label(name, d.field, crate::ui_elided_label::Elide::Tail);
            let info = div().w(px(layout.label)).max_w_full().min_w_0().flex_none()
                .flex().items_center().gap(px(d.card_gap / 2.))
                .child(ui_style::glyph(Glyph::Info, 16., t.accent))
                .child(div().flex().flex_col().min_w_0().flex_1().child(filename).child(self.settings_note(&detail, cx)));
            let actions = div().w(px(layout.action)).max_w_full().min_w_0().flex_none()
                .flex().flex_wrap().items_center().gap(px(d.card_gap / 2.))
                .when(!layout.stacked, |actions| actions.justify_end()).child(copy).child(reveal);
            body = body.child(self.settings_divider(cx))
                .child(div().w_full().min_w_0().flex().py(px(1.))
                    .gap(px(if layout.stacked { d.card_gap / 2. } else { layout.gap }))
                    .when(layout.stacked, |row| row.flex_col())
                    .when(!layout.stacked, |row| row.items_center())
                    .child(info).child(actions));
        }
        body.child(self.settings_divider(cx)).child(controls).into_any_element()
    }

    fn diagnostic_file_action(&mut self, path: &Path, page: &Entity<crate::settings_tab::appearance::SettingsUi>,
        copy: bool, cx: &mut Context<Self>) {
        if !reports().iter().any(|report| report.path == path) {
            page.update(cx, |ui, cx| { ui.diagnostic_feedback = Some("文件已移动，请刷新列表".into()); cx.notify(); });
            return;
        }
        let result = fm_platform_windows::locate(path).map_err(|error| error.to_string()).and_then(|file| {
            if copy {
                fm_platform_windows::file_clipboard::write(self.native_handle, &[file], false)
                    .map(|_| Some("已复制文件，可直接粘贴到文件夹或反馈窗口".to_owned()))
                    .map_err(|error| error.to_string())
            } else {
                let request = SystemRequest { schema: SYSTEM_COMMAND_SCHEMA, id: crate::next(),
                    origin: CommandOrigin::Sidebar, session: self.tabs[self.active].session.id,
                    command: SystemCommand::Reveal, files: vec![file] };
                self.operations.update(cx, |hub, cx| hub.system(request, self.native_handle, cx));
                Ok(None)
            }
        });
        page.update(cx, |ui, cx| {
            ui.diagnostic_feedback = result.unwrap_or_else(|error| Some(fm_settings::localization::format("操作失败：{error}", &[("error", error.to_string())])));
            cx.notify();
        });
    }
}

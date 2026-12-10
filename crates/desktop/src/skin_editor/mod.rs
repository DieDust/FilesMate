//! Independent appearance editor. Host owns its entry, container and real preview surfaces.
pub mod layout;
pub mod picker;
pub mod preview;
pub mod scaled;
pub(super) mod state;
pub mod theme_policy;
mod view;
use super::State;
use crate::{input, semantic, ui_style};
use fm_contracts::{Skin, ThemeSnapshot, skin::Color};
use fm_platform_windows::accessibility::Role;
use fm_settings::skin::SkinDocument;
use gpui::{prelude::*, *};
use std::{collections::BTreeMap, path::PathBuf, rc::Rc};

/// The host must supply existing browser/menu and preview elements, with their real routes.
/// This component deliberately has no imitation file rows, context menu or preview card.
pub struct PreviewSlots {
    pub browser: AnyElement,
    pub selection: AnyElement,
}
#[derive(Clone, Copy)]
pub enum EditorIcon {
    Reset,
    Import,
    Export,
}
/// Supply the existing application icon and color-picker services; no second icon catalog.
pub struct EditorAdapters {
    pub icon: Rc<dyn Fn(EditorIcon, f32, u32) -> AnyElement>,
    pub pick_color: Rc<dyn Fn(Color, &mut App) -> Task<Result<Option<Color>, String>>>,
}
impl EditorAdapters {
    pub fn shared(theme: Entity<ThemeSnapshot>) -> Self {
        Self {
            icon: Rc::new(|icon, side, ink| {
                use crate::ui_catalog::Glyph;
                let glyph = match icon {
                    EditorIcon::Reset => Glyph::Undo,
                    EditorIcon::Import => Glyph::Open,
                    EditorIcon::Export => Glyph::Up,
                };
                ui_style::glyph(glyph, side, ink).into_any_element()
            }),
            pick_color: Rc::new(move |color, cx| picker::open(color, theme.clone(), cx)),
        }
    }
}
pub struct EditorClosed;
pub struct SkinEditor {
    preferences: Entity<State>,
    theme: Entity<ThemeSnapshot>,
    field_theme: Entity<ThemeSnapshot>,
    adapters: EditorAdapters,
    session: Option<u64>,
    document: SkinDocument,
    mode: Skin,
    name: Entity<input::Input>,
    colors: Vec<Entity<input::Input>>,
    focus: BTreeMap<u64, FocusHandle>,
    expanded: [bool; 3],
    notice: String,
    failed: bool,
    io_busy: bool,
    submitted_revision: Option<u64>,
    directory: PathBuf,
}
impl EventEmitter<EditorClosed> for SkinEditor {}
#[derive(Clone, Copy)]
enum Action {
    Mode(Skin),
    Toggle(usize),
    Reset,
    AutoStates,
    Save,
    Import,
    Export,
    Close,
    Pick(usize),
}
const LABELS: [&str; 13] = [
    "\u{7a97}\u{53e3}\u{80cc}\u{666f}",
    "\u{5185}\u{5bb9}\u{80cc}\u{666f}",
    "\u{4fa7}\u{680f}\u{80cc}\u{666f}",
    "\u{83dc}\u{5355}\u{80cc}\u{666f}",
    "\u{4e3b}\u{8981}\u{6587}\u{5b57}",
    "\u{6b21}\u{8981}\u{6587}\u{5b57}",
    "\u{7981}\u{7528}\u{6587}\u{5b57}",
    "\u{8fb9}\u{6846}",
    "\u{5f3a}\u{8c03}\u{8272}",
    "\u{60ac}\u{505c}\u{80cc}\u{666f}",
    "\u{9009}\u{4e2d}\u{80cc}\u{666f}",
    "\u{7126}\u{70b9}\u{8fb9}\u{6846}",
    "\u{641c}\u{7d22}\u{9ad8}\u{4eae}",
];
const VISIBLE_ROLES: [usize; 13] = [0, 1, 16, 2, 3, 4, 5, 6, 12, 7, 8, 9, 10];
fn field_snapshot(theme: &ThemeSnapshot) -> ThemeSnapshot {
    let mut t = theme.clone();
    t.font_size = theme.font_size * 16. / 13.;
    t
}

impl SkinEditor {
    /// Complete default adapter: the real shared icon catalog and reusable GPUI picker.
    pub fn open_shared(
        preferences: Entity<State>,
        directory: PathBuf,
        cx: &mut App,
    ) -> Result<Entity<Self>, String> {
        let session = preferences.update(cx, |state, cx| state.begin_skin_preview(cx))?;
        let theme = preferences.read(cx).skin_preview_theme(session)?;
        let editor = cx.new(|cx| {
            Self::new(
                preferences,
                directory,
                EditorAdapters::shared(theme),
                session,
                cx,
            )
        });
        editor.update(cx, |s, cx| s.preview(cx))?;
        Ok(editor)
    }
    /// Every preview renderer observes this same draft entity; persisted windows use State::skin_theme.
    pub fn preview_theme(&self) -> Entity<ThemeSnapshot> {
        self.theme.clone()
    }
    /// Shared editor API for a renderer or native host; the same validation/linkage path as hex input.
    pub fn set_token(
        &mut self,
        mode: Skin,
        role: usize,
        color: Color,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if self.session.is_none() || self.io_busy {
            return Err("Skin editor is unavailable".into());
        }
        let mut next = self.document.clone();
        next.palette_mut(mode).set_color(role, color)?;
        next.validate()?;
        self.document = next;
        self.submitted_revision = None;
        self.sync_inputs(cx);
        self.preview(cx)
    }
    pub fn document(&self) -> &SkinDocument {
        &self.document
    }
    /// Open once and keep the entity alive. Dropping it restores the latest committed theme.
    pub fn open(
        preferences: Entity<State>,
        directory: PathBuf,
        adapters: EditorAdapters,
        cx: &mut App,
    ) -> Result<Entity<Self>, String> {
        let session = preferences.update(cx, |state, cx| state.begin_skin_preview(cx))?;
        let editor = cx.new(|cx| Self::new(preferences, directory, adapters, session, cx));
        editor.update(cx, |s, cx| s.preview(cx))?;
        Ok(editor)
    }
    fn new(
        preferences: Entity<State>,
        directory: PathBuf,
        adapters: EditorAdapters,
        session: u64,
        cx: &mut Context<Self>,
    ) -> Self {
        let state = preferences.read(cx);
        let theme = state
            .skin_preview_theme(session)
            .expect("active preview session");
        let document = state.prefs.export_skin();
        let mode = if crate::ui_style::color_math::dark_surface(state.skin_theme().read(cx).canvas) {
            Skin::Dark
        } else {
            Skin::Light
        };
        let editor_theme = preferences.read(cx).skin_theme();
        let field_theme = cx.new(|cx| field_snapshot(editor_theme.read(cx)));
        let name = cx.new(|cx| {
            let mut field = input::Input::new("皮肤名称", field_theme.clone(), cx);
            field.buffer.text = document.name.clone();
            field
        });
        let colors: Vec<_> = VISIBLE_ROLES
            .into_iter()
            .map(|role| document.palette(mode).color(role))
            .map(|color| {
                cx.new(|cx| {
                    let mut field = input::Input::new("#RRGGBB", field_theme.clone(), cx);
                    field.chrome = false;
                    field.buffer.text = format!("#{:06X}", color.rgb());
                    field
                })
            })
            .collect();
        for field in colors.iter().chain(std::iter::once(&name)) {
            cx.observe(field, |s, _, cx| s.changed(cx)).detach();
        }
        cx.observe(&theme, |_, _, cx| cx.notify()).detach();
        cx.observe(&editor_theme, |s, theme, cx| {
            let value = field_snapshot(theme.read(cx));
            s.field_theme.update(cx, |field, cx| {
                *field = value;
                cx.notify();
            });
            cx.notify();
        })
        .detach();
        cx.observe(&preferences, |_, _, cx| cx.notify()).detach();
        cx.on_release(|s, cx| {
            if let Some(id) = s.session.take() {
                s.preferences
                    .update(cx, |state, cx| state.cancel_skin_preview(id, cx));
            }
        })
        .detach();
        Self {
            preferences,
            theme,
            field_theme,
            adapters,
            session: Some(session),
            document,
            mode,
            name,
            colors,
            focus: BTreeMap::new(),
            expanded: [true; 3],
            notice: String::new(),
            failed: false,
            io_busy: false,
            submitted_revision: None,
            directory,
        }
    }
    fn draft_from_inputs(&self, cx: &App) -> Result<SkinDocument, String> {
        let mut next = self.document.clone();
        let name = self.name.read(cx);
        if name.buffer.marked.is_some() {
            return Err(fm_settings::localization::tr("请先完成名称输入").into());
        }
        next.name = name.buffer.text.clone();
        for (index, input) in self.colors.iter().enumerate() {
            let field = input.read(cx);
            if field.buffer.marked.is_some() {
                return Err(fm_settings::localization::tr("请先完成颜色输入").into());
            }
            let color: Color =
                serde_json::from_value(serde_json::Value::String(field.buffer.text.clone()))
                    .map_err(|_| fm_settings::localization::format("{}：请输入 #RRGGBB", &[("0", format!("{}", fm_settings::localization::tr(LABELS[index])))]))?;
            if color != self.document.palette(self.mode).color(VISIBLE_ROLES[index]) {
                next.palette_mut(self.mode)
                    .set_color(VISIBLE_ROLES[index], color)?;
            }
        }
        next.validate()?;
        Ok(next)
    }
    fn changed(&mut self, cx: &mut Context<Self>) {
        if self.session.is_none() {
            return;
        }
        match self.draft_from_inputs(cx) {
            Ok(next) if next != self.document => {
                self.document = next;
                self.submitted_revision = None;
                self.sync_inputs(cx);
                let result = self.preview(cx);
                self.report(result, fm_settings::localization::tr("修改即时预览，尚未保存"), cx);
            }
            Ok(_) => {
                if self.failed {
                    self.failed = false;
                    self.notice.clear();
                    cx.notify();
                }
            }
            Err(error) => self.report(Err(error), "", cx),
        }
    }
    fn preview(&self, cx: &mut Context<Self>) -> Result<(), String> {
        let id = self.session.ok_or(fm_settings::localization::tr("编辑器已关闭"))?;
        self.preferences.update(cx, |state, cx| {
            state.preview_skin(id, self.document.clone(), self.mode, cx)
        })
    }
    fn sync_inputs(&mut self, cx: &mut Context<Self>) {
        let text = std::iter::once(self.document.name.clone()).chain(
            VISIBLE_ROLES
                .into_iter()
                .map(|role| self.document.palette(self.mode).color(role))
                .map(|c| format!("#{:06X}", c.rgb())),
        );
        for (field, text) in std::iter::once(&self.name)
            .chain(self.colors.iter())
            .zip(text)
        {
            field.update(cx, |input, cx| {
                input.buffer = Default::default();
                input.buffer.text = text;
                let end = input.buffer.text.len();
                input.buffer.selection = end..end;
                input.buffer.anchor = end;
                cx.notify();
            });
        }
    }
    fn report(&mut self, result: Result<(), String>, ok: &str, cx: &mut Context<Self>) {
        self.failed = result.is_err();
        self.notice = result.err().unwrap_or_else(|| ok.into());
        cx.notify();
    }
    /// Overview entry retains the editor's validation, draft lifetime, cancellation and I/O guards.
    pub(crate) fn overview_json_dialog(&mut self, import: bool, cx: &mut Context<Self>) {
        self.action(if import { Action::Import } else { Action::Export }, cx);
    }
    fn action(&mut self, action: Action, cx: &mut Context<Self>) {
        if self.session.is_none() {
            return;
        }
        if self.io_busy && !matches!(action, Action::Close) {
            return;
        }
        match action {
            Action::Pick(index) => self.pick_color(index, cx),
            Action::Close => {
                if let Some(id) = self.session.take() {
                    self.preferences
                        .update(cx, |state, cx| state.cancel_skin_preview(id, cx));
                }
                cx.emit(EditorClosed);
                cx.notify();
            }
            Action::Toggle(index) => {
                self.expanded[index] = !self.expanded[index];
                cx.notify();
            }
            Action::Mode(mode) => {
                match self.draft_from_inputs(cx) {
                    Ok(doc) => self.document = doc,
                    Err(error) => {
                        self.report(Err(error), "", cx);
                        return;
                    }
                }
                self.mode = mode;
                self.sync_inputs(cx);
                let result = self.preview(cx);
                self.report(result, fm_settings::localization::tr("浅色与深色分别配置；导出包含全部方案"), cx);
            }
            Action::Reset => {
                self.submitted_revision = None;
                self.document.reset_mode(self.mode);
                self.sync_inputs(cx);
                let result = self.preview(cx);
                self.report(result, fm_settings::localization::tr("当前方案已重置，保存后生效"), cx);
            }
            Action::AutoStates => {
                self.submitted_revision = None;
                self.document.palette_mut(self.mode).restore_auto();
                self.sync_inputs(cx);
                let result = self.preview(cx);
                self.report(result, fm_settings::localization::tr("交互状态色已恢复强调色自动联动"), cx);
            }
            Action::Save => {
                let preferences = self.preferences.read(cx);
                if self.submitted_revision.is_some_and(|revision| revision > preferences.saved &&
                    preferences.last_save_failure.as_ref().is_none_or(|(failed, _)| *failed < revision)) {
                    return;
                }
                self.submitted_revision = None;
                let result = self.draft_from_inputs(cx).and_then(|doc| {
                    self.document = doc;
                    self.preview(cx)?;
                    self.preferences.update(cx, |state, cx| {
                        state.save_skin_preview(self.session.unwrap(), cx)
                    })
                });
                if result.is_ok() {
                    self.submitted_revision = Some(self.preferences.read(cx).revision);
                }
                self.report(result, fm_settings::localization::tr("正在保存…"), cx);
            }
            Action::Import => self.import_dialog(cx),
            Action::Export => self.export_dialog(cx),
        }
    }
    fn pick_color(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.io_busy {
            return;
        }
        self.io_busy = true;
        cx.notify();
        let before = self.document.palette(self.mode).color(VISIBLE_ROLES[index]);
        let task = (self.adapters.pick_color)(before, cx);
        cx.spawn(async move |editor, cx| {
            let result = task.await;
            let _ = editor.update(cx, |s, cx| {
                s.io_busy = false;
                if s.session.is_none() {
                    return;
                }
                match result {
                    Ok(Some(color)) => {
                        let changed = s
                            .document
                            .palette_mut(s.mode)
                            .set_color(VISIBLE_ROLES[index], color);
                        s.submitted_revision = None;
                        s.sync_inputs(cx);
                        let result = changed.and_then(|_| s.preview(cx));
                        s.report(result, "", cx);
                    }
                    Ok(None) => cx.notify(),
                    Err(e) => s.report(Err(e), "", cx),
                }
            });
        })
        .detach();
    }
    fn import_dialog(&mut self, cx: &mut Context<Self>) {
        if self.io_busy {
            return;
        }
        self.io_busy = true;
        cx.notify();
        let picker = crate::file_dialog::prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(fm_settings::localization::tr("导入完整皮肤 JSON").into()),
        }, cx);
        cx.spawn(async move |editor, cx| {
            let result = match picker.await {
                Ok(Ok(Some(paths))) => match paths.first() {
                    Some(path) => {
                        let path = path.clone();
                        cx.background_executor()
                            .spawn(async move { SkinDocument::read(&path).map(Some) })
                            .await
                    }
                    None => Ok(None),
                },
                Ok(Ok(None)) => Ok(None),
                Ok(Err(error)) => Err(error.to_string()),
                Err(error) => Err(error.to_string()),
            };
            let _ = editor.update(cx, |s, cx| {
                s.io_busy = false;
                if s.session.is_none() {
                    return;
                }
                match result {
                    Ok(Some(doc)) => {
                        s.submitted_revision = None;
                        s.document = doc;
                        s.sync_inputs(cx);
                        let r = s.preview(cx);
                        s.report(r, fm_settings::localization::tr("已导入预览，保存后写入配置"), cx);
                    }
                    Ok(None) => cx.notify(),
                    Err(error) => s.report(Err(error), "", cx),
                }
            });
        })
        .detach();
    }
    fn export_dialog(&mut self, cx: &mut Context<Self>) {
        if self.io_busy {
            return;
        }
        let document = match self.draft_from_inputs(cx) {
            Ok(doc) => doc,
            Err(e) => {
                self.report(Err(e), "", cx);
                return;
            }
        };
        self.io_busy = true;
        cx.notify();
        let picker = crate::file_dialog::prompt_for_new_path(&self.directory, Some("FilesMate.skin.json"), cx);
        cx.spawn(async move |editor, cx| {
            let result = match picker.await {
                Ok(Ok(Some(path))) => {
                    cx.background_executor()
                        .spawn(async move { document.export_new(&path).map(|_| true) })
                        .await
                }
                Ok(Ok(None)) => Ok(false),
                Ok(Err(e)) => Err(e.to_string()),
                Err(e) => Err(e.to_string()),
            };
            let _ = editor.update(cx, |s, cx| {
                s.io_busy = false;
                match result {
                    Ok(true) => s.report(Ok(()), fm_settings::localization::tr("已导出完整浅色、深色与森林方案"), cx),
                    Ok(false) => cx.notify(),
                    Err(e) => s.report(Err(e), "", cx),
                }
            });
        })
        .detach();
    }
}

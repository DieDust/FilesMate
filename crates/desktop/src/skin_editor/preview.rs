//! Production shell preview. Data and styles only; no host, actor, command or real input entity.
pub(crate) use crate::chrome_ui as chrome;
use super::PreviewSlots;
use crate::ui_catalog::CommandId;
use chrome::Icon;
use crate::{semantic, preview_window::{DetailsDensity, FileInformation, information_view_with_density}};
use fm_contracts::{FileId, LocatedFile, ThemeSnapshot};
use gpui::{prelude::*, *};
use std::{path::PathBuf, rc::Rc, cell::{Cell, RefCell}};
pub type DirectoryRenderer = Rc<dyn Fn(&ThemeSnapshot, &semantic::Frame, &mut App) -> AnyElement>;
pub struct SharedPreview {
    theme: Entity<ThemeSnapshot>, directory: Option<DirectoryRenderer>,
    preferences: RefCell<fm_settings::Preferences>, viewport: Cell<Size<Pixels>>,
}
impl SharedPreview {
    pub fn new(theme: Entity<ThemeSnapshot>, directory: Option<DirectoryRenderer>, _: &mut App) -> Self {
        Self { theme, directory, preferences: RefCell::new(fm_settings::Preferences::default()), viewport: Cell::new(size(px(1120.), px(700.))) }
    }
    pub(crate) fn configure(&self, p: fm_settings::Preferences, viewport: Size<Pixels>) {
        self.preferences.replace(p); self.viewport.set(viewport);
    }
    pub fn slots(&self, frame: &semantic::Frame, cx: &mut App) -> PreviewSlots { self.slots_scaled(frame, 1., cx) }
    pub fn slots_scaled(&self, frame: &semantic::Frame, scale: f32, cx: &mut App) -> PreviewSlots { self.render_scaled(frame, scale, cx) }
    pub(crate) fn overview_scaled(&self, frame: &semantic::Frame, scale: f32, _: f32, cx: &mut App) -> AnyElement { self.render_scaled(frame, scale, cx).browser }
    fn render_scaled(&self, frame: &semantic::Frame, scale: f32, cx: &mut App) -> PreviewSlots {
        let t = self.theme.read(cx).clone(); let viewport = self.viewport.get();
        let scale = super::scaled::normalize(scale);
        let directory = self.directory.as_ref().map(|draw| draw(&t, frame, cx)).unwrap_or_else(|| div().into_any_element());
        let browser = chrome::preview::window(t.clone(), self.preferences.borrow().clone(), chrome::preview::Scene::Directory, directory);
        let selected = FileInformation {
            attributes:Some(16),
            verification: fm_contracts::EntryVerification::DirectorySnapshot,
            file: LocatedFile {
                id: FileId {
                    volume: 0,
                    object: 0,
                },
                path: PathBuf::from(fm_settings::localization::tr("DEMO:/文档/工作资料")),
            },
            name: fm_settings::localization::tr("工作资料").into(),
            is_dir: true,
            size: None,
            modified_ms: 1791873000000,
            created_ms: None,
            accessed_ms: None,
        };
        let selection = div().size_full().border_1().border_color(rgb(t.border)).bg(crate::ui_style::surface(&t, t.panel))
            .child(information_view_with_density(&selected.file, Some(&selected), &t, DetailsDensity::Compact));
        PreviewSlots { browser: super::scaled::preview(browser, scale, f32::from(viewport.height) * scale).into_any_element(),
            selection: super::scaled::preview(selection, scale, 160. * scale).into_any_element() }
    }
}
pub fn directory_width(destination_width: f32, scale: f32) -> f32 {
    directory_width_with_theme(destination_width, scale, &ThemeSnapshot::new(fm_contracts::Skin::Light, 0))
}
pub fn directory_width_with_theme(destination_width: f32, scale: f32, theme: &ThemeSnapshot) -> f32 {
    let width = destination_width.max(0.) / super::scaled::normalize(scale);
    let sidebar = if chrome::Density::for_width(width).sidebar_labels() { chrome::metrics(theme).sidebar_width } else { 52. };
    (width - sidebar).max(0.)
}

pub(crate) fn details_control(theme: &ThemeSnapshot) -> Stateful<Div> {
    let command = CommandId::PreviewPane.spec();
    chrome::action(
        command.key,
        command.label,
        Icon::RightPane,
        false,
        true,
        false,
        theme,
    )
    .w(px(40.))
    .min_w(px(40.))
    .h(px(40.))
}

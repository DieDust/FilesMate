//! Navigation Shell artwork uses the same bounded async broker as file icons.
//! Only the preset opts into this treatment. Missing artwork keeps its own glyph.
use crate::{ui_catalog::Glyph, ui_style};
use fm_contracts::ThemeSnapshot;
use fm_settings::DefaultPinnedFolder;
use gpui::{prelude::*, *};
pub(crate) use fm_platform_windows::system_icons::ShellLocation;

pub(crate) fn enabled(t: &ThemeSnapshot) -> bool {
    t.explorer && super::system::enabled()
}

pub(crate) fn icon(location: ShellLocation, fallback: Glyph, side: f32, ink: u32) -> Div {
    div().size(px(side)).flex_none().child(super::system::location(location, side, move || {
        ui_style::glyph(fallback, side, ink).into_any_element()
    }))
}

pub(crate) fn drive(letter: Option<char>, mapped: bool, side: f32, ink: u32) -> Div {
    static SYSTEM: std::sync::OnceLock<Option<char>> = std::sync::OnceLock::new();
    let system = SYSTEM.get_or_init(|| std::env::var("SystemDrive").ok()
        .and_then(|drive| drive.chars().next()).map(|letter| letter.to_ascii_uppercase()));
    let location = if mapped {
        ShellLocation::NetworkDrive
    } else if letter.is_some() && letter == *system {
        ShellLocation::SystemDrive
    } else {
        ShellLocation::Drive
    };
    icon(location, Glyph::Drive, side, ink)
}

pub(crate) fn folder(folder: DefaultPinnedFolder, side: f32) -> Img {
    let location = match folder {
        DefaultPinnedFolder::Desktop => ShellLocation::Desktop,
        DefaultPinnedFolder::Downloads => ShellLocation::Downloads,
        DefaultPinnedFolder::Documents => ShellLocation::Documents,
        DefaultPinnedFolder::Pictures => ShellLocation::Pictures,
        DefaultPinnedFolder::Music => ShellLocation::Music,
        DefaultPinnedFolder::Videos => ShellLocation::Videos,
    };
    super::system::location(location, side, move || {
        super::system_file_icon("", true, side).into_any_element()
    })
}

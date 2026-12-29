//! Original project-owned FilesMate art, loaded through GPUI's color SVG image renderer.
use gpui::{prelude::*, *};
use std::borrow::Cow;
#[path = "icon_frame.rs"]
mod frame;
#[path = "icon_asset.rs"]
mod bundled;
#[path = "system_file_icons.rs"]
pub(crate) mod system;
#[cfg(feature = "c-folder-cover-v4")]
#[path = "cover_c_quality_assets.rs"]
pub(crate) mod cover_c_quality_assets;
pub struct Assets;

/// Rasterize only when the Windows notification menu opens. Use the same
/// vector paths as GPUI and leave color selection to the native menu.
pub(crate) fn tray_menu_mask(action: fm_platform_windows::tray::MenuAction, edge: u32) -> Option<Vec<u8>> {
    use crate::ui_catalog::Glyph;
    use fm_platform_windows::tray::MenuAction;
    use resvg::{tiny_skia, usvg};
    if !(16..=48).contains(&edge) { return None; }
    let glyph = match action {
        MenuAction::Restore => Glyph::RestoreWindow,
        MenuAction::Search => Glyph::Search,
        MenuAction::Exit => Glyph::Exit,
    };
    let tree = usvg::Tree::from_data(Glyph::asset(glyph.path())?, &usvg::Options::default()).ok()?;
    let mut pixmap = tiny_skia::Pixmap::new(edge, edge)?;
    let scale = edge as f32 / tree.size().width();
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    Some(pixmap.pixels().iter().map(|p| p.alpha()).collect())
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn tray_menu_glyphs_are_distinct_at_each_monitor_scale() {
    use fm_platform_windows::tray::MenuAction::*;
    for edge in [16, 20, 24, 28, 32, 40, 48] {
        let mut seen = std::collections::BTreeSet::new();
        for action in [Restore, Search, Exit] {
            let mask = tray_menu_mask(action, edge).unwrap();
            assert_eq!(mask.len(), (edge * edge) as usize);
            assert!(mask.iter().any(|&a| a > 200));
            assert!(mask.contains(&0));
            assert!(seen.insert(mask));
        }
    }
}

const NAMES: &[&str] = &[
    #[cfg(feature = "c-folder-cover-v4")] "filesmate/cover-c-empty.svg",
    #[cfg(feature = "c-folder-cover-v4")] "filesmate/cover-c-back.svg",
    #[cfg(feature = "c-folder-cover-v4")] "filesmate/cover-c-front.svg",
    #[cfg(feature = "c-folder-cover-v4")] "filesmate/cover-c-child-folder.svg",
    "filesmate/destination-cloud.svg",
    "filesmate/destination-recycle.svg",
    "filesmate/destination-tools.svg",
    "filesmate/destination-home.svg",
    "filesmate/brand-c.svg",
    "filesmate/cover-c-deep-rear.svg",
    "filesmate/system-pointer.png",
    "filesmate/pia00407.jpg",
    "filesmate/pia18033.jpg",
    "filesmate/pia00405.jpg",
    "filesmate/folder.png",
    "filesmate/document.png",
    "filesmate/image.png",
    "filesmate/audio.png",
    "filesmate/video.png",
    "filesmate/archive.png",
    "filesmate/archive.svg",
    "filesmate/audio.svg",
    "filesmate/code.svg",
    "filesmate/configuration.svg",
    "filesmate/cpp.svg",
    "filesmate/csharp.svg",
    "filesmate/csv.svg",
    "filesmate/database.svg",
    "filesmate/document.svg",
    "filesmate/ebook.svg",
    "filesmate/folder.svg",
    "filesmate/folder-photo-back.svg",
    "filesmate/folder-photo-front.svg",
    "filesmate/cad-part.svg",
    "filesmate/cad-assembly.svg",
    "filesmate/cad-drawing.svg",
    "filesmate/generic.svg",
    "filesmate/go.svg",
    "filesmate/html.svg",
    "filesmate/image.svg",
    "filesmate/java.svg",
    "filesmate/javascript.svg",
    "filesmate/json.svg",
    "filesmate/link.svg",
    "filesmate/log.svg",
    "filesmate/markdown.svg",
    "filesmate/pdf.svg",
    "filesmate/presentation.svg",
    "filesmate/python.svg",
    "filesmate/rar.svg",
    "filesmate/rust.svg",
    "filesmate/sevenzip.svg",
    "filesmate/spreadsheet.svg",
    "filesmate/system.svg",
    "filesmate/tar.svg",
    "filesmate/text.svg",
    "filesmate/toml.svg",
    "filesmate/typescript.svg",
    "filesmate/video.svg",
    "filesmate/word.svg",
    "filesmate/xml.svg",
    "filesmate/yaml.svg",
    "filesmate/zip.svg",
];
impl AssetSource for Assets {
    fn load(&self,path:&str)->Result<Option<Cow<'static,[u8]>>> {
        if path.starts_with("commands/") {
            return Ok(crate::ui_catalog::Glyph::asset(path).map(Cow::Borrowed));
        }
        if let Some(name) = path.strip_prefix("tag-icons/").and_then(|path| path.strip_suffix(".svg")) {
            return Ok(crate::host_tags::icons::asset(name).map(Cow::Borrowed));
        }
        #[cfg(feature = "c-folder-cover-v4")]
        if let Some(svg) = cover_c_quality_assets::load(path) {
            return Ok(Some(Cow::Owned(svg)));
        }
        // All badge sources are static FilesMate assets. Rotate their actual
        // artwork, including logos, in the SVG coordinate space; no overlays.
        if let Some(tag)=path.strip_prefix("filesmate/folder-insert/") {
            let Some((tilt,kind))=tag.split_once('/') else{return Ok(None)};
            if !matches!(tilt,"left"|"right"|"center"|"single") || kind.contains('/') || !kind.ends_with(".svg") {return Ok(None);}
            let src=format!("filesmate/{kind}");
            if !NAMES.contains(&src.as_str()){return Ok(None);}
            let Some(bytes)=self.load(&src)? else{return Ok(None)};
            let Some(svg)=std::str::from_utf8(&bytes).ok().filter(|s|s.contains("viewBox=\"0 0 128 128\"")) else{return Ok(None)};
            let (Some(start),Some(end))=(svg.find('>'),svg.rfind("</svg>")) else{return Ok(None)};
            let degrees=match tilt {"left"=>-6,"right"=>6,_=>0};
            let artwork=&svg[start+1..end];
            let out=format!("{}<g transform=\"rotate({degrees} 64 64)\">{}</g></svg>",&svg[..=start],artwork);
            return Ok(Some(Cow::Owned(out.into_bytes())));
        }
        let bytes:&'static[u8]=match path {
            "filesmate/pia00407.jpg" => include_bytes!("../assets/settings/pia00407.jpg"),
            "filesmate/pia18033.jpg" => include_bytes!("../assets/settings/pia18033.jpg"),
            "filesmate/pia00405.jpg" => include_bytes!("../assets/settings/pia00405.jpg"),
            "filesmate/system-pointer.png" => include_bytes!("../assets/settings/system-pointer.png"),
            "filesmate/destination-cloud.svg" => include_bytes!("../assets/file-icons/destination-cloud.svg"),
            "filesmate/destination-recycle.svg" => include_bytes!("../assets/file-icons/destination-recycle.svg"),
            "filesmate/destination-tools.svg" => include_bytes!("../assets/file-icons/destination-tools.svg"),
            "filesmate/destination-home.svg" => include_bytes!("../assets/file-icons/destination-home.svg"),
            "filesmate/brand-c.svg" => include_bytes!("../assets/brand-c.svg"),
            "filesmate/cover-c-deep-rear.svg" => include_bytes!("../assets/file-icons/format/cover-c-deep-rear.svg"),
            "filesmate/folder.png" => include_bytes!("../assets/file-icons/folder.png"),
            "filesmate/document.png" => include_bytes!("../assets/file-icons/document.png"),
            "filesmate/image.png" => include_bytes!("../assets/file-icons/image.png"),
            "filesmate/audio.png" => include_bytes!("../assets/file-icons/audio.png"),
            "filesmate/video.png" => include_bytes!("../assets/file-icons/video.png"),
            "filesmate/archive.png" => include_bytes!("../assets/file-icons/archive.png"),
            "filesmate/archive.svg" => include_bytes!("../assets/file-icons/format/archive.svg"),
            "filesmate/audio.svg" => include_bytes!("../assets/file-icons/format/audio.svg"),
            "filesmate/code.svg" => include_bytes!("../assets/file-icons/format/code.svg"),
            "filesmate/configuration.svg" => include_bytes!("../assets/file-icons/format/configuration.svg"),
            "filesmate/cpp.svg" => include_bytes!("../assets/file-icons/format/cpp.svg"),
            "filesmate/csharp.svg" => include_bytes!("../assets/file-icons/format/csharp.svg"),
            "filesmate/csv.svg" => include_bytes!("../assets/file-icons/format/csv.svg"),
            "filesmate/database.svg" => include_bytes!("../assets/file-icons/format/database.svg"),
            "filesmate/document.svg" => include_bytes!("../assets/file-icons/format/document.svg"),
            "filesmate/ebook.svg" => include_bytes!("../assets/file-icons/format/ebook.svg"),
            "filesmate/folder.svg" => include_bytes!("../assets/file-icons/format/folder.svg"),
            "filesmate/folder-photo-back.svg" => include_bytes!("../assets/file-icons/format/folder-photo-back.svg"),
            "filesmate/folder-photo-front.svg" => include_bytes!("../assets/file-icons/format/folder-photo-front.svg"),
            #[cfg(feature = "c-folder-cover-v4")]
            "filesmate/cover-c-empty.svg" => include_bytes!("../assets/file-icons/format/cover-c-empty.svg"),
            #[cfg(feature = "c-folder-cover-v4")]
            "filesmate/cover-c-back.svg" => include_bytes!("../assets/file-icons/format/cover-c-back.svg"),
            #[cfg(feature = "c-folder-cover-v4")]
            "filesmate/cover-c-front.svg" => include_bytes!("../assets/file-icons/format/cover-c-front.svg"),
            #[cfg(feature = "c-folder-cover-v4")]
            "filesmate/cover-c-child-folder.svg" => include_bytes!("../assets/file-icons/format/cover-c-child-folder.svg"),
            "filesmate/cad-part.svg" => include_bytes!("../assets/file-icons/format/cad-part.svg"),
            "filesmate/cad-assembly.svg" => include_bytes!("../assets/file-icons/format/cad-assembly.svg"),
            "filesmate/cad-drawing.svg" => include_bytes!("../assets/file-icons/format/cad-drawing.svg"),
            "filesmate/generic.svg" => include_bytes!("../assets/file-icons/format/generic.svg"),
            "filesmate/go.svg" => include_bytes!("../assets/file-icons/format/go.svg"),
            "filesmate/html.svg" => include_bytes!("../assets/file-icons/format/html.svg"),
            "filesmate/image.svg" => include_bytes!("../assets/file-icons/format/image.svg"),
            "filesmate/java.svg" => include_bytes!("../assets/file-icons/format/java.svg"),
            "filesmate/javascript.svg" => include_bytes!("../assets/file-icons/format/javascript.svg"),
            "filesmate/json.svg" => include_bytes!("../assets/file-icons/format/json.svg"),
            "filesmate/link.svg" => include_bytes!("../assets/file-icons/format/link.svg"),
            "filesmate/log.svg" => include_bytes!("../assets/file-icons/format/log.svg"),
            "filesmate/markdown.svg" => include_bytes!("../assets/file-icons/format/markdown.svg"),
            "filesmate/pdf.svg" => include_bytes!("../assets/file-icons/format/pdf.svg"),
            "filesmate/presentation.svg" => include_bytes!("../assets/file-icons/format/presentation.svg"),
            "filesmate/python.svg" => include_bytes!("../assets/file-icons/format/python.svg"),
            "filesmate/rar.svg" => include_bytes!("../assets/file-icons/format/rar.svg"),
            "filesmate/rust.svg" => include_bytes!("../assets/file-icons/format/rust.svg"),
            "filesmate/sevenzip.svg" => include_bytes!("../assets/file-icons/format/sevenzip.svg"),
            "filesmate/spreadsheet.svg" => include_bytes!("../assets/file-icons/format/spreadsheet.svg"),
            "filesmate/system.svg" => include_bytes!("../assets/file-icons/format/system.svg"),
            "filesmate/tar.svg" => include_bytes!("../assets/file-icons/format/tar.svg"),
            "filesmate/text.svg" => include_bytes!("../assets/file-icons/format/text.svg"),
            "filesmate/toml.svg" => include_bytes!("../assets/file-icons/format/toml.svg"),
            "filesmate/typescript.svg" => include_bytes!("../assets/file-icons/format/typescript.svg"),
            "filesmate/video.svg" => include_bytes!("../assets/file-icons/format/video.svg"),
            "filesmate/word.svg" => include_bytes!("../assets/file-icons/format/word.svg"),
            "filesmate/xml.svg" => include_bytes!("../assets/file-icons/format/xml.svg"),
            "filesmate/yaml.svg" => include_bytes!("../assets/file-icons/format/yaml.svg"),
            "filesmate/zip.svg" => include_bytes!("../assets/file-icons/format/zip.svg"),
            _=>return Ok(None),
        };
        Ok(Some(Cow::Borrowed(bytes)))
    }
    fn list(&self,path:&str)->Result<Vec<SharedString>> {
        Ok(NAMES.iter().chain(crate::ui_catalog::Glyph::PATHS).copied().filter(|name|name.starts_with(path)).map(SharedString::from).collect())
    }
}
pub fn brand(side:f32)->Img {bundled::icon("filesmate/brand-c.svg".into(),side)}
pub(crate) fn bundled_icon_path(name:&str,is_dir:bool)->SharedString {
    let ext=std::path::Path::new(name).extension().and_then(|v|v.to_str()).unwrap_or("").to_ascii_lowercase();
    bundled_suffix_path(&ext,is_dir)
}
fn bundled_suffix_path(ext:&str,is_dir:bool)->SharedString {
    let kind = if is_dir { "folder" } else { fm_preview::thumbnails::bundled_file_kind(ext) };
    SharedString::from(format!("filesmate/{kind}.svg"))
}

pub(crate) fn folder_insert_icon(directory: bool, suffix: &str, side: f32, tilt:i8, single:bool) -> Img {
    let normal=bundled_suffix_path(suffix,directory);
    let kind=normal.strip_prefix("filesmate/").expect("bundled file asset namespace");
    if tilt==0 && !matches!(kind,"text.svg"|"pdf.svg"|"zip.svg"){return bundled::icon(normal,side);}
    let pose=if single {"single"}else if tilt<0{"left"}else if tilt>0{"right"}else{"center"};
    bundled::icon(SharedString::from(format!("filesmate/folder-insert/{pose}/{kind}")),side)
}

#[::core::prelude::v1::test]
fn folder_art_rotates_one_intact_copy_of_each_file_icon() {
    for kind in ["generic", "video", "pdf"] {
        let original = Assets.load(&format!("filesmate/{kind}.svg")).unwrap().unwrap();
        let original = std::str::from_utf8(&original).unwrap();
        let art = &original[original.find('>').unwrap()+1..original.rfind("</svg>").unwrap()];
        for pose in ["left", "center", "right"] {
            let svg = Assets.load(&format!("filesmate/folder-insert/{pose}/{kind}.svg")).unwrap().unwrap();
            let svg = std::str::from_utf8(&svg).unwrap();
            assert_eq!(svg.matches(art).count(), 1);
            assert_eq!(svg.matches("<svg ").count(), 1);
        }
    }
}

pub fn bundled_file_icon(name: &str, is_dir: bool, side: f32) -> Img {
    let name = if !is_dir && std::path::Path::new(name).extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("apng")) { "image.png" } else { name };
    bundled::icon(bundled_icon_path(name, is_dir), side)
}
pub fn system_file_icon(name: &str, is_dir: bool, side: f32) -> Img {
    system::icon(name, is_dir, side, bundled_icon_path(name, is_dir))
}
#[path = "shell_locations.rs"]
pub(crate) mod locations;

/// Navigation conveys a location without probing folder contents. The neutral
/// silhouette is the same existing asset used while thumbnail occupancy is unknown.
pub(crate) fn navigation_directory(letter: Option<char>, side: f32, theme: &fm_contracts::ThemeSnapshot) -> AnyElement {
    if system::enabled() {
        if theme.explorer && letter.is_some() {
            return locations::drive(letter, false, side, theme.muted).into_any_element();
        }
        return system_file_icon("", true, side).into_any_element();
    }
    if letter.is_some() {
        return crate::chrome_ui::Icon::SidebarDrive(letter).render(theme, side, theme.muted).into_any_element();
    }
    bundled_file_icon("", true, side).into_any_element()
}

fn resource_extension(entry: &fm_contracts::Entry) -> Option<&str> {
    if entry.is_dir || entry.is_link
        || !(entry.details.verification.verified() || entry.details.verification.pending()) {
        return None;
    }
    let ext = entry.file.path.extension()?.to_str()?;
    (ext.eq_ignore_ascii_case("exe") || ext.eq_ignore_ascii_case("lnk")
        || ext.eq_ignore_ascii_case("ico")).then_some(ext)
}

pub(crate) fn entry_icon(entry: &fm_contracts::Entry, side: f32) -> Img {
    entry_icon_with_viewport(entry, side, None)
}

pub(crate) fn entry_icon_with_viewport(entry: &fm_contracts::Entry, side: f32, viewport: Option<u64>) -> Img {
    system::embedded_entry_icon(entry, side, viewport)
        .unwrap_or_else(|| file_icon_with_viewport(&entry.name, entry.is_dir, side, viewport))
}

pub(crate) fn launcher_entry_icon(entry: &fm_contracts::Entry, available: bool, side: f32) -> AnyElement {
    let icon = if available { entry_icon(entry, side) } else { file_icon(&entry.name, entry.is_dir, side) };
    system::visible_icon(icon, side).into_any_element()
}

pub fn file_icon(name: &str, is_dir: bool, side: f32) -> Img {
    file_icon_with_viewport(name, is_dir, side, None)
}

pub(crate) fn file_icon_with_viewport(name: &str, is_dir: bool, side: f32, viewport: Option<u64>) -> Img {
    if system::enabled() {
        system::type_icon(name, is_dir, side, bundled_icon_path(name, is_dir), viewport)
    } else {
        bundled_file_icon(name, is_dir, side)
    }
}

/// Windows system arrow, used by opening-mode illustrations.
pub fn pointer(side: f32) -> Img { img("filesmate/system-pointer.png").size(px(side)).flex_shrink_0().object_fit(ObjectFit::Contain) }

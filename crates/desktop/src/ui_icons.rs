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
            let (height,tag)=if let Some(rest)=tag.strip_prefix("pocket/"){
                let Some((v,t))=rest.split_once('/') else{return Ok(None)};
                let Some(height)=v.parse::<u16>().ok().filter(|n|(112..=256).contains(n) && n%4==0) else{return Ok(None)};
                (Some(height),t)
            }else{(None,tag)};
            let Some((tilt,kind))=tag.split_once('/') else{return Ok(None)};
            if !matches!(tilt,"left"|"right"|"center"|"single") || kind.contains('/') || !kind.ends_with(".svg") {return Ok(None);}
            let src=format!("filesmate/{kind}");
            if !NAMES.contains(&src.as_str()){return Ok(None);}
            let Some(bytes)=self.load(&src)? else{return Ok(None)};
            let Some(svg)=std::str::from_utf8(&bytes).ok().filter(|s|s.contains("viewBox=\"0 0 128 128\"")) else{return Ok(None)};
            let (Some(start),Some(end))=(svg.find('>'),svg.rfind("</svg>")) else{return Ok(None)};
            let degrees=match tilt {"left"=>-6,"right"=>6,_=>0};
            let artwork=&svg[start+1..end];
            if let Some(height)=height {
                // Keep the top of the real art and its badge at their original
                // aspect. The lower section of the same file extends into the
                // sleeve. This also carries the artwork's own shadow beneath the front.
                let lower=height-56;
                let out=format!(r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="128" height="{height}" viewBox="0 0 128 {height}" fill="none"><defs><g id="fm-print">{artwork}</g></defs><g transform="rotate({degrees} 64 64)"><svg x="0" y="0" width="128" height="56" viewBox="0 0 128 56" overflow="hidden"><use xlink:href="#fm-print"/></svg><svg x="0" y="56" width="128" height="{lower}" viewBox="0 56 128 72" preserveAspectRatio="none" overflow="hidden"><use xlink:href="#fm-print"/></svg></g></svg>"##);
                return Ok(Some(Cow::Owned(out.into_bytes())));
            }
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
        Ok(NAMES.iter().copied().filter(|name|name.starts_with(path)).map(SharedString::from).collect())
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

#[cfg(feature = "c-folder-cover-v4")]
pub(crate) fn pocket_file_icon(suffix:&str,side:f32,height:f32,tilt:i8)->Img {
    let normal=bundled_suffix_path(suffix,false);
    let kind=normal.strip_prefix("filesmate/").expect("bundled file namespace");
    let pose=match tilt.cmp(&0){std::cmp::Ordering::Less=>"left",std::cmp::Ordering::Greater=>"right",_=>"center"};
    // Quantize the depth to keep the existing asset cache bounded during zoom.
    let units=((height/side*32.).round().clamp(28.,64.) as u16)*4;
    let path=SharedString::from(format!("filesmate/folder-insert/pocket/{units}/{pose}/{kind}"));
    bundled::icon(path,height.max(side)).w(px(side)).h(px(height)).object_fit(ObjectFit::Fill)
}

pub fn bundled_file_icon(name: &str, is_dir: bool, side: f32) -> Img {
    let name = if !is_dir && std::path::Path::new(name).extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("apng")) { "image.png" } else { name };
    bundled::icon(bundled_icon_path(name, is_dir), side)
}
pub fn system_file_icon(name: &str, is_dir: bool, side: f32) -> Img {
    system::icon(name, is_dir, side, bundled_icon_path(name, is_dir))
}
/// Navigation conveys a location without probing folder contents. The neutral
/// silhouette is the same existing asset used while thumbnail occupancy is unknown.
pub(crate) fn navigation_directory(letter: Option<char>, side: f32, theme: &fm_contracts::ThemeSnapshot) -> AnyElement {
    if system::enabled() {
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
    (ext.eq_ignore_ascii_case("exe") || ext.eq_ignore_ascii_case("lnk")).then_some(ext)
}

pub(crate) fn embedded_entry_icon(entry:&fm_contracts::Entry,side:f32)->Option<Img> {
    // The worker verifies the snapshot's identity and version before opening resources.
    let ext = resource_extension(entry)?;
    if ext.eq_ignore_ascii_case("exe") {
        Some(system::executable(entry.file.clone(), Some((entry.size, entry.modified_ms)), side,
            bundled_icon_path(&entry.name, false)))
    } else {
        Some(system::application_shortcut(entry, side))
    }
}
pub(crate) fn entry_icon(entry:&fm_contracts::Entry,side:f32)->Img {
    embedded_entry_icon(entry,side).unwrap_or_else(||file_icon(&entry.name,entry.is_dir,side))
}

pub(crate) fn launcher_entry_icon(entry: &fm_contracts::Entry, available: bool, side: f32) -> AnyElement {
    let icon = if available { entry_icon(entry, side) } else { file_icon(&entry.name, entry.is_dir, side) };
    system::visible_icon(icon, side).into_any_element()
}

pub fn file_icon(name: &str, is_dir: bool, side: f32) -> Img {
    if system::enabled() { system_file_icon(name, is_dir, side) }
    else { bundled_file_icon(name, is_dir, side) }
}

/// Windows system arrow, used by opening-mode illustrations.
pub fn pointer(side: f32) -> Img { img("filesmate/system-pointer.png").size(px(side)).flex_shrink_0().object_fit(ObjectFit::Contain) }

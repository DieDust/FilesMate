//! Read-only registered capability probe. Registration alone is not rendering proof.
use serde::Serialize;
use std::{io, path::Path};
use windows::{
    Win32::System::Registry::{HKEY_CLASSES_ROOT, RRF_RT_REG_SZ, RegGetValueW},
    core::PCWSTR,
};
#[derive(Debug, Clone, Serialize)]
pub struct Capability {
    pub extension: String,
    pub preview_handler: Option<String>,
    pub thumbnail_provider: Option<String>,
}
fn value(key: &str) -> Option<String> {
    let key: Vec<u16> = key.encode_utf16().chain(Some(0)).collect();
    let mut b = [0u16; 2048];
    let mut size = (b.len() * 2) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CLASSES_ROOT,
            PCWSTR(key.as_ptr()),
            PCWSTR::null(),
            RRF_RT_REG_SZ,
            None,
            Some(b.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if status.0 != 0 || size < 2 || size as usize > b.len() * 2 || size % 2 != 0 {
        return None;
    }
    let n = size as usize / 2;
    String::from_utf16(b[..n].strip_suffix(&[0]).unwrap_or(&b[..n])).ok()
}
fn handler(ext: &str, class: &str) -> Option<String> {
    let association = format!(".{ext}");
    let mut keys = vec![
        association.clone(),
        format!("SystemFileAssociations\\{association}"),
    ];
    if let Some(p) = value(&association).filter(|s| s.len() <= 256 && !s.contains('\\')) {
        keys.push(p);
    }
    keys.into_iter().find_map(|k| {
        value(&format!("{k}\\shellex\\{class}"))
            .filter(|s| s.len() == 38 && s.starts_with('{') && s.ends_with('}'))
    })
}
pub fn probe(path: &Path) -> Capability {
    let extension = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if extension.len() > 16 || !extension.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Capability {
            extension,
            preview_handler: None,
            thumbnail_provider: None,
        };
    }
    Capability {
        preview_handler: handler(&extension, "{8895b1c6-b41f-4c1c-a562-0d564250836f}"),
        thumbnail_provider: handler(&extension, "{e357fccd-a995-4576-b01f-234630154e96}"),
        extension,
    }
}
/// Existing bounded thumbnail adapter. Never activates Office/WPS or a preview handler.
pub fn poster(file: &fm_contracts::LocatedFile) -> io::Result<Vec<u8>> {
    crate::verify(file)?;
    crate::thumbnail_preview::render(file)
}

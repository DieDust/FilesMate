use std::{io, path::{Component, Path, PathBuf, Prefix}};
use fm_contracts::FileId;

pub const MAX_EDGE: u16 = 256;
pub(crate) const HEADER: usize = 12;
pub(crate) const MAGIC: [u8; 8] = *b"FMIC\x01\0\0\0";
pub(crate) const MAX_FRAME: usize = HEADER + MAX_EDGE as usize * MAX_EDGE as usize * 4;

#[derive(Clone, Debug, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct IconFile {
    pub(crate) path: PathBuf,
    pub(crate) id: FileId,
    pub(crate) stamp: Option<(u64,u64)>,
}
pub(crate) const MAX_REQUEST: usize = 64 * 1024;

#[derive(Clone, Debug, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct IconKey {
    pub directory: bool,
    pub extension: String,
    pub pixels: u16,
    pub(crate) file: Option<IconFile>,
}
impl IconKey {
    pub fn is_resource(&self) -> bool {
        self.file.is_some()
    }
    pub fn for_name(name: &str, directory: bool, logical_edge: f32, scale: f32) -> Self {
        let wanted = if logical_edge.is_finite() && scale.is_finite() && logical_edge > 0. && scale > 0. {
            (logical_edge * scale).ceil().clamp(16., MAX_EDGE as f32) as u16
        } else {
            32
        };
        let pixels = [16, 24, 32, 48, 64, 96, 128, 192, 256]
            .into_iter()
            .find(|edge| *edge >= wanted)
            .unwrap();
        let extension = Path::new(name)
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or("");
        let extension = if !directory
            && extension.len() <= 32
            && extension
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
        {
            extension.to_ascii_lowercase()
        } else {
            String::new()
        };
        Self {
            directory,
            extension,
            pixels,
            file:None,
        }
    }
    pub fn for_executable(path:PathBuf, id:FileId, stamp:Option<(u64,u64)>,
        logical_edge:f32, scale:f32) -> Option<Self> {
        let mut key=Self::for_name("application.exe",false,logical_edge,scale);
        key.file=Some(IconFile{path,id,stamp});
        key.validate().ok().map(|_|key)
    }
    pub fn for_application_shortcut(path:PathBuf,id:FileId,stamp:(u64,u64),
        logical_edge:f32,scale:f32) -> Option<Self> {
        let mut key=Self::for_name("application.lnk",false,logical_edge,scale);
        key.file=Some(IconFile{path,id,stamp:Some(stamp)});
        key.validate().ok().map(|_|key)
    }
    pub(crate) fn validate(&self) -> io::Result<()> {
        if self.pixels < 16
            || self.pixels > MAX_EDGE
            || self.extension.len() > 32
            || !self
                .extension
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
            || (self.directory && !self.extension.is_empty())
        {
            return Err(io::Error::other("Invalid system icon key"));
        }
        if let Some(file)=&self.file {
            let path=&file.path;
            if self.directory || !matches!(self.extension.as_str(),"exe"|"lnk")
                || (self.extension=="lnk" && file.stamp.is_none())
                || file.id.volume==0 || file.id.object==0
                || !path.is_absolute()
                || !matches!(path.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)))
                || path.components().any(|part|matches!(part,Component::ParentDir|Component::CurDir))
                || path.extension().and_then(|ext|ext.to_str()).is_none_or(|ext|!ext.eq_ignore_ascii_case(&self.extension))
                || path.to_str().is_none_or(|literal|literal.len()>MAX_REQUEST/4
                    || literal.chars().any(|c|c.is_control())) {
                return Err(io::Error::other("Invalid file icon request"));
            }
        }
        Ok(())
    }
}

/// Straight-alpha BGRA, matching GPUI's image decoder (which unpremultiplies SVGs).
pub struct Pixels {
    pub edge: u16,
    pub bgra: Vec<u8>,
}
pub(crate) fn decode(frame: &[u8], key: &IconKey) -> io::Result<Pixels> {
    key.validate()?;
    if frame.len() < HEADER || frame[..8] != MAGIC || frame[10..12] != [0, 0] {
        return Err(io::Error::other("Invalid icon frame header"));
    }
    let edge = u16::from_le_bytes([frame[8], frame[9]]);
    let expected = HEADER + edge as usize * edge as usize * 4;
    if edge != key.pixels || expected > MAX_FRAME || frame.len() != expected {
        return Err(io::Error::other("Invalid icon frame dimensions or payload"));
    }
    let bgra = frame[HEADER..].to_vec();
    if bgra
        .chunks_exact(4)
        .any(|pixel| pixel[3] == 0 && pixel[..3] != [0, 0, 0])
    {
        return Err(io::Error::other("Transparent icon pixels contain a matte"));
    }
    Ok(Pixels { edge, bgra })
}

/// Recover coverage from two DrawIconEx results, including legacy AND masks.
/// Drawing over black supplies premultiplied BGR; unpremultiply it for GPUI.
/// Never invent opaque
/// alpha from an all-zero native alpha plane or place a white matte behind it.
pub(crate) fn recover_alpha(black: &[u8], white: &[u8]) -> io::Result<Vec<u8>> {
    if black.len() != white.len() || black.len() % 4 != 0 {
        return Err(io::Error::other("Invalid matte lengths"));
    }
    let mut output = Vec::with_capacity(black.len());
    for (dark, light) in black.chunks_exact(4).zip(white.chunks_exact(4)) {
        if (0..3).any(|channel| light[channel] < dark[channel]) {
            return Err(io::Error::other("XOR/inverting icon cannot be represented as RGBA"));
        }
        let transmission = (0..3).map(|channel| light[channel] - dark[channel]).max().unwrap();
        let alpha = 255 - transmission;
        let straight = |channel: u8| {
            if alpha == 0 {
                0
            } else {
                ((channel.min(alpha) as u16 * 255 + alpha as u16 / 2) / alpha as u16) as u8
            }
        };
        output.extend_from_slice(&[straight(dark[0]), straight(dark[1]), straight(dark[2]), alpha]);
    }
    Ok(output)
}

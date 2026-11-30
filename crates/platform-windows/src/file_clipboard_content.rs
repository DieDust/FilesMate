use super::*;
use std::sync::LazyLock;

const CF_DIB: u32 = 8;
const CF_UNICODETEXT: u32 = 13;
const CF_HDROP: u32 = 15;
const CF_DIBV5: u32 = 17;
const MAX_TEXT_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_CONTENT_BYTES: usize = 64 * 1024 * 1024;

pub enum DirectoryPaste {
    Files(Snapshot),
    Text { text: String, markdown: bool },
    Image { format: ImageClipboardFormat, bytes: Vec<u8>, name: Option<String> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageClipboardFormat {
    Png,
    Jpeg,
    Gif,
    Webp,
    Dib,
}

struct Formats {
    markdown: [u32; 2],
    image: [(u32, ImageClipboardFormat); 7],
    filename: u32,
}

static FORMATS: LazyLock<Formats> = LazyLock::new(|| {
    use ImageClipboardFormat::*;
    let register = |name: windows_core::PCWSTR| unsafe { RegisterClipboardFormatW(name.0) };
    Formats {
        markdown: [register(windows_core::w!("text/markdown")), register(windows_core::w!("text/x-markdown"))],
        image: [
            (register(windows_core::w!("GIF")), Gif),
            (register(windows_core::w!("image/gif")), Gif),
            (register(windows_core::w!("PNG")), Png),
            (register(windows_core::w!("image/png")), Png),
            (register(windows_core::w!("JFIF")), Jpeg),
            (register(windows_core::w!("image/jpeg")), Jpeg),
            (register(windows_core::w!("image/webp")), Webp),
        ],
        filename: register(windows_core::w!("FileNameW")),
    }
});

pub fn paste_available() -> bool {
    [CF_HDROP, CF_UNICODETEXT, CF_DIBV5, CF_DIB].into_iter().any(available)
        || FORMATS.markdown.into_iter().any(available)
        || FORMATS.image.iter().any(|(id, _)| available(*id))
}

/// Snapshot the best supported representation while one clipboard ownership is held.
/// A present file list is authoritative, including its existing cut/copy semantics.
pub fn read_for_paste(owner: isize) -> io::Result<Option<DirectoryPaste>> {
    let _open = open(owner)?;
    if available(CF_HDROP) {
        return read_open_files().map(|files| Some(DirectoryPaste::Files(files)));
    }

    let name = image_name().ok().flatten();
    let named_format = name.as_deref().and_then(ImageClipboardFormat::from_name);
    let mut image_error = None;
    let mut image = |id, format| match with_bytes(id, MAX_CONTENT_BYTES, |bytes| {
        format_matches(format, bytes).then(|| bytes.to_vec())
    }) {
        Ok(Some(Some(bytes))) => Some(DirectoryPaste::Image { format, bytes, name: name.clone() }),
        Ok(Some(None)) => {
            image_error = Some(io::Error::new(io::ErrorKind::InvalidData, "Clipboard image data is invalid"));
            None
        }
        Ok(None) => None,
        Err(error) => {
            image_error = Some(error);
            None
        }
    };
    // When a producer also advertises a compatible source name, prefer the
    // corresponding native bytes over a re-encoded compatibility representation.
    for (id, format) in FORMATS.image.into_iter()
        .filter(|(_, format)| Some(*format) == named_format)
        .chain(FORMATS.image.into_iter().filter(|(_, format)| Some(*format) != named_format))
        .chain([(CF_DIBV5, ImageClipboardFormat::Dib), (CF_DIB, ImageClipboardFormat::Dib)])
    {
        if let Some(data) = image(id, format) {
            return Ok(Some(data));
        }
    }
    if let Some(error) = image_error {
        return Err(error);
    }

    for id in FORMATS.markdown {
        if let Some(Some(text)) = with_bytes(id, MAX_TEXT_BYTES, markdown_text)? {
            return Ok(Some(DirectoryPaste::Text { text, markdown: true }));
        }
    }
    let text = with_bytes(CF_UNICODETEXT, MAX_TEXT_BYTES, unicode_text)?.flatten();
    Ok(text.map(|text| DirectoryPaste::Text { text, markdown: false }))
}

impl ImageClipboardFormat {
    pub fn from_name(name: &str) -> Option<Self> {
        let extension = std::path::Path::new(name).extension()?.to_str()?;
        match extension.to_ascii_lowercase().as_str() {
            "png" => Some(Self::Png),
            "jpg" | "jpeg" | "jpe" | "jfif" => Some(Self::Jpeg),
            "gif" => Some(Self::Gif),
            "webp" => Some(Self::Webp),
            _ => None,
        }
    }
}

fn available(format: u32) -> bool {
    format != 0 && unsafe { IsClipboardFormatAvailable(format) != 0 }
}

fn with_bytes<T>(format: u32, limit: usize, read: impl FnOnce(&[u8]) -> T) -> io::Result<Option<T>> {
    if !available(format) {
        return Ok(None);
    }
    let memory = unsafe { GetClipboardData(format) };
    if memory.is_null() {
        return Err(io::Error::last_os_error());
    }
    let size = unsafe { GlobalSize(memory) };
    if size == 0 || size > limit {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "Clipboard data exceeds its size limit or is empty"));
    }
    let data = unsafe { GlobalLock(memory) }.cast::<u8>();
    if data.is_null() {
        return Err(io::Error::last_os_error());
    }
    struct Locked(Raw);
    impl Drop for Locked {
        fn drop(&mut self) {
            unsafe { GlobalUnlock(self.0) };
        }
    }
    let _locked = Locked(memory);
    Ok(Some(read(unsafe { std::slice::from_raw_parts(data, size) })))
}

fn image_name() -> io::Result<Option<String>> {
    // FileNameW exists for a single named item. Treat it only as a name hint.
    // The producer's path is never read or used to construct a destination path.
    let name = with_bytes(FORMATS.filename, 64 * 1024, unicode_text)?.flatten();
    Ok(name.and_then(|name| {
        std::path::Path::new(&name).file_name()?.to_str().map(str::to_owned)
    }))
}

fn unicode_text(bytes: &[u8]) -> Option<String> {
    let mut units = Vec::new();
    for unit in bytes.chunks_exact(2) {
        let value = u16::from_le_bytes([unit[0], unit[1]]);
        if value == 0 {
            return (!units.is_empty()).then(|| String::from_utf16_lossy(&units));
        }
        units.push(value);
    }
    None
}

fn markdown_text(bytes: &[u8]) -> Option<String> {
    let bytes = bytes.split(|byte| *byte == 0).next()?;
    let text = std::str::from_utf8(bytes).ok()?.trim_start_matches('\u{feff}');
    (!text.is_empty()).then(|| text.to_owned())
}

fn format_matches(format: ImageClipboardFormat, bytes: &[u8]) -> bool {
    match format {
        ImageClipboardFormat::Png => bytes.starts_with(b"\x89PNG\r\n\x1a\n") && bytes.len() >= 33,
        ImageClipboardFormat::Jpeg => bytes.starts_with(b"\xff\xd8\xff") && bytes.len() > 3,
        ImageClipboardFormat::Gif => (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) && bytes.len() >= 13,
        ImageClipboardFormat::Webp => bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"),
        ImageClipboardFormat::Dib => bytes.get(..4)
            .is_some_and(|size| matches!(u32::from_le_bytes(size.try_into().unwrap()), 12 | 40 | 52 | 56 | 108 | 124)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_decoders_respect_format_and_terminators() {
        let bytes: Vec<u8> = "甲\r\n🙂\0padding".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(unicode_text(&bytes).as_deref(), Some("甲\r\n🙂"));
        assert_eq!(unicode_text(&bytes[..2]), None);
        assert_eq!(markdown_text(b"# title\n\0pad").as_deref(), Some("# title\n"));
        assert_eq!(markdown_text(b"\xff"), None);
    }

    #[test]
    fn name_extensions_and_encoded_bytes_must_agree() {
        assert_eq!(ImageClipboardFormat::from_name("照片.JPEG"), Some(ImageClipboardFormat::Jpeg));
        assert_eq!(ImageClipboardFormat::from_name("photo.png.exe"), None);
        assert!(!format_matches(ImageClipboardFormat::Png, b"\xff\xd8\xff\x00"));
        assert!(format_matches(ImageClipboardFormat::Jpeg, b"\xff\xd8\xff\x00"));
    }
}

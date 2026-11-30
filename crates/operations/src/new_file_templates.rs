//! Immutable, version-controlled payloads. No file I/O in the template provider.
use fm_contracts::NewFileFormat;

pub fn content(format: &NewFileFormat) -> &'static [u8] {
    match format {
        NewFileFormat::Folder | NewFileFormat::Custom(_) => b"",
        NewFileFormat::Txt => b"\r\n",
        NewFileFormat::Word => include_bytes!("../templates/blank.docx"),
        NewFileFormat::Excel => include_bytes!("../templates/blank.xlsx"),
        NewFileFormat::PowerPoint => include_bytes!("../templates/blank.pptx"),
        NewFileFormat::Markdown => b"# Untitled\n\n",
        NewFileFormat::Csv => b"\"\",\"\"\r\n",
        NewFileFormat::Rtf => b"{\\rtf1\\ansi\\deff0{\\fonttbl{\\f0 Calibri;}}\\viewkind4\\uc1\\pard\\f0\\fs22\\par}\r\n",
        NewFileFormat::Html => b"<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<title>Untitled</title>\n</head>\n<body>\n</body>\n</html>\n",
        NewFileFormat::Json => b"{}\n",
    }
}

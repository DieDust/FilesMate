use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const MAX_REQUEST: usize = 64 * 1024;
pub const MAX_MESSAGE: usize = 8 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocumentKind {
    Word,
    LegacyWord,
    Spreadsheet,
    Csv,
    LegacySpreadsheet,
    Presentation,
    LegacyPresentation,
}

impl DocumentKind {
    pub fn from_path(path: &Path) -> Option<Self> {
        match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "docx" => Some(Self::Word),
            "doc" => Some(Self::LegacyWord),
            "xlsx" => Some(Self::Spreadsheet),
            "csv" => Some(Self::Csv),
            "xls" => Some(Self::LegacySpreadsheet),
            "pptx" => Some(Self::Presentation),
            "ppt" => Some(Self::LegacyPresentation),
            _ => None,
        }
    }

    pub fn snapshot_name(self) -> &'static str {
        match self {
            Self::Word => "document.docx",
            Self::LegacyWord => "document.doc",
            Self::Spreadsheet => "document.xlsx",
            Self::Csv => "document.csv",
            Self::LegacySpreadsheet => "document.xls",
            Self::Presentation => "document.pptx",
            Self::LegacyPresentation => "document.ppt",
        }
    }

    pub fn has_content_view(self) -> bool {
        matches!(self, Self::Word | Self::Spreadsheet | Self::Csv | Self::Presentation)
    }

    pub fn prefers_content_view(self) -> bool {
        matches!(self, Self::Spreadsheet)
    }

    pub fn handler_ids(self) -> (&'static str, &'static str) {
        match self {
            Self::Word | Self::LegacyWord => (
                "84F66100-FF7C-4FB4-B0C0-02CD7FB668FE",
                "0C7FEF07-DCD9-4120-9647-D1CE32F289CD",
            ),
            Self::Spreadsheet | Self::Csv | Self::LegacySpreadsheet => (
                "00020827-0000-0000-C000-000000000046",
                "E260F96C-8EF4-4C24-A2B9-455F1D116531",
            ),
            Self::Presentation | Self::LegacyPresentation => (
                "65235197-874B-4A07-BDC5-E65EA825B718",
                "A1BBCFD9-B54C-443D-BC56-0BC3840120DB",
            ),
        }
    }

    pub fn accepts_handler(self, clsid: &str) -> bool {
        let (office, wps) = self.handler_ids();
        clsid.eq_ignore_ascii_case(office) || clsid.eq_ignore_ascii_case(wps)
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct Bounds {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Bounds {
    pub fn valid(self) -> bool {
        self.width > 0
            && self.height > 0
            && self.x.checked_add(self.width).is_some()
            && self.y.checked_add(self.height).is_some()
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Request {
    pub nonce: String,
    pub parent: i64,
    pub client_pid: u32,
    pub source: PathBuf,
    pub snapshot_root: PathBuf,
    pub volume: u64,
    pub object: u64,
    pub bytes: u64,
    pub modified_ms: u64,
    pub clsid: String,
    #[serde(flatten)]
    pub bounds: Bounds,
}

impl Request {
    pub fn valid_nonce(&self) -> bool {
        let parts: Vec<_> = self.nonce.split('-').collect();
        parts.len() == 3
            && parts[0].parse::<u32>() == Ok(self.client_pid)
            && self.client_pid != 0
            && parts[1].parse::<u64>().is_ok()
            && parts[2].parse::<u128>().is_ok()
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Message<'a> {
    pub nonce: std::borrow::Cow<'a, str>,
    #[serde(flatten)]
    pub action: Action,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Action {
    Size(Bounds),
    Show,
    Hide,
    Close,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verifies_the_provider_for_each_office_document_kind() {
        let word = DocumentKind::from_path(Path::new("sample.DOCX")).unwrap();
        let (word_office, word_wps) = word.handler_ids();
        assert!(word.accepts_handler(word_office));
        assert!(word.accepts_handler(word_wps));
        assert!(!word.accepts_handler(DocumentKind::Spreadsheet.handler_ids().0));
        assert!(DocumentKind::from_path(Path::new("sample.docm")).is_none());
    }

    #[test]
    fn legacy_office_formats_keep_their_extension_in_the_provider_input() {
        for (legacy, modern, snapshot) in [
            ("draft.DOC", DocumentKind::Word, "document.doc"),
            ("table.xls", DocumentKind::Spreadsheet, "document.xls"),
            ("slides.ppt", DocumentKind::Presentation, "document.ppt"),
        ] {
            let kind = DocumentKind::from_path(Path::new(legacy)).unwrap();
            assert_eq!(kind.snapshot_name(), snapshot);
            assert_eq!(kind.handler_ids(), modern.handler_ids());
            assert!(!kind.has_content_view());
        }
    }

    #[test]
    fn csv_keeps_its_format_and_opens_in_the_spreadsheet_provider() {
        let kind = DocumentKind::from_path(Path::new("ledger.CSV")).unwrap();
        assert_eq!(kind.snapshot_name(), "document.csv");
        assert_eq!(kind.handler_ids(), DocumentKind::Spreadsheet.handler_ids());
        assert!(kind.has_content_view());
        assert!(!kind.prefers_content_view());
    }

    #[test]
    fn reads_resize_and_rejects_unknown_operations() {
        let message: Message<'_> = serde_json::from_str(
            r#"{"nonce":"a","type":"size","x":0,"y":2,"width":700,"height":400}"#,
        )
        .unwrap();
        assert!(matches!(message.action, Action::Size(rect) if rect.valid()));
        assert!(serde_json::from_str::<Message<'_>>(r#"{"nonce":"a","type":"execute"}"#).is_err());
        assert!(
            !Bounds {
                x: i32::MAX,
                y: 0,
                width: 1,
                height: 1
            }
            .valid()
        );
    }
}

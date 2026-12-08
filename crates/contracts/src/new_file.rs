//! Stable format identifiers, default extensions, and initial payloads.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NewFileFormat {
    Folder,
    Txt,
    Word,
    Excel,
    PowerPoint,
    Markdown,
    Csv,
    Rtf,
    Html,
    Json,
    Custom(CustomFileExtension),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct CustomFileExtension(String);

impl CustomFileExtension {
    pub fn parse(input: &str) -> Option<Self> {
        let input = input.trim();
        let extension = input.strip_prefix('.').unwrap_or(input);
        (1..=32).contains(&extension.len()).then_some(extension)
            .filter(|value| value.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')))
            .map(|value| Self(value.to_ascii_lowercase()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for CustomFileExtension {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value).ok_or("invalid custom file extension")
    }
}

impl From<CustomFileExtension> for String {
    fn from(extension: CustomFileExtension) -> Self {
        extension.0
    }
}

impl NewFileFormat {
    pub const ALL: [Self; 10] = [
        Self::Folder,
        Self::Txt,
        Self::Word,
        Self::Excel,
        Self::PowerPoint,
        Self::Markdown,
        Self::Csv,
        Self::Rtf,
        Self::Html,
        Self::Json,
    ];

    pub fn id(&self) -> &'static str {
        match self {
            Self::Folder => "folder",
            Self::Txt => "txt",
            Self::Word => "word",
            Self::Excel => "excel",
            Self::PowerPoint => "power_point",
            Self::Markdown => "markdown",
            Self::Csv => "csv",
            Self::Rtf => "rtf",
            Self::Html => "html",
            Self::Json => "json",
            Self::Custom(_) => "custom",
        }
    }

    pub fn extension(&self) -> Option<&str> {
        match self {
            Self::Folder => None,
            Self::Txt => Some("txt"),
            Self::Word => Some("docx"),
            Self::Excel => Some("xlsx"),
            Self::PowerPoint => Some("pptx"),
            Self::Markdown => Some("md"),
            Self::Csv => Some("csv"),
            Self::Rtf => Some("rtf"),
            Self::Html => Some("html"),
            Self::Json => Some("json"),
            Self::Custom(extension) => Some(extension.as_str()),
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Folder => "文件夹",
            Self::Txt => "TXT 文本",
            Self::Word => "Word 文档",
            Self::Excel => "Excel 工作簿",
            Self::PowerPoint => "PowerPoint 演示文稿",
            Self::Markdown => "Markdown 文档",
            Self::Csv => "CSV 表格",
            Self::Rtf => "RTF 文档",
            Self::Html => "HTML 页面",
            Self::Json => "JSON 文件",
            Self::Custom(_) => "新建文件",
        }
    }

    pub fn default_name(&self) -> String {
        match self {
            Self::Folder => "新建文件夹".into(),
            Self::Custom(extension) => format!("新建文件.{}", extension.as_str()),
            format => format!("新建{}.{}", format.label(), format.extension().unwrap()),
        }
    }

    /// Plain text can be saved with a user-chosen extension. Format-specific
    /// templates still require the suffix that identifies their payload.
    pub fn matches_extension(&self, name: &str) -> bool {
        matches!(self, Self::Txt) || self.extension().is_none_or(|expected| {
            std::path::Path::new(name)
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case(expected))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_can_be_created_as_a_script_without_relaxing_office_templates() {
        assert!(NewFileFormat::Txt.matches_extension("ces.py"));
        assert!(NewFileFormat::Txt.matches_extension("notes.TXT"));
        assert!(!NewFileFormat::Word.matches_extension("ces.py"));
        assert!(NewFileFormat::Word.matches_extension("ces.DOCX"));
    }
}

//! Indexed-file categories. Registered applications require a separate catalog projection.
use crate::syntax::{self, Expr, Term};
pub const CATEGORY_LIMIT: usize = 32;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Builtin {
    All,
    Applications,
    Executables,
    Documents,
    Images,
    Media,
    Folders,
}
impl Builtin {
    pub const ALL: [Self; 7] = [
        Self::All,
        Self::Applications,
        Self::Executables,
        Self::Documents,
        Self::Images,
        Self::Media,
        Self::Folders,
    ];
    pub fn id(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Applications => "Apps",
            Self::Executables => "Executables",
            Self::Documents => "Documents",
            Self::Images => "Images",
            Self::Media => "Media",
            Self::Folders => "Folders",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::Applications => "应用",
            Self::Executables => "独立程序",
            Self::Documents => "文档",
            Self::Images => "图片",
            Self::Media => "影音",
            Self::Folders => "文件夹",
        }
    }
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|b| b.id() == id)
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Category {
    pub id: String,
    pub name: String,
    pub builtin: Option<Builtin>,
    /// Canonical lowercase suffixes without dots.
    pub extensions: Vec<String>,
    pub visible: bool,
}
impl Category {
    pub fn defaults() -> Vec<Self> {
        Builtin::ALL
            .into_iter()
            .map(|b| Self {
                id: b.id().into(),
                name: b.label().into(),
                builtin: Some(b),
                extensions: vec![],
                visible: true,
            })
            .collect()
    }
    pub fn custom(id: &str, name: &str, extensions: &str) -> Result<Self, String> {
        let result = Self {
            id: id.into(),
            name: name.into(),
            builtin: None,
            extensions: syntax::parse_extensions(extensions)?,
            visible: true,
        };
        result.validate()?;
        Ok(result)
    }
    pub fn validate(&self) -> Result<(), String> {
        if self.id.is_empty()
            || self.id.len() > 64
            || !self
                .id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "_-".contains(c))
            || self.name.trim().is_empty()
            || self.name.encode_utf16().count() > 24
            || self.name.chars().any(char::is_control)
        {
            return Err("分类标识或名称无效".into());
        }
        match self.builtin {
            Some(b)
                if self.id != b.id() || self.name != b.label() || !self.extensions.is_empty() =>
            {
                Err("内置分类定义不可替换".into())
            }
            Some(_) => Ok(()),
            None if Builtin::from_id(&self.id).is_some() => {
                Err("自定义分类不能占用内置标识".into())
            }
            None => syntax::parse_extensions(&self.extensions.join(",")).map(|_| ()),
        }
    }
    /// Apps is catalog membership, never an exe suffix alias. Directory-only
    /// consumers retain the stricter indexed_expression contract below.
    pub fn search_expression(&self, catalog: bool) -> Result<Expr, String> {
        self.validate()?;
        if self.builtin == Some(Builtin::Applications) && catalog { return Ok(Expr::All); }
        self.indexed_expression()
    }
    pub fn indexed_expression(&self) -> Result<Expr, String> {
        self.validate()?;
        let extensions = match self.builtin {
            Some(Builtin::All) => return Ok(Expr::All),
            Some(Builtin::Applications) => {
                return Err("应用分类需要已注册应用目录；文件索引不能替代应用源".into());
            }
            Some(Builtin::Folders) => return Ok(Expr::Term(Term::Kind(true))),
            Some(Builtin::Executables) => "exe,com",
            Some(Builtin::Documents) => {
                "pdf,doc,docx,odt,rtf,xls,xlsx,ods,ppt,pptx,odp,txt,md,markdown,csv,tsv,log,epub,mobi,azw,azw3,pages,tex,nfo,readme"
            }
            Some(Builtin::Images) => "png,jpg,jpeg,gif,bmp,webp,tif,tiff,ico,heic",
            Some(Builtin::Media) => {
                "mp3,wav,flac,aac,m4a,wma,ogg,opus,aiff,mp4,mkv,avi,mov,wmv,webm,m4v,mpeg,mpg"
            }
            None => return syntax::extension_condition(&self.extensions.join(",")),
        };
        syntax::extension_condition(extensions)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn custom_categories_are_canonical_and_apps_never_alias_executables() {
        let pdf = Category::custom("pdf-only", "PDF", "*.PDF; .pdf,txt").unwrap();
        assert_eq!(pdf.extensions, vec!["pdf", "txt"]);
        assert!(pdf.indexed_expression().is_ok());
        assert!(Category::custom("Apps", "伪应用", "exe").is_err());
        let apps = Category::defaults()
            .into_iter()
            .find(|c| c.builtin == Some(Builtin::Applications))
            .unwrap();
        assert!(apps.indexed_expression().is_err());
        assert!(apps.search_expression(false).is_err());
        assert_eq!(apps.search_expression(true).unwrap(),Expr::All);
    }
}

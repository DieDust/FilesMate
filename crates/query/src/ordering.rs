//! Stable sort identifiers; the index projection orders the complete match set before paging.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SortColumn {
    #[default]
    Name,
    Location,
    Type,
    Size,
    Modified,
    Created,
    Extension,
    Attributes,
    Accessed,
    FullPath,
    Tags,
    Priority,
}
impl SortColumn {
    pub const AVAILABLE: [Self; 11] = [
        Self::Name,
        Self::Location,
        Self::Type,
        Self::Size,
        Self::Modified,
        Self::Created,
        Self::Extension,
        Self::Attributes,
        Self::Accessed,
        Self::FullPath,
        Self::Tags,
    ];
    pub fn id(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Location => "location",
            Self::Type => "type",
            Self::Size => "size",
            Self::Modified => "modified",
            Self::Created => "created",
            Self::Extension => "extension",
            Self::Attributes => "attributes",
            Self::Accessed => "accessed",
            Self::FullPath => "path",
            Self::Tags => "tags",
            Self::Priority => "priority",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Name => "名称",
            Self::Location => "位置",
            Self::Type => "类型",
            Self::Size => "大小",
            Self::Modified => "修改日期",
            Self::Created => "创建日期",
            Self::Extension => "扩展名",
            Self::Attributes => "属性",
            Self::Accessed => "访问日期",
            Self::FullPath => "完整路径",
            Self::Tags => "标签",
            Self::Priority => "优先级（需要应用排名）",
        }
    }
    pub fn from_id(id: &str) -> Option<Self> {
        Self::AVAILABLE
            .into_iter()
            .chain([Self::Priority])
            .find(|c| c.id() == id)
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SearchSort {
    pub column: SortColumn,
    pub descending: bool,
}

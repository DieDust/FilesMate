//! Application menu identities. Shell registrations are observations, never commands.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThirdPartyMode {
    Direct,
    #[default]
    MoreOptions,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MenuCommand {
    Cut,
    Copy,
    Paste,
    Recycle,
    Rename,
    Open,
    OpenWith,
    SelectSameType,
    InvertSelection,
    CopyPath,
    CreateShortcut,
    Tags,
    Bookmark,
    Collect,
    Compress,
    Extract,
    Terminal,
    LockOwners,
    Properties,
    MoreOptions,
    MoveTo,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuGroup {
    Icons,
    Open,
    Selection,
    Paths,
    Organize,
    Archive,
    Tools,
    Properties,
    Shell,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MenuSpec {
    pub command: MenuCommand,
    pub key: &'static str,
    pub label: &'static str,
    pub group: MenuGroup,
}

/// Approved five-icon strip; Properties remains a text row below the groups.
pub const MENU_COMMANDS: [MenuSpec; 21] = [
    MenuSpec {
        command: MenuCommand::Cut,
        key: "clipboard-cut",
        label: "剪切",
        group: MenuGroup::Icons,
    },
    MenuSpec {
        command: MenuCommand::Copy,
        key: "clipboard-copy",
        label: "复制",
        group: MenuGroup::Icons,
    },
    MenuSpec {
        command: MenuCommand::Paste,
        key: "clipboard-paste",
        label: "粘贴",
        group: MenuGroup::Icons,
    },
    MenuSpec {
        command: MenuCommand::Recycle,
        key: "recycle",
        label: "删除",
        group: MenuGroup::Icons,
    },
    MenuSpec {
        command: MenuCommand::Rename,
        key: "rename",
        label: "重命名",
        group: MenuGroup::Icons,
    },
    MenuSpec {
        command: MenuCommand::Open,
        key: "system-open",
        label: "打开",
        group: MenuGroup::Open,
    },
    MenuSpec {
        command: MenuCommand::OpenWith,
        key: "system-open-with",
        label: "打开方式",
        group: MenuGroup::Open,
    },
    MenuSpec {
        command: MenuCommand::SelectSameType,
        key: "select-same-type",
        label: "选择同类",
        group: MenuGroup::Selection,
    },
    MenuSpec {
        command: MenuCommand::InvertSelection,
        key: "invert-selection",
        label: "反选",
        group: MenuGroup::Selection,
    },
    MenuSpec {
        command: MenuCommand::CopyPath,
        key: "system-copy-path",
        label: "复制路径",
        group: MenuGroup::Paths,
    },
    MenuSpec {
        command: MenuCommand::CreateShortcut,
        key: "create-shortcut",
        label: "创建快捷方式",
        group: MenuGroup::Paths,
    },
    MenuSpec {
        command: MenuCommand::Tags,
        key: "manage-tags",
        label: "标签",
        group: MenuGroup::Organize,
    },
    MenuSpec {
        command: MenuCommand::Bookmark,
        key: "bookmark-selection",
        label: "固定到快捷访问",
        group: MenuGroup::Organize,
    },
    MenuSpec {
        command: MenuCommand::Collect,
        key: "collect-selection",
        label: "加入收纳",
        group: MenuGroup::Organize,
    },
    MenuSpec {
        command: MenuCommand::Compress,
        key: "compress-selection",
        label: "压缩",
        group: MenuGroup::Archive,
    },
    MenuSpec {
        command: MenuCommand::Extract,
        key: "extract-selection",
        label: "解压",
        group: MenuGroup::Archive,
    },
    MenuSpec {
        command: MenuCommand::Terminal,
        key: "system-terminal",
        label: "在此处打开终端",
        group: MenuGroup::Tools,
    },
    MenuSpec {
        command: MenuCommand::LockOwners,
        key: "lock-owners",
        label: "谁在占用",
        group: MenuGroup::Tools,
    },
    MenuSpec {
        command: MenuCommand::Properties,
        key: "system-properties",
        label: "属性",
        group: MenuGroup::Properties,
    },
    MenuSpec {
        command: MenuCommand::MoreOptions,
        key: "shell-more-options",
        label: "更多选项",
        group: MenuGroup::Shell,
    },
    MenuSpec {
        command: MenuCommand::MoveTo,
        key: "move-target",
        label: "移动到…",
        group: MenuGroup::Organize,
    },
];

impl MenuCommand {
    pub fn spec(self) -> &'static MenuSpec {
        MENU_COMMANDS
            .iter()
            .find(|s| s.command == self)
            .expect("complete command catalog")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn context_catalog_has_five_icons_and_unique_stable_keys() {
        let icons: Vec<_> = MENU_COMMANDS
            .iter()
            .filter(|s| s.group == MenuGroup::Icons)
            .map(|s| s.command)
            .collect();
        assert_eq!(
            icons,
            [
                MenuCommand::Cut,
                MenuCommand::Copy,
                MenuCommand::Paste,
                MenuCommand::Recycle,
                MenuCommand::Rename
            ]
        );
        assert_eq!(MenuCommand::Properties.spec().group, MenuGroup::Properties);
        assert_eq!(MENU_COMMANDS[19].command, MenuCommand::MoreOptions);
        assert_eq!(MENU_COMMANDS[20].command, MenuCommand::MoveTo);
        for (i, spec) in MENU_COMMANDS.iter().enumerate() {
            assert!(
                !MENU_COMMANDS[..i]
                    .iter()
                    .any(|s| s.key == spec.key || s.command == spec.command)
            );
            assert!(!spec.label.is_empty());
        }
    }
}

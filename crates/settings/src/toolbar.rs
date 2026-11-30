use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToolbarAction {
    Refresh,
    Parent,
    CopyTarget,
    MoveTarget,
    SearchWindow,
    Settings,
    Theme,
}
impl ToolbarAction {
    pub const ALL: [Self; 7] = [
        Self::Refresh,
        Self::Parent,
        Self::CopyTarget,
        Self::MoveTarget,
        Self::SearchWindow,
        Self::Settings,
        Self::Theme,
    ];
    pub fn index(self) -> usize {
        Self::ALL.iter().position(|a| *a == self).unwrap()
    }
    pub fn label(self) -> &'static str {
        [
            crate::localization::tr("刷新"),
            crate::localization::tr("上一级"),
            crate::localization::tr("复制到目标"),
            crate::localization::tr("移动到目标"),
            crate::localization::tr("搜索窗口"),
            crate::localization::tr("设置"),
            crate::localization::tr("切换深浅模式"),
        ][self.index()]
    }
    pub fn key(self, overflow: bool) -> &'static str {
        if overflow {
            [
                "overflow-refresh",
                "overflow-up",
                "overflow-copy",
                "overflow-move",
                "overflow-search",
                "overflow-settings",
                "overflow-theme",
            ][self.index()]
        } else {
            [
                "refresh",
                "up",
                "copy",
                "move",
                "search-window",
                "settings",
                "theme",
            ][self.index()]
        }
    }
    pub fn edit_key(self, kind: usize) -> &'static str {
        [
            [
                "toolbar-refresh-toggle",
                "toolbar-refresh-up",
                "toolbar-refresh-down",
            ],
            ["toolbar-up-toggle", "toolbar-up-up", "toolbar-up-down"],
            [
                "toolbar-copy-toggle",
                "toolbar-copy-up",
                "toolbar-copy-down",
            ],
            [
                "toolbar-move-toggle",
                "toolbar-move-up",
                "toolbar-move-down",
            ],
            [
                "toolbar-search-toggle",
                "toolbar-search-up",
                "toolbar-search-down",
            ],
            [
                "toolbar-settings-toggle",
                "toolbar-settings-up",
                "toolbar-settings-down",
            ],
            [
                "toolbar-theme-toggle",
                "toolbar-theme-up",
                "toolbar-theme-down",
            ],
        ][self.index()][kind]
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Toolbar {
    pub order: Vec<ToolbarAction>,
    pub hidden: Vec<ToolbarAction>,
    pub items: Vec<crate::toolbar_layout::Item>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub item_order: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stored_order: Vec<String>,
}
impl Default for Toolbar {
    fn default() -> Self {
        Self {
            order: ToolbarAction::ALL.to_vec(),
            hidden: vec![],
            items: vec![],
            item_order: vec![],
            stored_order: vec![],
        }
    }
}
impl Toolbar {
    pub fn validate(&self) -> Result<(), String> {
        for order in [&self.item_order, &self.stored_order] {
            if order.len() > crate::toolbar_layout::ITEM_KEYS.len()
                || order.iter().enumerate().any(|(i, key)|
                    crate::toolbar_layout::edit_group(key).is_none() || order[..i].contains(key)) {
                return Err("Invalid or duplicate toolbar order key".into());
            }
        }
        if self.items.len() > crate::toolbar_layout::ITEM_KEYS.len() {
            return Err("Toolbar presentation budget exceeded".into());
        }
        for (i, item) in self.items.iter().enumerate() {
            item.validate()?;
            if self.items[..i].iter().any(|old| old.key == item.key) {
                return Err("Duplicate toolbar presentation key".into());
            }
        }
        if self.order.len() != 7
            || ToolbarAction::ALL
                .iter()
                .any(|a| self.order.iter().filter(|b| **b == *a).count() != 1)
            || self.hidden.len() > 7
            || self
                .hidden
                .iter()
                .enumerate()
                .any(|(i, a)| self.hidden[..i].contains(a))
        {
            return Err(crate::localization::tr("工具栏命令顺序必须唯一且完整；隐藏项不能重复").into());
        }
        Ok(())
    }
    pub fn toggle(&mut self, action: ToolbarAction) {
        if let Some(i) = self.hidden.iter().position(|a| *a == action) {
            self.hidden.remove(i);
        } else {
            self.hidden.push(action);
        }
    }
    pub fn shift(&mut self, action: ToolbarAction, down: bool) {
        if let Some(i) = self.order.iter().position(|a| *a == action) {
            if down && i + 1 < self.order.len() {
                self.order.swap(i, i + 1);
            }
            if !down && i > 0 {
                self.order.swap(i, i - 1);
            }
        }
    }
}

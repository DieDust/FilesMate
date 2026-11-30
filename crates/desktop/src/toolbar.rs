use crate::{Browser, CommandOrigin, OperationKind, Skin, semantic};
use fm_settings::ToolbarAction;
use crate::settings_tab::category::Category;
use gpui::{prelude::*, *};

impl Browser {
    pub(super) fn toolbar_command(&mut self, action: ToolbarAction, overflow: bool, cx: &mut Context<Self>) {
        let origin = if overflow {
            CommandOrigin::Menu
        } else {
            CommandOrigin::Toolbar
        };
        match action {
            ToolbarAction::Refresh => self.refresh_active(cx),
            ToolbarAction::Parent => {
                self.navigate_parent(cx)
            }
            ToolbarAction::CopyTarget => self.selected_operation(OperationKind::Copy, origin, cx),
            ToolbarAction::MoveTarget => self.selected_operation(OperationKind::Move, origin, cx),
            ToolbarAction::SearchWindow => self.open_search(cx),
            ToolbarAction::Settings => self.open_settings(cx),
            ToolbarAction::Theme => {
                use crate::shared_preferences::skin_editor::theme_policy::ThemePolicy;
                let mode = if self.theme.read(cx).skin == Skin::Dark { Skin::Light } else { Skin::Dark };
                self.preferences.update(cx, |state, cx| state.set_theme_policy(ThemePolicy::Fixed(mode), cx));
            }

        }
        if overflow {
            self.menu = false;
        }
        cx.notify();
    }
    pub(super) fn render_toolbar(&self, compact: bool, width: f32, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        self.render_configured_toolbar(compact, width, window, cx)
    }
    pub(super) fn render_toolbar_overflow(&self, cx: &mut Context<Self>) -> AnyElement {
        self.render_configured_overflow(cx)
    }
    pub(super) fn render_toolbar_settings(&self, width: f32, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        self.render_toolbar_customization(width, window, cx)
    }
    pub(super) fn settings_jump(&mut self, category: usize, cx: &mut Context<Self>) {
        let category = Category::from_index(category).destination().index();
        self.close_settings_skin_editors(cx);
        self.settings_query.update(cx, |input, cx| {
            input.buffer = Default::default();
            cx.notify();
        });
        self.set_settings_category(category, cx);
        self.settings_scroll(category, cx).set_offset(point(px(0.), px(0.)));
        self.restore_list_focus = true;
        crate::record(serde_json::json!({"event":"settings_search_jump","category":category}));
        cx.notify();
    }
    pub(super) fn render_settings_search(
        &self,
        frame: &semantic::Frame,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let input = self.settings_query.read(cx);
        let query = input.buffer.text.trim().to_lowercase();
        let composing = input.buffer.marked.is_some();
        let mut catalog = vec![
            (
                "settings-find-tags",
                fm_settings::localization::tr("管理标签"),
                "文件标签 标签分类 标签类型 标签颜色 tags labels",
                Category::Tags.index(),
            ),
            (
                "settings-find-theme",
                fm_settings::localization::tr("主题与皮肤"),
                fm_settings::localization::tr("主题 皮肤 浅色 深色 森林 theme skin dark light forest"),
                Category::Appearance.index(),
            ),
            (
                "settings-find-font",
                fm_settings::localization::tr("字体与字号"),
                fm_settings::localization::tr("字体 字号 font size 名称 详情"),
                Category::Appearance.index(),
            ),
            (
                "settings-find-motion",
                fm_settings::localization::tr("减少动效"),
                fm_settings::localization::tr("动效 动画 motion animation"),
                Category::Appearance.index(),
            ),
            (
                "settings-find-sort",
                fm_settings::localization::tr("排序"),
                fm_settings::localization::tr("排序 升序 降序 名称 大小 修改 类型 sort order"),
                Category::Files.index(),
            ),
            (
                "settings-find-columns",
                fm_settings::localization::tr("详情与搜索结果列"),
                fm_settings::localization::tr("列 详情 搜索 结果 位置 创建 扩展 属性 访问 路径 标签 columns"),
                Category::ViewPreview.index(),
            ),
            (
                "settings-find-scope",
                fm_settings::localization::tr("搜索默认范围"),
                fm_settings::localization::tr("搜索 默认 范围 当前 文件夹 子树 全局 search scope"),
                Category::SearchIndex.index(),
            ),
            (
                "settings-find-depth",
                fm_settings::localization::tr("递归默认层数"),
                fm_settings::localization::tr("递归 深度 层数 展开 recursive depth"),
                Category::ViewPreview.index(),
            ),
            (
                "settings-find-backup",
                fm_settings::localization::tr("配置备份"),
                fm_settings::localization::tr("配置 备份 保存 backup config save"),
                Category::Files.index(),
            ),
            (
                "settings-find-restore",
                fm_settings::localization::tr("恢复目录标签"),
                fm_settings::localization::tr("标签 会话 恢复 restart restore tabs session"),
                Category::General.index(),
            ),
            (
                "settings-find-updates",
                fm_settings::localization::tr("软件更新"),
                "更新 版本更新 检查更新 檢查更新 自动更新 自動更新 自动检查 自動檢查 自动安装 自動安裝 更新日志 更新日誌 GitHub updates check auto install release notes 更新履歴 自動確認 自動インストール",
                Category::General.index(),
            ),
            (
                "settings-find-alphabet",
                fm_settings::localization::tr("字母定位"),
                "字母索引 字母表 名称索引 字母快速定位 首字母 拼音 A-Z A–Z alphabet letter index fast scrolling 文字インデックス",
                Category::ViewPreview.index(),
            ),
            (
                "settings-find-toolbar",
                fm_settings::localization::tr("工具栏自定义"),
                fm_settings::localization::tr("工具栏 显示 隐藏 顺序 toolbar customize commands"),
                Category::Toolbar.index(),
            ),
        ];
        let sort_search_terms = format!("{} {}",
            fm_settings::localization::tr("筛选与排序"),
            fm_settings::localization::tr("类别 扩展名 排序项 显示 自定义 filter category extension sort"));
        catalog.push(("settings-find-filter-sort", Category::FilterSort.title(),
            &sort_search_terms, Category::FilterSort.index()));
        catalog.extend(fm_settings::workspace_policy::home::Component::ALL.into_iter().map(|component| (
            component.setting_key(),fm_settings::localization::tr(component.label()),
            fm_settings::localization::tr("显示主页组件"),Category::General.index(),
        )));
        let mut result = div()
            .w_full().min_w_0().flex_none()
            .flex()
            .flex_col()
            .gap_2()
            .px(px(2.)).pb(px(self.settings_design(cx).card_gap))
            .child(div().w_full().min_w_0().flex().items_center().gap(px(6.)).px(px(8.)).min_h(px(crate::ui_style::Typography::CONTROL_HEIGHT + 2.))
                .rounded(px(crate::ui_style::CornerRadii::new(self.theme.read(cx)).control)).border_1().border_color(rgb(self.theme.read(cx).border))
                .bg(crate::ui_style::surface(self.theme.read(cx), self.theme.read(cx).panel))
                .child(crate::ui_style::glyph(crate::ui_catalog::Glyph::Search, crate::ui_style::Typography::ICON, self.theme.read(cx).muted))
                .child(div().flex_1().min_w_0().child(self.preference_input(
                fm_settings::localization::tr("搜索设置"),
                920,
                self.settings_query.clone(),
                semantic::InputKind::SettingsQuery,
                frame,
                cx,
            ))));
        if composing {
            result = result.child(fm_settings::localization::tr("正在输入设置关键词"));
        } else if query.chars().count() > 256 {
            result = result.child(fm_settings::localization::tr("设置关键词最多256字"));
        } else if !query.is_empty() {
            let matches = catalog
                .into_iter()
                .filter(|(key, label, words, _)| {
                    query.split_whitespace().all(|word| words.to_lowercase().contains(word) || label.to_lowercase().contains(word) || key.contains(word))
                })
                .collect::<Vec<_>>();
            result = result.child(fm_settings::localization::format("找到{}项设置", &[("0", format!("{}", matches.len()))]));
            result = result.children(matches.into_iter().map(|(key, label, _, category)| {
                self.button(key, label, move |s, cx| s.settings_jump(category, cx), cx)
            }));
        }
        result.into_any_element()
    }
}

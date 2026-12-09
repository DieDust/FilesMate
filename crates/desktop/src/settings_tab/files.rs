//! Reuses the committed directory sorting preferences; open modes belong to their owner.
use crate::Browser;
use fm_contracts::{EntryGrouping, SortKey};
use gpui::{prelude::*, *};

impl Browser {
    pub(crate) fn render_settings_file_preferences(
        &self,
        width: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let m = crate::ui_style::Metrics::new(&t);
        let p = self.preferences.read(cx).prefs.clone();
        let wrap = || div().min_w_0().flex().flex_wrap().gap(px(m.gap));
        let grouping = wrap().children(
            [
                (EntryGrouping::FoldersFirst, fm_settings::localization::tr("文件夹在上")),
                (EntryGrouping::Mixed, fm_settings::localization::tr("混排")),
                (EntryGrouping::FilesFirst, fm_settings::localization::tr("文件在上")),
            ]
            .into_iter()
            .enumerate()
            .map(|(i, (value, label))| {
                self.settings_choice(
                    52110 + i as u64,
                    label,
                    p.view.grouping == value,
                    move |s, cx| {
                        s.preferences.update(cx, |state, cx| {
                            state.change(|p| p.view.grouping = value, cx)
                        })
                    },
                    cx,
                )
            }),
        );
        let sort = wrap()
            .children(
                [
                    (SortKey::Name, fm_settings::localization::tr("名称")),
                    (SortKey::Modified, fm_settings::localization::tr("修改日期")),
                    (SortKey::Type, fm_settings::localization::tr("类型")),
                    (SortKey::Size, fm_settings::localization::tr("大小")),
                ]
                .into_iter()
                .enumerate()
                .map(|(i, (sort, label))| {
                    self.settings_choice(
                        52150 + i as u64,
                        label,
                        p.sort == sort,
                        move |s, cx| {
                            s.preferences
                                .update(cx, |state, cx| state.change(|p| p.sort = sort, cx))
                        },
                        cx,
                    )
                }),
            )
            .child(self.settings_choice(
                52154,
                if p.descending { fm_settings::localization::tr("降序") } else { fm_settings::localization::tr("升序") },
                p.descending,
                |s, cx| {
                    s.preferences.update(cx, |state, cx| {
                        state.change(|p| p.descending = !p.descending, cx)
                    })
                },
                cx,
            ));
        let show_path = self.settings_toggle(
            52155, fm_settings::localization::tr("悬停时显示文件完整路径"),
            p.show_file_path_tooltip, |host, cx| {
                host.preferences.update(cx, |settings, cx| {
                    settings.change(|prefs| prefs.show_file_path_tooltip = !prefs.show_file_path_tooltip, cx);
                });
            }, cx,
        );
        self.settings_group(
            "settings-file-options",
            vec![
                self.settings_row(
                    fm_settings::localization::tr("排列顺序"),
                    fm_settings::localization::tr("文件夹与文件的排列方式。"),
                    grouping.into_any_element(),
                    width,
                    cx,
                ),
                self.settings_row(
                    fm_settings::localization::tr("排序"),
                    fm_settings::localization::tr("目录列表使用同一已提交排序设置。"),
                    sort.into_any_element(),
                    width,
                    cx,
                ),
                self.settings_row(
                    fm_settings::localization::tr("悬停时显示文件完整路径"),
                    "",
                    show_path,
                    width,
                    cx,
                ),
            ],
            cx,
        )
        .into_any_element()
    }
}

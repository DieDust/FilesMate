use super::presentation::{DragItem, DragKind};
use super::*;
impl Browser {
    pub(super) fn filter_sort_extensions(
        &self,
        width: f32,
        page: Entity<SettingsUi>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let d = self.settings_design(cx);
        let t = self.theme.read(cx).clone();
        let state = page.read(cx).filter_sort.as_ref().unwrap();
        let values = state
            .session
            .as_ref()
            .unwrap()
            .draft()
            .management()
            .extensions
            .clone();
        let row_ids: Vec<_> = values
            .iter()
            .map(|e| state.row_id("extension", e))
            .collect();
        let blocked = state.blocked() || !self.preferences.read(cx).sidebar_writable();
        let input = state.extension.clone();
        let renaming = state.renaming.is_some();
        let unknown_legacy = state.session.as_ref().unwrap().draft().extension_intent()
            == fm_settings::filter_sort_settings::ExtensionIntent::UnknownLegacy;
        let mut rows = div().w_full().min_w_0().flex().flex_col();
        for (index, extension) in values.iter().enumerate() {
            let base = row_ids[index];
            let rename = page.clone();
            let rename_value = extension.clone();
            let remove = page.clone();
            let remove_value = extension.clone();
            let up = page.clone();
            let up_value = extension.clone();
            let down = page.clone();
            let down_value = extension.clone();
            let row = div()
                .w_full()
                .min_w_0()
                .min_h(px(d.control_height + d.card_gap / 2.))
                .flex()
                .items_center()
                .gap(px(d.card_gap / 3.))
                .child(self.filter_sort_grip(
                    page.clone(),
                    DragKind::Extensions,
                    extension.clone(),
                    format!(".{extension}"),
                    !blocked,
                    cx,
                ))
                .child(div().flex_1().min_w_0().child(self.filter_sort_row_label(
                    base,
                    &format!(".{extension}"),
                    false,
                    false,
                    !blocked,
                    move |host, cx| {
                        host.filter_sort_rename_extension(&rename, rename_value.clone(), cx)
                    },
                    cx,
                )))
                .child(self.filter_sort_icon_button(
                    base + 1,
                    tr("上移扩展名"),
                    Glyph::SortAscending,
                    !blocked && index > 0,
                    move |host, cx| {
                        host.filter_sort_edit(
                            &up,
                            Edit::MoveExtension {
                                category: None,
                                extension: up_value.clone(),
                                to: index - 1,
                            },
                            cx,
                        )
                    },
                    cx,
                ))
                .child(self.filter_sort_icon_button(
                    base + 2,
                    tr("下移扩展名"),
                    Glyph::SortDescending,
                    !blocked && index + 1 < values.len(),
                    move |host, cx| {
                        host.filter_sort_edit(
                            &down,
                            Edit::MoveExtension {
                                category: None,
                                extension: down_value.clone(),
                                to: index + 1,
                            },
                            cx,
                        )
                    },
                    cx,
                ))
                .child(self.filter_sort_icon_button(
                    base + 3,
                    tr("删除扩展名"),
                    Glyph::Recycle,
                    !blocked,
                    move |host, cx| {
                        host.filter_sort_edit(
                            &remove,
                            Edit::RemoveExtension {
                                category: None,
                                extension: remove_value.clone(),
                            },
                            cx,
                        )
                    },
                    cx,
                ));
            rows = rows.child(self.filter_sort_drop_row(
                row,
                page.clone(),
                DragKind::Extensions,
                extension.clone(),
                cx,
            ));
        }
        if values.is_empty() {
            rows = rows.child(self.settings_note(tr("尚未添加扩展名"), cx));
        }
        let use_defaults = page.clone();
        let keep_empty = page.clone();
        let apply = page.clone();
        let right_inner = d.panel(width).content;
        let control_row = extension_controls_inline(right_inner, d.field);
        let editor = div()
            .w_full().min_w_0().flex().flex_col().gap(px(d.card_gap / 2.))
            .when(unknown_legacy, |body| body
                .child(self.settings_note(tr("旧版未记录空列表的设置意图，请选择并保存"), cx))
                .child(div().w_full().min_w_0().flex().flex_wrap().gap(px(d.card_gap / 2.))
                    .child(self.settings_button(780041, tr("载入常用预设"), !blocked,
                        move |host, cx| host.filter_sort_edit(&use_defaults, Edit::UseDefaultExtensions, cx), cx))
                    .child(self.settings_button(780042, tr("保留空列表"), !blocked,
                        move |host, cx| host.filter_sort_edit(&keep_empty, Edit::KeepEmptyExtensions, cx), cx))))
            .child(
                div().w_full().min_w_0().flex().items_start().gap(px(d.card_gap / 2.))
                    .when(!control_row, |body| body.flex_col())
                    .child(div().min_w_0().when(control_row, |body| body.flex_1())
                        .when(!control_row, |body| body.w_full())
                        .child(self.filter_sort_input(789004,
                            if renaming { tr("修改扩展名") } else { tr("添加扩展名") }, input, !blocked, cx)))
                    .child(div().flex_none().child(self.settings_button(780040,
                        if renaming { tr("应用修改") } else { tr("添加") }, !blocked,
                        move |host, cx| host.filter_sort_add_extensions(&apply, cx), cx))),
            )
            .child(self.settings_note(tr(fm_settings::filter_sort_settings::EXTENSION_HELP), cx));
        let tile_gap = d.card_gap / 2.;
        let tile_width = extension_preset_width(right_inner, tile_gap, d.text_scale);
        let mut common = div().w_full().min_w_0().flex().flex_wrap().gap(px(tile_gap));
        for (index, (name, input)) in presets::EXTENSION_GROUPS.iter().enumerate() {
            let target = page.clone();
            let input = input.to_string();
            let label = fm_settings::localization::format("添加{name}", &[("name", name.to_string())]);
            let body = extension_preset_surface(&t, !blocked)
                .w(px(tile_width)).max_w_full().min_w_0().flex_none()
                .p(px(d.card_gap / 2.)).flex().flex_col().gap(px(3.))
                .child(div().text_size(px(d.field)).font_weight(FontWeight::MEDIUM).child(label.clone()))
                .child(self.settings_note(&extension_preset_summary(presets::EXTENSION_GROUPS[index].1), cx));
            common = common.child(self.settings_visual_action(784100 + index as u64, &label,
                fm_platform_windows::accessibility::Role::Button, SettingsActionState::Checked(false), !blocked,
                body, move |host, cx| host.filter_sort_edit(&target, Edit::AddExtensions { category: None, input: input.clone() }, cx), cx));
        }
        // Leave the editor close to the top when the cards stack; all suffixes
        // remain in the list's own scroll viewport.
        let visible_rows = values.len().min(4);
        let left = self.filter_sort_scroll(page.clone(), 1, visible_rows, rows, cx);
        let right = editor.child(common);
        let end_drop = page.clone();
        self.settings_stack(cx)
            .child(
                self.settings_card(
                    "filter-sort-global-extensions",
                    tr("扩展名"),
                    width,
                    left,
                    cx,
                )
                .on_drop(cx.listener(move |host, drag: &DragItem, _, cx| {
                    host.filter_sort_drop(&end_drop, DragKind::Extensions, None, drag, cx);
                    cx.stop_propagation();
                })),
            )
            .child(self.settings_card(
                "filter-sort-common-extensions",
                tr("常用扩展名"),
                width,
                right,
                cx,
            ))
            .into_any_element()
    }
}

// These are action buttons, not selectable radio cards. The action wrapper owns
// the one GPUI hover style; choice_card already has one and cannot be wrapped.
fn extension_preset_surface(t: &ThemeSnapshot, enabled: bool) -> Div {
    div().min_w_0().border_1()
        .rounded(px(ui_style::Metrics::new(t).control_radius))
        .border_color(rgb(t.border))
        .text_color(rgb(if enabled { t.text } else { t.disabled }))
}

fn extension_controls_inline(width: f32, font: f32) -> bool {
    width.is_finite() && font.is_finite() && width >= 300. * (font / 18.).max(1.)
}
fn extension_preset_width(width: f32, gap: f32, scale: f32) -> f32 {
    let width = if width.is_finite() { width.max(0.) } else { 0. };
    let scale = if scale.is_finite() { scale.max(1.) } else { 1. };
    if width >= 280. * scale + gap { (width - gap) / 2. } else { width }
}
fn extension_preset_summary(input: &str) -> String {
    let suffixes: Vec<_> = input.split_ascii_whitespace().collect();
    let mut summary = suffixes.iter().take(3).map(|suffix| format!(".{suffix}")).collect::<Vec<_>>().join(" ");
    if suffixes.len() > 3 { summary.push_str(" …"); }
    summary
}

#[cfg(test)]
mod tests {
    use super::{extension_controls_inline, extension_preset_width, extension_preset_summary};
    #[test]
    fn preset_action_accepts_its_single_wrapper_hover_without_panicking() {
        use gpui::prelude::*;
        let theme = fm_settings::Preferences::default().theme(1);
        for enabled in [false, true] {
            let _control = super::extension_preset_surface(&theme, enabled)
                .when(enabled, |body| body.hover(|style| style.bg(
                    crate::ui_style::command_hover_surface(&theme, false))));
        }
    }
    #[test]
    fn extension_controls_and_presets_fit_narrow_and_wide_editor_panes() {
        assert!(!extension_controls_inline(250.,18.));
        assert!(extension_controls_inline(320.,18.));
        assert!(!extension_controls_inline(320.,24.));
        for width in [80.,200.,285.] { assert_eq!(extension_preset_width(width,6.,1.),width); }
        for width in [286.,320.,700.] {
            let tile=extension_preset_width(width,6.,1.);
            assert!((tile*2.+6.-width).abs()<0.01);
            assert!(tile>=140.);
        }
        assert_eq!(extension_preset_summary("pdf txt md doc docx"),".pdf .txt .md …");
        assert_eq!(extension_preset_summary("ttf otf"),".ttf .otf");
    }

}

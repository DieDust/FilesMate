//! Numeric expansion-depth drafts share the existing Enter and Apply route.
use super::{appearance::SettingsUi, components::SettingsPickerOption};
use crate::{Browser, input, semantic, ui_style};
use fm_platform_windows::accessibility::Role;
use fm_settings::localization::tr;
use gpui::{prelude::*, *};

const DEFAULT_DEPTH: &str = "settings.view.recursive.default_depth";
const MODIFIED_DEPTH: &str = "settings.view.recursive.modified_depth";
const APPLY_DEPTH: &str = "settings.view.recursive.apply_depth";
const MODIFIER_UNAVAILABLE: &str = "settings.view.recursive.modifier_unavailable";

impl Browser {
    fn recursive_depth_input(&self, id: u64, title: &str, input: Entity<input::Input>,
        width: f32, cx: &mut Context<Self>) -> Div {
        let d = self.settings_design(cx);
        input.update(cx, |input, _| {
            input.role = input::InputRole::SettingsOverviewControl;
            input.settings_overview_metrics = Some((d.field, d.control_height));
        });
        let frame = self.accessibility_frame.as_ref().expect("settings frame");
        let value = semantic::element(input.clone(), id, 1, Role::TextInput, title,
            Some(semantic::Route::InputEntity(input.clone())), Some(input.read(cx).focus.clone()), frame)
            .value(input.read(cx).buffer.text.clone());
        div().w(px(width)).max_w_full().min_w_0().flex_none().child(value)
    }

    pub(super) fn render_recursive_depth_controls(
        &self, width: f32, page: Entity<SettingsUi>, window: &Window, cx: &mut Context<Self>,
    ) -> Div {
        let d = self.settings_design(cx);
        let saved = &self.preferences.read(cx).prefs;
        let preferences = saved.recursive_click;
        let saved_depth = saved.recursive_depth;
        let normal_label = tr(DEFAULT_DEPTH);
        let modified_label = tr(MODIFIED_DEPTH);
        let apply_label = tr(APPLY_DEPTH);
        let gap = d.card_gap / 2.;
        let input_width = width.min(self.settings_text_width("65535", d.field, FontWeight::NORMAL, window, cx) + 32.);
        let apply_width = self.settings_text_width(apply_label, d.field, FontWeight::NORMAL, window, cx) + 22.;
        let modified = self.modified_depth_input(cx);
        let normal_buffer = &self.pref_depth.read(cx).buffer;
        let modified_buffer = &modified.read(cx).buffer;
        let can_apply = normal_buffer.marked.is_none() && modified_buffer.marked.is_none()
            && (normal_buffer.text.trim().parse::<u16>() != Ok(saved_depth)
                || modified_buffer.text.trim().parse::<u16>() != Ok(preferences.depth));
        let normal = self.recursive_depth_input(533, normal_label, self.pref_depth.clone(), input_width, cx);
        let special = self.recursive_depth_input(53922, modified_label, modified, input_width, cx);
        let choices=fm_settings::recursive_preferences::Modifier::ALL.into_iter().enumerate().map(|(i,value)|
            SettingsPickerOption {
                id:53930+i as u64,title:value.label().into(),selected:preferences.modifier==value,enabled:true,
                run:std::rc::Rc::new(move|host,cx|{
                    let (control,shift)=match value {
                        fm_settings::recursive_preferences::Modifier::Alt=>(false,false),
                        fm_settings::recursive_preferences::Modifier::ControlAlt=>(true,false),
                        fm_settings::recursive_preferences::Modifier::ShiftAlt=>(false,true),
                        fm_settings::recursive_preferences::Modifier::ControlShiftAlt=>(true,true),
                    };
                    match fm_settings::recursive_preferences::Modifier::from_keys(control,shift,true,false) {
                        Ok(value)=>host.preferences.update(cx,|state,cx|state.change(|p|p.recursive_click.modifier=value,cx)),
                        Err(error)=>host.operation_error(error,cx),
                    }
                }),
            }).collect();
        let modifier_label = tr("展开修饰键");
        let modifier=self.settings_picker(53923,modifier_label,preferences.modifier.label(),choices,page,cx);
        let apply = self.settings_button(52373, apply_label, can_apply,
            |host, cx| host.apply_recursive_depth_settings(cx), cx);
        let depth_width = (input_width + apply_width + gap).min(width);
        let special = div().w(px(depth_width)).max_w_full().min_w_0().flex_none()
            .flex().flex_row().flex_wrap().items_center().justify_end().gap(px(gap))
            .child(special).child(div().min_w_0().max_w_full().flex_none().child(apply));
        let help_theme = self.theme.read(cx).clone();
        let help = tr(MODIFIER_UNAVAILABLE).to_owned();
        let normal = self.settings_content_row(normal_label, "", width, input_width, normal.into_any_element(), cx)
            .id(super::settings_search::RECURSIVE_DEPTH);
        div().w(px(width)).min_w_0().flex_none().flex().flex_col().gap(px(gap))
            .child(self.settings_content_row(modifier_label, "", width, 156., modifier, cx)
                .id("recursive-depth-modifier")
                .tooltip(move |_, cx| cx.new(|_| ui_style::Hint {
                    text: help.clone(), theme: help_theme.clone(),
                }).into()))
            .child(self.settings_divider(cx))
            .child(self.settings_search_reveal(super::settings_search::RECURSIVE_DEPTH, normal, cx))
            .child(self.settings_divider(cx))
            .child(self.settings_content_row(modified_label, tr("0 = 全部层级"),
                width, depth_width, special.into_any_element(), cx))
    }
}

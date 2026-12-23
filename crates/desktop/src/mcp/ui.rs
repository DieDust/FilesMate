//! Dedicated native Settings page for "MCP connections" (`Category::Mcp`).

use super::bridge::{MCP_BRIDGE_ENABLED_KEY, bridge_enabled_in_prefs};
use crate::{Browser, ui_catalog::Glyph, ui_style};
use fm_settings::localization::tr;
use gpui::{prelude::*, *};

pub(crate) const SETTINGS_CARD_ID: &str = "settings-mcp-ai";
pub(crate) const BRIDGE_TOGGLE_ID: u64 = 897681;
const READONLY_TOGGLE_ID: u64 = 897684;
const COPY_CONFIG_BTN_ID: u64 = 897682;
const COPY_TOML_BTN_ID: u64 = 897685;
const COPY_CMD_BTN_ID: u64 = 897683;
const MCP_TEMPLATE_READONLY_KEY: &str = "mcp_template_read_only";

fn template_read_only(prefs: &fm_settings::Preferences) -> bool {
    prefs
        .extensions
        .get(MCP_TEMPLATE_READONLY_KEY)
        .and_then(|v| v.as_bool())
        .unwrap_or(true)
}

pub(super) fn exe_path_string() -> String {
    std::env::current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "filesmate-rust.exe".to_owned())
}

pub(crate) fn client_config_json(read_only: bool) -> String {
    let args: Vec<&str> = if read_only {
        vec!["--mcp", "--read-only"]
    } else {
        vec!["--mcp"]
    };
    let doc = serde_json::json!({
        "mcpServers": {
            "filesmate": {
                "command": exe_path_string(),
                "args": args
            }
        }
    });
    serde_json::to_string_pretty(&doc).unwrap_or_default()
}

pub(crate) fn client_config_toml(read_only: bool) -> String {
    let exe = exe_path_string().replace('\\', "\\\\");
    let args = if read_only {
        "[\"--mcp\", \"--read-only\"]"
    } else {
        "[\"--mcp\"]"
    };
    format!("[mcp_servers.filesmate]\ncommand = \"{exe}\"\nargs = {args}\n")
}

pub(crate) fn launch_command_line(read_only: bool) -> String {
    let exe = exe_path_string();
    if read_only {
        format!("\"{exe}\" --mcp --read-only")
    } else {
        format!("\"{exe}\" --mcp")
    }
}

impl Browser {
    pub(crate) fn render_mcp_settings_page(&self, width: f32, page: Entity<crate::settings_tab::appearance::SettingsUi>, cx: &mut Context<Self>) -> AnyElement {
        let clients = self.mcp_clients_card(width, page, cx);
        let t = self.theme.read(cx).clone();
        let d = self.settings_design(cx);
        let inner = (width - d.card_padding * 2. - 2.).max(0.);
        let prefs = self.preferences.read(cx).prefs.clone();
        let writable = self.preferences.read(cx).sidebar_writable();
        let enabled = bridge_enabled_in_prefs(&prefs);
        let active = crate::app_lifecycle::mcp_bridge_active(cx);
        let ro_template = template_read_only(&prefs);

        // --- Card 1: Live Window Bridge & Safety Controls ---
        let status_color = if enabled && active {
            ui_style::color_math::readable(t.accent, t.panel, 4.2)
        } else {
            t.muted
        };
        let status_bg = if enabled && active {
            ui_style::blend(t.accent, t.panel, 0.12)
        } else {
            ui_style::blend(t.muted, t.panel, 0.10)
        };
        let status_pill = div()
            .w_full()
            .px(px(10.))
            .py(px(7.))
            .rounded(px(ui_style::CornerRadii::new(&t).control))
            .bg(rgb(status_bg))
            .border_1()
            .border_color(rgba((status_color << 8) | 0x38))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .size(px(8.))
                    .flex_none()
                    .rounded_full()
                    .bg(rgb(status_color)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(t.details_font_size))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(status_color))
                    .child(tr(if enabled && active {
                        "mcp.status_ready"
                    } else {
                        "mcp.status_disabled"
                    })),
            );

        let bridge_toggle = self.settings_toggle_available(
            BRIDGE_TOGGLE_ID,
            tr("mcp.bridge_title"),
            enabled,
            writable,
            |host, cx| {
                let next = !bridge_enabled_in_prefs(&host.preferences.read(cx).prefs);
                host.preferences.update(cx, |state, cx| {
                    state.change(
                        |p| {
                            p.extensions.insert(
                                MCP_BRIDGE_ENABLED_KEY.into(),
                                serde_json::Value::Bool(next),
                            );
                        },
                        cx,
                    );
                });
                crate::app_lifecycle::set_mcp_bridge_enabled(next, cx);
            },
            cx,
        );
        let bridge_row = self.settings_content_row(
            tr("mcp.bridge_title"),
            tr("mcp.bridge_detail"),
            inner,
            d.toggle_width,
            bridge_toggle,
            cx,
        );

        let ro_toggle = self.settings_toggle_available(
            READONLY_TOGGLE_ID,
            tr("mcp.readonly_title"),
            ro_template,
            writable,
            |host, cx| {
                let next = !template_read_only(&host.preferences.read(cx).prefs);
                host.preferences.update(cx, |state, cx| {
                    state.change(
                        |p| {
                            p.extensions.insert(
                                MCP_TEMPLATE_READONLY_KEY.into(),
                                serde_json::Value::Bool(next),
                            );
                        },
                        cx,
                    );
                });
            },
            cx,
        );
        let ro_row = self.settings_content_row(
            tr("mcp.readonly_title"),
            tr("mcp.readonly_detail"),
            inner,
            d.toggle_width,
            ro_toggle,
            cx,
        );

        let bridge_card = self.settings_card_with_icon(
            SETTINGS_CARD_ID,
            tr("mcp.section_title"),
            Some(Glyph::Plug),
            width,
            div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(status_pill)
                .child(bridge_row)
                .child(self.settings_divider(cx))
                .child(ro_row)
                .when(!ro_template, |body| body.child(self.settings_note(tr("mcp.client.writable"),cx))),
            cx,
        );

        // --- Card 2: One-Click Client Setup ---
        let cmd_text = launch_command_line(ro_template);
        let cmd_tip = cmd_text.clone();
        let tip_theme = t.clone();
        let copy_json = self.settings_primary_button(
            COPY_CONFIG_BTN_ID,
            tr("mcp.copy_config"),
            true,
            move |host, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(client_config_json(ro_template)));
                host.operation_notice(tr("mcp.config_copied").into(), cx);
            },
            cx,
        );
        let copy_toml = self.settings_button(
            COPY_TOML_BTN_ID,
            tr("mcp.copy_toml"),
            true,
            move |host, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(client_config_toml(ro_template)));
                host.operation_notice(tr("mcp.toml_copied").into(), cx);
            },
            cx,
        );
        let copy_cmd = self.settings_button(
            COPY_CMD_BTN_ID,
            tr("mcp.copy_command"),
            true,
            move |host, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(launch_command_line(ro_template)));
                host.operation_notice(tr("mcp.command_copied").into(), cx);
            },
            cx,
        );

        let command_box = div()
            .id("settings-mcp-command-box")
            .w_full()
            .min_w_0()
            .px(px(10.))
            .py(px(8.))
            .rounded(px(ui_style::CornerRadii::new(&t).control))
            .border_1()
            .border_color(rgb(ui_style::blend(t.border, t.panel, 0.56)))
            .bg(ui_style::surface(&t, t.canvas))
            .text_size(px(t.details_font_size))
            .text_color(rgb(t.muted))
            .tooltip(move |_, cx| {
                cx.new(|_| ui_style::Hint {
                    text: cmd_tip.clone(),
                    theme: tip_theme.clone(),
                })
                .into()
            })
            .child(crate::ui_elided_label::label(
                cmd_text,
                t.details_font_size,
                crate::ui_elided_label::Elide::Middle,
            ));

        let setup_card = self.settings_card_with_icon(
            "settings-mcp-setup",
            tr("mcp.server_title"),
            Some(Glyph::Terminal),
            width,
            div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(
                    div()
                        .text_size(px(t.details_font_size))
                        .text_color(rgb(t.muted))
                        .child(tr("mcp.server_detail")),
                )
                .child(command_box)
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.))
                        .child(copy_json)
                        .child(copy_toml)
                        .child(copy_cmd),
                ),
            cx,
        );

        // --- Card 3: Available MCP operations and permissions ---
        let feature_item = |icon: Glyph, title_key: &'static str, desc_key: &'static str| {
            div()
                .w_full()
                .min_w_0()
                .px(px(10.))
                .py(px(8.))
                .rounded(px(ui_style::CornerRadii::new(&t).control))
                .bg(ui_style::surface(&t, t.canvas))
                .border_1()
                .border_color(rgba((t.border << 8) | 0x55))
                .flex()
                .items_start()
                .gap(px(9.))
                .child(
                    div()
                        .pt(px(2.))
                        .flex_none()
                        .child(ui_style::glyph(icon, 15., t.accent)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .text_size(px(d.field))
                                .child(tr(title_key)),
                        )
                        .child(
                            div()
                                .text_size(px(t.details_font_size))
                                .text_color(rgb(t.muted))
                                .child(tr(desc_key)),
                        ),
                )
        };

        let tools_card = self.settings_card_with_icon(
            "settings-mcp-capabilities",
            tr("mcp.tools_card_title"),
            Some(Glyph::Tools),
            width,
            div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(7.))
                .child(feature_item(
                    Glyph::Search,
                    "mcp.cap_browse_title",
                    "mcp.cap_browse_desc",
                ))
                .child(feature_item(
                    Glyph::SpaceMap,
                    "mcp.cap_space_title",
                    "mcp.cap_space_desc",
                ))
                .child(feature_item(
                    Glyph::Files,
                    "mcp.cap_organize_title",
                    "mcp.cap_organize_desc",
                ))
                .child(feature_item(
                    Glyph::Recycle,
                    "mcp.cap_safety_title",
                    "mcp.cap_safety_desc",
                ))
                .child(feature_item(
                    Glyph::Tag,
                    "mcp.cap_collab_title",
                    "mcp.cap_collab_desc",
                )),
            cx,
        );

        self.settings_sections(cx)
            .id("settings-mcp-body")
            .child(clients)
            .child(bridge_card)
            .child(setup_card)
            .child(tools_card)
            .into_any_element()
    }
}

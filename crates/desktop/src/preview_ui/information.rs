//! Read-only presentation of the captured entry; never stat or reopen a file here.
use super::FileInformation;
use crate::{ui_elided_label, ui_icons, ui_style};
use fm_contracts::{LocatedFile, ThemeSnapshot};
use gpui::{prelude::*, *};
#[path = "details_density.rs"]
mod density;
pub use density::DetailsDensity;

/// Shared by independent cards and the host sidebar. The host keeps its existing
/// semantic label from `information_text`, and passes the same captured identity.
pub fn information_view(
    file: &LocatedFile,
    information: Option<&FileInformation>,
    theme: &ThemeSnapshot,
) -> Div {
    information_view_with_density(file, information, theme, DetailsDensity::Full)
}

pub fn information_view_with_density(
    file: &LocatedFile,
    information: Option<&FileInformation>,
    theme: &ThemeSnapshot,
    density: DetailsDensity,
) -> Div {
    let metrics = density.metrics(theme);
    let compact = density == DetailsDensity::Compact;
    let supplied=information.filter(|info| info.file==*file);
    let notice=supplied.and_then(|info|crate::directory_read_status::notice(&info.verification)).unwrap_or_else(||fm_settings::localization::tr("详细信息暂不可用").to_owned());
    let info=supplied.filter(|info|crate::directory_read_status::usable_metadata_fields(&info.verification,info.attributes));
    let name = file
        .path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let kind = if info.is_none() {
        notice.to_owned()
    } else if info.is_some_and(|info| info.is_dir) {
        fm_settings::localization::tr("文件夹").to_owned()
    } else {
        file.path
            .extension()
            .and_then(|ext| ext.to_str())
            .filter(|ext| !ext.is_empty())
            .map(|ext| fm_settings::localization::format("{} 文件", &[("0", format!("{}", ext.to_ascii_uppercase()))]))
            .unwrap_or_else(|| fm_settings::localization::tr("文件").into())
    };
    // PreviewPane.xaml: 56 DIP icon, 12 DIP column gap, 18 DIP name,
    // 88 DIP property labels and 10 DIP row spacing. Reuse shared spacing/font.
    let mut body = div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .min_h(px(metrics.min_height))
        .px(px(metrics.padding_x))
        .py(px(metrics.padding_y))
        .when(compact, |d| d.justify_center())
        .gap(px(theme.gap * 2.))
        .font(ui_style::font(theme))
        .text_size(px(theme.details_font_size))
        .text_color(rgb(theme.text))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(metrics.gap))
                .child(ui_icons::file_icon(
                    &name,
                    info.is_some_and(|info| info.is_dir),
                    metrics.icon,
                ))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(px(theme.gap * 0.5))
                        .child(
                            div()
                                .font_weight(FontWeight(theme.font_weight.max(600) as f32))
                                .child(ui_elided_label::label(
                                    name,
                                    metrics.name,
                                    ui_elided_label::Elide::Middle,
                                )),
                        )
                        .child(
                            div()
                                .text_size(px(metrics.kind))
                                .text_color(rgb(theme.muted))
                                .child(kind),
                        )
                        .when(compact, |d| {
                            d.child(
                                div()
                                    .text_size(px(metrics.modified))
                                    .text_color(rgb(theme.muted))
                                    .child(
                                        info.map(|info| {
                                            fm_settings::localization::format("修改时间：{}", &[("0", format!("{}", crate::columns::format_local_timestamp(info.modified_ms)))])
                                        })
                                        .unwrap_or_else(|| notice.into()),
                                    ),
                            )
                        }),
                ),
        );
    if compact {
        return body;
    }
    let mut rows = vec![(fm_settings::localization::tr("位置"), file.path.display().to_string())];
    if let Some(info) = info {
        rows.push((
            fm_settings::localization::tr("修改时间"),
            crate::columns::format_local_timestamp(info.modified_ms),
        ));
        if let Some(created) = info.created_ms {
            rows.push((fm_settings::localization::tr("创建时间"), crate::columns::format_local_timestamp(created)));
        }
        if let Some(size) = info.size {
            rows.push((fm_settings::localization::tr("大小"), fm_settings::localization::format("{size} 字节", &[("size", format!("{}", size))])));
        }
        if let Some(accessed) = info.accessed_ms {
            rows.push((fm_settings::localization::tr("访问时间"), crate::columns::format_local_timestamp(accessed)));
        }
    }
    body = body.child(property_rows(rows, theme));
    if info.is_none() {
        body = body.child(div().text_color(rgb(theme.muted)).child(fm_settings::localization::tr("详细信息暂不可用")));
    }
    if info.is_some() {
        if let Some(reason)=supplied.and_then(|info|crate::directory_read_status::notice(&info.verification)) {
            body=body.child(div().text_color(rgb(theme.muted)).child(reason));
        }
    }
    body
}

pub(crate) fn property_rows(rows: impl IntoIterator<Item = (&'static str, String)>, theme: &ThemeSnapshot) -> Div {
    let mut properties = div().w_full().flex().flex_col().min_w_0().gap(px(theme.gap * 1.25));
    for (label, value) in rows {
        let hint = value.clone();
        let hint_theme = theme.clone();
        properties = properties.child(
            div()
                .w_full()
                .flex()
                .min_w_0()
                .gap(px(theme.gap * 1.5))
                .child(
                    div()
                        .w(px(theme.gap * 11.))
                        .flex_shrink_0()
                        .text_color(rgb(theme.muted))
                        .child(label),
                )
                .child(
                    div()
                        .id(label)
                        .flex_1()
                        .min_w_0()
                        .tooltip(move |_, cx| {
                            cx.new(|_| ui_style::Hint {
                                text: hint.clone(),
                                theme: hint_theme.clone(),
                            })
                            .into()
                        })
                        .child(ui_elided_label::label(
                            value,
                            theme.details_font_size,
                            ui_elided_label::Elide::Middle,
                        )),
                ),
        );
    }
    properties
}

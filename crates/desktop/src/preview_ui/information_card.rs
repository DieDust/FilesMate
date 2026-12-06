//! Popup information uses the common filename header and real captured fields.
//! Original image geometry comes from the typed preview.image message arguments,
//! never from a localized displayed string or the downsampled output raster.
use super::{FileInformation, body_style, markdown_view::colors};
use fm_contracts::{LocatedFile, MediaStatus, ThemeSnapshot, UiText};
use gpui::{prelude::*,*};
pub(super) fn image_dimensions(text:&UiText)->Option<(u32,u32)> {
    match text {
        UiText::Message{key,args} if *key=="preview.image"=>{
            let number=|name|args.iter().find(|(key,_)|*key==name).and_then(|(_,value)|
                if let UiText::Verbatim(value)=value {value.parse::<u32>().ok()}else{None});
            number("width").zip(number("height")).filter(|(w,h)|*w>0&&*h>0)
        }
        UiText::Sequence(values)=>values.iter().find_map(image_dimensions),
        _=>None,
    }
}
fn rows(file:&LocatedFile,information:Option<&FileInformation>,preview:&UiText)->Vec<(&'static str,String)> {
    let tr=fm_settings::localization::tr;
    let supplied=information.filter(|info|info.file==*file);
    let info=supplied.filter(|info|crate::directory_read_status::usable_metadata_fields(&info.verification,info.attributes));
    let kind=if info.is_some_and(|i|i.is_dir) {tr("文件夹").to_owned()}else{
        file.path.extension().and_then(|s|s.to_str()).map(|ext|
            fm_settings::localization::format("{} 文件",&[("0",ext.to_ascii_uppercase())])).unwrap_or_else(||tr("文件").into())
    };
    let mut rows=vec![(tr("preview.info.file_type"),kind)];
    if let Some((w,h))=image_dimensions(preview) {rows.push((tr("preview.info.image_size"),format!("{w} × {h}")));}
    if let Some(info)=info {
        if let Some(bytes)=info.size {rows.push((tr("大小"),crate::columns::format_size(bytes)));}
        rows.push((tr("修改时间"),crate::columns::format_local_timestamp(info.modified_ms)));
        if let Some(created)=info.created_ms {rows.push((tr("创建时间"),crate::columns::format_local_timestamp(created)));}
        if let Some(accessed)=info.accessed_ms {rows.push((tr("访问时间"),crate::columns::format_local_timestamp(accessed)));}
        if let Some(reason)=crate::directory_read_status::notice(&info.verification) {rows.push((tr("preview.info.status"),reason));}
    }else{rows.push((tr("preview.info.status"),supplied.and_then(|i|crate::directory_read_status::notice(&i.verification)).unwrap_or_else(||tr("详细信息暂不可用").to_owned()).into()));}
    rows.push((tr("位置"),file.path.display().to_string()));
    rows
}
pub(crate) fn launcher(file: &LocatedFile, information: Option<&FileInformation>, preview: &UiText,
    video: Option<(Option<&MediaStatus>, bool)>, theme: &ThemeSnapshot) -> Div {
    let tr = fm_settings::localization::tr;
    let mut fields = rows(file, information, preview);
    let (_, full_path) = fields.pop().expect("location");
    if let Some((Some(video), _)) = video {
        fields.insert(1, (tr("preview.info.video.resolution"), format!("{} × {}", video.width, video.height)));
        if video.duration_ms > 0 {
            fields.insert(2, (tr("preview.info.video.duration"), crate::media_controls::clock(video.duration_ms)));
        }
    }
    let gap = theme.gap;
    let font = theme.details_font_size;
    let location = file.path.parent().unwrap_or(&file.path).display().to_string();
    let tip_theme = theme.clone();
    div().w_full().min_w_0().flex().flex_col().gap(px(gap * 0.65))
        .font(crate::ui_style::font(theme)).text_size(px(font)).text_color(rgb(theme.text))
        .child(div().id("quick-information-location").min_w_0().w_full().flex().flex_col()
            .gap(px(3.)).pb(px(gap * 0.55)).border_b_1().border_color(rgb(theme.border))
            .tooltip(move |_,cx| cx.new(|_| crate::ui_style::Hint { text: full_path.clone(), theme: tip_theme.clone() }).into())
            .child(div().text_color(rgb(theme.muted)).child(tr("位置")))
            .child(crate::ui_elided_label::label(location, font, crate::ui_elided_label::Elide::Directory)))
        .child(div().w_full().min_w_0().flex().flex_col().children(fields.into_iter().map(|(label, value)| {
            div().w_full().min_w_0().flex().items_start().gap(px(gap * 0.65)).py(px(3.))
                .child(div().w(px((font * 6.3).clamp(60., 100.))).max_w(relative(0.42))
                    .flex_none().text_color(rgb(theme.muted)).child(label))
                .child(div().min_w_0().flex_1().whitespace_normal().font_weight(FontWeight::MEDIUM).child(value))
        })))
}

pub(crate) fn render(file:&LocatedFile,information:Option<&FileInformation>,preview:&UiText,
    video: Option<(Option<&MediaStatus>, bool)>, theme:&ThemeSnapshot)->Div {
    let palette = colors::surface(theme, theme.raised);
    let theme = &palette;
    let tr=fm_settings::localization::tr;
    let mut fields=rows(file,information,preview);
    // rows() always returns type first and the verified object's path last.
    let (_,kind)=fields.remove(0);
    let (_,path)=fields.pop().expect("location");
    let font=theme.details_font_size;
    let gap=theme.gap;
    let divider = rgba((theme.border << 8) | 0x60);
    let section=|| body_style::paper(div(), theme, theme.raised).w_full().min_w_0().flex().flex_col()
        .gap(px(gap * 0.3)).px(px((gap * 1.4).max(11.))).py(px((gap * 1.05).max(8.)));
    let fields_column=|| div().w_full().min_w_0().flex().flex_col();
    let heading=|label:&'static str| div().font_weight(FontWeight::SEMIBOLD)
        .text_size(px((font - 1.).max(11.5))).line_height(relative(1.2))
        .pb(px(gap * 0.35)).border_b_1().border_color(divider)
        .text_color(rgb(theme.muted)).child(label);
    let show_pdf_badge = file.path.extension().and_then(|s|s.to_str())
        .is_some_and(|ext|ext.eq_ignore_ascii_case("pdf"))
        && !information.is_some_and(|info|info.file==*file && info.is_dir);
    let row=|label:&'static str,value:String| div().min_w_0().w_full().flex()
        .items_start().gap(px(gap * 1.15)).line_height(relative(1.3))
        .py(px(gap * 0.42))
        .child(div().w(px((font * 7.5).clamp(74., 112.))).max_w(relative(0.44))
            .flex_none().text_color(rgb(theme.muted)).child(label))
        .child(div().min_w_0().flex_1().whitespace_normal().font_weight(FontWeight::MEDIUM)
            .when(show_pdf_badge && label==tr("preview.info.file_type"), |d| {
                d.flex().items_center().gap(px(gap * 0.7))
                    .child(crate::ui_icons::folder_insert_icon(false, "pdf", (font * 1.7).clamp(18., 26.), 0, true))
            }).child(value));
    let summary_group=section().child(heading(tr("常规")));
    let metadata_group=section().child(heading(tr("详细信息")));
    let mut summary=fields_column().child(row(tr("preview.info.file_type"),kind));
    let mut metadata=fields_column();
    let mut metadata_items=0;
    for (label,value) in fields {
        if label==tr("大小") || label==tr("preview.info.image_size") {
            summary=summary.child(row(label,value));
        } else {
            metadata=metadata.child(row(label,value));
            metadata_items+=1;
        }
    }
    let video = video.map(|(details, loading)| {
        let mut group = section().child(heading(tr("preview.info.video")));
        if let Some(details) = details {
            group = group.child(row(tr("preview.info.video.resolution"), format!("{} × {}", details.width, details.height)));
            if details.duration_ms > 0 {
                group = group.child(row(tr("preview.info.video.duration"), crate::media_controls::clock(details.duration_ms)));
            }
            if let Some(encoding) = details.encoding.as_ref() {
                if !encoding.codec.is_empty() {
                    let label = match encoding.codec.to_ascii_uppercase().as_str() {
                        "H264" | "AVC1" => "H.264",
                        "H265" | "HEVC" | "HEV1" | "HVC1" => "HEVC (H.265)",
                        _ => &encoding.codec,
                    };
                    group = group.child(row(tr("preview.info.video.codec"), label.to_owned()));
                }
                if let Some((n, d)) = encoding.frame_rate.filter(|&(_, d)| d > 0) {
                    let fps = f64::from(n) / f64::from(d);
                    let formatted = if n % d == 0 { format!("{fps:.0}") } else { format!("{fps:.2}") };
                    group = group.child(row(tr("preview.info.video.fps"), format!("{formatted} fps")));
                }
            }
            let audio = tr(if details.has_audio { "preview.info.video.audio_present" } else { "preview.info.video.audio_absent" });
            group.child(row(tr("preview.info.video.audio"), audio.to_owned()))
        } else {
            group.child(row(tr("preview.info.status"),
                tr(if loading { "preview.info.video.loading" } else { "preview.info.video.unavailable" }).to_owned()))
        }
    });
    let for_mouse=path.clone();
    let for_key=path.clone();
    let copy=div().id("preview-info-copy-path").tab_index(0).cursor_pointer()
        .rounded_full().px(px(gap * 0.9)).min_h(px(24.)).flex().items_center().gap(px(4.))
        .text_size(px((font - 1.).max(11.5))).font_weight(FontWeight::MEDIUM)
        .text_color(rgb(theme.accent))
        .hover(|d|d.bg(crate::ui_style::command_hover_surface(theme,false)))
        .focus(|d|d.border_1().border_color(rgb(theme.accent)))
        .on_click(move|event,_,cx|{if !event.is_keyboard(){cx.write_to_clipboard(ClipboardItem::new_string(for_mouse.clone()));}cx.stop_propagation();})
        .on_key_down(move|e:&KeyDownEvent,_,cx|{if !e.is_held&&!e.keystroke.modifiers.modified()&&matches!(e.keystroke.key.as_str(),"enter"|"space"){
            cx.write_to_clipboard(ClipboardItem::new_string(for_key.clone()));cx.stop_propagation();
        }})
        .child(crate::ui_style::glyph(crate::ui_catalog::Glyph::Copy, 12., theme.accent))
        .child(tr("复制路径"));
    let location=section()
        .child(div().w_full().flex().items_center().justify_between().gap(px(gap))
            .pb(px(gap * 0.35)).border_b_1().border_color(divider)
            .child(div().font_weight(FontWeight::SEMIBOLD)
                .text_size(px((font - 1.).max(11.5))).line_height(relative(1.2))
                .text_color(rgb(theme.muted)).child(tr("位置")))
            .child(copy))
        .child(div().w_full().min_w_0().pt(px(gap * 0.35)).whitespace_normal().line_height(relative(1.35))
            .child(path));
    body_style::workspace(theme).w_full().min_w_0().flex_none().flex().flex_col()
        .p(px((gap * 1.1).max(10.))).gap(px((gap * 0.9).max(8.)))
        .font(crate::ui_style::font(theme)).text_size(px(font)).text_color(rgb(theme.text))
        .child(summary_group.child(summary))
        .children(video)
        .when(metadata_items>0, |d| d.child(metadata_group.child(metadata)))
        .child(location)
}

//! Shared visible PDF navigation. Hosts retain owner/generation/semantic routes.
use super::{pdf_navigation as model,pdf_text_host::{Action,OnAction},markdown_view::layout::Navigation};
use super::{body_style, markdown_view::colors};
use fm_contracts::ThemeSnapshot;
use gpui::{prelude::*,*};
#[derive(Clone,Copy)] pub(crate) enum Kind { Toggle=0, Thumbnails=1, Outline=2 }
pub(crate) struct Control {pub kind:Kind,pub action:Action,pub label:String,pub selected:bool,pub expanded:Option<bool>}
pub(crate) fn control(theme:&ThemeSnapshot,kind:Kind,state:&model::State,on_action:&OnAction,decorate:impl FnOnce(Stateful<Div>,Control)->AnyElement)->AnyElement{
 let(action,label,selected,expanded)=match kind{
  Kind::Toggle=>(Action::ToggleNavigation,format!("{}{}",if state.open(){"收起"}else{"展开"},"导航栏"),false,Some(state.open())),
  Kind::Thumbnails=>(Action::ShowThumbnails,fm_settings::localization::tr("preview.pdf.thumbnails").to_owned(),state.mode()==model::Mode::Thumbnails,None),
  Kind::Outline=>(Action::ShowOutline,fm_settings::localization::tr("preview.pdf.outline.title").to_owned(),state.mode()==model::Mode::Outline,None),
 };
 let run=on_action.clone();let hint=label.clone();let t=theme.clone();let toggle=matches!(kind,Kind::Toggle);
 let m=crate::chrome_ui::metrics(theme);
 let selected_surface = body_style::navigation_selection(theme);
 let ink = if toggle { theme.text } else if selected {
    colors::readable(theme.accent, selected_surface, 4.5)
 } else {
    colors::readable(theme.text, body_style::navigation_color(theme), 4.5)
 };
 let visual=div().id(("pdf-left-navigation",kind as usize)).h(px(28.)).min_w_0().flex().items_center().justify_center()
  .when(toggle,|d|d.w(px(28.)).flex_shrink_0().font_family("Segoe Fluent Icons").text_size(px(16.)))
  .when(!toggle,|d|d.flex_1().px(px(m.gap*0.75)).text_size(px(crate::chrome_ui::ChromeRoles::TOOLBAR_LABEL)))
  .rounded(px(crate::ui_style::PdfChromeRadii::new(theme).control)).text_color(rgb(ink))
  .when(selected,|d|d.bg(rgb(selected_surface)).font_weight(FontWeight::SEMIBOLD))
  .hover(|d|d.bg(if selected { rgb(selected_surface).into() } else {
    crate::ui_style::command_hover_surface(theme,false)
  })).cursor_pointer()
  .tooltip(move|_,cx|cx.new(|_|crate::ui_style::Hint{text:hint.clone(),theme:t.clone()}).into())
  .on_click(move|e,w,cx|{if !e.is_keyboard(){run(action,w,cx);}cx.stop_propagation();})
  .child(div().min_w_0().truncate().child(if toggle{if state.open(){"\u{e76b}".into()}else{"\u{e76c}".into()}}else{label.clone()}));
 decorate(visual,Control{kind,action,label,selected,expanded})
}
pub(crate) fn compose(body:AnyElement,content:AnyElement,plan:Navigation,theme:&ThemeSnapshot,mut button:impl FnMut(Kind)->AnyElement)->Div {
    let row=body_style::workspace(theme).relative().flex().w_full().h_full()
        .flex_1().min_h_0().min_w_0().overflow_hidden();
    let body=div().flex().flex_col().flex_1().min_w_0().min_h_0().h_full().overflow_hidden().child(body);
    if plan.drawn <= 0. { return row.child(body); }
    let header=div().w_full().min_w_0().flex_none().flex().items_center()
        .px(px(theme.gap * 0.75)).py(px(theme.gap * 0.65)).gap(px(theme.gap*0.5))
        .child(button(Kind::Thumbnails)).child(button(Kind::Outline));
    let panel=div().w(px(plan.drawn)).h_full().min_w_0().min_h_0().flex_none().flex().flex_col()
        .bg(rgb(body_style::navigation_color(theme))).border_r_1()
        .border_color(body_style::navigation_border(theme)).occlude().child(header)
        .child(div().flex().flex_col().flex_1().min_h_0().min_w_0().w_full()
            .p(px(theme.gap*0.5)).overflow_hidden().child(content));
    if plan.overlay {row.child(body).child(panel.absolute().left_0().top_0())}
    else {row.child(panel).child(body)}
}

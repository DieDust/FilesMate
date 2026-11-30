//! Live status only for the automatic folder-size toggle, not general tooltip behavior.
use gpui::{prelude::*,*};
use crate::Browser;
struct LiveHint {
 owner:WeakEntity<Browser>,
 // Tooltip owns observation only, never a strong Browser, timer or native read.
 _subscription:Option<Subscription>,
}
pub(super) fn build(owner:WeakEntity<Browser>,cx:&mut App)->AnyView {
 cx.new(|cx|{
  let subscription=owner.upgrade().map(|entity|cx.observe(&entity,|_,_,cx|cx.notify()));
  LiveHint{owner,_subscription:subscription}
 }).into()
}
impl Render for LiveHint {
 fn render(&mut self,_:&mut Window,cx:&mut Context<Self>)->impl IntoElement {
  let Some(owner)=self.owner.upgrade()else{return div().into_any_element();};
  let browser=owner.read(cx);
  // The existing tooltip survives owner rerenders; read live label, not old String.
  let text=browser.folder_size_toggle_label();let t=browser.theme.read(cx).clone();
  div().max_w(px(360.)).p(px(t.gap))
   .rounded(px(crate::ui_style::Metrics::new(&t).card_radius))
   .bg(crate::ui_style::surface(&t,t.panel)).border_1().border_color(rgb(t.border))
   .font(crate::ui_style::font(&t)).text_size(px(t.details_font_size)).text_color(rgb(t.text))
   .child(text).into_any_element()
 }
}

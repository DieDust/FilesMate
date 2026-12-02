//! Modal conflict presentation; choices remain bound to the exact pending item.
use super::*;
use std::sync::Arc;
#[derive(Default)]
pub(crate) struct State {
    shown: Option<FileConflict>,
    cancel: Cancel,
    entries: [Option<Entry>; 2],
    pictures: [Option<Arc<RenderImage>>; 2],
}

impl Drop for State {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

fn comparison_field(
    id: u64, label: &str, value: Option<String>, differs: bool,
    theme: &ThemeSnapshot, frame: &semantic::Frame,
) -> semantic::Semantic {
    let caption = format!("{label} · {}", value.as_deref().unwrap_or("—"));
    let visual = div().w_full().min_w_0().whitespace_normal().text_size(px(theme.details_font_size))
        .text_color(rgb(if differs { theme.accent } else { theme.muted }))
        .when(differs, |d| d.font_weight(FontWeight::SEMIBOLD))
        .child(caption.clone());
    semantic::element(visual, id, 1, fm_platform_windows::accessibility::Role::Label,
        caption, None, None, frame)
}
const BUTTONS:[&str;4]=["conflict-cancel","conflict-keep","conflict-skip","conflict-replace"];
pub(crate) fn permits_route(route:&semantic::Route)->bool{matches!(route,semantic::Route::Button{key,..} if BUTTONS.contains(key))}
pub(crate) fn isolate_navigation(root:gpui::Div)->gpui::Div{root.capture_action(|_:&NewTab,_,cx|cx.stop_propagation()).capture_action(|_:&NewFileWindow,_,cx|cx.stop_propagation()).capture_action(|_:&SplitWorkspace,_,cx|cx.stop_propagation()).capture_action(|_:&ReopenClosedTab,_,cx|cx.stop_propagation()).capture_action(|_:&SleepTab,_,cx|cx.stop_propagation()).capture_action(|_:&BackDirectory,_,cx|cx.stop_propagation()).capture_action(|_:&ForwardDirectory,_,cx|cx.stop_propagation()).capture_action(|_:&ParentDirectory,_,cx|cx.stop_propagation()).capture_action(|_:&FocusAddress,_,cx|cx.stop_propagation()).capture_action(|_:&PinCurrent,_,cx|cx.stop_propagation()).capture_action(|_:&ShiftTabLeft,_,cx|cx.stop_propagation()).capture_action(|_:&ShiftTabRight,_,cx|cx.stop_propagation()).capture_action(|_:&OpenSettings,_,cx|cx.stop_propagation()).capture_action(|_:&CloseTab,_,cx|cx.stop_propagation()).capture_action(|_:&NewSearch,_,cx|cx.stop_propagation())}
fn same_pending(a:&FileConflict,b:&FileConflict)->bool{a.operation==b.operation&&a.item==b.item&&a.source==b.source&&a.existing==b.existing&&a.directory==b.directory}
impl Browser{
 fn load_conflict_details(&mut self, conflict: &FileConflict, cx: &mut Context<Self>) {
    let cancel = Cancel::default();
    self.conflict_card = State {
        shown: Some(conflict.clone()), cancel: cancel.clone(), entries: [None, None], pictures: [None, None],
    };
    let expected = conflict.clone();
    let files = [conflict.existing.clone(), conflict.source.clone()];
    let read_cancel = cancel.clone();
    let executor = cx.background_executor().clone();
    let task = executor.spawn(async move {
        files.map(|file| fm_platform_windows::resolve(&file, &read_cancel).ok())
    });
    cx.spawn(async move |browser, cx| {
        let entries = task.await;
        if cancel.is_cancelled() { return; }
        let thumbnails = entries.clone();
        if browser.update(cx, |s, cx| {
            if s.conflict_card.shown.as_ref().is_some_and(|shown| same_pending(shown, &expected)) {
                s.conflict_card.entries = entries;
                cx.notify();
            }
        }).is_err() { return; }
        for (index, entry) in thumbnails.into_iter().enumerate() {
            let Some(entry) = entry.filter(|e| !e.is_dir && !e.is_link
                && e.size <= 8 * 1024 * 1024 && fm_preview::thumbnails::is_image(&e.file.path)) else { continue };
            if cancel.is_cancelled() { break; }
            let read_cancel = cancel.clone();
            let picture = executor.spawn(async move {
                fm_preview::thumbnails::read(&entry.file, 80, &read_cancel).ok()
            }).await;
            let Some(pixels) = picture else { continue };
            if cancel.is_cancelled() { break; }
            let _ = browser.update(cx, |s, cx| {
                if s.conflict_card.shown.as_ref().is_some_and(|shown| same_pending(shown, &expected)) {
                    s.conflict_card.pictures[index] = Some(preview_window::render_image(pixels));
                    cx.notify();
                }
            });
        }
    }).detach();
 }
 pub(crate) fn decide_conflict_card(&mut self,expected:&FileConflict,choice:ConflictChoice,cx:&mut Context<Self>){
  self.operations.update(cx,|h,cx|{if h.conflict.as_ref().is_some_and(|now|same_pending(now,expected)){h.decide(choice,cx);}});
  self.restore_list_focus=true;cx.notify();
 }
 pub(crate) fn conflict_card_key(&mut self,e:&KeyDownEvent,w:&mut Window,cx:&mut Context<Self>)->bool{
  let Some(expected)=self.operations.read(cx).conflict.clone()else{return false};
  match e.keystroke.key.as_str(){
   "escape"=>self.decide_conflict_card(&expected,ConflictChoice::Cancel,cx),
   "tab"=>{let handles:Vec<_>=BUTTONS.iter().map(|id|self.semantic_focus(button_ids::node(id),cx)).collect();let current=handles.iter().position(|f|f.is_focused(w)).unwrap_or(0);let next=if e.keystroke.modifiers.shift{(current+handles.len()-1)%handles.len()}else{(current+1)%handles.len()};w.focus(&handles[next]);},
   _=>{}
  }cx.stop_propagation();true
 }
 pub(crate) fn render_conflict_card(&mut self,w:&mut Window,frame:&semantic::Frame,cx:&mut Context<Self>)->Option<AnyElement>{
  let pending = self.operations.read(cx).conflict.clone();
  let Some(c) = pending else {
      if self.conflict_card.shown.is_some() { self.conflict_card = State::default(); }
      return None;
  };
  if self.conflict_card.shown.as_ref().is_none_or(|shown| !same_pending(shown, &c)) {
      self.load_conflict_details(&c, cx);
      w.focus(&self.semantic_focus(button_ids::node("conflict-cancel"), cx));
  }
  let t=self.theme.read(cx).clone();let width=(f32::from(w.viewport_size().width)-32.).clamp(1.,632.);let height=(f32::from(w.viewport_size().height)-32.).max(1.);
  let name=c.existing.path.file_name().unwrap_or(c.existing.path.as_os_str()).to_string_lossy().into_owned();
  let tr = fm_settings::localization::tr;
  let mut choices=div().flex().flex_col().gap(px(8.));
  for(id,label,choice)in[("conflict-cancel","取消剩余操作",ConflictChoice::Cancel),("conflict-keep","保留两者",ConflictChoice::KeepBoth),("conflict-skip","跳过",ConflictChoice::Skip),("conflict-replace","替换并保留撤销",ConflictChoice::Replace)]{
   let expected=c.clone();choices=choices.child(self.button(id,tr(label),move|s,cx|s.decide_conflict_card(&expected,choice,cx),cx));
  }
  let entries = self.conflict_card.entries.each_ref().map(Option::as_ref);
  let sizes = entries.map(|entry| entry.filter(|e| !e.is_dir).map(|e| e.size));
  let dates = entries.map(|entry| entry.map(|e| e.modified_ms).filter(|ms| *ms != 0));
  let differs = |a: Option<u64>, b: Option<u64>| a.zip(b).is_some_and(|(a, b)| a != b);
  let compare = div().flex().gap(px(10.)).when(width < 440., |d| d.flex_col())
      .children([(&c.existing, "conflict.existing"), (&c.source, "conflict.incoming")]
          .into_iter().enumerate().map(|(i, (file, title))| {
          let picture = self.conflict_card.pictures[i].clone().map_or_else(
              || {
                  ui_style::glyph(if c.directory { ui_catalog::Glyph::Folder } else { ui_catalog::Glyph::Document },
                      25., t.muted).into_any_element()
              },
              |picture| img(picture).size_full().object_fit(ObjectFit::Contain).into_any_element());
          div().flex_1().min_w_0().flex().items_center().gap(px(10.)).p(px(10.))
              .rounded(px(ui_style::Metrics::new(&t).control_radius)).bg(ui_style::surface(&t,t.raised))
              .child(div().flex_none().size(px(48.)).flex().items_center().justify_center().child(picture))
              .child(div().flex_1().min_w_0().flex().flex_col().gap(px(3.))
                  .child(div().font_weight(FontWeight::SEMIBOLD).child(tr(title)))
                  .child(div().text_size(px(t.details_font_size)).whitespace_normal()
                      .child(file.path.to_string_lossy().into_owned()))
                  .child(comparison_field(69731 + 2 * i as u64, tr("大小"), sizes[i].map(columns::format_size),
                      differs(sizes[0], sizes[1]), &t, frame))
                  .child(comparison_field(69732 + 2 * i as u64, tr("修改时间"), dates[i].map(columns::format_local_timestamp),
                      differs(dates[0], dates[1]), &t, frame)))
      }));
  let panel=div().id("same-name-conflict-card").w(px(width)).max_h(px(height)).overflow_y_scroll().flex().flex_col().gap(px(12.)).p(px(20.))
   .rounded(px(crate::ui_style::Metrics::new(&t).card_radius)).border_1().border_color(rgb(t.border)).bg(crate::ui_style::surface(&t,t.panel)).shadow_md().occlude()
   .on_mouse_down(MouseButton::Left,|_,_,cx|cx.stop_propagation()).on_mouse_down(MouseButton::Right,|_,_,cx|cx.stop_propagation())
   .child(div().text_size(px(t.font_size+3.)).child(tr("conflict.title")))
   .child(div().whitespace_normal().child(name))
   .child(compare)
   .child(div().text_color(rgb(t.muted)).whitespace_normal().child(tr("conflict.hint")))
   .child(choices);
  Some(div().absolute().inset_0().flex().items_center().justify_center().p(px(16.)).bg(rgba(0x00000055)).occlude()
   .on_mouse_down(MouseButton::Left,|_,_,cx|cx.stop_propagation()).on_mouse_down(MouseButton::Right,|_,_,cx|cx.stop_propagation()).child(panel).into_any_element())
 }
}
#[cfg(test)]mod tests{use super::*;
 fn conflict()->FileConflict{let f=fm_contracts::LocatedFile{path:r"C:\fixture\same".into(),id:fm_contracts::FileId{volume:1,object:2}};FileConflict{operation:10,item:0,source:f.clone(),existing:f,directory:true}}
 #[test]fn stale_card_never_resolves_another_item(){let a=conflict();let mut b=a.clone();assert!(same_pending(&a,&b));b.item+=1;assert!(!same_pending(&a,&b));b=a.clone();b.operation+=1;assert!(!same_pending(&a,&b));}
 #[test]fn replacement_or_path_change_invalidates_card(){let a=conflict();let mut b=a.clone();b.existing.path=r"C:\fixture\other".into();assert!(!same_pending(&a,&b));b=a.clone();b.existing.id.object+=1;assert!(!same_pending(&a,&b));}
 #[test]fn obscured_semantic_routes_are_blocked(){let run:semantic::Command=std::rc::Rc::new(|_,_|{});for key in BUTTONS{assert!(permits_route(&semantic::Route::Button{key,run:run.clone()}));}assert!(!permits_route(&semantic::Route::Button{key:"toolbar-new-folder",run}));assert!(!permits_route(&semantic::Route::Input(semantic::InputKind::Path)));}
 #[test]fn safe_default_and_no_implicit_replace(){assert_eq!(BUTTONS[0],"conflict-cancel");assert_eq!(BUTTONS[3],"conflict-replace");}
}

//! A viewport-bound outline; release submits one atomic selection command.
use crate::*;
use fm_contracts::{SelectionMode,DIRECTORY_MARQUEE_LIMIT};
use std::{cell::Cell, collections::BTreeMap};
#[path="directory_marquee_input.rs"]
pub(crate) mod input;
use input::{Rect,CellHit};
#[path="directory_selection_feedback.rs"]
pub(crate) mod feedback;
#[derive(Clone,Copy,PartialEq)]
struct Binding {ticket:Ticket,revision:u64,query_generation:u64,selection_revision:u64,session:u64,viewport:Bounds<Pixels>,geometry:views::Geometry,horizontal:f32,vertical:f32,rows:usize,active:bool}
impl Binding {
    fn feedback_scope(mut self) -> Self {
        self.selection_revision = 0;
        self
    }

    fn same_gesture(self, other: Self) -> bool {
        Self { horizontal: other.horizontal, vertical: other.vertical, ..self } == other
    }

    fn content_point(self, point: (f32, f32)) -> (f32, f32) {
        input::content_point(point, (f32::from(self.viewport.left()), f32::from(self.viewport.top())),
            (self.horizontal, self.vertical))
    }

    fn pointer(self, position: Point<Pixels>) -> (f32, f32) {
        let viewport = self.viewport;
        (f32::from(position.x.clamp(viewport.left(), viewport.right())),
         f32::from(position.y.clamp(viewport.top(), viewport.bottom())))
    }
}

// A size pass can overlap a real file change as well as its own resort.
// Freeze only the painted identities. A new projection must prove each hit
// again before we can submit indices against its revision.
struct PressRows {
    root: LocatedFile,
    items: BTreeMap<usize, (RowId, LocatedFile)>,
    changed: bool,
}
impl PressRows {
    fn resolve<'a>(&self, hits: &[usize], rows: impl Iterator<Item=(usize, RowId, &'a LocatedFile)>) -> Option<Vec<usize>> {
        let mut wanted = std::collections::HashMap::with_capacity(hits.len());
        for index in hits {
            let (row, file) = self.items.get(index)?;
            if wanted.insert(*row, file).is_some() { return None; }
        }
        let mut indices = Vec::with_capacity(hits.len());
        for (index, row, file) in rows {
            if let Some(original) = wanted.remove(&row) {
                if file != original { return None; }
                indices.push(index);
            }
        }
        wanted.is_empty().then_some(indices)
    }
}

struct Gesture {
    press_rows: Option<PressRows>,
    binding: Binding,
    start: (f32, f32),
    pointer: (f32, f32),
    scrolled: bool,
    dragged: bool,
    parent_click_count: Option<usize>,
    depths: BTreeMap<usize, u32>,
    mode: SelectionMode,
    cells: Vec<CellHit>,
    preview: Option<std::collections::BTreeSet<usize>>,
}
impl Gesture {
    fn content_rect(&self) -> Rect {
        Rect::between(self.start, self.binding.content_point(self.pointer))
    }
}
#[derive(Clone)]
struct PaintedRow {key:fm_contracts::item_interaction::ItemKey,name:crate::item_interaction::NameHit,item:crate::item_interaction::NameHit}
#[derive(Default)]
pub(crate) struct State {pub viewport:Cell<Option<Bounds<Pixels>>>,last_press:Option<Instant>,gesture:Option<Gesture>,pending:Option<feedback::Pending<Binding,fm_contracts::item_interaction::ItemKey>>,painted:std::collections::BTreeMap<usize,PaintedRow>,pointer:input::Pointer<fm_contracts::item_interaction::ItemKey>,previous_blank_click:Option<Ticket>}
impl State {
 pub fn active(&self)->bool{self.gesture.is_some()}
 // Keep size-driven row movement away from click, double-click and marquee
 // handling. A lost capture or missing selection acknowledgement must not
 // leave the list permanently unsorted.
 pub(crate) fn defer_size_order(&self, now: Instant, awaiting_click: bool) -> bool {
  self.active() || self.last_press.is_some_and(|at| {
   let elapsed = now.saturating_duration_since(at);
   elapsed < Duration::from_millis(450)
    || ((self.selection_pending() || awaiting_click) && elapsed < Duration::from_secs(2))
  })
 }
 pub(crate) fn selection_pending(&self)->bool{self.pending.is_some()}
 pub(crate) fn cancel_gesture_only(&mut self)->bool{self.gesture.take().is_some()}
 pub(crate) fn selection_intent(&mut self){self.gesture=None;self.pending=None;}
 pub(crate) fn reject_selection(&mut self,ticket:Ticket,revision:u64,query_generation:u64){
  // Rejected has no request id. Conservatively discard same-surface feedback;
  // never use a rejection as selection authority or replay a newer intent.
  if self.pending.as_ref().is_some_and(|p|p.scope().ticket==ticket&&p.scope().revision<=revision&&p.scope().query_generation==query_generation){self.pending=None;}
 }
}
fn hits(cells:&[CellHit],rect:Rect)->Result<Vec<usize>,&'static str>{
 input::hits(cells,rect,DIRECTORY_MARQUEE_LIMIT).map_err(|error|match error {
  input::HitError::Unknown=>fm_settings::localization::tr("框选区域仍有未读取的项目，请等待后重新选择。"),
  input::HitError::Limit=>fm_settings::localization::tr("可见项目超过框选上限，请放大视图后重试。"),
 })
}
impl Browser {
 pub(crate) fn directory_pointer_scoped(&self)->bool {
  self.is_primary && matches!(self.tabs[self.active].kind, TabKind::Directory | TabKind::Search)
 }
 pub(crate) fn directory_selection_is_fresh(&self,index:usize)->bool{
  !self.selection_intent_pending()&&self.directory_projection_current()&&self.tabs[self.active].selection_fresh.contains(&index)
 }
 pub(crate) fn clear_directory_painted_hits(&mut self){self.directory_marquee.painted.clear();}
 pub(crate) fn register_directory_item_hits(&mut self,index:usize,key:Option<fm_contracts::item_interaction::ItemKey>,name:crate::item_interaction::NameHit,item:crate::item_interaction::NameHit){
  if let Some(key)=key {self.directory_marquee.painted.insert(index,PaintedRow{key,name,item});}
 }
 pub(crate) fn directory_pointer_down(&mut self,e:&MouseDownEvent,cx:&mut Context<Self>){
  if !self.directory_pointer_scoped(){return;}
  // A new press alone does not replace selection. Preserve the admitted
  // selection's ack barrier so it cannot arm a drag from stale one/group bits.
  if self.directory_marquee.cancel_gesture_only(){record(serde_json::json!({"event":"directory_marquee_cancelled"}));cx.notify();}
  self.directory_marquee.last_press=Some(Instant::now());
  self.directory_marquee.pointer.reset();
  if e.click_count != 2 || e.modifiers.modified() {
   self.directory_marquee.previous_blank_click = None;
  }
 }
 pub(crate) fn directory_pointer_item(&mut self,key:Option<fm_contracts::item_interaction::ItemKey>){
  if !self.directory_pointer_scoped(){return;}
  if let Some(key)=key {self.directory_marquee.pointer.item(key);}
  self.directory_marquee.previous_blank_click = None;
 }
 pub(crate) fn directory_pointer_click(&self,key:fm_contracts::item_interaction::ItemKey)->bool{
  !self.directory_pointer_scoped()||self.directory_marquee.pointer.accepts_click(key)
 }
 pub(crate) fn directory_pointer_up(&mut self,e:&MouseUpEvent,w:&mut Window,cx:&mut Context<Self>){
  if e.button!=MouseButton::Left||!self.directory_pointer_scoped(){return;}
  self.directory_marquee.last_press=Some(Instant::now());
  if self.directory_marquee.pointer.release(){self.directory_marquee_finish(e,w,cx);}
  // Let GPUI clear every row's pending press during Capture. Row click handlers
  // only accept a release owned by that row, so a blank release cannot open it.
 }
 fn marquee_binding(&self,w:&Window,cx:&App)->Option<Binding>{
  if !self.directory_pointer_scoped() || !self.directory_projection_current() || self.body_results(cx).is_some() {return None;}
  let tab=&self.tabs[self.active];let view=tab.view.as_ref()?;
  if tab.sleeping||tab.unavailable||view.ticket.lane!=Lane::Directory||tab.directory_ticket!=Some(view.ticket)||view.query_generation!=tab.query_generation||self.naming.is_some()||self.batch_rename.is_some()||self.session_closing.is_some(){return None;}
  Some(Binding{ticket:view.ticket,revision:view.revision,query_generation:view.query_generation,selection_revision:view.selection_revision,session:tab.session.id,viewport:self.directory_marquee.viewport.get()?,geometry:tab.geometry,horizontal:-f32::from(tab.horizontal.offset().x),vertical:-f32::from(tab.scroll.0.borrow().base_handle.offset().y),rows:view.rows,active:w.is_window_active()})
 }
 fn marquee_can_continue(&self, binding: Binding) -> bool {
  let Some(g) = self.directory_marquee.gesture.as_ref() else { return false; };
  let Some(press) = &g.press_rows else { return g.binding.same_gesture(binding); };
  let previous = g.binding;
  if !press.changed && previous.same_gesture(binding) { return true; }
  // A scrolled range can contain evicted rows. Never infer their identities.
  // Also reject changed selection, layout, navigation, query or scroll.
  !g.scrolled && binding.revision >= previous.revision
   && (Binding { revision: binding.revision, rows: binding.rows, ..previous }) == binding
   && self.tabs[self.active].view.as_ref().and_then(|v| v.root_file.as_ref()) == Some(&press.root)
 }
 pub(crate) fn cancel_stale_marquee(&mut self,w:&Window,cx:&mut Context<Self>){
  let current=self.marquee_binding(w,cx);
  if self.directory_marquee.active() {
   if let Some(binding) = current.filter(|b| b.active) {
    if self.marquee_can_continue(binding) {
     self.refresh_marquee(binding, None, cx);
    } else {
     self.directory_marquee_cancel(cx);
    }
   } else {
    self.directory_marquee_cancel(cx);
   }
  }
  let stale=self.directory_marquee.pending.as_ref().is_some_and(|p|!p.identities_match(|index,key|self.interaction_key(index)==Some(*key))||current.is_none_or(|b|!p.retain(&b.feedback_scope(),b.selection_revision,|index,key|{
   self.interaction_key(index)==Some(*key)&&self.directory_selection_is_fresh(index)
  })));
  if stale {self.directory_marquee.pending=None;cx.notify();}
 }
 pub(crate) fn directory_marquee_cancel(&mut self,cx:&mut Context<Self>)->bool{
  let active=self.directory_marquee.gesture.take().is_some();let pending=self.directory_marquee.pending.take().is_some();
  if active||pending {record(serde_json::json!({"event":"directory_marquee_cancelled"}));cx.notify();}
  // A paint-only pending ack must not swallow Escape's real cancel route.
  active
 }
 fn marquee_cells(&self,b:Binding,cx:&App)->Option<Vec<CellHit>>{
  let g=b.geometry;let v=b.viewport;let left=f32::from(v.origin.x);let top=f32::from(v.origin.y);let width=f32::from(v.size.width);let height=f32::from(v.size.height);
  if width<=0.||height<=0.||g.band_height<=0.||g.item_width<=0.{return None;}
  let first=(b.vertical.max(0.)/g.band_height).floor() as usize;let end=((b.vertical+height).max(0.)/g.band_height).ceil() as usize;
  let columns=if g.kind==views::LayoutKind::List {let stride=g.item_width+g.gap;(b.horizontal.max(0.)/stride).floor()as usize..(((b.horizontal+width).max(0.)/stride).ceil()as usize).min(g.column_count(b.rows))}else{0..g.columns};
  let mut cells=Vec::new();let clip=Rect{x:left,y:top,w:width,h:height};
  let row_width=if g.kind==views::LayoutKind::Details{self.view_columns(cx).column_end()}else{g.item_width};
  for band in first..end.min(g.bands(b.rows)){for column in columns.clone(){
   let index=if g.kind==views::LayoutKind::List{column.checked_mul(g.list_rows)?.checked_add(band)?}else{band.checked_mul(g.columns)?.checked_add(column)?};if index>=b.rows{continue;}
   let x=left+column as f32*(g.item_width+g.gap)-b.horizontal;
   let rect=Rect{x,y:top+band as f32*g.band_height-b.vertical,w:row_width,h:if g.kind==views::LayoutKind::Icons{g.highlight_height}else{g.band_height}};
   if !rect.intersects(clip){continue;}if cells.len()>=DIRECTORY_MARQUEE_LIMIT*4{return None;}
   let painted=self.directory_marquee.painted.get(&index).filter(|p|self.tabs[self.active].cache.get(&index).is_some_and(|r|r.available)&&self.interaction_key(index)==Some(p.key));
   let regions=painted.map(|p|{let mut regions=p.name.borrow().clone();regions.extend(p.item.borrow().iter().copied());regions}).unwrap_or_default();
   if regions.is_empty(){cells.push(CellHit{index,available:false,rect});continue;}
   for region in regions {let region=Rect{x:f32::from(region.origin.x),y:f32::from(region.origin.y),w:f32::from(region.size.width),h:f32::from(region.size.height)};
    if region.intersects(clip){cells.push(CellHit{index,available:true,rect:region});}
   }
  }}Some(cells)
 }
 pub(crate) fn directory_marquee_selected(&self,index:usize,selected:bool)->bool {
  let tab=&self.tabs[self.active];
  if let (Some(intent),Some(view),Some(row))=(&tab.click_intent,&tab.view,tab.cache.get(&index)) {
   if let Some(selected)=intent.paint(view,&row.entry.file){return selected;}
  }
  if let Some(g)=self.directory_marquee.gesture.as_ref(){
   if let Some(preview)=g.preview.as_ref(){return crate::interaction_policy::preview(selected,preview.contains(&index),match g.mode {SelectionMode::Replace=>0,SelectionMode::Add=>1,SelectionMode::Toggle=>2});}
  }
  self.directory_marquee.pending.as_ref().and_then(|p|self.interaction_key(index).and_then(|key|p.selected(index,&key))).unwrap_or(selected)
 }
 pub(crate) fn directory_marquee_begin(&mut self,e:&MouseDownEvent,w:&mut Window,cx:&mut Context<Self>)->bool{
  if !self.directory_marquee.pointer.can_begin_blank(){return false;}
  self.directory_marquee_cancel(cx);let Some(binding)=self.marquee_binding(w,cx)else{return false;};
  if cx.has_active_drag(){return false;}
  let Some(cells)=self.marquee_cells(binding,cx)else{return false;};let point=(f32::from(e.position.x),f32::from(e.position.y));
  if !binding.viewport.contains(&e.position)
      || cells.iter().any(|c|c.rect.contains(point.0,point.1))
  {return false;}
  self.item_interaction.cancel_context();self.cancel_inline_rename("marquee",false,cx);
  if !self.directory_marquee.pointer.blank(){return false;}
  // A bubbled item press is not a selection intent. Revoke only an admitted blank gesture.
  self.selection_intent_started();
  let parent_click_count = (matches!(e.click_count, 1 | 2) && !e.modifiers.modified()
      && self.blank_parent_available(cx)).then_some(e.click_count);
  let tab = &self.tabs[self.active];
  let press_rows = if self.functionality.auto_sizes && tab.kind == TabKind::Directory
      && tab.options.query.is_none() && tab.options.search.is_none() {
   tab.view.as_ref().and_then(|v| v.root_file.clone()).map(|root| {
    let mut items = BTreeMap::new();
    for hit in cells.iter().filter(|hit| hit.available) {
     if let Some(row) = tab.cache.get(&hit.index).filter(|r| r.available && r.id.0 > 0
         && r.entry.file.id.volume != 0 && r.entry.file.id.object != 0) {
      items.entry(hit.index).or_insert_with(|| (row.id, row.entry.file.clone()));
     }
    }
    PressRows { root, items, changed: false }
   })
  } else { None };
  self.directory_marquee.gesture=Some(Gesture {
   press_rows, binding, start: binding.content_point(point), pointer: point, scrolled: false, dragged: false,
   parent_click_count,
   depths: BTreeMap::new(), mode: if e.modifiers.control { SelectionMode::Toggle }
    else if e.modifiers.shift { SelectionMode::Add } else { SelectionMode::Replace },
   cells, preview: None,
  });
  self.refresh_marquee(binding, None, cx);
  w.focus(&self.focus);record(serde_json::json!({"event":"directory_marquee_started","ticket":binding.ticket,"revision":binding.revision,"selection_revision":binding.selection_revision,"session":binding.session}));cx.notify();true
 }
 fn refresh_marquee(&mut self, binding: Binding, position: Option<Point<Pixels>>, cx: &App) {
  let Some(mut gesture) = self.directory_marquee.gesture.take() else { return; };
  gesture.scrolled |= gesture.binding.horizontal != binding.horizontal || gesture.binding.vertical != binding.vertical;
  if !gesture.binding.same_gesture(binding) && let Some(press) = &mut gesture.press_rows {
   press.changed = true;
   gesture.parent_click_count = None;
  }
  gesture.binding = binding;
  if let Some(position) = position { gesture.pointer = binding.pointer(position); }

  // Virtualization evicts earlier pages during a long drag. The view revision
  // still owns those row indices, so retain only their small layout descriptors.
  for (&index, row) in &self.tabs[self.active].cache {
   if row.available && (gesture.depths.len() < DIRECTORY_MARQUEE_LIMIT * 4
       || gesture.depths.contains_key(&index)) {
    gesture.depths.insert(index, row.depth);
   }
  }
  let rect = gesture.content_rect();
  let in_drag = rect.w >= 3. || rect.h >= 3.;
  gesture.dragged |= in_drag;
  gesture.preview = if in_drag { self.marquee_hits(&gesture, cx).ok().map(|indices| indices.into_iter().collect()) }
   else { None };
  self.directory_marquee.gesture = Some(gesture);
 }

 fn marquee_hits(&self, gesture: &Gesture, cx: &App) -> Result<Vec<usize>, &'static str> {
  let mut rect = gesture.content_rect();
  if rect.w < 3. && rect.h < 3. { return Ok(Vec::new()); }
  let b = gesture.binding;
  if !gesture.scrolled {
   rect.x += f32::from(b.viewport.left()) - b.horizontal;
   rect.y += f32::from(b.viewport.top()) - b.vertical;
   let indices = hits(&gesture.cells, rect)?;
   if let Some(press) = gesture.press_rows.as_ref().filter(|p| p.changed) {
    let rows = self.tabs[self.active].cache.iter()
     .filter(|(_, row)| row.available)
     .map(|(&index, row)| (index, row.id, &row.entry.file));
    return press.resolve(&indices, rows)
     .ok_or_else(|| fm_settings::localization::tr("框选区域仍有未读取的项目，请等待后重新选择。"));
   }
   return Ok(indices);
  }
  self.scrolled_marquee_hits(b.geometry, b.rows, rect, &gesture.depths, cx)
 }

 pub(crate) fn directory_marquee_update(&mut self,e:&MouseMoveEvent,w:&mut Window,cx:&mut Context<Self>)->bool{
  if !self.directory_marquee.active(){return false;}
  if e.pressed_button != Some(MouseButton::Left) {
   self.directory_marquee_cancel(cx);
   return true;
  }
  let current = self.marquee_binding(w,cx).filter(|binding| binding.active);
  if let Some(binding) = current.filter(|binding| self.marquee_can_continue(*binding)) {
   self.refresh_marquee(binding, Some(e.position), cx);
   cx.notify();
  } else {
   self.directory_marquee_cancel(cx);
  }
  true
 }
 pub(crate) fn directory_marquee_finish(&mut self,e:&MouseUpEvent,w:&mut Window,cx:&mut Context<Self>)->bool{
  if !self.directory_marquee.active(){return false;}
  self.cancel_stale_marquee(w,cx);
  let Some(mut gesture) = self.directory_marquee.gesture.take() else { return true; };
  gesture.pointer = gesture.binding.pointer(e.position);
  if self.blank_parent_click(&gesture, e, cx) {
   self.navigate_parent(cx);
   cx.notify();
   return true;
  }
  let indices = self.marquee_hits(&gesture, cx);
  match indices {
   Ok(indices)=>{
    let view=self.tabs[self.active].view.as_ref().unwrap();
    if indices.is_empty()&&(gesture.mode!=SelectionMode::Replace||view.selected==0){cx.notify();return true;}
    let primary = indices.iter().rev().find_map(|i| self.tabs[self.active].cache.get(i)
     .filter(|row| row.available).map(|row| row.id));
    record(serde_json::json!({"event":"directory_marquee_commit","ticket":gesture.binding.ticket,"revision":gesture.binding.revision,"expected_selection_revision":gesture.binding.selection_revision,"indices":indices,"mode":gesture.mode}));
    let hit_indices=indices.iter().copied().collect::<std::collections::BTreeSet<_>>();
    let mode=match gesture.mode {SelectionMode::Replace=>0,SelectionMode::Add=>1,SelectionMode::Toggle=>2};
    let tab=&self.tabs[self.active];let retained=feedback::fresh_window(tab.top,DIRECTORY_PAGE,DIRECTORY_UI_PAGES);
    let predicted = tab.cache.range(retained).filter_map(|(&index, row)| {
     let key = self.interaction_key(index).filter(|_| row.available)?;
     Some((index, (key, crate::interaction_policy::preview(row.selected, hit_indices.contains(&index), mode))))
    }).collect();
    let pending=feedback::Pending::new(gesture.binding.feedback_scope(),gesture.binding.selection_revision,predicted);
    match self.send_directory_command(DirectoryCommand::Select {ticket:gesture.binding.ticket,revision:gesture.binding.revision,selection:SelectionCommand::Indices {indices,mode:gesture.mode,expected_selection_revision:gesture.binding.selection_revision},primary},cx){
     Ok(())=>{self.tabs[self.active].note_memory_selection_queued();
                self.tabs[self.active].selection_fresh.clear();self.directory_marquee.pending=Some(pending);},
     Err(error)=>{self.directory_marquee.pending=None;self.operation_error(error,cx);}
    }
   }
   Err(error)=>self.operation_error(fm_settings::localization::tr(error).into(),cx),
  }cx.notify();true
 }
 fn blank_parent_available(&self, cx: &App) -> bool {
  let tab = &self.tabs[self.active];
  tab.kind == TabKind::Directory && tab.options.query.is_none() && tab.options.search.is_none()
   && self.preferences.read(cx).prefs.opening.double_click_blank_parent
   && !self.approved_chrome.has_popup() && !self.file_context_requested()
   && !self.view_menu.open && !self.operation_decision_open(cx)
 }

 fn blank_parent_click(&mut self, gesture: &Gesture, event: &MouseUpEvent, cx: &App) -> bool {
  let previous = self.directory_marquee.previous_blank_click.take();
  let rect = gesture.content_rect();
  let (x, y) = gesture.pointer;
  if gesture.dragged || gesture.scrolled || rect.w >= 3. || rect.h >= 3.
   || !gesture.binding.viewport.contains(&event.position) || event.modifiers.modified()
   || !self.blank_parent_available(cx) || gesture.cells.iter().any(|cell| cell.rect.contains(x, y))
  {
   return false;
  }
  match gesture.parent_click_count {
   Some(1) => self.directory_marquee.previous_blank_click = Some(gesture.binding.ticket),
   Some(2) => return previous == Some(gesture.binding.ticket),
   _ => {}
  }
  false
 }
 pub(crate) fn render_directory_marquee(&self,cx:&App)->AnyElement{
  let Some(gesture)=self.directory_marquee.gesture.as_ref()else{return div().into_any_element();};
  let mut rect = gesture.content_rect();
  if rect.w < 3. && rect.h < 3. { return div().into_any_element(); }
  let b = gesture.binding;
  rect.x -= b.horizontal;
  rect.y -= b.vertical;
  let left = rect.x.max(0.);
  let top = rect.y.max(0.);
  let right = (rect.x + rect.w).min(f32::from(b.viewport.size.width));
  let bottom = (rect.y + rect.h).min(f32::from(b.viewport.size.height));
  if left >= right || top >= bottom { return div().into_any_element(); }
  let t = self.theme.read(cx);
  div().absolute().left(px(left)).top(px(top)).w(px(right - left)).h(px(bottom - top))
      .border_1().border_color(rgb(t.accent)).bg(rgba((t.accent << 8) | 0x24)).into_any_element()
 }
}
#[cfg(test)] mod tests {
 use super::*;
 #[::core::prelude::v1::test] fn non_contiguous_grid_hits_do_not_select_the_enclosing_range(){let cells=(0..6).map(|i|CellHit{index:i,available:true,rect:Rect{x:(i%3)as f32*20.,y:(i/3)as f32*20.,w:10.,h:10.}}).collect::<Vec<_>>();assert_eq!(hits(&cells,Rect{x:0.,y:0.,w:9.,h:40.}).unwrap(),vec![0,3]);}
 #[::core::prelude::v1::test] fn a_cache_gap_rejects_the_whole_rectangle(){let cells=vec![CellHit{index:1,available:true,rect:Rect{x:0.,y:0.,w:10.,h:10.}},CellHit{index:2,available:false,rect:Rect{x:20.,y:0.,w:10.,h:10.}}];assert!(hits(&cells,Rect{x:0.,y:0.,w:40.,h:10.}).is_err());}
 #[::core::prelude::v1::test] fn reversed_rectangle_and_boundary_gap_are_precise(){assert_eq!(Rect::between((20.,30.),(5.,4.)),Rect{x:5.,y:4.,w:15.,h:26.});let a=Rect{x:0.,y:0.,w:10.,h:10.};assert!(!a.contains(10.,5.));assert!(!a.intersects(Rect{x:10.,y:0.,w:3.,h:3.}));}

 #[::core::prelude::v1::test]
 fn refresh_maps_only_surviving_exact_members_never_their_old_positions() {
    let file = |object, name: &str| LocatedFile { id: fm_contracts::FileId { volume: 1, object }, path: name.into() };
    let a = file(11, "a");
    let b = file(12, "b");
    let press = PressRows { root: file(1, "root"), changed: true,
        items: BTreeMap::from([(2, (RowId(3), a.clone())), (3, (RowId(4), b.clone()))]) };
    let moved = [(1, RowId(4), &b), (2, RowId(3), &a)];
    assert_eq!(press.resolve(&[2,3], moved.into_iter()), Some(vec![1,2]));
    assert_eq!(press.resolve(&[3], moved.into_iter()), Some(vec![1]));
    assert_eq!(press.resolve(&[2,3], moved[..1].iter().copied()), None);
    assert_eq!(press.resolve(&[2], [(2, RowId(3), &file(13, "a"))].into_iter()), None);
    assert_eq!(press.resolve(&[2], [(2, RowId(3), &file(11, "other"))].into_iter()), None);
    assert_eq!(press.resolve(&[2], [(2, RowId(4), &a)].into_iter()), None);
    assert_eq!(press.resolve(&[1], moved.into_iter()), None);
 }
 #[::core::prelude::v1::test]
 fn folder_size_order_waits_for_click_feedback_with_a_bounded_grace_period() {
    let start = Instant::now();
    let mut state = State::default();
    assert!(!state.defer_size_order(start, false));
    state.last_press = Some(start);
    assert!(state.defer_size_order(start + Duration::from_millis(200), false));
    assert!(!state.defer_size_order(start + Duration::from_millis(500), false));
    assert!(state.defer_size_order(start + Duration::from_millis(500), true));
    assert!(!state.defer_size_order(start + Duration::from_secs(2), true));
}
}

//! One document-scoped navigation state shared by both PDF hosts.
use fm_application::preview_model::{pdf_reader, pdf_text};
use super::markdown_view::layout;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode { Thumbnails, Outline }
fn drawer_plan(width:f32,font:f32,gap:f32,open:bool)->layout::Navigation {
 let width=if width.is_finite(){width.max(0.)}else{0.};
 let font=if font.is_finite(){font.max(10.)}else{12.};
 let gap=if gap.is_finite(){gap.max(0.)}else{8.};
 let side=(font*14.+gap*2.).clamp(192.,248.);
 let compact=width<side+(font*18.).clamp(180.,320.)+12.;
 layout::Navigation{compact,reserve:if open && !compact {side}else{0.},
  drawn:if open{side.min(width)}else{0.},overlay:compact&&open}
}
#[derive(Clone, Debug)]
pub(crate) struct State { mode: Mode, open: bool, compact: Option<bool>, wide_open: bool, reserve: Option<f32> }
impl Default for State { fn default()->Self { Self{mode:Mode::Thumbnails,open:true,compact:None,wide_open:true,reserve:None} } }
impl State {
 pub fn mode(&self)->Mode {self.mode}
 pub fn open(&self)->bool {self.open}
 pub fn thumbnails(&self)->bool {self.open&&self.mode==Mode::Thumbnails}
 pub fn outline(&self)->bool {self.open&&self.mode==Mode::Outline}
 pub fn toggle(&mut self){self.open=!self.open;}
 pub fn choose(&mut self,mode:Mode){self.mode=mode;self.open=true;}
 pub fn toggle_mode(&mut self,mode:Mode){if self.mode==mode {self.toggle()}else{self.choose(mode)}}
 pub fn close_outline(&mut self){if self.mode==Mode::Outline{self.open=false;}}
 pub fn layout(&mut self,width:f32,font:f32,gap:f32)->(layout::Navigation,bool){
  let compact=drawer_plan(width,font,gap,self.open).compact;
  if self.compact!=Some(compact) {
   if compact{self.wide_open=self.open;self.open=false;}else if self.compact==Some(true){self.open=self.wide_open;}
   self.compact=Some(compact);
  }
  let plan=drawer_plan(width,font,gap,self.open);
  let changed=self.reserve.is_some_and(|old|(old-plan.reserve).abs()>0.5);self.reserve=Some(plan.reserve);(plan,changed)
 }
}
/// Bookmark highlight follows native page destinations, never guessed title text.
pub(crate) fn active_outline(outline:&pdf_text::Outline,page:u32)->Option<u32>{
 outline.nodes.iter().enumerate().filter_map(|(index,node)|node.destination.as_ref().filter(|d|d.page<=page).map(|d|((d.page,index),node.id))).max_by_key(|x|x.0).map(|x|x.1)
}
#[derive(Clone, Copy, Debug)]
pub(crate) struct Anchor {pub page:u32,pub fraction:f32}
impl Anchor {
 pub fn capture(layout:&pdf_reader::Layout)->Option<Self>{
  let p=layout.pages.iter().find(|p|p.top+p.size.height>layout.scroll_y).or_else(||layout.pages.last())?;
  (p.size.height>0.).then(||Self{page:p.page,fraction:((layout.scroll_y-p.top)/p.size.height).clamp(0.,1.)})
 }
 pub fn restore(self,layout:&pdf_reader::Layout,viewport_height:f32)->Option<f32>{
  let p=layout.pages.iter().find(|p|p.page==self.page)?;
  Some((p.top+self.fraction*p.size.height).clamp(0.,(layout.content_height-viewport_height).max(0.)))
 }
}
#[cfg(test)] mod tests {
 use super::*;
 #[test] fn wide_pdf_drawer_is_compact_and_responsive(){let mut s=State::default();let(p,_)=s.layout(900.,14.,8.);assert_eq!(p.drawn,212.);assert_eq!(p.reserve,212.);}
 #[test] fn modes_are_mutually_exclusive_without_changing_document_page(){let mut s=State::default();s.layout(900.,14.,8.);assert!(s.thumbnails());s.choose(Mode::Outline);assert!(s.outline()&&!s.thumbnails());s.choose(Mode::Thumbnails);assert!(s.thumbnails()&&!s.outline());s.toggle();assert!(!s.thumbnails()&&!s.outline());s.toggle();assert!(s.thumbnails());}
 #[test] fn narrow_drawer_and_wide_preference_survive_mode_changes(){let mut s=State::default();s.layout(900.,14.,8.);let(p,changed)=s.layout(240.,14.,8.);assert!(changed&&p.compact&&!p.overlay&&!s.open());s.choose(Mode::Outline);let(p,_)=s.layout(240.,14.,8.);assert!(p.overlay&&s.outline());let(p,_)=s.layout(900.,14.,8.);assert!(!p.overlay&&s.outline());s.toggle();s.layout(900.,14.,8.);s.layout(240.,14.,8.);s.choose(Mode::Thumbnails);s.layout(900.,14.,8.);assert!(!s.open()&&s.mode()==Mode::Thumbnails);}
 #[test] fn switching_tabs_preserves_body_width_but_collapse_reports_resize(){let mut s=State::default();let(a,_)=s.layout(800.,14.,8.);s.choose(Mode::Outline);let(b,changed)=s.layout(800.,14.,8.);assert!(!changed);assert_eq!(a.reserve,b.reserve);s.toggle();assert!(s.layout(800.,14.,8.).1);}
}

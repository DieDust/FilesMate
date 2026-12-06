//! Preview-only user resize memory policy. No window movement, I/O or native hooks.
//! The adapter must supply a genuine user-resize gesture, not generic bounds changes.
#[derive(Clone,Copy,Debug,PartialEq)]
pub(crate) struct Size { pub width:f32, pub height:f32 }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReaderWindow { Pdf, Document, Image, Archive }

impl ReaderWindow {
    pub(crate) fn initial_size(self, display: Option<Size>) -> Size {
        let (fallback, maximum, width_fraction, height_fraction) = match self {
            Self::Pdf => (Size { width: 1000., height: 720. }, Size { width: 1440., height: 980. }, 0.73, 0.76),
            Self::Document => (Size { width: 860., height: 640. }, Size { width: 1140., height: 820. }, 0.66, 0.70),
            Self::Image => (Size { width: 720., height: 560. }, Size { width: 920., height: 740. }, 0.56, 0.64),
            Self::Archive => (Size { width: 730., height: 510. }, Size { width: 1000., height: 650. }, 0.59, 0.59),
        };
        let Some(display) = display.filter(|display| {
            display.width.is_finite() && display.width > 0. &&
                display.height.is_finite() && display.height > 0.
        }) else {
            return fallback;
        };
        Size {
            width: (display.width * width_fraction).round().clamp(360., maximum.width),
            height: (display.height * height_fraction).round().clamp(180., maximum.height),
        }
    }
}

#[derive(Clone,Copy,Debug,PartialEq)]
pub(crate) struct Record { pub schema:u32, pub size:Size }
impl Record {
 pub(crate) fn valid(self)->bool {self.schema==1&&self.size.width.is_finite()&&self.size.height.is_finite()&&(360.0..=65536.0).contains(&self.size.width)&&(180.0..=65536.0).contains(&self.size.height)}
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) struct Owner { pub window:u64, pub epoch:u64 }
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) struct Gesture { owner:Owner, serial:u64 }
#[derive(Clone,Copy,Debug,PartialEq)]
pub(crate) struct Update { pub revision:u64, pub record:Record }
#[derive(Default,Debug)]
pub(crate) struct Memory { record:Option<Record>, revision:u64 }
impl Memory {
 pub(crate) fn loaded(record:Option<Record>)->Self{Self{record:record.filter(|r|r.valid()),revision:0}}
 pub(crate) fn record(&self)->Option<Record>{self.record}
 fn commit(&mut self,size:Size)->Option<Update>{let record=Record{schema:1,size};if !record.valid()||self.record==Some(record){return None;}let revision=self.revision.checked_add(1)?;self.record=Some(record);self.revision=revision;Some(Update{revision,record})}
}
#[derive(Clone,Copy,Debug)]
struct Pending { gesture:Gesture, dpi:f32, proposed:Option<Size> }
#[derive(Debug)]
pub(crate) struct Session { owner:Owner, serial:u64, pending:Option<Pending>, user_sized:bool, closed:bool }
impl Session {
 pub(crate) fn new(owner:Owner,loaded:Option<Record>)->Self{Self{owner,serial:0,pending:None,user_sized:loaded.is_some_and(Record::valid),closed:false}}
 pub(crate) fn automatic_preview_size_allowed(&self)->bool{!self.closed&&!self.user_sized}
 /// Native adapter calls this only for an owned preview's explicit resize gesture.
 pub(crate) fn begin(&mut self,owner:Owner,dpi:f32,preview:bool,normal:bool)->Option<Gesture>{
  if self.closed||owner!=self.owner||!preview||!normal||!valid_dpi(dpi){return None;}
  self.serial=self.serial.checked_add(1)?;let gesture=Gesture{owner,serial:self.serial};self.pending=Some(Pending{gesture,dpi,proposed:None});Some(gesture)
 }
 /// Only user sizing proposals belong here. WM_SIZE / observe_window_bounds alone do not.
 pub(crate) fn proposed(&mut self,gesture:Gesture,size:Size)->bool{let Some(p)=self.pending.as_mut()else{return false;};if self.closed||p.gesture!=gesture||!(Record{schema:1,size}.valid()){return false;}p.proposed=Some(size);true}
 /// Programmatic/DPI/minimize/maximize changes invalidate an in-flight user gesture.
 pub(crate) fn programmatic_or_dpi_change(&mut self){self.pending=None;}
 pub(crate) fn select_file(&mut self, loaded: Option<Record>) {
  self.programmatic_or_dpi_change();
  self.user_sized = loaded.is_some_and(Record::valid);
 }
 pub(crate) fn end(&mut self,gesture:Gesture,actual:Size,dpi:f32,preview:bool,normal:bool,memory:&mut Memory)->Option<Update>{
  if self.closed||self.pending.as_ref().is_none_or(|p|p.gesture!=gesture){return None;}
  let p=self.pending.take()?;let proposed=p.proposed?;
  if !preview||!normal||!valid_dpi(dpi)||(p.dpi-dpi).abs()>0.001||!(Record{schema:1,size:actual}.valid())||(actual.width-proposed.width).abs()>1.0||(actual.height-proposed.height).abs()>1.0{return None;}
  self.user_sized=true;memory.commit(actual)
 }
 /// No save-on-close of arbitrary current dimensions. Already committed user intent survives.
 pub(crate) fn close(&mut self){self.closed=true;self.pending=None;}
}
fn valid_dpi(dpi:f32)->bool{dpi.is_finite()&&(0.5..=8.0).contains(&dpi)}
/// Work-area physical dimensions and own non-client frame extents. No screen positions are saved.
pub(crate) fn restore(record:Record,work_physical:[i64;2],frame_physical:[i64;2],dpi:f32)->Option<Size>{
 if !record.valid()||!valid_dpi(dpi)||work_physical.iter().any(|v|*v<=0||*v>i64::from(i32::MAX))||frame_physical.iter().any(|v|*v<0){return None;}
 let max=[work_physical[0].checked_sub(frame_physical[0])?,work_physical[1].checked_sub(frame_physical[1])?];if max.iter().any(|v|*v<=0){return None;}
 let width=(f64::from(record.size.width)*f64::from(dpi)).floor().min(max[0]as f64)/f64::from(dpi);let height=(f64::from(record.size.height)*f64::from(dpi)).floor().min(max[1]as f64)/f64::from(dpi);
 Some(Size{width:width as f32,height:height as f32})
}
#[cfg(test)]mod tests{
 use super::*;
 fn size(w:f32,h:f32)->Size{Size{width:w,height:h}}
 fn owner()->Owner{Owner{window:7,epoch:11}}
 fn commit(session:&mut Session,memory:&mut Memory,s:Size)->Option<Update>{let g=session.begin(owner(),1.,true,true).unwrap();assert!(session.proposed(g,s));session.end(g,s,1.,true,true,memory)}
 #[test]fn genuine_resize_is_remembered_and_suppresses_later_auto_preview_size(){let mut m=Memory::default();let mut s=Session::new(owner(),None);assert!(s.automatic_preview_size_allowed());assert_eq!(commit(&mut s,&mut m,size(1100.,780.)).unwrap().revision,1);assert!(!s.automatic_preview_size_allowed());s.close();let reopened=Session::new(owner(),m.record());assert!(!reopened.automatic_preview_size_allowed());assert_eq!(m.record().unwrap().size,size(1100.,780.));}
 #[test]fn move_without_sizing_and_generic_bounds_changes_never_save(){let mut m=Memory::default();let mut s=Session::new(owner(),None);let g=s.begin(owner(),1.,true,true).unwrap();assert!(s.end(g,size(900.,700.),1.,true,true,&mut m).is_none());s.programmatic_or_dpi_change();s.close();assert_eq!(m.record(),None);}
 #[test]fn auto_layout_or_dpi_change_during_gesture_invalidates_commit(){for new_dpi in[1.,1.5]{let mut m=Memory::default();let mut s=Session::new(owner(),None);let g=s.begin(owner(),1.,true,true).unwrap();s.proposed(g,size(900.,700.));if new_dpi==1.{s.programmatic_or_dpi_change();}assert!(s.end(g,size(900.,700.),new_dpi,true,true,&mut m).is_none());assert_eq!(m.record(),None);}}
 #[test]fn foreign_stale_closed_and_reused_owner_events_cannot_write(){let mut m=Memory::default();let mut s=Session::new(owner(),None);assert!(s.begin(Owner{window:7,epoch:12},1.,true,true).is_none());let old=s.begin(owner(),1.,true,true).unwrap();let current=s.begin(owner(),1.,true,true).unwrap();assert!(!s.proposed(old,size(800.,600.)));assert!(s.end(old,size(800.,600.),1.,true,true,&mut m).is_none());s.proposed(current,size(1000.,700.));assert!(s.end(current,size(1000.,700.),1.,true,true,&mut m).is_some());let late=s.begin(owner(),1.,true,true).unwrap();s.proposed(late,size(800.,600.));s.close();assert!(s.end(late,size(800.,600.),1.,true,true,&mut m).is_none());assert_eq!(m.record().unwrap().size,size(1000.,700.));}
 #[test]fn information_minimized_maximized_and_mismatched_actual_are_rejected(){for(preview,normal)in[(false,true),(true,false)]{let mut s=Session::new(owner(),None);assert!(s.begin(owner(),1.,preview,normal).is_none());}let mut s=Session::new(owner(),None);let mut m=Memory::default();let g=s.begin(owner(),1.,true,true).unwrap();s.proposed(g,size(1000.,700.));assert!(s.end(g,size(600.,500.),1.,true,true,&mut m).is_none());assert!(m.record().is_none());}
 #[test]fn corrupt_record_and_nonfinite_sizes_are_ignored(){for sz in[size(f32::NAN,600.),size(900.,f32::INFINITY),size(0.,600.),size(900.,179.),size(70000.,600.)]{assert!(Memory::loaded(Some(Record{schema:1,size:sz})).record().is_none());}assert!(Memory::loaded(Some(Record{schema:99,size:size(900.,600.)})).record().is_none());}
 #[test]fn restored_logical_size_survives_dpi_change_and_work_area_clamp_does_not_mutate_preference(){let record=Record{schema:1,size:size(1200.,800.)};let memory=Memory::loaded(Some(record));for dpi in[1.,1.25,1.5,2.,3.]{let out=restore(record,[8000,6000],[16,48],dpi).unwrap();assert!((out.width-1200.).abs()<0.01);assert!((out.height-800.).abs()<0.01);}let small=restore(record,[800,600],[16,48],2.).unwrap();assert_eq!(small,size(392.,276.));assert_eq!(memory.record(),Some(record));}
 #[test]fn small_work_area_and_invalid_geometry_do_not_overflow(){let record=Record{schema:1,size:size(1200.,800.)};assert_eq!(restore(record,[200,100],[16,48],1.),Some(size(184.,52.)));for(work,frame,dpi)in[([0,600],[16,48],1.),([800,600],[-1,48],1.),([800,600],[16,700],1.),([800,600],[16,48],f32::NAN),([i64::MAX,600],[16,48],1.)]{assert!(restore(record,work,frame,dpi).is_none());}}
 #[test]fn duplicate_commits_do_not_churn_writer_revision(){let mut m=Memory::default();let mut s=Session::new(owner(),None);assert_eq!(commit(&mut s,&mut m,size(900.,600.)).unwrap().revision,1);assert!(commit(&mut s,&mut m,size(900.,600.)).is_none());assert_eq!(commit(&mut s,&mut m,size(950.,650.)).unwrap().revision,2);}
 #[test]fn independent_windows_share_only_committed_dimensions_not_owner_or_position(){let mut m=Memory::default();let mut a=Session::new(owner(),None);commit(&mut a,&mut m,size(900.,600.));let b=Session::new(Owner{window:9,epoch:12},m.record());assert_eq!(b.owner,Owner{window:9,epoch:12});assert_eq!(a.owner,owner());assert!(!b.automatic_preview_size_allowed());}
 #[test]fn reader_defaults_scale_with_the_current_display_and_keep_a_maximum(){
  assert_eq!(ReaderWindow::Pdf.initial_size(None),size(1000.,720.));
  assert_eq!(ReaderWindow::Pdf.initial_size(Some(size(1280.,720.))),size(934.,547.));
  assert_eq!(ReaderWindow::Pdf.initial_size(Some(size(5120.,2880.))),size(1440.,980.));
  assert_eq!(ReaderWindow::Document.initial_size(Some(size(1280.,720.))),size(845.,504.));
  assert_eq!(ReaderWindow::Document.initial_size(Some(size(f32::INFINITY,720.))),size(860.,640.));
  assert_eq!(ReaderWindow::Image.initial_size(Some(size(2400.,1600.))),size(920.,740.));
  assert_eq!(ReaderWindow::Archive.initial_size(Some(size(2400.,1600.))),size(1000.,650.));
 }
}

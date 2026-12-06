//! Native previews use a separate, bounded COM broker and an owned child HWND.
//! The UI thread does no filesystem, pipe, registry or COM work.
use fm_contracts::{LocatedFile,ThemeSnapshot};
use gpui::{prelude::*,*};
use std::{sync::{Arc,Mutex,atomic::{AtomicBool,AtomicUsize,Ordering}},time::{Duration,Instant},path::{Path,PathBuf}};
#[path="office_native_process.rs"] mod process;
#[path="office_native_viewport.rs"] mod viewport;
pub(crate) use viewport::preview_has_native_focus;
use std::{cell::RefCell, rc::Rc};
static ACTIVE:AtomicUsize=AtomicUsize::new(0);
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(super) struct Viewport{pub parent:isize,pub x:i32,pub y:i32,pub width:i32,pub height:i32,pub visible:bool,pub floating:bool}
#[derive(Clone,Debug,PartialEq,Eq)]
pub(super) enum Status{Waiting,Opening,Ready(&'static str),RetryAfterWiden(i32),Failed(String),Stopped}
pub(super) struct Shared{pub viewport:Mutex<Option<Viewport>>,pub status:Mutex<Status>,pub cancel:AtomicBool,pub presented:AtomicBool,pub proxy:Mutex<Option<(isize,u32,isize)>>}
impl Shared {
 fn stop(&self){self.cancel.store(true,Ordering::Release);if let Some((hwnd,pid,parent))=*self.proxy.lock().unwrap(){process::hide_owned(hwnd,pid,parent);}}
}
pub(crate) struct NativeOffice{file:LocatedFile,version:(u64,u64),shared:Arc<Shared>,host:Rc<RefCell<Option<viewport::Host>>>,last:Status,last_presented:bool,task:Option<Task<()>>,suspended:bool,started:bool,waiting:Instant}
pub(crate) fn eligible(path: &Path) -> bool {
    fm_office_preview::DocumentKind::from_path(path).is_some()
}
pub(crate) fn builtin_view(path: &Path) -> bool {
    fm_office_preview::DocumentKind::from_path(path)
        .is_some_and(fm_office_preview::DocumentKind::has_content_view)
}
pub(crate) fn prefers_builtin(path: &Path) -> bool {
    fm_office_preview::DocumentKind::from_path(path)
        .is_some_and(fm_office_preview::DocumentKind::prefers_content_view)
}

impl NativeOffice {
 pub(crate) fn attach<T:'static>(slot:&mut Option<Entity<Self>>,binding:Option<(&LocatedFile,(u64,u64))>,cx:&mut Context<T>){
  let binding=binding.filter(|(f,_)|eligible(&f.path));
  if slot.as_ref().is_some_and(|v|binding.is_some_and(|(f,version)|v.read(cx).file==*f&&v.read(cx).version==version)){return;}
  Self::clear(slot,cx);
  let Some((file,version))=binding else{return;};let file=file.clone();
  let view=cx.new(|cx|Self::new(file,version,cx));cx.observe(&view,|_,_,cx|cx.notify()).detach();*slot=Some(view);
 }
 pub(crate) fn clear(slot:&mut Option<Entity<Self>>,cx:&mut App) {
    if let Some(view) = slot.take() {
        view.update(cx, |s, _| {
            let host = s.host.borrow_mut().take();
            if let Some(host) = &host { host.return_activation(); }
            s.shared.stop();
            drop(host);
        });
    }
 }
 pub(crate) fn suspend(view:&Entity<Self>,suspended:bool,cx:&mut App){view.update(cx,|s,cx|{if s.suspended!=suspended{s.suspended=suspended;if suspended{if let Some(host)=s.host.borrow().as_ref(){host.return_activation();host.hide();}if let Some(ref mut v)=*s.shared.viewport.lock().unwrap(){v.visible=false;}if let Some((h,p,o))=*s.shared.proxy.lock().unwrap(){process::hide_owned(h,p,o);}}cx.notify();}});}
 fn new(file:LocatedFile,version:(u64,u64),cx:&mut Context<Self>)->Self{
  let shared=Arc::new(Shared{viewport:Mutex::new(None),status:Mutex::new(Status::Waiting),cancel:AtomicBool::new(false),presented:AtomicBool::new(false),proxy:Mutex::new(None)});
  cx.on_release(|s,_|{s.shared.stop();s.task=None;}).detach();
  let task=cx.spawn(async move|s,cx|{
   let mut interval=Duration::from_millis(12);
   loop {
    Timer::after(interval).await;
    let next=s.update(cx,|s,cx|{
       s.admit();let now=s.shared.status.lock().unwrap().clone();
       let presented = s.shared.presented.load(Ordering::Acquire);
       if now != s.last || presented != s.last_presented {
           if now != s.last {
               crate::record(serde_json::json!({"event":"office_native_status","file":s.file,"status":format!("{now:?}")}));
           }
           s.last = now;
           s.last_presented = presented;
           cx.notify();
       }
       match s.last {
        Status::Stopped|Status::Failed(_)=>None,
        Status::RetryAfterWiden(_)=>Some(Duration::from_millis(200)),
        _=>Some(Duration::from_millis(50)),
       }
    }).ok().flatten();
    let Some(next)=next else{break};
    interval=next;
   }
  });
  Self{file,version,shared,host:Rc::default(),last:Status::Waiting,last_presented:false,task:Some(task),suspended:false,started:false,waiting:Instant::now()}
 }
 fn admit(&mut self){
  if self.suspended||self.shared.cancel.load(Ordering::Acquire){return;}
  let failed_width=match *self.shared.status.lock().unwrap(){
   Status::RetryAfterWiden(width)=>Some(width),
   _=>None,
  };
  if self.started&&failed_width.is_none(){return;}
  let viewport=*self.shared.viewport.lock().unwrap();
  let Some(viewport)=viewport.filter(|v|v.visible&&v.width>0&&v.height>0) else{return};
  if let Some(width)=failed_width {
   // Small layout adjustments during a drag should not relaunch the provider.
   if viewport.width<width.saturating_add(64){return;}
   if self.started {
    self.started=false;
    self.waiting=Instant::now();
   }
  }
  // Cooperative admission creates no pending OS threads. A replacement waits
  // for its cancelled predecessor to unload, within a fixed five-second bound.
  if ACTIVE.fetch_update(Ordering::AcqRel,Ordering::Acquire,|n|(n<2).then_some(n+1)).is_err(){
   if self.waiting.elapsed()>Duration::from_secs(5){self.started=true;*self.shared.status.lock().unwrap()=Status::Failed("组件忙，显示只读摘要".into());}return;
  }
  self.started=true;
  if failed_width.is_some(){*self.shared.status.lock().unwrap()=Status::Opening;}
  let worker=self.shared.clone();let target=self.file.clone();let version=self.version;
  std::thread::spawn(move||{struct Permit;impl Drop for Permit{fn drop(&mut self){ACTIVE.fetch_sub(1,Ordering::AcqRel);}}let _permit=Permit;process::run(target,version,worker);});
 }
 pub(crate) fn showing(view: &Entity<Self>, cx: &App) -> bool {
    let office = view.read(cx);
    !office.suspended && office.shared.presented.load(Ordering::Acquire) && matches!(office.last, Status::Ready(_))
 }
 pub(crate) fn has_original(view: &Entity<Self>, cx: &App) -> bool {
    !matches!(view.read(cx).last, Status::Failed(_) | Status::Stopped)
 }
 pub(crate) fn status_label(view: &Entity<Self>, cx: &App) -> Option<String> {
   use fm_settings::localization::{format, tr};
   let view = view.read(cx);
   if view.suspended && matches!(view.last, Status::Waiting | Status::Opening | Status::Ready(_)) {
       return Some(tr("preview.office.read_only").into());
   }
   match &view.last {
    Status::Waiting | Status::Opening => Some(tr("preview.office.loading").into()),
    Status::Ready(name) => Some(format("preview.office.original_status", &[("provider", (*name).to_owned())])),
    Status::RetryAfterWiden(_) => Some(tr("preview.office.read_only").into()),
    Status::Failed(reason) if reason.starts_with("未安装可用组件") => Some(tr("preview.office.no_provider").into()),
    Status::Failed(reason) if reason.contains("只读摘要") => Some(tr("preview.office.render_failed").into()),
    Status::Failed(reason) => Some(reason.clone()),
    Status::Stopped => None,
   }
 }
 #[cfg(feature="alt204-diagnostic")]
 pub(crate) fn diagnostic(&self)->serde_json::Value{serde_json::json!({"file":self.file,"version":self.version,"status":format!("{:?}",self.last),"viewport":self.shared.viewport.lock().unwrap().map(|v|[v.x,v.y,v.width,v.height]),"proxy":*self.shared.proxy.lock().unwrap()})}
}
// A geometry-only GPUI overlay. The real, bounded summary remains visible until
// the broker paints its owned child HWND; a "ready" receipt is not pixels.
impl NativeOffice {
 pub(crate) fn standalone_anchor(view:&Entity<Self>,cx:&App)->Option<AnyElement>{
  let v=view.read(cx);
  if matches!(v.last,Status::Failed(_)|Status::Stopped){return None}
  Some(viewport_anchor(v.shared.clone(),!v.suspended,None).into_any_element())
 }
 pub(crate) fn floating_anchor(view: &Entity<Self>, cx: &App) -> Option<AnyElement> {
    let view = view.read(cx);
    if matches!(view.last, Status::Failed(_) | Status::Stopped) {
        if let Some(host) = view.host.borrow().as_ref() {
            host.return_activation();
            host.hide();
        }
        return None;
    }
    Some(viewport_anchor(view.shared.clone(), !view.suspended, Some(view.host.clone())).into_any_element())
 }
}
fn viewport_anchor(shared:Arc<Shared>,show:bool,host:Option<Rc<RefCell<Option<viewport::Host>>>>)->impl IntoElement {
 canvas(|bounds,_,_|bounds,move|_,bounds,w,_|{
    use raw_window_handle::{HasWindowHandle,RawWindowHandle};
    if let Ok(handle) = w.window_handle() {
        if let RawWindowHandle::Win32(handle) = handle.as_raw() {
            let owner = handle.hwnd.get();
            let scale = w.scale_factor();
            let clip = w.content_mask().bounds;
            let left = bounds.left().max(clip.left());
            let top = bounds.top().max(clip.top());
            let right = bounds.right().min(clip.right());
            let bottom = bounds.bottom().min(clip.bottom());
            let physical = |value: Pixels| (f32::from(value) * scale).round() as i32;
            let width = physical(right).saturating_sub(physical(left)).max(0);
            let height = physical(bottom).saturating_sub(physical(top)).max(0);
            let (x, y) = (physical(left), physical(top));
            let visible = show && width > 0 && height > 0;
            let mut rect = Viewport { parent: owner, x, y, width, height, visible, floating: false };
            if let Some(slot) = host.as_ref() {
                let mut slot = slot.borrow_mut();
                if slot.is_none() && visible {
                    *slot = viewport::Host::create(owner);
                    if slot.is_none() {
                        *shared.status.lock().unwrap() = Status::Failed("只读摘要".into());
                    }
                }
                let Some(host) = slot.as_ref() else { return };
                let bounds = windows::Win32::Foundation::RECT {
                    left: x, top: y, right: x + width, bottom: y + height,
                };
                host.place(bounds, visible && shared.presented.load(Ordering::Acquire));
                rect = Viewport { parent: host.hwnd(), x: 0, y: 0, floating: true, ..rect };
            }
            *shared.viewport.lock().unwrap() = Some(rect);
        }
    }
   }).absolute().inset_0().size_full()
}
/// Shared compact status row for both preview surfaces. No layout animation.
pub(crate) fn notice(theme: &ThemeSnapshot, text: String, action: Option<AnyElement>) -> AnyElement {
    let height = (theme.details_font_size * 1.75 + theme.gap).max(30.);
    div().w_full().min_w_0().h(px(height)).flex_shrink_0().px(px(theme.gap))
        .border_b_1().border_color(crate::preview_window::common_header::divider_color(theme))
        .bg(rgb(theme.raised)).flex().items_center().gap(px(theme.gap))
        .text_size(px(theme.details_font_size)).text_color(rgb(theme.muted))
        .child(crate::ui_style::glyph(crate::ui_catalog::Glyph::Info, theme.details_font_size, theme.muted).flex_none())
        .child(div().min_w_0().flex_1().child(crate::ui_elided_label::label(
            text, theme.details_font_size, crate::ui_elided_label::Elide::Tail)))
        .children(action.map(|action| div().min_w_0().flex_none().child(action)))
        .into_any_element()
}

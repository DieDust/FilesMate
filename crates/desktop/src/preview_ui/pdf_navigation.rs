//! One document-scoped navigation state shared by both PDF hosts.
use fm_application::preview_model::{pdf, pdf_reader, pdf_text};
use fm_contracts::{Entry, LocatedFile};
use gpui::{App, Global, Keystroke};
use serde::{Deserialize, Serialize};
use std::{cell::OnceCell, collections::VecDeque, fs::File, io::{Read, Write}, path::PathBuf, sync::{Arc, Mutex}, time::Duration};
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
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Anchor {pub page:u32,pub fraction:f32}
impl Anchor {
    pub fn capture(layout: &pdf_reader::Layout, viewport_height: f32) -> Option<Self> {
        let page = layout.pages.iter().find(|page| page.page == layout.current_page)?;
        let center = layout.scroll_y + viewport_height * 0.5;
        (page.size.height > 0.).then(|| Self {
            page: page.page,
            fraction: ((center - page.top) / page.size.height).clamp(0., 1.),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Document {
    pub file: LocatedFile,
    pub size: u64,
    pub modified_ms: u64,
}
impl Document {
    pub fn from_entry(entry: &Entry) -> Self {
        Self { file: entry.file.clone(), size: entry.size, modified_ms: entry.modified_ms }
    }

    pub fn matches_entry(&self, entry: &Entry) -> bool {
        self.file == entry.file && self.size == entry.size && self.modified_ms == entry.modified_ms
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Resume {
    pub anchor: Anchor,
    pub layout: pdf_reader::Mode,
    pub zoom: pdf::Mode,
}
impl Resume {
    fn valid(self) -> bool {
        (0. ..=1.).contains(&self.anchor.fraction) && self.anchor.page < pdf_reader::MAX_DOCUMENT_PAGES
            && self.layout != pdf_reader::Mode::Overview
            && match self.zoom {
                pdf::Mode::Percent(n) => (pdf::MIN_PERCENT..=pdf::MAX_PERCENT).contains(&n),
                _ => true,
            }
    }
    pub fn apply(self, state: &mut pdf::State, reader: &mut super::pdf_reader_host::Controller) {
        state.apply(match self.zoom {
            pdf::Mode::FitWidth => pdf::Action::FitWidth,
            pdf::Mode::FitPage => pdf::Action::FitPage,
            pdf::Mode::Percent(n) => pdf::Action::Percent(n),
        });
        state.apply(pdf::Action::Jump(self.anchor.page + 1));
        reader.set_mode(self.layout);
        reader.restore_anchor(self.anchor);
    }
}

const POSITION_LIMIT: usize = 32;
const POSITION_FILE_LIMIT: u64 = 256 * 1024;
type Entries = VecDeque<(Document, Resume)>;

#[derive(Serialize, Deserialize)]
struct Snapshot {
    schema: u32,
    entries: Entries,
}
#[derive(Clone)]
struct Writer {
    path: PathBuf,
    written: Arc<Mutex<u64>>,
}
impl Writer {
    fn save(&self, revision: u64, entries: Entries) -> std::io::Result<()> {
        let mut written = self.written.lock().unwrap_or_else(|error| error.into_inner());
        if revision <= *written { return Ok(()); }
        let bytes = serde_json::to_vec(&Snapshot { schema: 1, entries })?;
        if bytes.len() as u64 >= POSITION_FILE_LIMIT { return Ok(()); }
        let mut file = tempfile::NamedTempFile::new_in(self.path.parent().unwrap_or(&self.path))?;
        file.write_all(&bytes)?;
        file.as_file().sync_all()?;
        file.persist(&self.path)?;
        *written = revision;
        Ok(())
    }
}
#[derive(Default)]
struct Positions {
    path: PathBuf,
    entries: OnceCell<Entries>,
    writer: Option<Writer>,
    revision: u64,
    queued: bool,
}
impl Global for Positions {}

impl Positions {
    fn entries(&self) -> &Entries {
        self.entries.get_or_init(|| {
            (|| {
                let mut bytes = Vec::new();
                File::open(&self.path).ok()?.take(POSITION_FILE_LIMIT).read_to_end(&mut bytes).ok()?;
                if bytes.len() as u64 >= POSITION_FILE_LIMIT { return None; }
                let saved: Snapshot = serde_json::from_slice(&bytes).ok()?;
                (saved.schema == 1).then(|| saved.entries.into_iter().filter(|(_, position)| position.valid())
                    .take(POSITION_LIMIT).collect())
            })().unwrap_or_default()
        })
    }
}

pub(crate) fn configure_positions(path: PathBuf, writable: bool, cx: &mut App) {
    let writer = writable.then(|| Writer { path: path.clone(), written: Arc::new(Mutex::new(0)) });
    cx.set_global(Positions { path, writer, ..Default::default() });
    cx.on_app_quit(|cx| {
        let save = snapshot(cx);
        let executor = cx.background_executor().clone();
        async move {
            if let Some((writer, revision, entries)) = save {
                let _ = executor.spawn(async move { writer.save(revision, entries) }).await;
            }
        }
    }).detach();
}

fn snapshot(cx: &App) -> Option<(Writer, u64, Entries)> {
    let positions = cx.try_global::<Positions>()?;
    Some((positions.writer.clone()?, positions.revision, positions.entries.get()?.clone()))
}

pub(crate) fn last_position(document: &Document, cx: &App) -> Option<Resume> {
    cx.try_global::<Positions>()?.entries().iter().find_map(|(key, position)| (key == document).then_some(*position))
}

pub(crate) fn remember_position(document: Document, position: Resume, cx: &mut App) {
    if !position.valid() { return; }
    let positions = cx.default_global::<Positions>();
    if positions.entries().front().is_some_and(|(key, saved)| *key == document && *saved == position) { return; }
    let entries = positions.entries.get_mut().expect("initialized reading positions");
    entries.retain(|(key, _)| key.file != document.file);
    entries.push_front((document, position));
    entries.truncate(POSITION_LIMIT);
    positions.revision += 1;
    if positions.writer.is_none() || positions.queued { return; }
    positions.queued = true;
    cx.spawn(async move |cx| {
        cx.background_executor().timer(Duration::from_millis(650)).await;
        let save = cx.update(|cx| {
            cx.default_global::<Positions>().queued = false;
            snapshot(cx)
        }).ok().flatten();
        if let Some((writer, revision, entries)) = save {
            let _ = cx.background_executor().spawn(async move { writer.save(revision, entries) }).await;
        }
    }).detach();
}

#[derive(Clone, Copy)]
pub(crate) enum ReadingKey {
    Line(f32),
    Screen(f32),
    Pdf(pdf::Action),
}
impl ReadingKey {
    pub fn from_key(key: &Keystroke, pages: u32) -> Option<Self> {
        use pdf::Action;
        let modifiers = key.modifiers;
        if modifiers.alt || modifiers.shift { return None; }
        if modifiers.control || modifiers.platform {
            return Some(Self::Pdf(match key.key.as_str() {
                "0" => Action::FitPage,
                "2" => Action::FitWidth,
                "=" | "+" => Action::ZoomIn,
                "-" => Action::ZoomOut,
                _ => return None,
            }));
        }
        Some(match key.key.as_str() {
            "up" => Self::Line(-1.),
            "down" => Self::Line(1.),
            "pageup" => Self::Screen(-1.),
            "pagedown" => Self::Screen(1.),
            "home" => Self::Pdf(Action::Jump(1)),
            "end" => Self::Pdf(Action::Jump(pages)),
            _ => return None,
        })
    }
}
#[cfg(test)] mod tests {
 use super::*;
 #[test] fn wide_pdf_drawer_is_compact_and_responsive(){let mut s=State::default();let(p,_)=s.layout(900.,14.,8.);assert_eq!(p.drawn,212.);assert_eq!(p.reserve,212.);}
 #[test] fn modes_are_mutually_exclusive_without_changing_document_page(){let mut s=State::default();s.layout(900.,14.,8.);assert!(s.thumbnails());s.choose(Mode::Outline);assert!(s.outline()&&!s.thumbnails());s.choose(Mode::Thumbnails);assert!(s.thumbnails()&&!s.outline());s.toggle();assert!(!s.thumbnails()&&!s.outline());s.toggle();assert!(s.thumbnails());}
 #[test] fn narrow_drawer_and_wide_preference_survive_mode_changes(){let mut s=State::default();s.layout(900.,14.,8.);let(p,changed)=s.layout(240.,14.,8.);assert!(changed&&p.compact&&!p.overlay&&!s.open());s.choose(Mode::Outline);let(p,_)=s.layout(240.,14.,8.);assert!(p.overlay&&s.outline());let(p,_)=s.layout(900.,14.,8.);assert!(!p.overlay&&s.outline());s.toggle();s.layout(900.,14.,8.);s.layout(240.,14.,8.);s.choose(Mode::Thumbnails);s.layout(900.,14.,8.);assert!(!s.open()&&s.mode()==Mode::Thumbnails);}
 #[test] fn switching_tabs_preserves_body_width_but_collapse_reports_resize(){let mut s=State::default();let(a,_)=s.layout(800.,14.,8.);s.choose(Mode::Outline);let(b,changed)=s.layout(800.,14.,8.);assert!(!changed);assert_eq!(a.reserve,b.reserve);s.toggle();assert!(s.layout(800.,14.,8.).1);}
}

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
 // Leave a readable document column before allocating a docked drawer.
 let side=(font*10.+gap*2.).clamp(136.,182.);
 let compact=width<side+(font*18.).clamp(180.,320.)+12.;
 layout::Navigation{compact,reserve:if open && !compact {side}else{0.},
  drawn:if open{side.min(width)}else{0.},overlay:compact&&open}
}
#[derive(Clone, Debug)]
pub(crate) struct State { mode: Mode, open: bool, compact: Option<bool>, wide_open: bool, reserve: Option<f32> }
impl Default for State { fn default()->Self { Self{mode:Mode::Thumbnails,open:true,compact:None,wide_open:true,reserve:None} } }
impl State {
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Display {
    layout: pdf_reader::Mode,
    zoom: pdf::Mode,
}
impl Default for Display {
    fn default() -> Self {
        Self { layout: pdf_reader::Mode::Continuous, zoom: pdf::Mode::FitWidth }
    }
}
impl Display {
    fn valid(self) -> bool {
        self.layout != pdf_reader::Mode::Overview && match self.zoom {
            pdf::Mode::Percent(n) => (pdf::MIN_PERCENT..=pdf::MAX_PERCENT).contains(&n),
            _ => true,
        }
    }
    fn apply(self, state: &mut pdf::State, reader: &mut super::pdf_reader_host::Controller) {
        state.apply(match self.zoom {
            pdf::Mode::FitWidth => pdf::Action::FitWidth,
            pdf::Mode::FitPage => pdf::Action::FitPage,
            pdf::Mode::Percent(n) => pdf::Action::Percent(n),
        });
        reader.set_mode(self.layout);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Resume {
    anchor: Anchor,
    // Retain the schema 1 fields for older binaries. New anchor writes keep the
    // same legacy display default across every PDF and leave format settings alone.
    #[serde(flatten)]
    legacy_display: Display,
}
impl Anchor {
    fn valid(self) -> bool {
        (0. ..=1.).contains(&self.fraction) && self.page < pdf_reader::MAX_DOCUMENT_PAGES
    }
}

const DISPLAY_KEY: &str = "preview_pdf_display_v1";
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
    legacy_display: OnceCell<Display>,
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
                (saved.schema == 1).then(|| saved.entries.into_iter().filter(|(_, position)| position.anchor.valid())
                    .take(POSITION_LIMIT).collect())
            })().unwrap_or_default()
        })
    }

    fn legacy_display(&self) -> Display {
        *self.legacy_display.get_or_init(|| {
            self.entries().iter().map(|(_, resume)| resume.legacy_display)
                .find(|display| display.valid()).unwrap_or_default()
        })
    }
}

pub(crate) fn export_positions(cx: &App) -> Option<serde_json::Value> {
    let entries = cx.try_global::<Positions>()?.entries.get()?.clone();
    serde_json::to_value(Snapshot { schema: 1, entries }).ok()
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

fn last_position(document: &Document, cx: &App) -> Option<Resume> {
    cx.try_global::<Positions>()?.entries().iter().find_map(|(key, position)| (key == document).then_some(*position))
}

fn saved_display(preferences: &fm_settings::Preferences) -> Option<Display> {
    serde_json::from_value::<Display>(preferences.extensions.get(DISPLAY_KEY)?.clone()).ok()
        .filter(|display| display.valid())
}

fn legacy_display(cx: &App) -> Display {
    cx.try_global::<Positions>().map(Positions::legacy_display).unwrap_or_default()
}

pub(crate) fn restore_reading(document: Option<&Document>, state: &mut pdf::State,
    reader: &mut super::pdf_reader_host::Controller, cx: &App) {
    let display = cx.try_global::<crate::shared_preferences::Shared>()
        .and_then(|settings| saved_display(&settings.0.read(cx).prefs))
        .unwrap_or_else(|| legacy_display(cx));
    display.apply(state, reader);
    if let Some(position) = document.and_then(|document| last_position(document, cx))
        .filter(|position| position.anchor.page < state.pages())
    {
        state.apply(pdf::Action::Jump(position.anchor.page + 1));
        reader.restore_anchor(position.anchor);
    }
}

fn change_display(change: impl FnOnce(&mut Display), cx: &mut App) {
    let Some(settings) = cx.try_global::<crate::shared_preferences::Shared>().map(|settings| settings.0.clone()) else { return; };
    let saved = saved_display(&settings.read(cx).prefs);
    let mut display = saved.unwrap_or_else(|| legacy_display(cx));
    change(&mut display);
    if saved == Some(display) || !display.valid() { return; }
    let Ok(value) = serde_json::to_value(display) else { return; };
    settings.update(cx, |settings, cx| {
        settings.change(|preferences| {
            preferences.extensions.insert(DISPLAY_KEY.to_owned(), value);
        }, cx);
    });
}

fn zoom_choice(action: pdf::Action, changed: bool) -> bool {
    match action {
        pdf::Action::FitWidth | pdf::Action::FitPage | pdf::Action::Percent(_) => true,
        pdf::Action::ZoomIn | pdf::Action::ZoomOut => changed,
        _ => false,
    }
}

pub(crate) fn remember_zoom(action: pdf::Action, changed: bool, zoom: pdf::Mode, cx: &mut App) {
    if zoom_choice(action, changed) { change_display(|display| display.zoom = zoom, cx); }
}

pub(crate) fn remember_layout(layout: pdf_reader::Mode, cx: &mut App) {
    if layout != pdf_reader::Mode::Overview {
        change_display(|display| display.layout = layout, cx);
    }
}

pub(crate) fn remember_position(document: Document, anchor: Anchor, cx: &mut App) {
    if !anchor.valid() { return; }
    let positions = cx.default_global::<Positions>();
    let position = Resume { anchor, legacy_display: positions.legacy_display() };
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
 #[test]
 fn drawer_uses_less_width_and_docks_only_when_the_page_column_fits() {
     let normal = drawer_plan(900., 14., 8., true);
     assert_eq!(normal.drawn, 156.);
     assert_eq!(normal.reserve, 156.);
     assert_eq!(drawer_plan(900., 10., 4., true).drawn, 136.);
     assert_eq!(drawer_plan(900., 22., 8., true).drawn, 182.);
     let narrow = drawer_plan(419., 14., 8., true);
     assert!(narrow.overlay);
     assert_eq!(narrow.reserve, 0.);
     assert_eq!(drawer_plan(420., 14., 8., true).reserve, 156.);
 }
 #[test] fn modes_are_mutually_exclusive_without_changing_document_page(){let mut s=State::default();s.layout(900.,14.,8.);assert!(s.thumbnails());s.choose(Mode::Outline);assert!(s.outline()&&!s.thumbnails());s.choose(Mode::Thumbnails);assert!(s.thumbnails()&&!s.outline());s.toggle();assert!(!s.thumbnails()&&!s.outline());s.toggle();assert!(s.thumbnails());}
 #[test] fn narrow_drawer_and_wide_preference_survive_mode_changes(){let mut s=State::default();s.layout(900.,14.,8.);let(p,changed)=s.layout(240.,14.,8.);assert!(changed&&p.compact&&!p.overlay&&!s.open());s.choose(Mode::Outline);let(p,_)=s.layout(240.,14.,8.);assert!(p.overlay&&s.outline());let(p,_)=s.layout(900.,14.,8.);assert!(!p.overlay&&s.outline());s.toggle();s.layout(900.,14.,8.);s.layout(240.,14.,8.);s.choose(Mode::Thumbnails);s.layout(900.,14.,8.);assert!(!s.open()&&s.mode==Mode::Thumbnails);}
 #[test] fn switching_tabs_preserves_body_width_but_collapse_reports_resize(){let mut s=State::default();let(a,_)=s.layout(800.,14.,8.);s.choose(Mode::Outline);let(b,changed)=s.layout(800.,14.,8.);assert!(!changed);assert_eq!(a.reserve,b.reserve);s.toggle();assert!(s.layout(800.,14.,8.).1);}

    fn document(object: u64) -> Document {
        Document {
            file: LocatedFile { id: fm_contracts::FileId { volume: 1, object }, path: format!("report-{object}.pdf").into() },
            size: 100,
            modified_ms: 1,
        }
    }

    #[test]
    fn legacy_reading_positions_keep_their_disk_shape() {
        let value = serde_json::json!({
            "anchor": { "page": 8, "fraction": 0.25 },
            "layout": "Spread",
            "zoom": { "Percent": 125 }
        });
        let resume: Resume = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(resume.anchor.page, 8);
        assert_eq!(resume.legacy_display, Display { layout: pdf_reader::Mode::Spread, zoom: pdf::Mode::Percent(125) });
        assert_eq!(serde_json::to_value(resume).unwrap(), value);
    }

    #[test]
    fn different_legacy_pdfs_share_the_newest_valid_display_but_keep_their_anchors() {
        let old = Resume {
            anchor: Anchor { page: 4, fraction: 0.5 },
            legacy_display: Display { layout: pdf_reader::Mode::Single, zoom: pdf::Mode::FitPage },
        };
        let newest = Resume {
            anchor: Anchor { page: 16, fraction: 0.75 },
            legacy_display: Display { layout: pdf_reader::Mode::Spread, zoom: pdf::Mode::Percent(150) },
        };
        let invalid = Resume {
            anchor: Anchor { page: 1, fraction: 0.1 },
            legacy_display: Display { layout: pdf_reader::Mode::Overview, zoom: pdf::Mode::FitPage },
        };
        let mut positions = Positions {
            entries: OnceCell::from(VecDeque::from([
                (document(3), invalid), (document(2), newest), (document(1), old),
            ])),
            ..Default::default()
        };
        assert_eq!(positions.legacy_display(), newest.legacy_display);
        assert_eq!(positions.entries()[1].1.anchor, newest.anchor);
        assert_eq!(positions.entries()[2].1.anchor, old.anchor);
        positions.entries.get_mut().unwrap().push_front((document(1), old));
        assert_eq!(positions.legacy_display(), newest.legacy_display);
    }

    #[test]
    fn format_display_only_accepts_saved_reading_modes_and_valid_zoom() {
        let mut preferences = fm_settings::Preferences::default();
        assert_eq!(saved_display(&preferences), None);
        let choice = Display { layout: pdf_reader::Mode::Spread, zoom: pdf::Mode::Percent(125) };
        preferences.extensions.insert(DISPLAY_KEY.into(), serde_json::to_value(choice).unwrap());
        assert_eq!(saved_display(&preferences), Some(choice));
        for invalid in [
            Display { layout: pdf_reader::Mode::Overview, ..choice },
            Display { zoom: pdf::Mode::Percent(0), ..choice },
        ] {
            preferences.extensions.insert(DISPLAY_KEY.into(), serde_json::to_value(invalid).unwrap());
            assert_eq!(saved_display(&preferences), None);
        }
    }

    #[test]
    fn page_navigation_and_rotation_are_not_zoom_preferences() {
        for action in [pdf::Action::Next, pdf::Action::Jump(15), pdf::Action::RotateClockwise] {
            assert!(!zoom_choice(action, true));
        }
        assert!(!zoom_choice(pdf::Action::ZoomIn, false));
        assert!(zoom_choice(pdf::Action::ZoomOut, true));
        assert!(zoom_choice(pdf::Action::FitWidth, false));
    }
}

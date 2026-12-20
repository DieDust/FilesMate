//! One active consent window per desktop. No tool exposes the decision or ticket.
//! The pipe stays free for other clients while a person reviews the selection.
use super::{
    BridgeResponse,
    policy::{Kind, Review},
};
use crate::{OperationHub, ui_catalog::Glyph, ui_style};
use fm_contracts::{FileReport, ItemState, ThemeSnapshot};
use fm_settings::localization::{self, tr};
use gpui::{prelude::*, *};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};

struct Pending {
    plan: Rc<Review>,
    heartbeat: Duration,
    decision: Option<(Vec<usize>, Vec<usize>)>,
    operation: Option<u64>,
    result: Option<Value>,
}
mod inbox;
mod sizing;
use inbox::Inbox;
thread_local! {
    static ACTIVE: RefCell<Vec<Pending>> = const {RefCell::new(Vec::new())};
    static INBOX: RefCell<Option<WindowHandle<Inbox>>> = const {RefCell::new(None)};
}
// The worker, not the person at the keyboard, keeps a request alive.
// Use awake time so suspending Windows cannot look like a disconnected worker.
fn awake_time() -> Option<Duration> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn QueryUnbiasedInterruptTime(time: *mut u64) -> i32;
    }
    let mut ticks = 0;
    // SAFETY: the output is a writable u64, in units of 100 ns.
    (unsafe { QueryUnbiasedInterruptTime(&mut ticks) } != 0)
        .then(|| Duration::from_nanos(ticks.saturating_mul(100)))
}

impl Pending {
    fn live_at(&self, now: Duration) -> bool {
        let grace = if self.operation.is_some() || self.decision.is_some() { 10 } else { 7 };
        now.saturating_sub(self.heartbeat) < Duration::from_secs(grace)
    }
    fn live(&self) -> bool {
        awake_time().is_some_and(|now| self.live_at(now))
    }
}
fn state(name: &str) -> BridgeResponse {
    BridgeResponse::ok(json!({"state":name}))
}
fn dismiss(id:&str){
    ACTIVE.with_borrow_mut(|all|all.retain(|p|p.plan.id!=id || p.decision.is_some()))
}
pub(crate) fn in_progress()->bool {
    ACTIVE.with_borrow(|all|all.iter().any(Pending::live))
}
pub(super) fn open(theme: Entity<ThemeSnapshot>, request: Review, cx: &mut App) -> BridgeResponse {
    if request.items.is_empty() || request.items.len()>2048 || !super::clients::access::valid(&request.id) {
        return state("failed");
    }
    let plan=Rc::new(request);
    let id=plan.id.clone();
    let Some(now) = awake_time() else { return state("failed") };
    let added=ACTIVE.with_borrow_mut(|all|{
        all.retain(Pending::live);
        if all.len()>=24 || all.iter().any(|p|p.plan.id==id){return false}
        all.push(Pending{plan:plan.clone(),heartbeat:now,decision:None,operation:None,result:None});
        true
    });
    if !added{return state("busy")}
    let window=INBOX.with_borrow(|h|*h);
    if let Some(h)=window && h.update(cx,|inbox,w,cx|inbox.append(plan.clone(),w,cx)).is_ok(){
        return state("waiting")
    }
    let layout = Layout::new(&plan, theme.read(cx));
    let dim = size(px(layout.width), px(layout.extent(layout.lines).min(710.)));
    let result = cx.open_window(
        WindowOptions {
            clip_composition_corners: true,
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, dim, cx))),
            titlebar: Some(TitlebarOptions {
                title: Some(format!("FilesMate · {}", tr("mcp.review.title")).into()),
                appears_transparent: true,
                ..Default::default()
            }),
            window_min_size: Some(size(
                px((layout.width - 48.).max(516.)),
                px(layout.extent(1)).min(dim.height),
            )),
            show: true,
            focus: true,
            is_resizable: true,
            is_minimizable: false,
            ..Default::default()
        },
        move |w, cx| {
            crate::ui_scale::observe(w, cx);
            cx.new(|cx| Inbox::new(plan, theme, w, cx))
        },
    );
    let Ok(handle)=result else {
        dismiss(&id);
        return state("failed");
    };
    INBOX.set(Some(handle));
    // A closed review host may still own a recycle receipt. Expire it even
    // when the last confirmation window has already gone away.
    cx.spawn(async move |_| {
        loop {
            Timer::after(Duration::from_secs(2)).await;
            if !ACTIVE.with_borrow_mut(|all|{
                all.retain(Pending::live);
                all.iter().any(|p|p.plan.id==id)
            }){break}
        }
    }).detach();
    state("waiting")
}

pub(super) fn check(
    hub: Entity<OperationHub>,
    id: &str,
    commit: bool,
    abandon: bool,
    cx: &mut App,
) -> BridgeResponse {
    ACTIVE.with_borrow_mut(|slot| {
        let Some(index) = slot.iter().position(|p| p.plan.id == id) else {
            return state("cancelled");
        };
        let p=&mut slot[index];
        let Some(now) = awake_time().filter(|&t| !abandon && p.live_at(t)) else {
            slot.remove(index);
            return state("cancelled");
        };
        p.heartbeat = now;
        if let Some(result) = p.result.take() {
            slot.remove(index);
            return BridgeResponse::ok(json!({"state":"done","result":result}));
        }
        if p.operation.is_some() {
            return state("running");
        }
        let Some((selected, folders)) = &p.decision else {
            return state("waiting");
        };
        if !commit || p.plan.kind != Kind::Recycle {
            let result = BridgeResponse::ok(
                json!({"state":"accepted","selected":selected,"folders":folders}),
            );
            if p.plan.kind != Kind::Recycle {
                slot.remove(index);
            }
            return result;
        }
        let sources: Option<Vec<_>> = selected
            .iter()
            .map(|&i| p.plan.items.get(i)?.source.as_ref().map(|s| s.file.clone()))
            .collect();
        let Some(sources) = sources.filter(|f| !f.is_empty()) else {
            slot.remove(index);
            return state("failed");
        };
        let op = crate::next();
        if !hub.update(cx, |h, cx| h.start_mcp_recycle(op, sources, cx)) {
            slot.remove(index);
            return state("failed");
        }
        p.operation = Some(op);
        state("running")
    })
}

// Called only from the operation hub. Do not offer a second, elevated execution.
pub(crate) fn finished(report: &FileReport) -> bool {
    ACTIVE.with_borrow_mut(|slot|{
        let Some(p)=slot.iter_mut().find(|p|p.operation==Some(report.operation)) else{return false};
        let mut rows=Vec::new();
        let mut count=0usize;
        let mut undoable=0usize;
        for item in &report.items{
            let (status,error)=match &item.state{
                ItemState::Complete=>{count+=1;undoable+=usize::from(item.undoable);("recycled",None)},
                ItemState::Failed(e)=>("error",Some(e)),ItemState::OutcomeUnknown(e)=>("unknown",Some(e)),
                ItemState::Cancelled=>("cancelled",None),ItemState::Skipped=>("skipped",None),
            };
            rows.push(json!({"path":item.source.as_ref().map(|f|&f.path),"status":status,"error":error,"undoable":item.undoable}));
        }
        if let Some((selected,_))=&p.decision{
            for (i,item) in p.plan.items.iter().enumerate(){
                if selected.binary_search(&i).is_err(){rows.push(json!({"path":item.path,"status":"excluded_by_user"}))}
            }
        }
        p.result=Some(json!({"dry_run":false,"recycled_count":count,"undoable_count":undoable,"operation_id":report.operation,"results":rows}));
        true
    })
}

struct Card {
    plan: Rc<Review>,
    theme: Entity<ThemeSnapshot>,
    include: Vec<bool>,
    grants: Vec<bool>,
    grant_scroll: UniformListScrollHandle,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    cursor: Option<usize>,
    began: Instant,
    grouped: bool,
    chosen: bool,
}
impl Drop for Card {
    fn drop(&mut self) {
        dismiss(&self.plan.id)
    }
}
impl Card {
    fn new(
        plan: Rc<Review>,
        theme: Entity<ThemeSnapshot>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        let _ = window;
        Self {
            cursor: None,
            include: vec![true; plan.items.len()],
            grants: vec![false; plan.folders.len()],
            plan,
            grant_scroll: Default::default(),
            theme,
            focus,
            scroll: Default::default(),
            began: Instant::now(),
            grouped:false,
            chosen:true,
        }
    }
    fn select_group(&mut self,on:bool){
        self.chosen=on;
        if self.plan.kind==Kind::Recycle {self.include.fill(on)}
        if !on {self.grants.fill(false)}
    }
    fn approve(&self) -> bool {
        let selected: Vec<_> = self
            .include
            .iter()
            .enumerate()
            .filter_map(|(i, &on)| on.then_some(i))
            .collect();
        if !self.chosen || selected.is_empty() || self.began.elapsed() < Duration::from_millis(450) {
            return false;
        }
        ACTIVE.with_borrow_mut(|s| {
            if let Some(p) = s.iter_mut().find(|p|p.plan.id==self.plan.id)
                && p.live()
                && p.decision.is_none()
            {
                let grants = self
                    .grants
                    .iter()
                    .enumerate()
                    .filter_map(|(i, on)| on.then_some(i))
                    .collect();
                p.decision = Some((selected, grants));
                true
            } else {false}
        })
    }
    fn accept(&self, window:&mut Window) {
        if !self.grouped && self.approve(){window.remove_window()}
    }
}

use super::policy::Item;
use crate::operation_dialog::{Tone, button_face};
use crate::ui_elided_label::{Elide, label, tab_title_width};

const PAD: f32 = 20.;
const GAP: f32 = 12.;
const LEAD: f32 = 48.;

fn centered(width: f32) -> Div {
    div()
        .w(px(width))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
}
fn selection_mark(t: &ThemeSnapshot, on: bool, partial: bool) -> Div {
    if !partial {
        return ui_style::checkbox(on, t);
    }
    ui_style::checkbox(false, t)
        .bg(rgb(t.accent))
        .border_color(rgb(t.accent))
        .child(
            div()
                .w(px(8.))
                .h(px(2.))
                .rounded(px(1.))
                .bg(rgb(t.on_accent)),
        )
}
fn symbol(kind: Kind) -> Glyph {
    match kind {
        Kind::Recycle => Glyph::Recycle,
        Kind::Copy | Kind::OverwriteCopy => Glyph::Copy,
        Kind::Move | Kind::OverwriteMove => Glyph::Move,
        Kind::Rename => Glyph::Rename,
        Kind::Organize => Glyph::Sort,
        Kind::Mkdir => Glyph::NewFolder,
        Kind::Restore => Glyph::Undo,
        Kind::Untag => Glyph::Tag,
        Kind::Remove | Kind::Clear => Glyph::Files,
    }
}

// The window and its content use the same sums. Keep a single vertical grid
// even if the platform rounds the non-client frame at fractional scale factors.
#[derive(Clone, Copy)]
struct Layout {
    header: f32,
    row: f32,
    footer: f32,
    note: f32,
    button: f32,
    width: f32,
    lines: usize,
}
impl Layout {
    fn new(plan: &Review, t: &ThemeSnapshot) -> Self {
        let scale = (t.font_size / 13.)
            .max(t.details_font_size / 12.)
            .clamp(1., 1.5);
        let line = |s: f32| (s * 1.5).ceil();
        let detail = line(t.details_font_size);
        let copy = plan.items.iter().any(different_folders);
        let text = line(t.font_size) + 2. + detail;
        let button = ui_style::Metrics::new(t).control_height.max(36.);
        let note = if plan.folders.len() > 1 {
            scope_row(t) * (plan.folders.len().min(3) as f32 + 1.) + 16.
        } else if !plan.folders.is_empty() {
            detail * 2. + 26.
        } else if plan.kind == Kind::Recycle
            && plan
                .items
                .iter()
                .any(|i| i.source.as_ref().is_some_and(|s| s.dir))
        {
            detail + 20.
        } else {
            0.
        };
        Self {
            header: (line(t.font_size + 5.) + 2. + detail).max(LEAD) + 32.,
            row: (text + 24. + if copy { detail + 2. } else { 0. }).max(64.),
            note,
            button,
            footer: button + 30.,
            width: (572. * scale).round(),
            lines: plan.items.len().clamp(1, 6),
        }
    }
    fn chrome(self) -> f32 {
        self.header + self.note + self.footer
    }
    fn extent(self, n: usize) -> f32 {
        self.chrome() + self.row * n as f32
    }
    fn fit_row(self, client_height: f32) -> f32 {
        let available = client_height - self.chrome();
        if (available - self.lines as f32 * self.row).abs() <= 5. {
            available / self.lines as f32
        } else {
            self.row
        }
    }
}
fn scope_row(t: &ThemeSnapshot) -> f32 {
    (t.details_font_size * 1.5 + 12.).ceil().max(32.)
}
fn different_folders(i: &Item) -> bool {
    i.to.as_ref().is_some_and(|p| p.parent() != i.path.parent())
}
fn clipped(text: String, size: f32, ink: u32, t: &ThemeSnapshot) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .text_color(rgb(ink))
        .child(label(text, size, Elide::Middle).with_clipped_tooltip(Some(t)))
}
fn measure(text: &str, sz: f32, t: &ThemeSnapshot, w: &Window) -> f32 {
    tab_title_width(text, sz, ui_style::font(t), rgb(t.text).into(), w).ceil()
}
fn detail(value: String, t: &ThemeSnapshot) -> Div {
    div()
        .w_full()
        .min_w_0()
        .flex()
        .items_center()
        .child(clipped(value, t.details_font_size, t.muted, t))
}
fn path_line(title: &'static str, width: f32, path: &std::path::Path, t: &ThemeSnapshot) -> Div {
    div()
        .w_full()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(
            div()
                .w(px(width))
                .flex_none()
                .text_size(px(t.details_font_size))
                .text_color(rgb(t.muted))
                .child(title),
        )
        .child(clipped(
            path.display().to_string(),
            t.details_font_size,
            t.text,
            t,
        ))
}

impl Card {
    fn row(
        &self,
        index: usize,
        height: f32,
        path_width: f32,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme.read(cx);
        let item = &self.plan.items[index];
        let recycle = self.plan.kind == Kind::Recycle;
        let checked = self.include[index];
        let file = &item.path;
        let dir = item.source.as_ref().is_some_and(|s| s.dir) || self.plan.kind == Kind::Mkdir;
        let name = file
            .file_name()
            .unwrap_or(file.as_os_str())
            .to_string_lossy()
            .into_owned();
        let before = file.parent().unwrap_or(file);
        let color = if checked { t.text } else { t.muted };
        let changed = item
            .to
            .as_ref()
            .filter(|dst| dst.file_name() != file.file_name());
        let mut names = div().w_full().min_w_0().flex().gap(px(8.)).items_center();
        if let Some(dst) = changed {
            let new = dst
                .file_name()
                .unwrap_or(dst.as_os_str())
                .to_string_lossy()
                .into_owned();
            let width = measure(&name, t.font_size, t, w) + 3.;
            names = names
                .child(
                    div()
                        .w(px(width))
                        .max_w(relative(0.45))
                        .min_w_0()
                        .flex()
                        .child(clipped(name.clone(), t.font_size, t.muted, t)),
                )
                .child(ui_style::glyph(Glyph::Forward, 16., t.muted))
                .child(clipped(new, t.font_size, t.text, t).font_weight(FontWeight::SEMIBOLD));
        } else {
            names = names.child(
                clipped(name.clone(), t.font_size, color, t).font_weight(FontWeight::SEMIBOLD),
            );
        }
        let mut desc = div()
            .min_w_0()
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(names);
        if let Some(dst) = item.to.as_ref().filter(|_| different_folders(item)) {
            desc = desc
                .child(path_line(tr("来源"), path_width, before, t))
                .child(path_line(
                    tr("目标"),
                    path_width,
                    dst.parent().unwrap_or(dst),
                    t,
                ));
        } else if !before.as_os_str().is_empty() {
            desc = desc.child(detail(before.display().to_string(), t));
        }
        let mut lead = centered(LEAD);
        if recycle {
            lead = lead.justify_between().child(ui_style::checkbox(checked, t));
        }
        lead = lead.child(div().when(!checked, |d| d.opacity(0.6)).child(
            crate::ui_icons::file_icon(&name, dir, if recycle { 26. } else { 32. }),
        ));
        let inset = if self.grouped { ui_style::CornerRadii::new(t).control } else { 0. };
        let mut row = div()
            .id(("review-item", index))
            .w_full()
            .h(px(height))
            .flex()
            .items_center()
            .px(px(PAD - inset))
            .gap(px(GAP))
            .when(index > 0, |d| {
                d.border_t_1()
                    .border_color(rgb(ui_style::blend(t.border, t.panel, 0.45)))
            })
            .when(self.cursor == Some(index), |r| {
                r.bg(rgb(ui_style::blend(t.accent, t.panel, 0.11)))
            })
            .child(lead)
            .child(desc);
        if let Some(source) = &item.source {
            row = row.child(
                div()
                    .flex_none()
                    .text_size(px(t.details_font_size))
                    .text_color(rgb(t.muted))
                    .child(if source.dir {
                        tr("文件夹").to_owned()
                    } else {
                        crate::columns::format_size(source.size)
                    }),
            );
        }
        if recycle {
            row = row
                .cursor_pointer()
                .hover(|r| r.bg(rgb(ui_style::blend(t.accent, t.panel, 0.065))))
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.cursor = None;
                    s.include[index] = !s.include[index];
                    s.chosen=s.include.iter().any(|v|*v);
                    cx.notify();
                }));
        }
        if inset > 0. {
            div().w_full().px(px(inset)).child(row).into_any_element()
        } else {
            row.into_any_element()
        }
    }
    fn key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let key = &*e.keystroke.key;
        if key == "escape" {
            w.remove_window();
            cx.stop_propagation();
            return;
        }
        if self.plan.kind != Kind::Recycle {
            return;
        }
        match key {
            "up" | "down" => {
                let next = match (self.cursor, key) {
                    (None, _) => 0,
                    (Some(i), "up") => i.saturating_sub(1),
                    (Some(i), _) => (i + 1).min(self.include.len() - 1),
                };
                self.cursor = Some(next);
                self.scroll.scroll_to_item(next, ScrollStrategy::Center);
            }
            "space" if self.cursor.is_some() => {
                let i = self.cursor.unwrap();
                self.include[i] = !self.include[i];
            }
            "a" if e.keystroke.modifiers.control => self.include.fill(true),
            _ => return,
        }
        self.chosen=self.include.iter().any(|v|*v);
        cx.stop_propagation();
        cx.notify();
    }
}

impl Render for Card {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme.read(cx).clone();
        let layout = Layout::new(&self.plan, &t);
        let radius = ui_style::CornerRadii::new(&t);
        let frame = if self.grouped {ui_style::inset_radius(radius.control, 1.)} else {ui_style::sync_popup_corners(w, cx, radius.surface)};
        let kind = self.plan.kind;
        let recycle = kind == Kind::Recycle;
        let overwrite = matches!(kind, Kind::OverwriteCopy | Kind::OverwriteMove);
        let danger = recycle || overwrite;
        let ink = if danger { t.danger } else { t.accent };
        let divider = rgb(ui_style::blend(t.border, t.panel, 0.66));
        let count = self.include.len();
        let mut selected = 0;
        let mut folders = 0;
        let mut bytes = 0u64;
        for (on, item) in self.include.iter().zip(&self.plan.items) {
            if !on {
                continue;
            }
            selected += 1;
            if let Some(source) = &item.source {
                if source.dir {
                    folders += 1
                } else {
                    bytes = bytes.saturating_add(source.size)
                }
            }
        }
        let hint = localization::format(
            if recycle {
                "mcp.review.from"
            } else if overwrite {
                "mcp.review.replace_note"
            } else if self.plan.items.iter().any(|i| i.to.is_some()) {
                "mcp.review.transfer"
            } else {
                "mcp.review.once"
            },
            &[(
                "client",
                self.plan
                    .client
                    .as_deref()
                    .unwrap_or(tr("mcp.review.manual"))
                    .into(),
            )],
        );
        let header = div()
            .w_full()
            .flex_none()
            .h(px(layout.header))
            .px(px(PAD))
            .flex()
            .gap(px(GAP))
            .items_center()
            .when(!self.grouped, |d|d.window_control_area(WindowControlArea::Drag))
            .child(
                centered(LEAD)
                    .h(px(LEAD))
                    .rounded(px(radius.surface))
                    .bg(rgb(ui_style::blend(ink, t.panel, 0.09)))
                    .child(ui_style::glyph(symbol(kind), 25., ink)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(px(t.font_size + 5.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tr(kind.key())),
                    )
                    .child(
                        div()
                            .text_size(px(t.details_font_size))
                            .text_color(rgb(t.muted))
                            .child(hint),
                    ),
            )
            .when_else(self.grouped,|d|{
                let counter=if recycle {
                    localization::format("mcp.review.summary",&[("count",selected.to_string()),("total",count.to_string())])
                }else{localization::format("mcp.review.items",&[("count",count.to_string())])};
                d.child(div().flex_none().text_size(px(t.details_font_size)).text_color(rgb(t.muted)).child(counter))
                .child(centered(32.).h(px(36.)).id("group-pick").cursor_pointer()
                    .child(selection_mark(&t,self.chosen && (!recycle||selected==count),recycle && selected>0 && selected<count))
                    .on_click(cx.listener(|s,_,_,cx|{
                        s.select_group(!s.chosen || !s.include.iter().all(|v|*v));cx.notify();
                    })))
            },|d|d.child(centered(30.)
                    .h(px(30.))
                    .id("review-close")
                    .rounded(px(radius.control))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(t.hover)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(|_, w, _| w.remove_window())
                    .child(ui_style::glyph(Glyph::Close, 16., t.muted))));
        let height = if self.grouped {layout.row} else {layout.fit_row(w.viewport_size().height.into())};
        let path_width = if self.plan.items.iter().any(different_folders) {
            measure(tr("来源"), t.details_font_size, &t, w).max(measure(
                tr("目标"),
                t.details_font_size,
                &t,
                w,
            )) + 1.
        } else {
            0.
        };
        let rows = uniform_list(
            "review-list",
            count,
            cx.processor(move |s, range: std::ops::Range<usize>, w, cx| {
                range
                    .map(|i| s.row(i, height, path_width, w, cx))
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(self.scroll.clone())
        .size_full();
        let mut body = div()
            .size_full()
            .overflow_hidden()
            .rounded(px(frame))
            .font(ui_style::font(&t))
            .text_size(px(t.font_size))
            .line_height(relative(1.4))
            .text_color(rgb(t.text))
            // GPUI clips overflow to a rectangle. The grouped wrapper paints
            // both fill and outline, so no square child can cover its corners.
            .when(!self.grouped, |body| body.bg(rgb(t.panel)))
            .flex()
            .flex_col()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| s.key(e, w, cx)))
            .child(header.border_b_1().border_color(divider))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .child(rows),
            );
        let note = div()
            .w_full()
            .flex_none()
            .h(px(layout.note))
            .px(px(PAD))
            .flex()
            .gap(px(GAP))
            .items_center()
            .border_t_1()
            .border_color(divider);
        if !self.grants.is_empty() {
            let total = self.grants.len();
            let selected = self.grants.iter().filter(|on| **on).count();
            let all = selected == total;
            let mut wording = div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(px(t.details_font_size))
                        .font_weight(FontWeight::MEDIUM)
                        .child(tr("mcp.review.session")),
                );
            if total == 1 {
                wording = wording.child(detail(self.plan.folders[0].display().to_string(), &t));
            }
            let master = div()
                .id("review-session")
                .w_full()
                .px(px(PAD))
                .flex()
                .flex_none()
                .gap(px(GAP))
                .items_center()
                .cursor_pointer()
                .h(px(if total == 1 {
                    layout.note - 1.
                } else {
                    scope_row(&t)
                }))
                .when(self.grouped && total == 1, |r| r.rounded_b(px(frame)))
                .hover(|r| r.bg(rgb(t.hover)))
                .child(centered(LEAD).child(selection_mark(&t, all, selected != 0 && !all)))
                .child(wording)
                .when(total > 1, |d| {
                    d.child(
                        div()
                            .flex_none()
                            .text_size(px(t.details_font_size))
                            .text_color(rgb(t.muted))
                            .child(format!("{selected} / {total}")),
                    )
                })
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.grants.fill(!all);
                    cx.notify();
                }));
            let mut section = div()
                .w_full()
                .flex_none()
                .flex()
                .flex_col()
                .h(px(layout.note))
                .border_t_1()
                .border_color(divider)
                .child(master);
            if total > 1 {
                let scopes = uniform_list(
                    "review-grants",
                    total,
                    cx.processor(|s, range: std::ops::Range<usize>, _, cx| {
                        let t = s.theme.read(cx);
                        range
                            .map(|i| {
                                div()
                                    .id(("review-grant", i))
                                    .w_full()
                                    .h(px(scope_row(t)))
                                    .flex()
                                    .items_center()
                                    .px(px(PAD))
                                    .gap(px(GAP))
                                    .cursor_pointer()
                                    .hover(|d| d.bg(rgb(t.hover)))
                                    .child(centered(LEAD).child(ui_style::checkbox(s.grants[i], t)))
                                    .child(clipped(
                                        s.plan.folders[i].display().to_string(),
                                        t.details_font_size,
                                        t.text,
                                        t,
                                    ))
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        s.grants[i] = !s.grants[i];
                                        cx.notify();
                                    }))
                                    .into_any_element()
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(self.grant_scroll.clone())
                .h(px(scope_row(&t) * total.min(3) as f32))
                .w_full();
                section = section.pt(px(7.)).pb(px(8.)).child(scopes);
            }
            body = body.child(section);
        } else if layout.note > 0. {
            body = body.child(
                note.child(centered(LEAD).child(ui_style::glyph(Glyph::Info, 16., t.muted)))
                    .child(
                        div()
                            .text_size(px(t.details_font_size))
                            .text_color(rgb(t.muted))
                            .child(tr("mcp.review.caution")),
                    ),
            );
        }
        if self.grouped {return body;}
        let mut summary = if recycle {
            localization::format(
                "mcp.review.summary",
                &[
                    ("count", selected.to_string()),
                    ("total", count.to_string()),
                ],
            )
        } else {
            localization::format("mcp.review.items", &[("count", count.to_string())])
        };
        if folders == 0 && selected > 0 && self.plan.items.iter().any(|i| i.source.is_some()) {
            summary.push_str("  ·  ");
            summary.push_str(&crate::columns::format_size(bytes));
        }
        let info = div()
            .id("review-all")
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(8.))
            .when(recycle, |s| {
                s.cursor_pointer()
                    .child(selection_mark(
                        &t,
                        selected == count,
                        selected != 0 && selected < count,
                    ))
                    .on_click(cx.listener(|s, _, _, cx| {
                        let select = !s.include.iter().all(|v| *v);
                        s.include.fill(select);
                        s.chosen=select;
                        s.cursor = None;
                        cx.notify();
                    }))
            })
            .child(clipped(summary, t.details_font_size, t.muted, &t));
        let button = |id: &'static str, text: &'static str, tone, enabled| {
            button_face(id, text, tone, enabled, &t)
                .min_w(px(86.))
                .h(px(layout.button))
                .px(px(16.))
        };
        body.child(
            div()
                .w_full()
                .flex_none()
                .h(px(layout.footer))
                .pb(px(1.))
                .px(px(PAD))
                .flex()
                .gap(px(10.))
                .items_center()
                .border_t_1()
                .border_color(divider)
                .bg(rgb(ui_style::blend(t.sidebar, t.panel, 0.45)))
                .child(info)
                .child(
                    button(
                        "review-cancel",
                        tr("mcp.client.cancel"),
                        Tone::Neutral,
                        true,
                    )
                    .on_click(|_, w, _| w.remove_window()),
                )
                .child(
                    button(
                        "review-accept",
                        tr(kind.key()),
                        if danger {
                            Tone::DangerSolid
                        } else {
                            Tone::Primary
                        },
                        selected > 0,
                    )
                    .when(selected > 0, |d| {
                        d.on_click(cx.listener(|s, _, w, _| s.accept(w)))
                    }),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Duration, Item, Kind, Layout, Pending, Review};

    #[test]
    fn an_idle_review_lives_with_its_worker_only() {
        let mut p = Pending {
            plan: Review {
                id: "sample".into(), kind: Kind::Recycle, client: None,
                items: vec![Item::reference("sample".into())], folders: vec![],
            }.into(),
            heartbeat: Duration::ZERO, decision: None, operation: None, result: None,
        };
        for second in 1..=3600 {
            let now = Duration::from_secs(second);
            assert!(p.live_at(now));
            p.heartbeat = now;
        }
        assert!(p.decision.is_none() && p.operation.is_none());
        assert!(!p.live_at(p.heartbeat + Duration::from_secs(7)));
        p.decision = Some((vec![0], vec![]));
        assert!(!p.live_at(p.heartbeat + Duration::from_secs(10)));
    }

    #[test]
    fn one_to_six_rows_share_the_same_insets_at_every_size() {
        let mut theme = fm_settings::Preferences::default().theme(1);
        for sz in [10., 13., 18., 24.] {
            theme.font_size = sz;
            theme.details_font_size = sz.min(20.);
            for count in 1..=6 {
                let plan = Review {
                    id: String::new(),
                    kind: Kind::Recycle,
                    client: None,
                    items: vec![Item::reference("example".into()); count],
                    folders: Vec::new(),
                };
                let layout = Layout::new(&plan, &theme);
                for offset in [-2., 0., 2.] {
                    let viewport = layout.extent(count) + offset;
                    assert!(
                        (layout.chrome() + layout.fit_row(viewport) * count as f32 - viewport)
                            .abs()
                            < 0.01
                    );
                }
                assert!(layout.row >= 64.);
                assert_eq!(layout.footer - layout.button, 30.);
            }
        }
    }
}

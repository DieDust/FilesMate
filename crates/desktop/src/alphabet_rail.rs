//! A pointer-driven section index over the accepted file-list projection.
use crate::*;
use fm_application::alphabet_jump::{self, GROUPS, Positions, Scope, Sections};
use fm_settings::view_preferences::AlphabetDisplay;
use std::{cell::Cell, rc::Rc, sync::mpsc};

pub(crate) const TOOLBAR_KEY: &str = "alphabet-locator";
pub(crate) const TOOLBAR_WIDTH: f32 = 37.;
const EDGE: f32 = 12.;
const PANEL_GAP: f32 = 7.;
const TILE: f32 = 32.;
const TILE_GAP: f32 = 3.;
const CAPSULE_WIDTH: f32 = 31.;
const CAPSULE_HEIGHT: f32 = 74.;
const TRACK_WIDTH: f32 = 42.;
const TRACK_HOVER_MARGIN: f32 = 6.;
const TRACK_PADDING: f32 = 3.;
const TRACK_BORDER: f32 = 1.;
const TRACK_VERTICAL_GUTTER: f32 = 14.;
const TRACK_MIN_ROW: f32 = 16.;
const TRACK_MAX_ROW: f32 = 23.;
const SCOPE_ROW: f32 = 29.;
const SCOPE_HEIGHT: f32 = SCOPE_ROW * 2. + 14.;
const LETTER_NODE: u64 = 7_101_111;
pub(crate) const TOOLBAR_NODE: u64 = LETTER_NODE - 2;

#[derive(Clone, Copy)]
struct RailColors {
    surface: u32,
    border: u32,
    label: u32,
    unavailable_label: u32,
    hover: u32,
    hover_label: u32,
    selected: u32,
    selected_label: u32,
}

fn floating_rail_surface(theme: &ThemeSnapshot) -> u32 {
    let surface = ui_style::ink(theme, ui_style::SurfaceRole::Floating);
    if ui_style::color_math::dark_surface(surface) {
        ui_style::color_math::mix(surface, 0, 62, 100)
    } else {
        surface
    }
}

fn floating_rail_background(theme: &ThemeSnapshot, surface: u32) -> Background {
    if ui_style::color_math::dark_surface(surface) {
        rgb(surface).into()
    } else {
        ui_style::floating_material(theme)
    }
}

impl RailColors {
    fn new(theme: &ThemeSnapshot, surface: u32) -> Self {
        use ui_style::color_math::{ink_endpoint, mix, readable};
        let label = ink_endpoint(surface);
        let hover = mix(surface, theme.accent, 12, 100);
        let selected = readable(theme.accent, surface, 3.0);
        Self {
            surface,
            border: theme.border,
            label,
            unavailable_label: readable(mix(surface, label, 42, 100), surface, 3.5),
            hover,
            hover_label: ink_endpoint(hover),
            selected,
            selected_label: ink_endpoint(selected),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Projection {
    owner: scroll_drag::DirectoryOwner,
    revision: u64,
}

#[derive(Clone, Copy, Default)]
enum Availability {
    #[default]
    Loading,
    Ready(Sections),
    Retry,
}

#[derive(Clone, Copy)]
struct Scrub {
    start: Point<Pixels>,
    moved: bool,
    raw: Option<usize>,
    target: Option<usize>,
}

#[derive(Default)]
pub(super) struct Rail {
    projection: Cell<Option<Projection>>,
    available: Cell<Availability>,
    mode: Cell<AlphabetDisplay>,
    hover_letter: Cell<Option<(usize, Bounds<Pixels>)>>,
    scope_bounds: Cell<Option<Bounds<Pixels>>>,
    scope_dismiss: Cell<Option<Instant>>,
    track_bounds: Cell<Option<Bounds<Pixels>>>,
    edge_bounds: Cell<Option<Bounds<Pixels>>>,
    window_hovered: Cell<bool>,
    scroll: ScrollHandle,
    motion: Cell<u64>,
    flash: Cell<Option<(usize, u64)>>,
    edge_open: Cell<bool>,
    grid_open: Cell<bool>,
    dismiss: Cell<Option<Instant>>,
    fading: Cell<bool>,
    animate: Cell<bool>,
    landed: Cell<Option<(usize, Scope)>>,
    gesture: Cell<Option<Scrub>>,
    toolbar_bounds: Cell<Option<Bounds<Pixels>>>,
}
impl Rail {
    fn show_edge(&self) {
        self.dismiss.set(None);
        self.fading.set(false);
        if !self.edge_open.replace(true) {
            self.motion.set(self.motion.get().wrapping_add(1));
        }
    }

    fn close(&self) {
        self.dismiss.set(None);
        self.fading.set(false);
        self.edge_open.set(false);
        self.grid_open.set(false);
        self.gesture.set(None);
        self.clear_scope();
        self.track_bounds.set(None);
        self.edge_bounds.set(None);
        self.flash.set(None);
    }

    fn clear_scope(&self) {
        self.hover_letter.set(None);
        self.scope_bounds.set(None);
        self.scope_dismiss.set(None);
    }

    fn keeps_edge_open(&self, pointer: Point<Pixels>) -> bool {
        self.edge_bounds.get().is_some_and(|bounds| {
            pointer.x >= bounds.left() - px(TRACK_HOVER_MARGIN)
                && pointer.x <= bounds.right() + px(EDGE)
                && pointer.y >= bounds.top() && pointer.y <= bounds.bottom()
        }) || self.hover_letter.get().zip(self.scope_bounds.get())
            .is_some_and(|((_, letter), menu)| scope_passage(pointer, letter, menu))
    }

    fn data(&self, scope: Scope) -> Positions {
        match self.available.get() {
            Availability::Ready(positions) => positions.positions(scope),
            _ => [None; GROUPS],
        }
    }
    fn click_scope(&self, group: usize, alternate: bool) -> Option<Scope> {
        let folders = self.data(Scope::Folders)[group].is_some();
        let files = self.data(Scope::Files)[group].is_some();
        match (folders, files) {
            (true, true) if alternate && self.landed.get() == Some((group, Scope::Folders)) => Some(Scope::Files),
            (true, _) => Some(Scope::Folders),
            (false, true) => Some(Scope::Files),
            (false, false) => None,
        }
    }
}

/// Resolve gaps in the direction of the gesture while keeping the current match at either end.
fn scrub_target(positions: &Positions, group: usize, prior: Option<usize>, direction: Option<usize>) -> Option<usize> {
    if positions[group].is_some() {
        return Some(group);
    }
    match direction {
        Some(previous) if group > previous => (group + 1..GROUPS)
            .find(|&index| positions[index].is_some()).or(prior),
        Some(previous) if group < previous => (0..group).rev()
            .find(|&index| positions[index].is_some()).or(prior),
        _ => prior,
    }
}

fn hit_group(y: Pixels, bounds: Bounds<Pixels>) -> Option<usize> {
    let height = f32::from(bounds.size.height);
    if height <= 0. { return None; }
    let fraction = f32::from(y - bounds.top()) / height;
    Some(((fraction * GROUPS as f32).floor() as usize).min(GROUPS - 1))
}

struct TrackLayout {
    row_height: f32,
    scroll_height: f32,
    height: f32,
}

fn track_layout(viewport_height: f32, has_status: bool) -> TrackLayout {
    let frame = 2. * (TRACK_PADDING + TRACK_BORDER);
    let content_height = viewport_height - TRACK_VERTICAL_GUTTER - frame;
    let rows = GROUPS + usize::from(has_status);
    let row_height = (content_height / rows as f32)
        .floor().clamp(TRACK_MIN_ROW, TRACK_MAX_ROW);
    let status_height = if has_status { row_height } else { 0. };
    let letters_height = row_height * GROUPS as f32;
    let scroll_height = letters_height.min((content_height - status_height).max(row_height));
    TrackLayout {
        row_height,
        scroll_height,
        height: scroll_height + status_height + frame,
    }
}

fn scope_passage(pointer: Point<Pixels>, letter: Bounds<Pixels>, menu: Bounds<Pixels>) -> bool {
    letter.contains(&pointer) || menu.contains(&pointer)
        || (pointer.x >= menu.right() - px(3.) && pointer.x <= letter.left() + px(5.)
            && pointer.y >= letter.top().min(menu.top()) - px(4.)
            && pointer.y <= letter.bottom().max(menu.bottom()) + px(4.))
}

fn hide_scope_later(rail: Rc<Rail>, window: &Window, cx: &mut Context<Browser>) {
    if rail.scope_dismiss.get().is_some() { return; }
    let stamp = Instant::now();
    rail.scope_dismiss.set(Some(stamp));
    cx.spawn_in(window, async move |host, cx| {
        Timer::after(Duration::from_millis(200)).await;
        let _ = host.update_in(cx, |_, window, cx| {
            if rail.scope_dismiss.get() == Some(stamp) {
                rail.clear_scope();
                hide_edge_later(rail.clone(), window, cx);
                cx.notify();
            }
        });
    }).detach();
}

fn pointer_over_edge(rail: &Rail, window: &Window) -> bool {
    window.is_window_hovered() && rail.keeps_edge_open(window.mouse_position())
}

fn hide_edge_later(rail: Rc<Rail>, window: &Window, cx: &mut Context<Browser>) {
    if rail.mode.get() != AlphabetDisplay::Automatic || !rail.edge_open.get()
        || rail.grid_open.get() || rail.gesture.get().is_some() || rail.hover_letter.get().is_some()
        || rail.dismiss.get().is_some() || pointer_over_edge(&rail, window) {
        return;
    }
    let stamp = Instant::now();
    rail.dismiss.set(Some(stamp));
    let fade = rail.animate.get();
    cx.spawn_in(window, async move |host, cx| {
        Timer::after(Duration::from_millis(165)).await;
        let closing = host.update_in(cx, |_, window, cx| {
            if rail.dismiss.get() != Some(stamp) { return false; }
            if pointer_over_edge(&rail, window) { rail.show_edge(); return false; }
            if fade { rail.fading.set(true); } else { rail.close(); }
            cx.notify();
            fade
        }).unwrap_or(false);
        if closing {
            Timer::after(Duration::from_millis(110)).await;
            let _ = host.update_in(cx, |_, window, cx| {
                if rail.dismiss.get() != Some(stamp) { return; }
                if pointer_over_edge(&rail, window) { rail.show_edge(); } else { rail.close(); }
                cx.notify();
            });
        }
    }).detach();
}

impl Browser {
    fn alphabet_name_sorted(&self) -> bool {
        self.tabs.get(self.active).is_some_and(|tab| {
            tab.options.search.as_ref().map_or(tab.options.sort == SortKey::Name, |query| {
                fm_query::ordering::SortColumn::from_id(&query.sort)
                    == Some(fm_query::ordering::SortColumn::Name)
            })
        })
    }

    fn alphabet_projection(&self, cx: &App) -> Option<Projection> {
        if !self.alphabet_eligible(cx) || !self.alphabet_name_sorted() { return None; }
        let tab = self.tabs.get(self.active)?;
        let view = tab.view.as_ref()?;
        tab.directory_projection_current().then(|| Projection {
            owner: scroll_drag::DirectoryOwner::capture(tab.session.id, view),
            revision: view.revision,
        })
    }

    pub(super) fn alphabet_lane_width(&self, cx: &App) -> f32 {
        if self.preferences.read(cx).prefs.view.alphabet == AlphabetDisplay::Always
            && self.alphabet_projection(cx).is_some()
        {
            TRACK_WIDTH
        } else {
            0.
        }
    }

    // The toolbar anchors open menus. Replacing a query temporarily drops its rows,
    // but must not move the controls (or the menus) away from the pointer.
    pub(crate) fn alphabet_toolbar_visible(&self, cx: &App) -> bool {
        self.preferences.read(cx).prefs.view.alphabet_allowed(workspace_host::panel_mode(self))
            && self.tabs.get(self.active).is_some_and(|tab| matches!(tab.kind, TabKind::Directory | TabKind::Search))
            && !self.inline_create_visible() && self.body_results(cx).is_none()
            && !matches!(self.tags.mode, host_tags::Mode::Results(_) | host_tags::Mode::Manage)
    }

    pub(crate) fn alphabet_eligible(&self, cx: &App) -> bool {
        let Some(tab) = self.tabs.get(self.active) else { return false; };
        let available = self.alphabet_toolbar_visible(cx)
            && tab.directory_projection_current() && tab.view.as_ref().is_some_and(|view| view.rows > 0);
        if !available {
            tab.alphabet.close();
            tab.alphabet.projection.set(None);
            tab.alphabet.toolbar_bounds.set(None);
        }
        available
    }

    fn cached_alphabet_positions(&self, rows: usize) -> Option<Sections> {
        let tab = &self.tabs[self.active];
        if tab.cache.len() < rows || rows > 4096 { return None; }
        let mut positions = Sections::default();
        for index in 0..rows {
            let row = tab.cache.get(&index)?;
            if row.available {
                positions.add(&row.entry.name, index, row.entry.is_dir);
            }
        }
        Some(positions)
    }

    fn read_alphabet_positions(&self, projection: Projection, rail: Rc<Rail>, cx: &mut Context<Self>) {
        if self.alphabet_projection(cx) != Some(projection) || rail.projection.get() != Some(projection) {
            return;
        }
        let tab = &self.tabs[self.active];
        let Some(view) = tab.view.as_ref() else { return; };
        let (reply, receiver) = mpsc::sync_channel(1);
        rail.available.set(Availability::Loading);
        if tab.send_directory_command(&self.directories.client, DirectoryCommand::AlphabetJump {
            ticket: view.ticket, revision: view.revision, query_generation: view.query_generation, reply,
        }, cx).is_err() {
            rail.available.set(Availability::Retry);
            return;
        }
        let result = cx.background_executor().spawn(async move { receiver.recv_timeout(Duration::from_secs(3)) });
        cx.spawn(async move |host, cx| {
            let positions = result.await;
            let _ = host.update(cx, |host, cx| {
                if host.alphabet_projection(cx) == Some(projection) && rail.projection.get() == Some(projection) {
                    rail.available.set(match positions {
                        Ok(Ok(data)) => Availability::Ready(data),
                        _ => Availability::Retry,
                    });
                    cx.notify();
                } else if rail.projection.get() == Some(projection) {
                    rail.projection.set(None);
                }
            });
        }).detach();
    }

    fn alphabet_position(&self, projection: Projection, rail: &Rail, group: usize, scope: Scope, cx: &App) -> Option<usize> {
        if self.alphabet_projection(cx) != Some(projection) || rail.projection.get() != Some(projection) {
            return None;
        }
        let index = rail.data(scope).get(group).copied().flatten()?;
        let tab = &self.tabs[self.active];
        if index >= tab.view.as_ref()?.rows || tab.cache.get(&index).is_some_and(|row|
            !row.available || usize::from(alphabet_jump::group(&row.entry.name)) != group
                || match scope { Scope::All => false, Scope::Files => row.entry.is_dir, Scope::Folders => !row.entry.is_dir }) {
            return None;
        }
        Some(index)
    }

    fn commit_alphabet(&mut self, projection: Projection, rail: &Rail, group: usize, scope: Scope,
        cx: &mut Context<Self>) {
        let Some(index) = self.alphabet_position(projection, rail, group, scope, cx) else { return; };
        self.cancel_inline_rename("alphabet-jump", false, cx);
        self.selection_intent_started();
        self.accessibility_epoch += 1;
        let tab = &mut self.tabs[self.active];
        let request = DirectoryCommand::Select {
            ticket: projection.owner.ticket, revision: projection.revision,
            selection: SelectionCommand::Index { index, toggle: false }, primary: None,
        };
        if let Err(error) = tab.send_directory_command(&self.directories.client, request, cx) {
            self.operation_error(error, cx);
            return;
        }
        tab.note_memory_selection_queued();
        tab.selection_fresh.clear();
        let session = tab.session.id;
        rail.landed.set(Some((group, scope)));
        let flash = (group, next());
        rail.flash.set(Some(flash));
        let indicator = tab.alphabet.clone();
        cx.spawn(async move |host, cx| {
            Timer::after(Duration::from_millis(520)).await;
            let _ = host.update(cx, |_, cx| {
                if indicator.flash.get() == Some(flash) { indicator.flash.set(None); cx.notify(); }
            });
        }).detach();
        self.reveal_view_source(index);
        record(serde_json::json!({"event":"alphabet_jump","group":group,"index":index,"scope":if scope == Scope::Folders { "folders" } else { "files" },"session":session}));
        cx.notify();
    }

    fn activate_letter(&mut self, projection: Projection, rail: &Rail, group: usize,
        alternate: bool, cx: &mut Context<Self>) {
        if let Some(scope) = rail.click_scope(group, alternate) {
            self.commit_alphabet(projection, rail, group, scope, cx);
        }
    }

    fn alphabet_scope_options(&self, projection: Projection, rail: Rc<Rail>, theme: &ThemeSnapshot,
        cx: &mut Context<Self>) -> Option<AnyElement> {
        use fm_settings::localization::tr;
        let (group, trigger) = rail.hover_letter.get().filter(|_| rail.gesture.get().is_none())?;
        let landed = rail.landed.get();
        let observe = rail.clone();
        let state = rail.clone();
        let owner = cx.weak_entity();
        let surface = floating_rail_surface(theme);
        let mut options = div().id(("alphabet-letter-options", group)).relative()
            .w(px(116.)).p(px(5.)).flex().flex_col().gap(px(3.)).occlude()
            .rounded(px(ui_style::CornerRadii::new(theme).surface.max(10.)))
            .border_1().border_color(rgb(ui_style::blend(theme.border, surface, 0.70)))
            .bg(floating_rail_background(theme, surface))
            .shadow(ui_style::elevation::shadows(theme, ui_style::elevation::Elevation::Popover))
            .child(canvas(move |bounds, _, _| { observe.scope_bounds.set(Some(bounds)); bounds },
                move |bounds, _, window, _| {
                    let rail = state.clone();
                    let owner = owner.clone();
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                        if phase != DispatchPhase::Capture || rail.hover_letter.get().map(|(key, _)| key) != Some(group) { return; }
                        if scope_passage(event.position, trigger, bounds) {
                            rail.scope_dismiss.set(None);
                            let fading = rail.fading.get();
                            rail.show_edge();
                            if fading { let _ = owner.update(cx, |_, cx| cx.notify()); }
                        } else {
                            let rail = rail.clone();
                            let _ = owner.update(cx, |_, cx| hide_scope_later(rail, window, cx));
                        }
                    });
                }).absolute().inset_0().size_full())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        let hover = rail.clone();
        options = options.on_hover(cx.listener(move |_, inside: &bool, _, cx| {
            if *inside {
                hover.scope_dismiss.set(None);
                hover.show_edge();
                cx.notify();
            }
        }));
        for (index, scope, glyph, name) in [
            (0, Scope::Folders, ui_catalog::Glyph::Folder, "文件夹"),
            (1, Scope::Files, ui_catalog::Glyph::Document, "文件"),
        ] {
            let choose = rail.clone();
            let available = rail.data(scope)[group].is_some();
            options = options.child(div().id(("alphabet-scope-option", index as u64)).h(px(SCOPE_ROW))
                .px(px(8.)).gap(px(7.)).rounded(px(ui_style::CornerRadii::new(theme).row)).flex().items_center()
                .text_size(px(12.)).text_color(rgb(if available { theme.text } else { theme.disabled }))
                .when(available, |d| d.cursor_pointer().hover(|d| d.bg(rgb(theme.selected))))
                .when(landed == Some((group, scope)), |d| d.bg(rgb(theme.selected)))
                .child(ui_style::glyph(glyph, 15., if available { theme.accent } else { theme.disabled }))
                .child(tr(name)).on_click(cx.listener(move |host, event: &ClickEvent, _, cx| {
                    if available && !event.is_keyboard() { host.commit_alphabet(projection, &choose, group, scope, cx); }
                    cx.stop_propagation();
                })));
        }
        Some(deferred(anchored().position_mode(AnchoredPositionMode::Window)
            .anchor(Corner::TopRight)
            .position(point(trigger.left() - px(2.), trigger.center().y - px(SCOPE_HEIGHT / 2.)))
            .snap_to_window_with_margin(px(8.))
            .child(ui_style::appear_menu(("alphabet-options-entry", group), options, theme, false)))
            .with_priority(79).into_any_element())
    }

    fn alphabet_scrub_to(&mut self, projection: Projection, rail: &Rail, position: Point<Pixels>,
        bounds: Bounds<Pixels>, cx: &mut Context<Self>) {
        let Some(mut drag) = rail.gesture.get() else { return; };
        if !drag.moved && f32::from(position.y - drag.start.y).abs().max(f32::from(position.x - drag.start.x).abs()) < 4. { return; }
        let Some(group) = hit_group(position.y, bounds) else { return; };
        let first = !drag.moved;
        drag.moved = true;
        rail.clear_scope();
        if !first && drag.raw == Some(group) { return; }
        let target = scrub_target(&rail.data(Scope::All), group, drag.target, drag.raw);
        let changed = target != drag.target || first;
        drag.raw = Some(group);
        drag.target = target;
        rail.gesture.set(Some(drag));
        if changed {
            if let Some(group) = target {
                if let Some(index) = rail.click_scope(group, false).and_then(|scope|
                    self.alphabet_position(projection, rail, group, scope, cx)) {
                    self.reveal_view_source(index);
                    record(serde_json::json!({"event":"alphabet_scrub","group":group,"index":index}));
                }
            }
        }
        cx.notify();
    }

    pub(crate) fn toggle_alphabet_grid(&mut self, cx: &mut Context<Self>) {
        if !self.alphabet_eligible(cx) { return; }
        let rail = &self.tabs[self.active].alphabet;
        let open = !rail.grid_open.get();
        rail.close();
        rail.grid_open.set(open);
        cx.notify();
    }

    pub(crate) fn render_alphabet_toolbar_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let tab = &self.tabs[self.active];
        let rail = tab.alphabet.clone();
        let t = self.theme.read(cx).clone();
        let active = rail.grid_open.get();
        let node = button_ids::node(TOOLBAR_KEY);
        let item = self.effective_toolbar_item(TOOLBAR_KEY, cx);
        let label = item.accessible_text(fm_settings::localization::tr("字母定位")).to_owned();
        if !self.alphabet_eligible(cx) {
            let button = toolbar_face(&item, &t, false, false);
            return match &self.accessibility_frame {
                Some(frame) => semantic::element(button, node, 1,
                    fm_platform_windows::accessibility::Role::Button, label, None, None, frame)
                    .disabled(true).into_any_element(),
                None => button.into_any_element(),
            };
        }
        let focus = self.semantic_focus(node, cx).tab_stop(true);
        let key_focus = focus.clone();
        let measure = rail.clone();
        let keyboard = rail.clone();
        let hint = t.clone();
        let hint_label = label.clone();
        let button = toolbar_face(&item, &t, active, true).relative().track_focus(&focus)
            .child(canvas(move |bounds, _, _| measure.toolbar_bounds.set(Some(bounds)), |_, _, _, _| {})
                .absolute().inset_0().size_full())
            .tooltip(move |_, cx| cx.new(|_| ui_style::Hint {text: hint_label.clone(), theme: hint.clone()}).into())
            .on_click(cx.listener(|host, event: &ClickEvent, _, cx| {
                if !event.is_keyboard() { host.toggle_alphabet_grid(cx); }
                cx.stop_propagation();
            }))
            .on_key_down(cx.listener(move |host, event: &KeyDownEvent, window, cx| {
                if key_focus.is_focused(window) {
                    host.key_alphabet(&keyboard, event, cx);
                }
            }));
        match &self.accessibility_frame {
            Some(frame) => semantic::element(button, node, 1,
                fm_platform_windows::accessibility::Role::Button, label,
                Some(semantic::Route::Button { key: TOOLBAR_KEY, run: Rc::new(Self::toggle_alphabet_grid) }),
                Some(focus), frame).expanded(active).into_any_element(),
            None => button.into_any_element(),
        }
    }

    fn key_alphabet(&mut self, rail: &Rc<Rail>, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let mods = event.keystroke.modifiers;
        if mods.control || mods.alt || mods.platform || event.is_held || !self.alphabet_eligible(cx) { return; }
        let key = event.keystroke.key.as_str();
        let active = rail.grid_open.get() || rail.edge_open.get() || rail.mode.get() == AlphabetDisplay::Always;
        match key {
            "enter" | "space" => self.toggle_alphabet_grid(cx),
            "escape" if active => { rail.close(); cx.notify(); }
            _ if active && key.len() == 1 => {
                let byte = key.as_bytes()[0].to_ascii_uppercase();
                let group = if byte.is_ascii_uppercase() { usize::from(byte - b'A') }
                    else if byte == b'#' { GROUPS - 1 } else { return; };
                if let Some(projection) = self.alphabet_projection(cx) {
                    self.activate_letter(projection, rail, group, true, cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    pub(super) fn render_alphabet_rail(&self, viewport_width: f32, viewport_height: f32,
        theme: &ThemeSnapshot, window: &mut Window, frame: &semantic::Frame,
        cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.alphabet_eligible(cx) { return None; }
        let projection = self.alphabet_projection(cx);
        let tab = &self.tabs[self.active];
        let rail = tab.alphabet.clone();
        let mode = self.preferences.read(cx).prefs.view.alphabet;
        if rail.mode.replace(mode) != mode { rail.close(); }
        rail.animate.set(!theme.reduce_motion && theme.animation_ms > 0);
        let pin = mode == AlphabetDisplay::Always;
        let docked = pin && projection.is_some();
        let grid = rail.grid_open.get();
        let show_edge = pin || rail.edge_open.get();
        if rail.window_hovered.replace(window.is_window_hovered()) && !window.is_window_hovered() && show_edge {
            if rail.hover_letter.get().is_some() {
                hide_scope_later(rail.clone(), window, cx);
            } else {
                hide_edge_later(rail.clone(), window, cx);
            }
        }
        if projection.is_none() {
            rail.projection.set(None);
            rail.clear_scope();
            rail.edge_open.set(false);
            rail.gesture.set(None);
            rail.track_bounds.set(None);
        }
        if !grid && (mode == AlphabetDisplay::Manual || projection.is_none()) { return None; }

        if let Some(projection) = projection.filter(|_| grid || show_edge) {
            let previous = rail.projection.replace(Some(projection));
            if previous != Some(projection) {
                rail.landed.set(None);
                rail.clear_scope();
                rail.scroll.set_offset(point(px(0.), px(0.)));
                if previous.is_some() { rail.gesture.set(None); }
                if let Some(positions) = self.cached_alphabet_positions(tab.view.as_ref()?.rows) {
                    rail.available.set(Availability::Ready(positions));
                } else {
                    self.read_alphabet_positions(projection, rail.clone(), cx);
                }
            }
        }
        let focus = self.semantic_focus(LETTER_NODE - 1, cx).tab_stop(true);
        let key_focus = focus.clone();
        let keyboard = rail.clone();
        let floating = floating_rail_surface(theme);
        let surface = if !docked {
            floating
        } else if ui_style::color_math::dark_surface(theme.panel) {
            ui_style::color_math::mix(theme.panel, 0, 15, 100)
        } else {
            theme.panel
        };
        let mut index = div().id("alphabet-index-host").flex().flex_col().justify_center()
            .items_center().track_focus(&focus)
            .when(docked, |d| d.w(px(TRACK_WIDTH)).h_full().flex_shrink_0()
                .border_l_1().border_color(rgba((theme.border << 8) | 0x45))
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation()))
            .when(!docked, |d| d.absolute().top_0().bottom_0().right(px(EDGE))
                .w(px(TRACK_WIDTH)).items_end())
            .on_key_down(cx.listener(move |host, event: &KeyDownEvent, window, cx| {
                if key_focus.is_focused(window) { host.key_alphabet(&keyboard, event, cx); }
            }));

        // Both floating menus are siblings in the window layer. The drawing
        // engine cannot enqueue another deferred surface while painting one.
        let grid_panel = grid.then(|| {
            let button = rail.toolbar_bounds.get();
            let window_size = window.viewport_size();
            let position = button.map_or_else(
                || point(window_size.width - px(16.), px(chrome_ui::metrics(theme).title_height + 70.)),
                |button| point(button.right(), button.bottom() + px(5.)));
            let panel = match projection {
                Some(projection) => self.render_alphabet_grid(projection, rail.clone(), viewport_width,
                    viewport_height, floating, theme, frame, cx),
                None => self.render_alphabet_sort_hint(&rail, viewport_width, floating, theme, frame, cx),
            };
            deferred(anchored().position_mode(AnchoredPositionMode::Window).anchor(Corner::TopRight)
                .position(position).snap_to_window_with_margin(px(8.)).child(panel)).with_priority(75).into_any_element()
        });
        if grid && !docked {
            return grid_panel;
        }
        let colors = RailColors::new(theme, surface);
        if show_edge {
            index = index.child(self.render_alphabet_track(projection?, rail.clone(), viewport_height, docked, colors,
                theme, focus, frame, cx));
            if !docked {
                index = index.child(self.alphabet_edge_hover(&rail, cx));
            }
        } else {
            let hover = rail.clone();
            let press = rail.clone();
            let key = rail.clone();
            let mouse_focus = focus.clone();
            let edge = div().id("alphabet-edge-trigger").w(px(CAPSULE_WIDTH)).h(px(CAPSULE_HEIGHT))
                .flex_none().cursor_pointer().rounded_full().border_1()
                .border_color(rgb(ui_style::blend(colors.border, colors.surface, 0.72)))
                .bg(floating_rail_background(theme, colors.surface))
                .shadow(ui_style::elevation::shadows(theme, ui_style::elevation::Elevation::Popover))
                .hover(move |d| {
                    d.bg(rgb(colors.hover))
                        .border_color(rgb(ui_style::blend(colors.selected, colors.border, 0.50)))
                })
                .flex().flex_col().items_center().justify_center().gap(px(4.))
                .text_size(px(12.5)).font_weight(FontWeight::BOLD).text_color(rgb(colors.label))
                .child("A")
                .child(div().h(px(12.)).w(px(2.)).rounded_full().bg(rgb(ui_style::blend(colors.selected, colors.border, 0.45))))
                .child("Z")
                .on_hover(cx.listener(move |host, over: &bool, _, cx| {
                    if *over && host.alphabet_eligible(cx) { hover.show_edge(); cx.notify(); }
                }))
                .on_mouse_down(MouseButton::Left, cx.listener(move |host, event: &MouseDownEvent, window, cx| {
                    if !host.alphabet_eligible(cx) { return; }
                    window.focus(&mouse_focus);
                    press.show_edge();
                    press.gesture.set(Some(Scrub { start: event.position, moved: false, raw: None, target: None }));
                    cx.stop_propagation();
                    cx.notify();
                }));
            index = index.child(semantic::element(edge, LETTER_NODE - 1, 1,
                fm_platform_windows::accessibility::Role::Button, fm_settings::localization::tr("展开字母定位"),
                Some(semantic::Route::Button {key: "alphabet-edge", run: Rc::new(move |host, cx| {
                    if host.alphabet_eligible(cx) { key.show_edge(); cx.notify(); }
                })}), Some(focus), frame).expanded(false));
        }
        let scope_options = projection.filter(|_| show_edge && !grid)
            .and_then(|projection| self.alphabet_scope_options(projection, rail.clone(), theme, cx));
        Some(index.children(scope_options).children(self.alphabet_feedback(&rail, theme, colors))
            .children(grid_panel).into_any_element())
    }

    fn alphabet_edge_hover(&self, rail: &Rc<Rail>, cx: &Context<Self>) -> AnyElement {
        let measured = rail.clone();
        let state = rail.clone();
        let owner = cx.weak_entity();
        canvas(move |bounds, _, _| measured.edge_bounds.set(Some(bounds)), move |_, _, window, _| {
            let rail = state.clone();
            let owner = owner.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture { return; }
                if rail.keeps_edge_open(event.position) {
                    if rail.dismiss.get().is_some() {
                        let fading = rail.fading.get();
                        rail.show_edge();
                        if fading { let _ = owner.update(cx, |_, cx| cx.notify()); }
                    }
                } else if rail.dismiss.get().is_none() && rail.gesture.get().is_none()
                    && rail.hover_letter.get().is_none() {
                    let _ = owner.update(cx, |_, cx| hide_edge_later(rail.clone(), window, cx));
                }
            });
        }).absolute().inset_0().size_full().into_any_element()
    }

    fn alphabet_feedback(&self, rail: &Rail, theme: &ThemeSnapshot, colors: RailColors) -> Option<AnyElement> {
        let (group, raw, flash_key) = rail.gesture.get().filter(|gesture| gesture.moved)
            .and_then(|gesture| Some((gesture.target?, gesture.raw?, gesture.target? as u64)))
            .or_else(|| rail.flash.get().filter(|_| rail.hover_letter.get().is_none())
                .map(|(group, seq)| (group, group, seq)))?;
        let bounds = rail.track_bounds.get()?;
        let row_y = bounds.top() + bounds.size.height * ((raw as f32 + 0.5) / GROUPS as f32);
        let scope = rail.landed.get().filter(|(key, _)| *key == group).map(|(_, scope)| scope);
        let indicator = div().relative().size(px(54.)).flex().flex_col().items_center().justify_center()
            .rounded(px(16.))
            .border_1().border_color(rgba(0xffffff38))
            .shadow(ui_style::elevation::shadows(theme, ui_style::elevation::Elevation::Floating))
            .bg(rgb(colors.selected))
            .text_color(rgb(colors.selected_label))
            .child(div().text_size(px(24.)).line_height(relative(1.05)).font_weight(FontWeight::BOLD)
                .child(alphabet_jump::label(group as u8)))
            .when_some(scope, |d, scope| {
                d.child(div().mt(px(2.)).flex().items_center().justify_center()
                    .child(ui_style::glyph(
                        if scope == Scope::Folders { ui_catalog::Glyph::Folder } else { ui_catalog::Glyph::Document },
                        10.,
                        colors.selected_label,
                    )))
            });
        let loupe: AnyElement = if rail.animate.get() {
            let duration = Duration::from_millis(u64::from(theme.animation_ms.min(110)));
            indicator
                .with_animation(
                    ("alphabet-loupe", flash_key),
                    Animation::new(duration),
                    |element, progress| {
                        let remaining = (1. - progress).powi(3);
                        element.opacity(1. - 0.55 * remaining).left(px(7. * remaining))
                    },
                )
                .into_any_element()
        } else {
            indicator.into_any_element()
        };
        Some(deferred(anchored().position_mode(AnchoredPositionMode::Window).anchor(Corner::TopRight)
            .position(point(bounds.left() - px(PANEL_GAP + 2.), row_y - px(27.)))
            .snap_to_window_with_margin(px(8.)).child(loupe)).with_priority(78).into_any_element())
    }

    fn letter_button(&self, projection: Projection, rail: &Rc<Rail>, group: usize, track_row: Option<f32>,
        colors: RailColors, focus: Option<FocusHandle>, theme: &ThemeSnapshot, frame: &semantic::Frame,
        cx: &mut Context<Self>) -> AnyElement {
        use fm_settings::localization::tr;
        use ui_style::color_math::ink_endpoint;
        let track = track_row.is_some();
        let enabled = rail.data(Scope::All)[group].is_some();
        let active = rail.gesture.get().filter(|gesture| gesture.moved).and_then(|d| d.target)
            .or_else(|| rail.landed.get().map(|(group, _)| group));
        let selected = active == Some(group);
        let pointer = rail.clone();
        let accessible = rail.clone();
        let hover = rail.clone();
        let measure = Rc::new(Cell::new(None));
        let capture = measure.clone();
        let letter = alphabet_jump::label(group as u8);
        let scope = rail.landed.get().filter(|(key, _)| *key == group).map(|(_, scope)| scope);
        let tile = ui_style::blend(theme.accent, theme.raised, 0.06);
        let label = if !enabled {
            colors.unavailable_label
        } else if track {
            colors.label
        } else {
            ink_endpoint(tile)
        };
        let (hover_fill, hover_label) = if track {
            (colors.hover, colors.hover_label)
        } else {
            (theme.selected, ink_endpoint(theme.selected))
        };
        let selected_label = colors.selected_label;
        let mut button = div().id(("alphabet-letter", group)).relative().flex_none()
            .w(px(if track { TRACK_WIDTH - 10. } else { TILE })).h(px(track_row.unwrap_or(TILE)))
            .flex().items_center().justify_center()
            .when(track, |d| d.rounded_full())
            .when(!track, |d| d.rounded(px(9.)))
            .text_size(px(if track { if selected { 12.5 } else { 11.5 } } else { 13. }))
            .font_weight(if enabled { FontWeight::BOLD } else { FontWeight::MEDIUM })
            .text_color(rgb(label))
            .when(!track && enabled && !selected, |d| d
                .border_1()
                .border_color(rgb(ui_style::blend(theme.border, theme.raised, 0.42)))
                .bg(rgb(tile)))
            .when(enabled, |d| d.cursor_pointer())
            .when(enabled && !selected, |d| d.hover(move |d| d.bg(rgb(hover_fill)).text_color(rgb(hover_label))))
            .when(selected, |d| d.bg(rgb(colors.selected)).text_color(rgb(selected_label))
                .shadow(vec![ui_style::elevation::control(theme)]))
            .child(letter.clone())
            .when_some(scope, |d, scope| {
                if track {
                    d.child(div().absolute().right(px(3.)).bottom(px(2.)).size(px(4.)).rounded_full()
                        .bg(rgb(if selected { selected_label } else { theme.accent })))
                } else {
                    d.child(div().absolute().right(px(3.)).bottom(px(2.))
                        .child(ui_style::glyph(
                            if scope == Scope::Folders { ui_catalog::Glyph::Folder } else { ui_catalog::Glyph::Document },
                            9., if selected { selected_label } else { theme.accent },
                        )))
                }
            })
            .child(canvas(move |bounds, _, _| capture.set(Some(bounds)), |_, _, _, _| {})
                .absolute().inset_0().size_full())
            .when(track, |d| d.on_hover(cx.listener(move |_, over: &bool, window, cx| {
                if *over && enabled && hover.gesture.get().is_none() {
                    if let (Some((active, letter)), Some(menu)) =
                        (hover.hover_letter.get(), hover.scope_bounds.get())
                        && active != group && scope_passage(window.mouse_position(), letter, menu)
                    {
                        return;
                    }
                    if let Some(bounds) = measure.get() {
                        if hover.hover_letter.replace(Some((group, bounds))) != Some((group, bounds)) {
                            hover.scope_bounds.set(None);
                            hover.scope_dismiss.set(None);
                            hover.show_edge();
                            cx.notify();
                        }
                    }
                }
            })));
        if track {
            button = button.on_mouse_down(MouseButton::Left, cx.listener(move |_, event: &MouseDownEvent, window, cx| {
                if let Some(focus) = &focus { window.focus(focus); }
                pointer.show_edge();
                pointer.gesture.set(Some(Scrub { start: event.position, moved: false, raw: Some(group), target: enabled.then_some(group) }));
                cx.stop_propagation();
            }));
        } else {
            button = button.on_click(cx.listener(move |host, event: &ClickEvent, _, cx| {
                if enabled && !event.is_keyboard() { host.activate_letter(projection, &pointer, group, true, cx); }
                cx.stop_propagation();
            }));
        }
        let name = if group + 1 == GROUPS { tr("数字和其他字符").to_owned() } else { letter };
        let route = enabled.then(|| semantic::Route::Button {
            key: "alphabet-index",
            run: Rc::new(move |host, cx| host.activate_letter(projection, &accessible, group, true, cx)),
        });
        semantic::element(button, LETTER_NODE + group as u64, 1,
            fm_platform_windows::accessibility::Role::Button, name, route, None, frame)
            .disabled(!enabled).selected(selected).into_any_element()
    }

    fn render_alphabet_track(&self, projection: Projection, rail: Rc<Rail>, height: f32,
        docked: bool, colors: RailColors, theme: &ThemeSnapshot, focus: FocusHandle, frame: &semantic::Frame,
        cx: &mut Context<Self>) -> AnyElement {
        let drag_host = cx.weak_entity();
        let drag_state = rail.clone();
        let measured = rail.clone();
        let capture = canvas(move |bounds, _, _| { measured.track_bounds.set(Some(bounds)); bounds }, move |bounds, _, window, _| {
            let weak = drag_host.clone();
            let state = drag_state.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture || state.gesture.get().is_none() { return; }
                let _ = weak.update(cx, |host, cx| {
                    if event.pressed_button != Some(MouseButton::Left) {
                        state.gesture.set(None);
                        hide_edge_later(state.clone(), window, cx);
                        cx.notify();
                    } else {
                        let visible = state.scroll.bounds();
                        let bottom = (visible.bottom() - px(0.1)).max(visible.top());
                        let position = point(event.position.x, event.position.y.clamp(visible.top(), bottom));
                        host.alphabet_scrub_to(projection, &state, position, bounds, cx);
                    }
                });
                cx.stop_propagation();
            });
            let weak = drag_host.clone();
            let state = drag_state.clone();
            window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture || event.button != MouseButton::Left { return; }
                let Some(gesture) = state.gesture.take() else { return; };
                let _ = weak.update(cx, |host, cx| {
                    if let Some(group) = gesture.target {
                        host.activate_letter(projection, &state, group, !gesture.moved, cx);
                    }
                    if !state.scroll.bounds().contains(&event.position) {
                        hide_edge_later(state.clone(), window, cx);
                    }
                    cx.notify();
                });
                cx.stop_propagation();
            });
        }).absolute().inset_0().size_full();
        let availability = rail.available.get();
        let layout = track_layout(height, !matches!(availability, Availability::Ready(_)));
        let row_height = layout.row_height;
        let letters = div().id("alphabet-track-content").relative().flex_none().flex().flex_col().items_center()
            .h(px(row_height * GROUPS as f32)).w_full()
            .children((0..GROUPS).map(|group| self.letter_button(projection, &rail, group,
                Some(row_height), colors, Some(focus.clone()), theme, frame, cx)))
            .child(capture);
        let status = match availability {
            Availability::Ready(_) => None,
            Availability::Loading => Some(div().flex().items_center().justify_center().h(px(row_height))
                .text_color(rgb(colors.label)).child("…").into_any_element()),
            Availability::Retry => {
                let retry = rail.clone();
                let hint = theme.clone();
                Some(div().id("alphabet-track-retry").h(px(row_height)).flex().items_center().justify_center()
                    .cursor_pointer().rounded(px(7.)).hover(move |d| d.bg(rgb(colors.hover)))
                    .child(ui_style::glyph(ui_catalog::Glyph::Refresh, 13., colors.hover_label))
                    .tooltip(move |_, cx| cx.new(|_| ui_style::Hint {
                        text: fm_settings::localization::tr("重新读取字母索引").into(), theme: hint.clone(),
                    }).into())
                    .on_click(cx.listener(move |host, _, _, cx| {
                        host.read_alphabet_positions(projection, retry.clone(), cx);
                        cx.stop_propagation();
                        cx.notify();
                    })).into_any_element())
            }
        };
        let track_height = layout.height;
        let pill_radius = (TRACK_WIDTH / 2.).min(18.);
        let scroll_hover = rail.clone();
        let track = div().id("alphabet-track").relative().flex_none().occlude()
            .flex().flex_col().justify_center().p(px(TRACK_PADDING))
            .h(px(track_height)).min_h_0().overflow_hidden()
            .when(docked, |d| d.w_full()
                .when(ui_style::color_math::dark_surface(colors.surface), |d| {
                    d.w(px(TRACK_WIDTH - 4.)).rounded(px(pill_radius)).bg(rgb(colors.surface))
                }))
            .when(!docked, |d| d.w(px(TRACK_WIDTH)).rounded(px(pill_radius))
                .border_1().border_color(rgb(ui_style::blend(colors.border, colors.surface, 0.72)))
                .bg(floating_rail_background(theme, colors.surface))
                .shadow(ui_style::elevation::shadows(theme, ui_style::elevation::Elevation::Floating)))
            .on_scroll_wheel(cx.listener(move |_, _: &ScrollWheelEvent, _, cx| {
                if scroll_hover.hover_letter.get().is_some() {
                    scroll_hover.clear_scope();
                    cx.notify();
                }
            }))
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .children(status.map(|status| div().flex_none().child(status)))
            .child(div().id("alphabet-track-scroll").w_full().h(px(layout.scroll_height)).flex_none()
                .overflow_y_scroll().track_scroll(&rail.scroll).child(letters));
        if docked {
            track.into_any_element()
        } else if rail.fading.get() {
            track.with_animation("alphabet-track-dismiss", Animation::new(Duration::from_millis(115)),
                |d, value| {
                    let eased = 1. - (1. - value).powi(3);
                    d.opacity(1. - eased).left(px(5. * eased))
                }).into_any_element()
        } else if rail.animate.get() && rail.mode.get() == AlphabetDisplay::Automatic {
            let start_height = CAPSULE_HEIGHT.min(track_height);
            let duration = Duration::from_millis(u64::from(theme.animation_ms.min(155)));
            // The overlay centers the changing frame. The full-height track stays
            // aligned behind the clip as the frame grows in both directions.
            track.with_animation(("alphabet-track-expand", rail.motion.get()),
                Animation::new(duration).with_easing(|t| 1. - (1. - t).powi(3)),
                move |d, value| d.opacity(0.68 + 0.32 * value)
                    .left(px(4. * (1. - value)))
                    .h(px(start_height + (track_height - start_height) * value))
                    .w(px(CAPSULE_WIDTH + (TRACK_WIDTH - CAPSULE_WIDTH) * value))
                    .rounded(px(CAPSULE_WIDTH / 2. + (pill_radius - CAPSULE_WIDTH / 2.) * value)))
                .into_any_element()
        } else {
            track.into_any_element()
        }
    }

    fn alphabet_panel_dismiss(&self, rail: &Rc<Rail>, cx: &Context<Self>) -> AnyElement {
        let state = rail.clone();
        let weak = cx.weak_entity();
        canvas(|bounds, _, _| bounds, move |bounds, _, window, _| {
            let weak = weak.clone();
            let state = state.clone();
            window.on_mouse_event(move |event: &MouseDownEvent, phase, _, cx| {
                if phase != DispatchPhase::Capture || !state.grid_open.get() || bounds.contains(&event.position)
                    || state.toolbar_bounds.get().is_some_and(|button| button.contains(&event.position))
                    || state.hover_letter.get().is_some() && state.scope_bounds.get().is_some_and(|scope| scope.contains(&event.position)) { return; }
                state.close();
                let _ = weak.update(cx, |_, cx| cx.notify());
            });
        }).absolute().inset_0().size_full().into_any_element()
    }

    fn render_alphabet_sort_hint(&self, rail: &Rc<Rail>, width: f32, floating: u32,
        theme: &ThemeSnapshot, frame: &semantic::Frame, cx: &mut Context<Self>) -> AnyElement {
        use fm_settings::localization::tr;
        let needs_name = !self.alphabet_name_sorted();
        let message = if needs_name { tr("alphabet.name_sort_required") } else { tr("读取字母索引…") };
        let mut panel = div().id("alphabet-sort-hint").relative().w(px((width - 16.).clamp(1., 214.)))
            .flex().flex_col().gap_2().p(px(10.)).occlude()
            .rounded(px(ui_style::CornerRadii::new(theme).surface.max(10.)))
            .border_1().border_color(rgb(ui_style::blend(theme.border, floating, 0.70)))
            .bg(floating_rail_background(theme, floating))
            .shadow(ui_style::elevation::shadows(theme, ui_style::elevation::Elevation::Popover))
            .child(div().text_size(px(12.)).text_color(rgb(ui_style::color_math::ink_endpoint(floating))).child(message));
        if needs_name {
            let label = tr("alphabet.use_name_sort");
            let id = LETTER_NODE - 3;
            let focus = self.semantic_focus(id, cx).tab_stop(true);
            let button = div().id("alphabet-name-sort").h(px(28.)).px_2().flex().justify_center().items_center()
                .rounded(px(ui_style::CornerRadii::new(theme).control)).bg(rgb(theme.selected))
                .text_size(px(12.)).text_color(rgb(theme.accent)).cursor_pointer().track_focus(&focus)
                .hover(|button| button.bg(rgb(theme.hover))).child(label)
                .on_click(cx.listener(|host, event: &ClickEvent, _, cx| {
                    if !event.is_keyboard() { host.choose_directory_sort(SortKey::Name, cx); }
                    cx.stop_propagation();
                }));
            panel = panel.child(semantic::element(button, id, 1,
                fm_platform_windows::accessibility::Role::Button, label,
                Some(semantic::Route::Button { key: "alphabet-name-sort",
                    run: Rc::new(|host, cx| host.choose_directory_sort(SortKey::Name, cx)) }),
                Some(focus), frame));
        }
        ui_style::appear_menu("alphabet-sort-hint", panel.child(self.alphabet_panel_dismiss(rail, cx)), theme, false)
    }

    fn render_alphabet_grid(&self, projection: Projection, rail: Rc<Rail>, width: f32,
        height: f32, floating: u32, theme: &ThemeSnapshot, frame: &semantic::Frame,
        cx: &mut Context<Self>) -> AnyElement {
        use fm_settings::localization::tr;
        let columns = (((width - 32.) / (TILE + TILE_GAP)).floor() as usize).clamp(1, 5);
        let panel_width = columns as f32 * (TILE + TILE_GAP) + 15.;
        let colors = RailColors::new(theme, floating);
        let keys = div().id("alphabet-grid-letters").flex().flex_col().items_center()
            .gap(px(TILE_GAP)).max_h(px((height - 65.).max(TILE))).overflow_y_scroll()
            .children((0..GROUPS).step_by(columns).map(|first| {
                div().flex().flex_none().gap(px(TILE_GAP)).children((first..(first + columns).min(GROUPS)).map(|group|
                    self.letter_button(projection, &rail, group, None, colors, None, theme, frame, cx)))
            }));
        let dismiss = self.alphabet_panel_dismiss(&rail, cx);
        let header = match rail.available.get() {
            Availability::Loading => div().child(tr("读取字母索引…")).into_any_element(),
            Availability::Retry => div().id("alphabet-retry").cursor_pointer().child(tr("重新读取字母索引"))
                .on_click(cx.listener(move |host, _, _, cx| {
                    host.read_alphabet_positions(projection, rail.clone(), cx);
                    cx.notify();
                })).into_any_element(),
            Availability::Ready(_) => div().child(tr("字母定位")).font_weight(FontWeight::SEMIBOLD).into_any_element(),
        };
        let panel = div().id("alphabet-grid").relative().w(px(panel_width)).flex_none().flex().flex_col()
            .p(px(9.)).gap(px(6.)).occlude()
            .rounded(px(ui_style::CornerRadii::new(theme).surface.max(12.)))
            .border_1().border_color(rgb(ui_style::blend(theme.border, floating, 0.70)))
            .bg(floating_rail_background(theme, floating))
            .shadow(ui_style::elevation::shadows(theme, ui_style::elevation::Elevation::Floating))
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(div().min_h(px(26.)).pb(px(3.)).border_b_1()
                .border_color(rgb(ui_style::blend(theme.border, floating, 0.45)))
                .flex().items_center().justify_center().text_size(px(12.))
                .text_color(rgb(colors.label)).child(header))
            .child(keys).child(dismiss);
        ui_style::appear_menu("alphabet-grid-reveal", panel, theme, false)
    }
}

pub(crate) fn toolbar_face(item: &fm_settings::toolbar_layout::Item, theme: &ThemeSnapshot,
    selected: bool, enabled: bool) -> Stateful<Div> {
    use ui_style::color_math::ink_endpoint;
    let caption = item.text_visible().then(|| item.display_text(fm_settings::localization::tr("字母定位")).to_owned());
    let hover_ink = ui_style::ink(theme, ui_style::SurfaceRole::ControlHover);
    div().id(TOOLBAR_KEY).min_w(px(TOOLBAR_WIDTH)).h(px(chrome_ui::metrics(theme).control_height))
        .px(px(6.)).gap(px(5.)).flex_none().flex().justify_center().items_center()
        .rounded(px(ui_style::CornerRadii::new(theme).control))
        .text_size(px(11.)).font_weight(FontWeight::BOLD)
        .text_color(rgb(if enabled { ink_endpoint(theme.panel) } else { theme.muted }))
        .when(enabled, |d| d.cursor_pointer())
        .when(enabled && !selected, |d| d.hover(|d| d.bg(ui_style::surface(theme, hover_ink))
            .text_color(rgb(ink_endpoint(hover_ink)))))
        .when(selected, |d| d.bg(rgb(theme.selected)).text_color(rgb(ink_endpoint(theme.selected))))
        .when(item.icon_visible(), |d| d.child("A–Z"))
        .when_some(caption, |d, caption| d.child(caption))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rail_colors_follow_the_list_surface_and_keep_letter_contrast() {
        use fm_contracts::Skin;
        use ui_style::color_math::contrast;
        for skin in [Skin::Light, Skin::Dark, Skin::Forest] {
            let mut theme = ThemeSnapshot::new(skin, 0);
            for custom in [false, true] {
                if custom {
                    theme.panel = 0x79545c;
                    theme.muted = theme.panel;
                    theme.accent = theme.panel;
                }
                for surface in [theme.panel, ui_style::ink(&theme, ui_style::SurfaceRole::Floating)] {
                    let colors = RailColors::new(&theme, surface);
                    assert_eq!(colors.surface, surface);
                    assert!(contrast(colors.label, colors.surface) >= 4.5);
                    assert!([0, 0xffffff].contains(&colors.label));
                    assert_ne!(colors.unavailable_label, colors.label);
                    assert!(contrast(colors.unavailable_label, colors.surface) >= 3.5);
                    assert!([0, 0xffffff].contains(&colors.hover_label));
                    assert!([0, 0xffffff].contains(&colors.selected_label));
                    assert!(contrast(colors.hover_label, colors.hover) >= 4.5);
                    assert!(contrast(colors.selected, colors.surface) >= 3.0);
                    assert!(contrast(colors.selected_label, colors.selected) >= 4.5);
                }
            }
        }
    }

    #[test]
    fn scrubbing_skips_empty_sections_in_both_directions() {
        let mut positions = [None; GROUPS];
        positions[2] = Some(3);
        positions[5] = Some(7);
        assert_eq!(scrub_target(&positions, 3, Some(2), Some(2)), Some(5));
        assert_eq!(scrub_target(&positions, 4, Some(5), Some(5)), Some(2));
        assert_eq!(scrub_target(&positions, 6, Some(5), Some(5)), Some(5));
        assert_eq!(scrub_target(&positions, 3, None, None), None);
    }

    #[test]
    fn scope_passage_covers_a_diagonal_move_between_letter_and_menu() {
        let letter = Bounds::new(point(px(200.), px(200.)), size(px(32.), px(20.)));
        let menu = Bounds::new(point(px(86.), px(176.)), size(px(112.), px(72.)));
        assert!(scope_passage(point(px(205.), px(209.)), letter, menu));
        assert!(scope_passage(point(px(199.), px(224.)), letter, menu));
        assert!(scope_passage(point(px(165.), px(230.)), letter, menu));
        assert!(!scope_passage(point(px(195.), px(260.)), letter, menu));
    }

    #[test]
    fn hover_lane_stays_open_above_and_below_letters_and_after_scope_closes() {
        let rail = Rail::default();
        rail.edge_bounds.set(Some(Bounds::new(point(px(200.), px(10.)), size(px(42.), px(600.)))));
        let top = point(px(242.), px(16.));
        let bottom = point(px(245.), px(603.));
        let inactive_letter = point(px(208.), px(295.));
        let scope = point(px(165.), px(230.));
        rail.hover_letter.set(Some((4, Bounds::new(point(px(200.), px(200.)), size(px(32.), px(20.))))));
        rail.scope_bounds.set(Some(Bounds::new(point(px(86.), px(176.)), size(px(112.), px(72.)))));
        assert!(rail.keeps_edge_open(scope));
        rail.clear_scope();
        for pointer in [top, bottom, inactive_letter] {
            assert!(rail.keeps_edge_open(pointer));
        }
        assert!(!rail.keeps_edge_open(scope));
        assert!(!rail.keeps_edge_open(point(px(210.), px(2.))));
    }

    #[test]
    fn track_fits_all_sections_at_default_window_height() {
        for has_status in [false, true] {
            // The 700px window leaves about 472px inside the file list.
            let layout = track_layout(472., has_status);
            assert_eq!(layout.scroll_height, layout.row_height * GROUPS as f32);
            assert!(layout.height <= 472. - TRACK_VERTICAL_GUTTER);
        }
        assert_eq!(track_layout(650., false).row_height, TRACK_MAX_ROW);
    }

    #[test]
    fn very_short_views_scroll_without_squeezing_letters_further() {
        for has_status in [false, true] {
            let layout = track_layout(330., has_status);
            assert_eq!(layout.row_height, TRACK_MIN_ROW);
            assert!(layout.scroll_height < layout.row_height * GROUPS as f32);
            assert!(layout.height <= 330. - TRACK_VERTICAL_GUTTER);
        }
    }

    #[test]
    fn vertical_positions_clamp_to_valid_letters() {
        let bounds = Bounds::new(point(px(30.), px(24.)), size(px(23.), px(270.)));
        assert_eq!(hit_group(px(0.), bounds), Some(0));
        assert_eq!(hit_group(px(37.), bounds), Some(1));
        assert_eq!(hit_group(px(294.), bounds), Some(26));
    }
}

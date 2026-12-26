use super::*;

mod overview;
use crate::{chrome_ui, columns::{format_count_commas, format_size}, ui_catalog::Glyph, ui_icons, ui_style};
use std::sync::atomic::Ordering;

#[derive(Clone, Copy)]
enum Act {
    Up,
    Root,
    Scan,
    Stop { card: bool },
    Service,
    Filter,
    Mode(Mode),
    Sizes(bool),
    Summary,
    Locate,
    Collect,
    Preview,
    Recycle,
    MoreMenu,
    Panel,
    Switcher,
    OpenHub,
    Reset,
    ClearSelection,
}

fn target_hint(t: &ThemeSnapshot) -> Div {
    div()
        .flex_none()
        .whitespace_nowrap()
        .text_size(px(t.details_font_size))
        .text_color(rgb(ui_style::color_math::readable(t.accent, t.panel, 4.5)))
        .child(tr("切换"))
}

pub(super) fn tint(i: usize, t: &ThemeSnapshot) -> u32 {
    let light = ui_style::color_math::light_surface(t.panel);
    let accent = if light {
        t.accent
    } else {
        ui_style::color_math::readable(t.accent, t.panel, 3.6)
    };
    let blue_accent = (t.accent & 0xff) > ((t.accent >> 8) & 0xff).saturating_add(16);
    let second = if blue_accent {
        if light { 0x10b981 } else { 0x34d399 }
    } else if light {
        0x3b82f6
    } else {
        0x60a5fa
    };
    let palette = if light {
        [
            accent, second, 0x8b5cf6, 0xf59e0b, 0xec4899, 0x0ea5e9, 0x22c55e, 0x64748b,
            0xff7043, 0x5367db, 0xc88822, 0xb649cc,
        ]
    } else {
        [
            accent, second, 0xa78bfa, 0xfbbf24, 0xf472b6, 0x38bdf8, 0x4ade80, 0x94a3b8,
            0xff976e, 0x8497ff, 0xe7a948, 0xdd79ea,
        ]
    };
    palette[i % palette.len()]
}

pub(super) fn percent(value: u64, total: u64) -> String {
    if total == 0 {
        return "—".into();
    }
    let p = value as f64 * 100. / total as f64;
    if value > 0 && p < 0.05 {
        "<0.1%".into()
    } else {
        format!("{p:.1}%")
    }
}

fn drive_letter(path: &std::path::Path) -> Option<char> {
    if path.parent().is_some() {
        return None;
    }
    let text = path.to_string_lossy();
    let mut chars = text.chars();
    let letter = chars.next().filter(|c| c.is_ascii_alphabetic())?;
    (chars.next() == Some(':')).then(|| letter.to_ascii_uppercase())
}

fn root_label(path: &std::path::Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

fn item_icon(
    tree: &Tree,
    node: Option<u32>,
    kind: Option<&str>,
    side: f32,
    color: u32,
    surface: u32,
) -> AnyElement {
    if let Some(id) = node {
        let name = tree.label(id);
        return ui_icons::file_icon(&name, tree.get(id).folder(), side).into_any_element();
    }
    if let Some(ext) = kind {
        let suffix = ext.trim_start_matches('.');
        if !suffix.is_empty() && fm_preview::thumbnails::bundled_file_kind(suffix) != "generic" {
            return ui_icons::bundled_file_icon(&format!("item.{suffix}"), false, side)
                .into_any_element();
        }
    }
    div()
        .size(px(side))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .child(ui_style::glyph(
            Glyph::Tag,
            (side * 0.84).max(13.),
            ui_style::color_math::readable(color, surface, 3.0),
        ))
        .into_any_element()
}

fn row_height(scope: &Scope, t: &ThemeSnapshot) -> f32 {
    if scope.path_rows() {
        (t.font_size * 1.45 + t.details_font_size * 1.35 + 16.).max(46.)
    } else {
        (t.font_size * 1.55 + 14.).max(34.)
    }
}

fn strip() -> Div {
    div().flex().items_center().min_w_0().gap(px(5.))
}

fn edge(t: &ThemeSnapshot) -> Div {
    div()
        .bg(ui_style::card_surface(t, t.panel))
        .border_1()
        .border_color(rgba((t.border << 8) | 0x66))
        .rounded(px(ui_style::CornerRadii::new(t).surface))
        .min_w_0()
        .min_h_0()
        .overflow_hidden()
}

fn elided(text: String, t: &ThemeSnapshot, size: f32, tooltip: bool) -> Div {
    elided_hit(text, t, size, tooltip, None, false)
}

fn elided_hit(text: String, t: &ThemeSnapshot, size: f32, tooltip: bool, hit: Option<crate::item_interaction::NameHit>, keep_prefix: bool) -> Div {
    use crate::ui_elided_label::{Elide, label};
    let len = text.len();
    let inner = label(text, size, if keep_prefix { Elide::Tail } else { Elide::Middle });
    let inner = if let Some(h) = hit { inner.with_name_hit(h, len) } else { inner };
    div().min_w_0().overflow_hidden().child(if tooltip {
        inner.with_clipped_tooltip(Some(t))
    } else {
        inner
    })
}

fn pos(r: view::Rect) -> Div {
    div()
        .absolute()
        .left(relative(r.x))
        .top(relative(r.y))
        .w(relative(r.w))
        .h(relative(r.h))
        .overflow_hidden()
}

fn approx_text_width(text: &str, font_size: f32) -> f32 {
    text.chars()
        .map(|c| {
            if c.is_ascii() {
                font_size * 0.56
            } else {
                font_size * 1.02
            }
        })
        .sum()
}

// The elider uses a 1.5em line. Reserve the border and minimal padding,
// never drop a label simply because the complete filename would not fit.
pub(super) fn fits_tile_name(w: f32, h: f32, font: f32) -> bool {
    w >= font * 2.1 + 4. && h >= (font * 1.5).ceil() + 2.
}

pub(super) fn tile_detail(bytes: u64, total: u64, room: f32, font: f32) -> Option<String> {
    if room < font * 2. { return None; }
    let amount = format_size(bytes);
    let fits = |text: &str| approx_text_width(text, font) + font * 0.5 <= room;
    if fits(&amount) {
        if room >= font * 7. {
            let both = format!("{amount} · {}", percent(bytes, total));
            if fits(&both) { return Some(both); }
        }
        return Some(amount);
    }
    let pct = percent(bytes, total);
    fits(&pct).then_some(pct)
}

// A shared radius keeps focus rings, hover and the painted card aligned.
// Tiny cells scale down so adjacent boundaries remain easy to distinguish.
fn map_radius(t: &ThemeSnapshot, gap: u8, w: f32, h: f32) -> f32 {
    if gap == 0 { return 0.; }
    (gap as f32 + 3.).min(ui_style::CornerRadii::new(t).control.max(6.)).min(w.min(h) * 0.14)
}

struct BlockGeometry<'a> {
    cells: Vec<AnyElement>,
    map_w: f32,
    map_h: f32,
    hover_rect: &'a mut Option<motion::Rect>,
    selected_rect: &'a mut Option<motion::Rect>,
}

impl Analyzer {
    fn act(&mut self, a: Act, _w: &mut Window, cx: &mut Context<Self>) {
        match a {
            Act::Panel => {
                self.switcher_open = false;
                self.settings_open = !self.settings_open;
                if self.settings_open {
                    self.menu_entry.begin();
                }
                cx.notify()
            }
            Act::Switcher => {
                self.settings_open = false;
                self.switcher_open = !self.switcher_open;
                if self.switcher_open {
                    self.switcher_entry.begin();
                    if self.drives.is_empty() && !self.drives_loading {
                        self.refresh_drives(cx);
                    }
                }
                cx.notify()
            }
            Act::OpenHub => self.open_picker_hub(cx),
            Act::Reset => self.use_layout(Layout::default(), cx),
            Act::Stop { .. } => self.stop_scan(cx),
            Act::Service => {
                #[cfg(feature = "native-search-default")]
                self.request_service(cx);
            }
            Act::Scan => {
                self.settings_open = false;
                self.motion.borrow_mut().snap();
                self.start(cx)
            }
            Act::Filter => self.toggle_filter(!self.filter_open, _w, cx),
            Act::Up => self.up(cx),
            Act::Root => {
                self.settings_open = false;
                // Keep the active filter in sync with the visible input,
                // just as Up, breadcrumbs and history navigation do.
                self.query(Scope {
                    filter: self.scope.filter.clone(),
                    ..Scope::root(self.scope.disk)
                }, cx)
            }
            Act::Sizes(disk) => self.query(
                Scope {
                    disk,
                    ..self.scope.clone()
                },
                cx,
            ),
            Act::Mode(mode) => self.query(
                Scope {
                    mode,
                    extension: None,
                    ..self.scope.clone()
                },
                cx,
            ),
            Act::Summary => {
                self.settings_open = false;
                self.copy(true, cx)
            }
            Act::Locate => self.submit(false, cx),
            Act::Collect => self.submit(true, cx),
            Act::Preview => {
                let id = self.target();
                if self.tree.as_ref().is_some_and(|t| !t.get(id).folder()) {
                    self.invoke_file_action(id, FileAction::Preview, cx);
                }
            }
            Act::Recycle => {
                let id = self.target();
                self.invoke_file_action(id, FileAction::Recycle, cx);
            }
            Act::MoreMenu => {
                let id = self.target();
                let anchor = self
                    .more_anchor
                    .get()
                    .map(|b| point(b.left(), b.top() - px(4.)))
                    .unwrap_or_else(|| point(px(320.), px(420.)));
                self.open_item_menu(id, anchor, _w, cx);
            }
            Act::ClearSelection => {
                self.selected = None;
                self.nested = None;
                self.motion.borrow_mut().clear_targets();
                cx.notify()
            }
        }
    }

    fn actionable(&self) -> bool {
        self.rows.is_some()
            && !self
                .selected
                .is_some_and(|i| self.rows.as_ref().is_some_and(|rows| rows.kind(i).is_some()))
    }

    fn tool(
        &self,
        a: Act,
        show: bool,
        primary: bool,
        t: &ThemeSnapshot,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        use Act::*;
        let ready = self.rows.is_some();
        let actionable = self.actionable();
        let (id, key, hint_extra, icon, on, enabled) = match a {
            Panel => (
                "space-config",
                "图表布局",
                "",
                Glyph::Settings,
                self.settings_open,
                self.tree.is_some(),
            ),
            Switcher => (
                "space-target-switch",
                "space.switch_target",
                "",
                Glyph::ChevronDown,
                self.switcher_open,
                true,
            ),
            OpenHub => (
                "space-open-hub",
                "space.back_to_hub",
                "",
                Glyph::DesktopPc,
                false,
                true,
            ),
            Reset => (
                "space-reset",
                "重置",
                " (Ctrl+0)",
                Glyph::Undo,
                false,
                self.layout != Layout::default(),
            ),
            Root => (
                "space-root",
                "回到起点",
                "",
                Glyph::Up,
                false,
                self.tree.is_some() && (self.scope.dir != 0 || self.scope.extension.is_some()),
            ),
            Up => (
                "space-up",
                "上一级",
                " (Backspace)",
                Glyph::Up,
                false,
                self.tree.as_ref().and_then(|tree| self.scope.up(tree)).is_some(),
            ),
            Service => (
                "space-ntfs-service",
                if self.service_pending {"space.service_pending"} else {self.progress.service_action().unwrap_or("space.ntfs_enable")},
                "", Glyph::Settings, false, !self.service_pending,
            ),
            Stop { card } => (
                if card { "space-stop-card" } else { "space-stop" },
                "取消", " (Esc)", Glyph::Close, false, self.scanning(),
            ),
            Scan => ("space-rescan", "重新扫描", " (F5)", Glyph::Refresh, false, true),
            Filter => (
                "space-filter",
                "筛选",
                " (Ctrl+F)",
                Glyph::Search,
                self.filter_open || !self.scope.filter.is_empty(),
                self.tree.is_some(),
            ),
            Mode(view::Mode::Folders) => (
                "space-folders",
                "按目录",
                "",
                Glyph::Folder,
                self.scope.mode == view::Mode::Folders,
                true,
            ),
            Mode(view::Mode::Types) => (
                "space-types",
                "按类型",
                "",
                Glyph::Tag,
                self.scope.mode == view::Mode::Types,
                true,
            ),
            Mode(view::Mode::Largest) => (
                "space-large",
                "大文件",
                "",
                Glyph::SortDescending,
                self.scope.mode == view::Mode::Largest,
                true,
            ),
            Sizes(true) => ("space-disk", "磁盘占用", "", Glyph::SpaceMap, self.scope.disk, true),
            Sizes(false) => ("space-logical", "文件大小", "", Glyph::Document, !self.scope.disk, true),
            Summary => ("space-summary", "复制统计", "", Glyph::Copy, false, ready),
            Locate => ("space-find", "在文件夹中定位", " (Enter)", Glyph::Folder, false, actionable),
            Collect => ("space-collect", "加入收纳", "", Glyph::Add, false, actionable),
            Preview => (
                "space-preview",
                "预览",
                " (Space)",
                Glyph::Preview,
                false,
                actionable
                    && self
                        .tree
                        .as_ref()
                        .is_some_and(|tree| !tree.get(self.target()).folder()),
            ),
            Recycle => (
                "space-recycle",
                "移入回收站",
                " (Delete)",
                Glyph::Recycle,
                false,
                actionable
                    && self
                        .tree
                        .as_ref()
                        .is_some_and(|tree| tree.path(self.target()).parent().is_some()),
            ),
            MoreMenu => ("space-more", "更多", "", Glyph::More, false, actionable),
            ClearSelection => (
                "space-clear-selection",
                "关闭",
                " (Esc)",
                Glyph::Close,
                false,
                self.selected.is_some(),
            ),
        };
        let label = tr(key);
        let tip = if hint_extra.is_empty() {
            label.to_owned()
        } else {
            format!("{label}{hint_extra}")
        };
        let theme = t.clone();
        let emphasize = primary && enabled;
        let h = (t.font_size + 15.).clamp(28., 38.);
        let accent_fill = ui_style::blend(t.accent, t.panel, 0.14);
        let accent_ink = ui_style::color_math::readable(t.accent, accent_fill, 4.5);
        chrome_ui::action_with_pending_tooltip(
            id,
            label,
            icon.into(),
            show,
            enabled,
            on || emphasize,
            false,
            false,
            false,
            t,
        )
        .h(px(h))
        .line_height(px(h))
        .text_size(px(t.details_font_size.max(12.)))
        .when(emphasize, |d| {
            d.bg(rgb(accent_fill))
                .border_1()
                .border_color(rgba((t.accent << 8) | 0x52))
                .text_color(rgb(accent_ink))
                .font_weight(FontWeight::MEDIUM)
        })
        .tooltip(move |_, cx| {
            cx.new(|_| ui_style::Hint {
                text: tip.clone(),
                theme: theme.clone(),
            })
            .into()
        })
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .when(enabled, |d| d.on_click(cx.listener(move |s, _, w, cx| s.act(a, w, cx))))
    }

    fn hover_item(&mut self, i: usize, over: bool, cx: &mut Context<Self>) {
        if self.drag.is_some() {
            return;
        }
        self.peek = None;
        if !over && self.hovered != Some(i) {
            return;
        }
        let next = over.then_some(i);
        if next != self.hovered {
            self.hovered = next;
            cx.notify()
        }
    }

    fn hot(&self, i: usize) -> bool {
        self.hovered == Some(i)
    }

    fn list(&self, n: usize, width: f32, t: &ThemeSnapshot, cx: &mut Context<Self>) -> Div {
        let epoch = self.epoch;
        let show_shares = width >= t.font_size * 22.5;
        let folders = !self.scope.path_rows();
        let file_only = folders && self.tree.as_ref().is_some_and(|tree| tree.counts(self.scope.dir).folders == 0);
        let show_files = folders && !file_only && width >= t.font_size * 26.;
        let show_dirs = folders && !file_only && width >= t.font_size * 32.;
        // At the narrow end of a drag, spend the width on the part that
        // distinguishes numbered files. The type is already in the filter.
        let tight = width < t.font_size * 16.;
        let dense = self.rows.as_ref().is_some_and(|r| !r.overview.is_empty());
        let physical = self.tree.as_ref().is_some_and(|tree| tree.physical);
        let both_sizes = folders && physical && width >= t.font_size * 39.;
        let wide_bars = !dense && width >= t.font_size * if folders { 49. } else { 30. };
        let count_w = (t.details_font_size * 5.4)
            .max(approx_text_width(tr("文件夹数"), t.details_font_size) + 4.).max(58.);
        let disk = physical && self.scope.disk;
        let other_label = if disk { "文件大小" } else { "磁盘占用" };
        let metric_label = tr(if disk { "磁盘占用" } else if both_sizes { "文件大小" } else { "大小" });
        let metric_width = approx_text_width(metric_label, t.details_font_size) + 20.;
        let size_w = (t.details_font_size * 5.8).max(62.)
            .max(if both_sizes {
                metric_width.max(approx_text_width(tr(other_label), t.details_font_size) + 6.)
            } else { 0. }).min((width * 0.32).max(52.));
        // The largest result is first. A short byte value needs much less
        // room than a decimal MB figure in a narrow pane.
        let tiny_sizes = self.rows.as_ref().zip(self.tree.as_ref()).is_some_and(|(rows, tree)| {
            rows.len() > 0 && rows.bytes(tree, &self.scope, 0) < 1024
        });
        let size_w = if tight && tiny_sizes {
            size_w.min((t.details_font_size * 3.75).max(46.))
        } else { size_w };
        let share_w = (t.details_font_size * 4.3).max(46.);
        let header_h = (t.details_font_size + 18.).max(30.);
        let gutter = 10.;
        let header_bg = ui_style::blend(t.sidebar, t.panel, 0.25);

        let header = div()
            .flex_none()
            .w_full()
            .h(px(header_h))
            .pl(px(12.))
            .pr(px(gutter + 5.))
            .bg(ui_style::surface(t, header_bg))
            .border_b_1()
            .border_color(rgba((t.border << 8) | 0x66))
            .flex()
            .items_center()
            .gap(px(6.))
            .text_color(rgb(t.muted))
            .text_size(px(t.details_font_size))
            .font_weight(FontWeight::MEDIUM)
            .child(div().flex_1().min_w_0().truncate().child(tr(
                if self.scope.mode == Mode::Types && self.scope.extension.is_none() {
                    "文件类型"
                } else {
                    "名称"
                },
            )))
            .child(
                div()
                    .w(px(size_w))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(3.))
                    .child(if size_w >= metric_width { metric_label } else { tr("大小") })
                    .child(ui_style::glyph(Glyph::Down, 11., t.muted)),
            )
            .when(both_sizes, |d| d.child(
                div().w(px(size_w)).flex_none().text_right().whitespace_nowrap().child(tr(other_label))
            ))
            .when(show_files, |d| d.child(
                div().w(px(count_w)).flex_none().text_right().whitespace_nowrap().child(tr("文件数"))
            ))
            .when(show_dirs, |d| d.child(
                div().w(px(count_w)).flex_none().text_right().whitespace_nowrap().child(tr("文件夹数"))
            ))
            .when(show_shares, |d| {
                d.child(
                    div()
                        .w(px(share_w))
                        .flex_none()
                        .text_right()
                        .whitespace_nowrap()
                        .child(tr("占比")),
                )
            });

        let rows = uniform_list(
            ("space-list", epoch),
            n,
            cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                let mut list = Vec::new();
                if epoch != s.epoch {
                    return list;
                }
                let (Some(tree), Some(rows)) = (&s.tree, &s.rows) else {
                    return list;
                };
                let t = s.theme.read(cx).clone();
                let light = ui_style::color_math::light_surface(t.panel);
                let tall = s.scope.path_rows();
                let row_h = row_height(&s.scope, &t);
                let icon_side = (t.font_size + 4.).clamp(16., 24.);
                let row_radius = ui_style::CornerRadii::new(&t).row.max(6.);

                for i in range.take_while(|&i| i < rows.len()) {
                    let id = rows.id(i);
                    let kind = rows.kind(i);
                    let bytes = rows.bytes(tree, &s.scope, i);
                    let color = tint(rows.color_index(tree, i), &t);
                    let selected = s.selected == Some(i);
                    let hovered = s.hot(i);
                    let fraction = if rows.total > 0 {
                        (bytes as f64 / rows.total as f64).clamp(0., 1.) as f32
                    } else {
                        0.
                    };
                    let row_surface_ink = if selected {
                        ui_style::ink(&t, ui_style::SurfaceRole::FileSelected)
                    } else if hovered {
                        ui_style::blend(color, t.panel, if light { 0.11 } else { 0.17 })
                    } else {
                        t.panel
                    };
                    let name = rows.name(tree, i);
                    let hit = crate::item_interaction::NameHit::default();
                    let mut title = div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        .justify_center()
                        .child(
                            elided_hit(name, &t, t.font_size, true, Some(hit.clone()), tight)
                                .w_full()
                                .flex_none()
                                .when(!tight && (selected || (bytes > 0 && i < 3)), |d| {
                                    d.font_weight(FontWeight::MEDIUM)
                                }),
                        );
                    if tall {
                        let detail = if let Some(j) = id {
                            tree.path(tree.parent(j)).display().to_string()
                        } else {
                            format!("{} {}", tr("文件数"), format_count_commas(rows.files(tree, i).into()))
                        };
                        title = title.child(
                            elided(detail, &t, t.details_font_size, true)
                                .w_full()
                                .flex_none()
                                .text_color(rgb(t.muted)),
                        );
                    }

                    let dot_bg = if bytes == 0 {
                        rgba((t.muted << 8) | 0x42)
                    } else {
                        rgb(color).into()
                    };

                    let mut row = div()
                        .id(("space-row", i))
                        .relative()
                        .w_full()
                        .h(px(row_h))
                        .pl(px(if tight { 6. } else { 9. }))
                        .pr(px(gutter))
                        .flex()
                        .items_center()
                        .gap(px(if tight { 4. } else { 7. }))
                        .cursor_pointer()
                        .rounded(px(row_radius))
                        .overflow_hidden()
                        .border_1()
                        .border_color(if selected {
                            rgba((t.accent << 8) | 0x5c)
                        } else {
                            rgba(0)
                        })
                        .when(selected, |d| {
                            d.bg(ui_style::role_surface(&t, ui_style::SurfaceRole::FileSelected))
                        })
                        .when(!selected && hovered, |d| {
                            d.bg(ui_style::surface(&t, row_surface_ink))
                        });

                    if !wide_bars && !selected && rows.total > 0 && bytes > 0 {
                        let wash_alpha = if hovered {
                            if light { 0x1e } else { 0x2a }
                        } else if light {
                            0x12
                        } else {
                            0x1c
                        };
                        row = row.child(
                            div()
                                .absolute()
                                .left_0()
                                .top(px(2.))
                                .bottom(px(2.))
                                .w(relative(fraction.max(0.015)))
                                .rounded(px(row_radius - 1.))
                                .bg(rgba((color << 8) | wash_alpha)),
                        );
                    }

                    row = row
                        .child(
                            div()
                                .flex_none()
                                .size(px(if tight { 6. } else { 8. }))
                                .rounded_full()
                                .bg(dot_bg),
                        )
                        .when(!tight, |d| d.child(div().flex_none().child(
                            item_icon(tree, id, kind, icon_side, color, row_surface_ink),
                        )))
                        .child(title)
                        .when(wide_bars && rows.total > 0, |d| {
                            let track_w = (width * 0.26).clamp(76., 210.);
                            d.child(
                                div()
                                    .flex_none()
                                    .w(px(track_w))
                                    .h(px((t.font_size * 0.42).clamp(5., 7.)))
                                    .overflow_hidden()
                                    .rounded_full()
                                    .bg(rgb(ui_style::blend(t.muted, t.panel, 0.14)))
                                    .child(
                                        div()
                                            .h_full()
                                            .w(relative(fraction))
                                            .rounded_full()
                                            .bg(rgb(color)),
                                    ),
                            )
                        })
                        .child(
                            div()
                                .flex_none()
                                .w(px(size_w))
                                .text_right()
                                .whitespace_nowrap()
                                .text_size(px(t.details_font_size))
                                .font_weight(if selected || (bytes > 0 && i < 3) {
                                    FontWeight::MEDIUM
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(rgb(if bytes == 0 { t.muted } else { t.text }))
                                .child(format_size(bytes)),
                        )
                        .when(both_sizes, |d| d.child(
                            div().flex_none().w(px(size_w)).text_right().whitespace_nowrap()
                                .text_size(px(t.details_font_size)).text_color(rgb(t.muted))
                                .child(id.map(|n| format_size(tree.get(n).bytes(!disk))).unwrap_or_default())
                        ))
                        .when(show_files, |d| d.child(
                            div().flex_none().w(px(count_w)).text_right().whitespace_nowrap()
                                .text_size(px(t.details_font_size)).text_color(rgb(t.muted))
                                .child(rows.files(tree, i).to_string())
                        ))
                        .when(show_dirs, |d| d.child(
                            div().flex_none().w(px(count_w)).text_right().whitespace_nowrap()
                                .text_size(px(t.details_font_size)).text_color(rgb(t.muted))
                                .child(id.filter(|&n| tree.get(n).folder())
                                    .map(|n| tree.counts(n).folders.to_string()).unwrap_or_default())
                        ))
                        .when(show_shares, |d| {
                            d.child(
                                div()
                                    .flex_none()
                                    .w(px(share_w))
                                    .text_right()
                                    .whitespace_nowrap()
                                    .text_size(px(t.details_font_size))
                                    .text_color(rgb(t.muted))
                                    .child(percent(bytes, rows.total)),
                            )
                        });

                    let row = row
                        .on_hover(cx.listener(move |s, over: &bool, _, cx| {
                            if s.epoch == epoch {
                                s.hover_item(i, *over, cx)
                            }
                        }))
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                                cx.stop_propagation();
                                if s.epoch != epoch {
                                    return;
                                }
                                if let Some(node) = id {
                                    s.selected = Some(i);
                                    s.nested = None;
                                    s.notice = None;
                                    s.open_item_menu(node, e.position, w, cx);
                                    cx.notify();
                                }
                            }),
                        )
                        .on_click(cx.listener(move |s, event, w, cx| {
                            if s.epoch == epoch {
                                s.click_item(i, None, Some(&hit), None, event, w, cx)
                            }
                        }));
                    list.push(s.draggable(row, id).into_any_element());
                }
                list
            }),
        )
        .track_scroll(self.scroll.clone())
        .size_full();

        edge(t)
            .flex()
            .flex_col()
            .child(header)
            .child(div().flex_1().min_h_0().p(px(4.)).child(rows))
    }

    fn mode_switcher(
        &self,
        t: &ThemeSnapshot,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active_key = match self.scope.mode {
            Mode::Folders => 1u64,
            Mode::Types => 2u64,
            Mode::Largest => 3u64,
        };
        let group = ui_style::ChoiceGroup::new("space-mode-segments", Some(active_key), t)
            .segmented_track();
        let pill_h = (t.font_size + if compact { 10. } else { 12. }).clamp(24., 34.);
        let pad_x = if compact { 7. } else { 10. };
        let items = [
            (Mode::Folders, 1u64, "按目录"),
            (Mode::Types, 2u64, "按类型"),
            (Mode::Largest, 3u64, "大文件"),
        ]
        .into_iter()
        .map(|(mode, key, title)| {
            let selected = self.scope.mode == mode;
            let text = tr(title);
            let pill = ui_style::choice_segment_item(
                t,
                ui_style::ChoiceCardState {
                    selected,
                    enabled: true,
                },
            )
            .id(("space-mode-pill", key))
            .h(px(pill_h))
            .px(px(pad_x))
            .flex()
            .items_center()
            .justify_center()
            .whitespace_nowrap()
            .text_size(px(t.details_font_size.max(12.)))
            .child(text)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |s, _, w, cx| s.act(Act::Mode(mode), w, cx)));
            group.item(key, pill)
        });
        group.finish(
            div()
                .flex_none()
                .flex()
                .items_center()
                .p(px(2.5))
                .gap(px(2.))
                .children(items),
        )
    }

    fn compact_view_toggle(
        &self,
        narrow_auto: bool,
        t: &ThemeSnapshot,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_list = if narrow_auto {
            self.compact_list
        } else {
            self.layout.kind == Arrangement::List
        };
        let selected_key = if is_list { 2u64 } else { 1u64 };
        let group = ui_style::ChoiceGroup::new("space-compact-view", Some(selected_key), t)
            .segmented_track();
        let pill_h = (t.font_size + 10.).clamp(24., 34.);
        let icon_side = (t.details_font_size + 2.).clamp(13., 17.);
        let items = [
            (false, 1u64, "仅图表", chrome_ui::Icon::Shared(Glyph::SpaceMap)),
            (true, 2u64, "仅列表", chrome_ui::Icon::List),
        ]
        .into_iter()
        .map(|(want_list, key, tip_key, icon)| {
            let selected = is_list == want_list;
            let ink = if selected {
                ui_style::color_math::readable(t.accent, t.panel, 4.5)
            } else {
                ui_style::blend(t.text, t.muted, 0.84)
            };
            let tip = tr(tip_key).to_owned();
            let theme = t.clone();
            let pill = ui_style::choice_segment_item(
                t,
                ui_style::ChoiceCardState {
                    selected,
                    enabled: true,
                },
            )
            .id(("space-compact-pill", key))
            .h(px(pill_h))
            .w(px(pill_h + 2.))
            .flex()
            .items_center()
            .justify_center()
            .child(icon.render(t, icon_side, ink))
            .tooltip(move |_, cx| {
                cx.new(|_| ui_style::Hint {
                    text: tip.clone(),
                    theme: theme.clone(),
                })
                .into()
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |s, _, _, cx| {
                if narrow_auto {
                    if s.compact_list != want_list {
                        s.compact_list = want_list;
                        s.motion.borrow_mut().snap();
                        cx.notify();
                    }
                } else {
                    let kind = if want_list {
                        Arrangement::List
                    } else {
                        Arrangement::Map
                    };
                    s.use_layout(Layout { kind, ..s.layout }, cx);
                }
            }));
            group.item(key, pill)
        });
        group.finish(
            div()
                .flex_none()
                .flex()
                .items_center()
                .p(px(2.5))
                .gap(px(2.))
                .children(items),
        )
    }

    fn options_trigger(&self, show_label: bool, t: &ThemeSnapshot, cx: &mut Context<Self>) -> Div {
        let anchor = self.menu_anchor.clone();
        let enabled = self.tree.is_some();
        let label = tr("图表布局");
        let tip = label.to_owned();
        let theme = t.clone();
        let h = (t.font_size + 15.).clamp(28., 38.);
        let btn = chrome_ui::action_with_pending_tooltip(
            "space-config",
            label,
            Glyph::Settings.into(),
            show_label,
            enabled,
            self.settings_open,
            false,
            false,
            false,
            t,
        )
        .h(px(h))
        .line_height(px(h))
        .text_size(px(t.details_font_size.max(12.)))
        .child(ui_style::glyph(
            Glyph::ChevronDown,
            10.,
            if enabled { t.muted } else { t.disabled },
        ))
        .when(!self.settings_open && !show_label, |d| {
            d.tooltip(move |_, cx| {
                cx.new(|_| ui_style::Hint {
                    text: tip.clone(),
                    theme: theme.clone(),
                })
                .into()
            })
        })
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .when(enabled, |d| {
            d.on_click(cx.listener(|s, _, w, cx| s.act(Act::Panel, w, cx)))
        });

        div()
            .relative()
            .flex_none()
            .child(
                canvas(
                    move |bounds, _, _| anchor.set(Some(bounds)),
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0()
                .size_full(),
            )
            .child(btn)
    }

    fn options_popover(
        &self,
        t: &ThemeSnapshot,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.settings_open {
            return None;
        }
        let tree = self.tree.as_ref()?;
        use Arrangement::*;
        let layout = self.layout;
        let m = ui_style::Metrics::new(t);
        let vp = w.viewport_size();
        let width = (t.font_size * 21.5)
            .clamp(264., 352.)
            .min((f32::from(vp.width) - 16.).max(224.));

        // 1. Arrangement 2x2 grid
        let mut grid_rows = Vec::new();
        for pair in [
            [
                (Side, "左右分栏", chrome_ui::Icon::PaneLayout(1), 0usize),
                (Stack, "上下分栏", chrome_ui::Icon::PaneLayout(2), 1usize),
            ],
            [
                (Map, "仅图表", chrome_ui::Icon::Shared(Glyph::SpaceMap), 2usize),
                (List, "仅列表", chrome_ui::Icon::List, 3usize),
            ],
        ] {
            let mut row = div().flex().min_w_0().gap(px(6.));
            for (kind, title, icon, idx) in pair {
                let active = layout.kind == kind;
                let ink = if active {
                    ui_style::color_math::readable(t.accent, t.panel, 4.5)
                } else {
                    t.text
                };
                let card_btn = ui_style::choice_card(
                    t,
                    ui_style::ChoiceCardState {
                        selected: active,
                        enabled: true,
                    },
                )
                .id(("space-arrangement", idx))
                .flex_1()
                .min_w_0()
                .h(px((t.font_size + 18.).max(32.)))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(px(t.details_font_size.max(12.)))
                .when(active, |d| d.font_weight(FontWeight::SEMIBOLD))
                .text_color(rgb(ink))
                .child(icon.render(t, 14., ink))
                .child(div().min_w_0().truncate().child(tr(title)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.use_layout(Layout { kind, ..s.layout }, cx)
                }));
                row = row.child(card_btn);
            }
            grid_rows.push(row);
        }

        // 2. Metric toggle
        let metric_section: AnyElement = if tree.physical {
            let active_key = if self.scope.disk { 1u64 } else { 2u64 };
            let group = ui_style::ChoiceGroup::new("space-metric-segments", Some(active_key), t)
                .segmented_track();
            let seg_h = (t.font_size + 14.).clamp(28., 36.);
            let items = [(true, 1u64, "磁盘占用"), (false, 2u64, "文件大小")]
                .into_iter()
                .map(|(disk, key, title)| {
                    let selected = self.scope.disk == disk;
                    let pill = ui_style::choice_segment_item(
                        t,
                        ui_style::ChoiceCardState {
                            selected,
                            enabled: true,
                        },
                    )
                    .id(("space-metric-pill", key))
                    .w_full()
                    .h(px(seg_h))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(t.details_font_size.max(12.)))
                    .child(div().truncate().child(tr(title)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |s, _, w, cx| s.act(Act::Sizes(disk), w, cx)));
                    div().flex_1().min_w_0().child(group.item(key, pill))
                });
            group.finish(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .p(px(2.5))
                    .gap(px(2.))
                    .children(items),
            )
        } else {
            div()
                .px(px(6.))
                .py(px(4.))
                .text_size(px(t.details_font_size))
                .text_color(rgb(t.muted))
                .child(tr("仅文件大小"))
                .into_any_element()
        };

        // 3. Steppers
        let mut steppers = div().flex().flex_col().gap(px(4.));
        let mut has_steppers = false;
        for (i, title, value, unit) in [
            (0usize, "列表比例", layout.displayed_portion(self.region), "%"),
            (1, "显示层数", layout.depth, ""),
            (2, "色块间距", layout.gap, ""),
            (3, "字号", layout.scale, "%"),
        ] {
            if i == 0 && matches!(layout.kind, Map | List) || i > 0 && layout.kind == List {
                continue;
            }
            has_steppers = true;
            let mut controls = div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(3.))
                .p(px(2.))
                .rounded(px(m.control_radius))
                .bg(ui_style::surface(t, ui_style::blend(t.canvas, t.border, 0.2)))
                .border_1()
                .border_color(rgb(ui_style::blend(t.border, t.panel, 0.6)));
            for increment in [false, true] {
                let mut next = layout;
                let adjust = |n: u8, k: u8| {
                    if increment {
                        n.saturating_add(k)
                    } else {
                        n.saturating_sub(k)
                    }
                };
                match i {
                    0 => next.set_portion(adjust(value, 5)),
                    1 => next.depth = layout.step_depth(self.visible_depth.get(), increment),
                    2 => next.gap = adjust(value, 1),
                    _ => next.scale = adjust(value, 5),
                }
                next = next.bounded();
                if increment {
                    controls = controls.child(
                        div()
                            .id(("space-layout-value", i))
                            .min_w(px(t.details_font_size * if i == 1 { 3.2 } else if unit.is_empty() { 1.9 } else { 3.4 }))
                            .text_center()
                            .text_size(px(t.details_font_size))
                            .font_weight(FontWeight::MEDIUM)
                            .when(i == 1, |d| {
                                let theme = t.clone();
                                d.cursor_pointer()
                                    .text_color(rgb(if value == Layout::AUTO { t.accent } else { t.text }))
                                    .rounded(px(m.row_radius))
                                    .hover(|s| s.bg(rgb(ui_style::blend(t.accent, t.panel, 0.16))))
                                    .tooltip(move |_, cx| cx.new(|_| ui_style::Hint {
                                        text: tr("space.depth_hint").to_owned(), theme: theme.clone(),
                                    }).into())
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        let depth = if value == Layout::AUTO { s.visible_depth.get() } else { Layout::AUTO };
                                        s.use_layout(Layout { depth, ..s.layout }, cx)
                                    }))
                            })
                            .child(if i == 1 && value == Layout::AUTO {
                                tr("space.depth_auto").to_owned()
                            } else { format!("{value}{unit}") }),
                    );
                }
                let enabled = next != layout && (i != 0 || next.displayed_portion(self.region) != value);
                let theme = t.clone();
                let tip = format!("{} · {}", tr(title), tr(if increment { "增大" } else { "减小" }));
                let btn_side = (t.font_size + 11.).clamp(24., 32.);
                let b = div()
                    .id(("space-adjust", i * 2 + usize::from(increment)))
                    .size(px(btn_side))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(m.row_radius))
                    .bg(ui_style::surface(t, t.panel))
                    .child(ui_style::glyph(
                        if increment { Glyph::Add } else { Glyph::Minimize },
                        12.,
                        if enabled { t.text } else { t.disabled },
                    ))
                    .tooltip(move |_, cx| {
                        cx.new(|_| ui_style::Hint {
                            text: tip.clone(),
                            theme: theme.clone(),
                        })
                        .into()
                    })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .when(!enabled, |d| d.opacity(0.45))
                    .when(enabled, |d| {
                        d.cursor_pointer()
                            .hover(|s| s.bg(rgb(ui_style::blend(t.accent, t.panel, 0.16))))
                            .on_click(cx.listener(move |s, _, _, cx| s.use_layout(next, cx)))
                    });
                controls = controls.child(b);
            }
            steppers = steppers.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .px(px(4.))
                    .py(px(2.))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(t.details_font_size.max(12.)))
                            .text_color(rgb(t.text))
                            .child(tr(title)),
                    )
                    .child(controls),
            );
        }

        // 4. Utility actions
        let menu_row = |id: &'static str,
                        title: &'static str,
                        icon: Glyph,
                        shortcut: &'static str,
                        enabled: bool,
                        act: Act,
                        cx: &mut Context<Self>| {
            chrome_ui::popovers::choice(id, false, enabled, t)
                .w_full()
                .text_size(px(t.details_font_size.max(12.)))
                .child(ui_style::glyph(
                    icon,
                    14.,
                    if enabled { t.text } else { t.disabled },
                ))
                .child(div().flex_1().min_w_0().truncate().child(tr(title)))
                .when(!shortcut.is_empty(), |d| {
                    d.child(
                        div()
                            .flex_none()
                            .text_size(px((t.details_font_size - 1.).max(10.5)))
                            .text_color(rgb(t.muted))
                            .child(shortcut),
                    )
                })
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .when(enabled, |d| {
                    d.on_click(cx.listener(move |s, _, w, cx| s.act(act, w, cx)))
                })
        };

        let can_root = self.scope.dir != 0 || self.scope.extension.is_some();
        let can_reset = self.layout != Layout::default();
        let actions = div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(menu_row(
                "space-menu-summary",
                "复制统计",
                Glyph::Copy,
                "",
                self.rows.is_some(),
                Act::Summary,
                cx,
            ))
            .child(menu_row(
                "space-menu-hub",
                "space.back_to_hub",
                Glyph::DesktopPc,
                "",
                true,
                Act::OpenHub,
                cx,
            ))
            .when(can_root, |d| {
                d.child(menu_row(
                    "space-menu-root",
                    "回到起点",
                    Glyph::Up,
                    "",
                    true,
                    Act::Root,
                    cx,
                ))
            })
            .child(menu_row(
                "space-menu-reset",
                "重置",
                Glyph::Undo,
                "Ctrl+0",
                can_reset,
                Act::Reset,
                cx,
            ));

        let anchor = self.menu_anchor.clone();
        let origin = anchor
            .get()
            .map(|b| point(b.right() - px(width), b.bottom() + px(4.)))
            .unwrap_or_else(|| point(px((f32::from(vp.width) - width - 12.).max(8.)), px(48.)));
        let max_h = (f32::from(vp.height - origin.y) - 10.).max(180.);

        let card = div()
            .id("space-options-card")
            .w(px(width))
            .max_h(px(max_h))
            .overflow_y_scroll()
            .occlude()
            .flex()
            .flex_col()
            .p(px(10.))
            .gap(px(2.))
            .rounded(px(m.card_radius))
            .border_1()
            .border_color(rgb(t.border))
            .bg(ui_style::floating_material(t))
            .shadow(ui_style::elevation::shadows(
                t,
                ui_style::elevation::Elevation::Popover,
            ))
            .font(ui_style::font(t))
            .text_size(px(t.font_size))
            .text_color(rgb(t.text))
            .child(chrome_ui::popovers::heading(tr("图表布局"), t))
            .child(div().flex().flex_col().gap(px(6.)).children(grid_rows))
            .child(chrome_ui::popovers::divider(t))
            .child(metric_section)
            .when(has_steppers, |d| {
                d.child(chrome_ui::popovers::divider(t)).child(steppers)
            })
            .child(chrome_ui::popovers::divider(t))
            .child(actions)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                if anchor.get().is_some_and(|b| b.contains(&e.position)) {
                    return;
                }
                if s.settings_open {
                    s.settings_open = false;
                    cx.notify();
                }
            }));

        Some(
            deferred(
                anchored()
                    .position_mode(AnchoredPositionMode::Window)
                    .position(origin)
                    .snap_to_window_with_margin(px(6.))
                    .child(ui_style::appear_menu(
                        self.menu_entry.id("space-options-popover"),
                        card,
                        t,
                        false,
                    )),
            )
            .with_priority(90)
            .into_any_element(),
        )
    }

    fn drive_display_name(drive: &DriveChoice) -> String {
        if let Some(letter) = drive.letter {
            format!("{} ({letter}:)", tr("space.local_drive"))
        } else {
            drive.path.display().to_string()
        }
    }

    fn picker_hub(&self, t: &ThemeSnapshot, width: f32, cx: &mut Context<Self>) -> Stateful<Div> {
        let light = ui_style::color_math::light_surface(t.panel);
        let radii = ui_style::CornerRadii::new(t);
        let compact = width < 540.;
        let pad_x = if compact { 16. } else { 28. };
        let pad_y = if compact { 16. } else { 24. };
        let cols = if width >= 780. {
            3
        } else if width >= 480. {
            2
        } else {
            1
        };

        let accent_bg = ui_style::blend(t.accent, t.panel, if light { 0.12 } else { 0.20 });
        let accent_ink = ui_style::color_math::readable(t.accent, t.panel, 4.5);

        let hero_left = div()
            .flex()
            .items_center()
            .gap(px(12.))
            .min_w_0()
            .flex_1()
            .child(
                div()
                    .flex_none()
                    .size(px(42.))
                    .rounded(px(radii.surface + 2.))
                    .bg(rgb(accent_bg))
                    .border_1()
                    .border_color(rgba((t.accent << 8) | 0x44))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(ui_style::glyph(Glyph::SpaceMap, 20., accent_ink)),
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
                            .font_weight(FontWeight::BOLD)
                            .text_size(px(t.font_size + 5.))
                            .truncate()
                            .child(tr("磁盘空间分析")),
                    )
                    .child(
                        div()
                            .text_size(px(t.details_font_size.max(12.)))
                            .text_color(rgb(t.muted))
                            .child(tr("space.hub_subtitle")),
                    ),
            );

        let refresh_tip = tr("刷新磁盘列表").to_owned();
        let refresh_theme = t.clone();
        let refresh_btn = div()
            .id("space-hub-refresh")
            .flex_none()
            .size(px(34.))
            .rounded(px(radii.control))
            .border_1()
            .border_color(rgba((t.border << 8) | 0x88))
            .bg(ui_style::surface(t, t.raised))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|d| d.bg(ui_style::role_surface(t, ui_style::SurfaceRole::ControlHover)))
            .child(ui_style::glyph(Glyph::Refresh, 14., t.text))
            .tooltip(move |_, cx| {
                cx.new(|_| ui_style::Hint {
                    text: refresh_tip.clone(),
                    theme: refresh_theme.clone(),
                })
                .into()
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|s, _, _, cx| s.refresh_drives(cx)));

        let choose_fg = t.on_accent;
        let choose_btn = div()
            .id("space-hub-choose-folder")
            .flex_none()
            .h(px(34.))
            .px(px(14.))
            .rounded(px(radii.control))
            .bg(rgb(t.accent))
            .text_color(rgb(choose_fg))
            .font_weight(FontWeight::SEMIBOLD)
            .text_size(px(t.details_font_size.max(12.5)))
            .flex()
            .items_center()
            .gap(px(6.))
            .cursor_pointer()
            .hover(|d| d.bg(rgb(ui_style::blend(0xffffff, t.accent, 0.10))))
            .child(ui_style::glyph(Glyph::Folder, 14., choose_fg))
            .child(div().whitespace_nowrap().child(tr("space.choose_folder")))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|s, _, _, cx| s.pick_custom_folder(cx)));

        let hero = div()
            .w_full()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .child(hero_left)
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(refresh_btn)
                    .child(choose_btn),
            );

        // Local drives grid
        let mut drive_rows = Vec::new();
        if self.drives.is_empty() {
            drive_rows.push(
                edge(t)
                    .w_full()
                    .p(px(20.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(8.))
                    .text_color(rgb(t.muted))
                    .child(ui_style::glyph(Glyph::DesktopPc, 16., t.muted))
                    .child(if self.drives_loading {
                        tr("正在扫描…")
                    } else {
                        tr("space.no_drives")
                    })
                    .into_any_element(),
            );
        } else {
            for (row_idx, chunk) in self.drives.chunks(cols).enumerate() {
                let mut row = div().w_full().flex().gap(px(12.));
                for (col_idx, drive) in chunk.iter().enumerate() {
                    let frac = if drive.available && drive.total > 0 {
                        (drive.used as f64 / drive.total as f64).clamp(0.0, 1.0) as f32
                    } else {
                        0.0
                    };
                    let bar_color = if !drive.available {
                        t.muted
                    } else if frac >= 0.90 {
                        ui_style::status::danger(t, t.panel)
                    } else if frac >= 0.75 {
                        ui_style::status::warning(t, t.panel)
                    } else {
                        t.accent
                    };
                    let pct_text = if drive.available && drive.total > 0 {
                        format!("{:.0}%", frac * 100.0)
                    } else {
                        "—".to_owned()
                    };
                    let badge_bg = ui_style::blend(bar_color, t.panel, if light { 0.12 } else { 0.22 });
                    let badge_ink = ui_style::color_math::readable(bar_color, badge_bg, 4.5);
                    let drive_path = drive.path.clone();
                    let can_click = drive.available;
                    let card_id = ("space-hub-drive", row_idx * 16 + col_idx);

                    let mut card = edge(t)
                        .id(card_id)
                        .flex_1()
                        .min_w_0()
                        .p(px(14.))
                        .flex()
                        .flex_col()
                        .gap(px(10.))
                        .when(can_click, |d| {
                            d.cursor_pointer()
                                .hover(|h| {
                                    h.border_color(rgba((t.accent << 8) | 0xaa))
                                        .bg(ui_style::role_surface(t, ui_style::SurfaceRole::ControlHover))
                                })
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    s.switch_target(drive_path.clone(), cx);
                                }))
                        })
                        .when(!can_click, |d| d.opacity(0.65));

                    let top_row = div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .child(div().flex_none().child(ui_icons::navigation_directory(
                                    drive.letter,
                                    28.,
                                    t,
                                )))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(px(1.))
                                        .child(
                                            div()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_size(px(t.font_size + 0.5))
                                                .truncate()
                                                .child(Self::drive_display_name(drive)),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(t.details_font_size))
                                                .text_color(rgb(t.muted))
                                                .truncate()
                                                .child(drive.path.display().to_string()),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .flex_none()
                                .px(px(7.))
                                .py(px(2.))
                                .rounded_full()
                                .bg(rgb(badge_bg))
                                .text_size(px(t.details_font_size))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(badge_ink))
                                .whitespace_nowrap()
                                .child(pct_text),
                        );

                    let bar = div()
                        .w_full()
                        .h(px(6.))
                        .rounded_full()
                        .overflow_hidden()
                        .bg(rgb(ui_style::blend(t.muted, t.panel, 0.16)))
                        .when(drive.available && drive.total > 0, |d| {
                            d.child(
                                div()
                                    .h_full()
                                    .w(relative(frac.max(0.015)))
                                    .rounded_full()
                                    .bg(rgb(bar_color)),
                            )
                        });

                    let meta = if drive.available {
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .text_size(px(t.details_font_size))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(rgb(t.muted))
                                    .child(format!(
                                        "{} {} / {}",
                                        tr("已用"),
                                        format_size(drive.used),
                                        format_size(drive.total)
                                    )),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .whitespace_nowrap()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(t.text))
                                    .child(format!(
                                        "{} {}",
                                        tr("可用空间"),
                                        format_size(drive.free)
                                    )),
                            )
                    } else {
                        div()
                            .text_size(px(t.details_font_size))
                            .text_color(rgb(t.muted))
                            .child(tr("space.drive_unavailable"))
                    };

                    card = card.child(top_row).child(bar).child(meta);
                    row = row.child(card);
                }
                for _ in chunk.len()..cols {
                    row = row.child(div().flex_1().min_w_0());
                }
                drive_rows.push(row.into_any_element());
            }
        }

        let drives_section = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(t.details_font_size.max(12.)))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(t.muted))
                    .child(ui_style::glyph(Glyph::DesktopPc, 13., t.muted))
                    .child(tr("space.local_drives")),
            )
            .child(div().w_full().flex().flex_col().gap(px(10.)).children(drive_rows));

        let quick_section = (!self.quick_folders.is_empty()).then(|| {
            let chips = self.quick_folders.iter().enumerate().map(|(idx, folder)| {
                let path = folder.path.clone();
                let folder_name = folder
                    .path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| tr(folder.label).to_owned());
                let full_display = folder.path.display().to_string();
                let tip_theme = t.clone();
                edge(t)
                    .id(("space-hub-quick", idx))
                    .min_w(px(148.))
                    .max_w(px(260.))
                    .px(px(12.))
                    .py(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .cursor_pointer()
                    .hover(|h| {
                        h.border_color(rgba((t.accent << 8) | 0x99))
                            .bg(ui_style::role_surface(t, ui_style::SurfaceRole::ControlHover))
                    })
                    .child(div().flex_none().child(ui_icons::file_icon(&folder_name, true, 22.)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(1.))
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_size(px(t.font_size))
                                    .truncate()
                                    .child(tr(folder.label)),
                            )
                            .child(
                                div()
                                    .text_size(px((t.details_font_size - 0.5).max(10.5)))
                                    .text_color(rgb(t.muted))
                                    .truncate()
                                    .child(full_display.clone()),
                            ),
                    )
                    .tooltip(move |_, cx| {
                        cx.new(|_| ui_style::Hint {
                            text: full_display.clone(),
                            theme: tip_theme.clone(),
                        })
                        .into()
                    })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.switch_target(path.clone(), cx);
                    }))
            });
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(t.details_font_size.max(12.)))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(t.muted))
                        .child(ui_style::glyph(Glyph::Folder, 13., t.muted))
                        .child(tr("space.quick_folders")),
                )
                .child(div().w_full().flex().flex_wrap().gap(px(10.)).children(chips))
        });

        let footer_tip = div()
            .w_full()
            .pt(px(4.))
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(px(t.details_font_size))
            .text_color(rgb(t.muted))
            .child(ui_style::glyph(Glyph::Info, 13., t.muted))
            .child(div().flex_1().min_w_0().child(tr("space.hub_tip")));

        div()
            .id("space-picker-hub")
            .size_full()
            .overflow_y_scroll()
            .px(px(pad_x))
            .py(px(pad_y))
            .flex()
            .flex_col()
            .items_center()
            .child(
                div()
                    .w_full()
                    .max_w(px(900.))
                    .flex()
                    .flex_col()
                    .gap(px(22.))
                    .child(hero)
                    .child(drives_section)
                    .children(quick_section)
                    .child(footer_tip),
            )
    }

    fn switcher_popover(
        &self,
        t: &ThemeSnapshot,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.switcher_open || self.choosing {
            return None;
        }
        let m = chrome_ui::metrics(t);
        let vp = w.viewport_size();
        let width = (t.font_size * 21.).clamp(260., 340.).min((f32::from(vp.width) - 16.).max(220.));
        let anchor = self.switcher_anchor.clone();
        let origin = anchor
            .get()
            .map(|b| point(b.left(), b.bottom() + px(4.)))
            .unwrap_or_else(|| point(px(14.), px(46.)));
        let max_h = (f32::from(vp.height - origin.y) - 10.).max(180.);

        let drive_rows: Vec<AnyElement> = self
            .drives
            .iter()
            .enumerate()
            .map(|(idx, drive)| {
                let current = !self.path.as_os_str().is_empty()
                    && self.path.as_os_str().eq_ignore_ascii_case(drive.path.as_os_str());
                let path = drive.path.clone();
                let enabled = drive.available;
                chrome_ui::popovers::choice(("space-switch-drive", idx), current, enabled, t)
                    .w_full()
                    .text_size(px(t.details_font_size.max(12.)))
                    .child(div().flex_none().child(ui_icons::navigation_directory(
                        drive.letter,
                        16.,
                        t,
                    )))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(Self::drive_display_name(drive)),
                    )
                    .when(drive.available, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .whitespace_nowrap()
                                .text_size(px((t.details_font_size - 0.5).max(11.)))
                                .text_color(rgb(t.muted))
                                .child(format_size(drive.free)),
                        )
                    })
                    .when(current, |d| {
                        d.child(ui_style::glyph(Glyph::Check, 12., t.accent))
                    })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .when(enabled, |d| {
                        d.on_click(cx.listener(move |s, _, _, cx| {
                            s.switch_target(path.clone(), cx);
                        }))
                    })
                    .into_any_element()
            })
            .collect();

        let choose_row = chrome_ui::popovers::choice("space-switch-choose-folder", false, true, t)
            .w_full()
            .text_size(px(t.details_font_size.max(12.)))
            .child(ui_style::glyph(Glyph::Folder, 14., t.accent))
            .child(div().flex_1().min_w_0().truncate().child(tr("space.choose_folder")))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|s, _, _, cx| s.pick_custom_folder(cx)));

        let hub_row = chrome_ui::popovers::choice("space-switch-back-hub", false, true, t)
            .w_full()
            .text_size(px(t.details_font_size.max(12.)))
            .child(ui_style::glyph(Glyph::DesktopPc, 14., t.text))
            .child(div().flex_1().min_w_0().truncate().child(tr("space.back_to_hub")))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|s, _, _, cx| s.open_picker_hub(cx)));

        let card = div()
            .id("space-switcher-card")
            .w(px(width))
            .max_h(px(max_h))
            .overflow_y_scroll()
            .occlude()
            .flex()
            .flex_col()
            .p(px(8.))
            .gap(px(2.))
            .rounded(px(m.card_radius))
            .border_1()
            .border_color(rgb(t.border))
            .bg(ui_style::floating_material(t))
            .shadow(ui_style::elevation::shadows(
                t,
                ui_style::elevation::Elevation::Popover,
            ))
            .font(ui_style::font(t))
            .text_size(px(t.font_size))
            .text_color(rgb(t.text))
            .child(chrome_ui::popovers::heading(tr("space.switch_target"), t))
            .children(drive_rows)
            .when(!self.drives.is_empty(), |d| {
                d.child(chrome_ui::popovers::divider(t))
            })
            .child(choose_row)
            .child(hub_row)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                if anchor.get().is_some_and(|b| b.contains(&e.position)) {
                    return;
                }
                if s.switcher_open {
                    s.switcher_open = false;
                    cx.notify();
                }
            }));

        Some(
            deferred(
                anchored()
                    .position_mode(AnchoredPositionMode::Window)
                    .position(origin)
                    .snap_to_window_with_margin(px(6.))
                    .child(ui_style::appear_menu(
                        self.switcher_entry.id("space-switcher-popover"),
                        card,
                        t,
                        false,
                    )),
            )
            .with_priority(90)
            .into_any_element(),
        )
    }

    fn divider(
        &self,
        available: f32,
        t: &ThemeSnapshot,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let stack = self.layout.kind == Arrangement::Stack;
        let active = self.drag.is_some();
        let theme = t.clone();
        let bar = div()
            .rounded_full()
            .bg(rgb(if active {
                t.accent
            } else {
                ui_style::blend(t.muted, t.border, 0.55)
            }))
            .when(stack, |d| d.w(px(if active { 56. } else { 40. })).h(px(if active { 4. } else { 3. })))
            .when(!stack, |d| d.h(px(if active { 56. } else { 40. })).w(px(if active { 4. } else { 3. })));
        div()
            .id("space-divider")
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .when(stack, |d| d.w_full().h(px(layout::DIVIDER_WIDTH)).cursor(CursorStyle::ResizeUpDown))
            .when(!stack, |d| d.h_full().w(px(layout::DIVIDER_WIDTH)).cursor(CursorStyle::ResizeLeftRight))
            .when(active, |d| d.bg(rgba((t.accent << 8) | 0x24)))
            .hover(|d| d.bg(rgb(ui_style::blend(t.accent, t.panel, 0.14))))
            .when(!active, |d| d.tooltip(move |_, cx| {
                cx.new(|_| ui_style::Hint {
                    text: tr("拖动调整大小，双击重置").into(),
                    theme: theme.clone(),
                })
                .into()
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                    w.focus(&s.focus);
                    if e.click_count == 2 {
                        let mut next = s.layout;
                        next.set_portion(Layout { kind: next.kind, ..Layout::default() }.portion());
                        s.use_layout(next, cx)
                    } else {
                        s.hovered = None;
                        s.peek = None;
                        s.drag = Some(Divider::new(s.layout, available, e.position));
                        s.motion.borrow_mut().snap();
                        cx.notify()
                    }
                    cx.stop_propagation()
                }),
            )
            .child(bar)
    }

    fn mosaic(
        &self,
        tree: &Tree,
        rows: &Rows,
        width: f32,
        height: f32,
        t: &ThemeSnapshot,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        if rows.total == 0 {
            return edge(t)
                .size_full()
                .flex()
                .flex_col()
                .justify_center()
                .items_center()
                .gap(px(8.))
                .text_color(rgb(t.muted))
                .child(ui_style::glyph(Glyph::Info, 26., t.muted))
                .child(tr("没有可绘制的大小"));
        }
        if !rows.overview.is_empty() {
            return self.type_map(tree, rows, [width, height], t, w, cx);
        }
        let pad_card = 5.0_f32;
        let inner_w = (width - pad_card * 2. - 2.).max(1.);
        let inner_h = (height - pad_card * 2. - 2.).max(1.);
        let mut hover_rect = None;
        let mut selected_rect = None;
        let mut geom = BlockGeometry {
            cells: Vec::with_capacity(rows.tiles.len()),
            map_w: inner_w,
            map_h: inner_h,
            hover_rect: &mut hover_rect,
            selected_rect: &mut selected_rect,
        };
        self.blocks(
            tree,
            rows,
            &rows.tiles,
            None,
            1,
            0.,
            0.,
            inner_w,
            inner_h,
            t,
            &mut geom,
            cx,
        );
        let tree_map = div().relative().size_full().min_h_0().min_w_0().overflow_hidden()
            .children(geom.cells);

        let now = std::time::Instant::now();
        let force_snap = self.drag.is_some() || t.reduce_motion || t.animation_ms == 0;
        let ring_dur = ui_style::motion_duration(t, ui_style::MotionRole::Selection)
            .min(Duration::from_millis(120));
        let scope_dur = ui_style::content_duration(t);
        let scope_sample = if force_snap {
            None
        } else {
            self.motion.borrow_mut().sample_scope(now, scope_dur)
        };
        let overlay_frame = self.motion.borrow_mut().sample_overlay(
            hover_rect,
            selected_rect,
            [inner_w, inner_h],
            force_snap,
            ring_dur,
            scope_dur,
            now,
        );
        if overlay_frame.active || scope_sample.is_some() {
            w.request_animation_frame();
        }

        let theme = t.clone();
        let gap = self.layout.gap;
        let overlay = canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let to_bounds = |r: motion::Rect| {
                    Bounds::new(
                        point(bounds.left() + px(r[0]), bounds.top() + px(r[1])),
                        size(px(r[2].max(0.)), px(r[3].max(0.))),
                    )
                };
                let radius_for = |r: motion::Rect| map_radius(&theme, gap, r[2], r[3]);
                if let Some((er, alpha)) = overlay_frame.expand {
                    let b = to_bounds(er);
                    let a_stroke = ((alpha * 210.).clamp(0., 210.)) as u32;
                    let a_fill = ((alpha * 28.).clamp(0., 28.)) as u32;
                    window.paint_quad(
                        fill(b, rgba((theme.accent << 8) | a_fill))
                            .corner_radii(px(radius_for(er)))
                            .border_widths(px(2.))
                            .border_color(rgba((theme.accent << 8) | a_stroke)),
                    );
                }
                if let Some(hr) = overlay_frame.hover
                    && overlay_frame.selection != Some(hr)
                {
                    let b = to_bounds(hr);
                    let light = ui_style::color_math::light_surface(theme.panel);
                    let edge_ink = if light { 0x111827 } else { 0xffffff };
                    window.paint_quad(
                        fill(b, rgba((0xffffff << 8) | if light { 0x16 } else { 0x10 }))
                            .corner_radii(px(radius_for(hr)))
                            .border_widths(px(1.5))
                            .border_color(rgba((edge_ink << 8) | if light { 0x48 } else { 0x6c })),
                    );
                }
                if let Some(sr) = overlay_frame.selection {
                    let b = to_bounds(sr);
                    let rad = radius_for(sr);
                    let inner = Bounds::new(
                        point(b.left() + px(1.5), b.top() + px(1.5)),
                        size(
                            (b.size.width - px(3.)).max(px(0.)),
                            (b.size.height - px(3.)).max(px(0.)),
                        ),
                    );
                    window.paint_quad(
                        outline(inner, rgba((0xffffff << 8) | 0xaa), BorderStyle::Solid)
                            .border_widths(px(1.))
                            .corner_radii(px((rad - 1.5).max(0.))),
                    );
                    window.paint_quad(
                        outline(b, rgb(theme.accent), BorderStyle::Solid)
                            .border_widths(px(2.25))
                            .corner_radii(px(rad)),
                    );
                }
            },
        )
        .absolute()
        .inset_0()
        .size_full();

        let inner_stage = div()
            .id(("space-map-stage", self.epoch))
            .on_hover(cx.listener(|s, over: &bool, _, cx| {
                if !over && s.hovered.take().is_some() {
                    s.peek = None;
                    cx.notify();
                }
            }))
            .relative()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .when_some(scope_sample, |d, sample| {
                d.opacity(sample.opacity).left(px(sample.slide_x))
            })
            .child(tree_map)
            .child(overlay);
        edge(t)
            .size_full()
            .p(px(pad_card))
            .child(inner_stage)
    }

    #[allow(clippy::too_many_arguments)]
    fn blocks(
        &self,
        tree: &Tree,
        rows: &Rows,
        tiles: &[view::Tile],
        parent: Option<(usize, u32, u32)>,
        depth: u8,
        origin_x: f32,
        origin_y: f32,
        width: f32,
        height: f32,
        t: &ThemeSnapshot,
        geom: &mut BlockGeometry<'_>,
        cx: &mut Context<Self>,
    ) {
        let aspect = (width / height.max(1.)).clamp(0.05, 20.);
        self.visible_depth.set(if depth == 1 { 1 } else { depth.max(self.visible_depth.get()) });
        let (tiles, tail) = view::Tile::visible(tiles, width * height);
        let visible = tiles.iter().chain(tail.as_ref());
        let rects = view::partition(&visible.clone().map(|v| v.bytes).collect::<Vec<_>>(), aspect);
        let epoch = self.epoch;
        let light = ui_style::color_math::light_surface(t.panel);
        let scale = self.layout.scale as f32 / 100.;
        let main = (t.font_size * scale).max(10.);
        let small = (t.details_font_size * scale).max(9.);
        let gap = self.layout.gap as f32 * if depth > 2 { 0.68 } else { 1. };
        let show_tile_tip = self.drag.is_none() && !self.settings_open && !self.owner.upgrade()
            .is_some_and(|h| h.read(cx).current_chrome_menu().is_some());

        for (j, (tile, rect)) in visible.zip(rects).enumerate() {
            let i = parent.map(|p| p.0).unwrap_or(j);
            let rest = tile.item.is_none() && tile.node.is_none();
            let raw_w = rect.w * width;
            let raw_h = rect.h * height;
            let (tile, caption) = if depth > 1 && self.layout.depth == Layout::AUTO
                && !tile.inside.is_empty() && raw_w > small * 9.
            {
                tile.compact(tree, ((raw_w / small - 6.) * 1.42) as usize)
            } else {
                (tile, None)
            };
            let node = tile.node;
            let up = parent.map(|p| p.1);
            // Directory backgrounds carry the branch colour. Files use the
            // same swatch as the extension key, even in another branch.
            let file = node.filter(|&id| !tree.get(id).folder());
            let base = if let Some((_, _, branch)) = parent {
                if let Some(id) = file {
                    tint(view::file_color(tree.name(id)), t)
                } else {
                    branch
                }
            } else {
                tint(if rest { i } else { rows.color_index(tree, i) }, t)
            };
            let hot = (self.peek.is_some() && self.peek == node)
                || (self.peek.is_none() && depth == 1 && self.hovered == Some(i) && !rest);
            let chosen = (node.is_some() && self.nested == node)
                || (self.nested.is_none() && depth == 1 && self.selected == Some(i) && !rest);
            let ink = if rest { t.muted } else { base };

            let pad = (gap * 0.55).min(raw_w * 0.12).min(raw_h * 0.12);
            let (w, h) = ((raw_w - 2. * pad).max(0.), (raw_h - 2. * pad).max(0.));
            let tx = origin_x + rect.x * width + pad;
            let ty = origin_y + rect.y * height + pad;

            let ft = if depth == 1 { main + 0.5 } else if depth == 2 { small.max(main - 0.5) } else { small };
            let head = (ft * 1.5).ceil() + if depth == 1 { 6. } else { 3. };
            let group = depth < self.layout.depth
                && !tile.inside.is_empty()
                && w >= ft * 5.5
                && h >= head * 2.4;

            if hot && w > 2. && h > 2. {
                *geom.hover_rect = Some([tx, ty, w, h]);
            }
            if chosen && w > 2. && h > 2. {
                *geom.selected_rect = Some([tx, ty, w, h]);
            }

            // A single soft shell owns the branch. Inside it, headings and
            // whitespace carry the hierarchy without stacking outlines.
            let outer = group && depth == 1;
            let inner_heading = group && !outer;
            let strength = if rest {
                if light { 0.09 } else { 0.14 }
            } else if group {
                if light { 0.105 } else { 0.16 }
            } else if file.is_some() || node.is_none() {
                if light { 0.245 } else { 0.34 }
            } else if light {
                0.32 - (j % 3) as f32 * 0.037
            } else {
                0.38 - (j % 3) as f32 * 0.036
            };
            let lift = if chosen { 0.12 } else if hot { 0.075 } else { 0. };
            let bg = ui_style::blend(ink, t.panel, strength + lift);
            let edge = ui_style::blend(ink, t.border, if outer { 0.68 } else { 0.48 });
            let border = rgba((edge << 8) | if outer { 0xb0 } else { 0x60 });
            let fg = ui_style::color_math::readable(t.text, bg, 5.2);
            let fg_sub = ui_style::color_math::readable(t.muted, bg, 4.5);
            let rounded = map_radius(t, self.layout.gap, w, h);
            let frame = if inner_heading { 0. } else { 1. };

            let norm_origin = [
                tx / geom.map_w,
                ty / geom.map_h,
                w / geom.map_w,
                h / geom.map_h,
            ];

            let hit = crate::item_interaction::NameHit::default();
            let label_hit = hit.clone();
            let mut piece = div()
                .id(("space-cell", j))
                .relative()
                .size_full()
                .flex()
                .flex_col()
                .overflow_hidden()
                .when(!inner_heading || hot || chosen, |d| d.bg(ui_style::card_surface(t, bg)))
                .when(!inner_heading, |d| d.border_1().border_color(border))
                .rounded(px(rounded))
                .text_color(rgb(fg))
                .cursor_pointer()
                .when(show_tile_tip, |d| {
                    let tip_theme = t.clone();
                    let tip_tree = self.tree.clone();
                    let tip_bytes = tile.bytes;
                    let tip_total = rows.total;
                    let tip_kind_name = (node.is_none() && !rest)
                        .then(|| (rows.name(tree, i), rows.files(tree, i)));
                    d.tooltip(move |_, cx| {
                        let amount_s = format_size(tip_bytes);
                        let pct_s = percent(tip_bytes, tip_total);
                        let text = if let Some(n) = node
                            && let Some(tr_ref) = tip_tree.as_ref()
                        {
                            let path_s = tr_ref.path(n).display().to_string();
                            let nd = tr_ref.get(n);
                            if nd.folder() {
                                format!(
                                    "{path_s}\n{amount_s} · {pct_s} · {} {} · {} {}",
                                    tr("文件数"),
                                    tr_ref.counts(n).files,
                                    tr("文件夹数"),
                                    tr_ref.counts(n).folders
                                )
                            } else {
                                format!("{path_s}\n{amount_s} · {pct_s}")
                            }
                        } else if let Some((ref label, files_n)) = tip_kind_name {
                            format!(
                                "{label}\n{amount_s} · {pct_s} · {} {files_n}",
                                tr("文件数")
                            )
                        } else {
                            format!("{}\n{amount_s} · {pct_s}", tr("其他项目"))
                        };
                        cx.new(|_| ui_style::Hint {
                            text,
                            theme: tip_theme.clone(),
                        })
                        .into()
                    })
                })
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                        cx.stop_propagation();
                        if s.epoch != epoch || s.drag.is_some() {
                            return;
                        }
                        if let Some(target_node) = node {
                            s.selected = Some(i);
                            s.nested = (depth > 1).then_some(target_node);
                            s.notice = None;
                            s.open_item_menu(target_node, e.position, w, cx);
                            cx.notify();
                        }
                    }),
                )
                .on_click(cx.listener(move |s, event, window, cx| {
                    cx.stop_propagation();
                    if s.epoch != epoch || s.drag.is_some() { return; }
                    if rest && up.is_none() {
                        s.show_list_row(i, cx)
                    } else {
                        let nested = if rest { up } else { node.filter(|_| depth > 1) };
                        s.click_item(i, nested, Some(&hit), Some(norm_origin), event, window, cx)
                    }
                }));

            if group || fits_tile_name(w, h, small) {
                use crate::ui_elided_label::{Elide, label};
                let name = if let Some(n) = node {
                    caption.unwrap_or_else(|| tree.label(n))
                } else if rest {
                    tr("其他项目").to_owned()
                } else {
                    rows.name(tree, i)
                };
                let len = name.len();
                if group {
                    let pad_x = if depth == 1 { 7. } else { 4. };
                    let icon = (ft + 1.5).clamp(13., 19.);
                    let show_icon = w > ft * 9. && node.is_some();
                    let available = w - pad_x * 2. - frame * 2. - if show_icon { icon + 4. } else { 0. };
                    let mut row = strip()
                        .h(px(head))
                        .w_full()
                        .px(px(pad_x))
                        .gap(px(4.))
                        .flex_none();
                    if show_icon {
                        row = row.child(ui_icons::file_icon(&name, true, icon));
                    }
                    let name_w = approx_text_width(&name, ft).clamp(ft * 3.1, ft * 16.);
                    row = row.child(
                        div().flex_1().min_w_0().overflow_hidden()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(label(name, ft, Elide::Tail).with_name_hit(label_hit, len)),
                    );
                    // Do not repeat file counts and percentages at every depth.
                    // The list and tooltip retain the full breakdown.
                    let room = available - name_w.min(available * 0.65).max(ft * 3.1) - 6.;
                    if room > small * 3. {
                        let amount = format_size(tile.bytes);
                        let detail = if depth <= 2 && room >= small * 9.5 {
                            format!("{amount} · {}", percent(tile.bytes, rows.total))
                        } else {
                            amount
                        };
                        if approx_text_width(&detail, small) + small * 0.5 < room {
                            row = row.child(div().flex_none().whitespace_nowrap()
                                .text_size(px(small)).text_color(rgb(fg_sub)).child(detail));
                        }
                    }
                    // Only the heading is a drag source. Gaps are deliberately inert.
                    piece = piece.child(self.draggable(row.id("folder-heading"), node));
                    piece = piece.child(
                        div()
                            .id("space-folder-body")
                            .on_click(|_, _, cx| cx.stop_propagation())
                            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                            .on_mouse_move(|_, _, cx| cx.stop_propagation())
                            .flex_1()
                            .min_h_0(),
                    );
                } else {
                    let line = if w < main * 6. || h < ft * 1.5 + 3. { small } else { ft };
                    let spacious = w > main * 8.8 && h > main * 4.;
                    let pad_x = if spacious { 7. } else if w > small * 5. { 3. } else { 1. };
                    let room = w - 2. * pad_x - 2.;
                    let mode = if file.is_some() && room >= line * 7. { Elide::Middle } else { Elide::Tail };
                    let title = label(name.clone(), line, mode).with_name_hit(label_hit, len);
                    let mut row = strip().w_full().min_w_0().overflow_hidden()
                        .font_weight(if spacious || file.is_none() { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM });
                    if spacious && depth == 1 && w > main * 11. && let Some(n) = node {
                        row = row.gap(px(5.)).child(ui_icons::file_icon(
                            &name, tree.get(n).folder(), (line + 3.).clamp(14., 20.),
                        ));
                    }
                    row = row.child(div().flex_1().min_w_0().overflow_hidden()
                        .child(if spacious { title } else { title.align_center_ink() }));
                    piece = piece.px(px(pad_x)).justify_center().child(row);
                    if h >= (line * 1.5).ceil() + (small * 1.5).ceil() + 3.
                        && let Some(detail) = tile_detail(tile.bytes, rows.total, room, small)
                    {
                        piece = piece.child(div().w_full().whitespace_nowrap().overflow_hidden()
                            .when(!spacious, |d| d.text_center())
                            .text_size(px(small)).text_color(rgb(fg_sub))
                            .font_weight(FontWeight::MEDIUM).child(detail));
                    }
                }
            }

            // Keep all blocks in a single positioning context. Nesting flex
            // layouts caused repeated measurement of the entire subtree.
            let slot = geom.cells.len();
            geom.cells.push(
                // The painted gap is split evenly between the adjacent hover targets.
                // Clicking bare padding must never activate an enclosing folder.
                pos(view::Rect {
                    x: (tx - pad) / geom.map_w,
                    y: (ty - pad) / geom.map_h,
                    w: raw_w / geom.map_w,
                    h: raw_h / geom.map_h,
                })
                    .id(("space-hit", slot))
                    .on_mouse_move(cx.listener(move |s, _: &MouseMoveEvent, _, cx| {
                        cx.stop_propagation();
                        if s.epoch != epoch || s.drag.is_some() { return; }
                        let row = (!rest).then_some(i);
                        if s.peek != node || s.hovered != row {
                            s.hovered = row;
                            s.peek = node;
                            cx.notify();
                        }
                    }))
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .p(px(pad))
                    .child(if group {
                        piece
                    } else {
                        self.draggable(piece, node)
                    })
                    .into_any_element(),
            );
            // Paint from ancestors to leaves. Each hit target is a sibling,
            // so a click cannot bubble up and open an ancestor.
            if group && let Some(id) = node {
                // Children are absolutely positioned siblings. Reserve a continuous
                // inset along the parent's left, bottom and right borders.
                let inset = if outer { frame + (gap * 0.7).min(4.) } else { 0. };
                self.blocks(
                    tree, rows, &tile.inside, Some((i, id, base)), depth + 1,
                    tx + inset, ty + frame + head,
                    (w - inset * 2.).max(1.), (h - frame - head - inset).max(1.),
                    t, geom, cx,
                );
            }
        }
    }

    fn distribution_strip(
        &self,
        tree: &Tree,
        rows: &Rows,
        t: &ThemeSnapshot,
        width: f32,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if rows.total == 0 || rows.is_empty() {
            return None;
        }
        let light = ui_style::color_math::light_surface(t.panel);
        let epoch = self.epoch;
        // The drive meter is meaningful only for an unfiltered physical root.
        // Logical file sizes can legitimately exceed the volume capacity.
        let drive_cap = tree.capacity.filter(|c| {
            c.total_bytes > 0 && tree.root.path.parent().is_none()
                && self.scope.dir == 0 && !self.scope.is_subset()
        });
        let physical_cap = drive_cap.filter(|c| tree.physical && self.scope.disk
            && !c.quota_limited && rows.total == tree.get(0).disk && rows.total <= c.used_bytes);
        let denom = physical_cap.map_or(rows.total, |c| c.total_bytes.max(rows.total));
        let summary = !rows.overview.is_empty();
        let top_n = if summary { rows.overview.len() } else { rows.len().min(7) };
        let mut shown_bytes = 0u64;
        let mut bar = div()
            .w_full()
            .h(px(7.))
            .rounded_full()
            .overflow_hidden()
            .bg(rgb(ui_style::blend(t.muted, t.panel, if light { 0.14 } else { 0.22 })))
            .flex()
            .items_center()
            .gap(px(1.5));

        for i in 0..top_n {
            let part = rows.overview.get(i);
            let bytes = part.map_or_else(|| rows.bytes(tree, &self.scope, i), |p| p.bytes);
            if bytes == 0 {
                break;
            }
            let frac = (bytes as f64 / denom as f64) as f32;
            if frac < 0.006 {
                continue;
            }
            shown_bytes = shown_bytes.saturating_add(bytes);
            let (color, active, name) = if let Some(part) = part {
                let color = part.kind.as_deref().map_or(t.muted, |k| tint(view::extension_color(k), t));
                let active = self.hovered.or(self.selected)
                    .is_some_and(|row| rows.slice_for(tree, row) == Some(i));
                (color, active, part.label().to_owned())
            } else {
                (tint(rows.color_index(tree, i), t), self.hovered == Some(i) || self.selected == Some(i), rows.name(tree, i))
            };
            let tip = format!("{name}\n{} · {}", format_size(bytes), percent(bytes, rows.total));
            let tip_theme = t.clone();
            bar = bar.child(
                div()
                    .id(("space-dist-seg", i))
                    .h_full()
                    .w(relative(frac))
                    .min_w(px(3.))
                    .rounded(px(2.))
                    .cursor_pointer()
                    .bg(if active {
                        rgb(ui_style::blend(
                            if light { 0x000000 } else { 0xffffff },
                            color,
                            0.16,
                        ))
                    } else {
                        rgb(color)
                    })
                    .tooltip(move |_, cx| {
                        cx.new(|_| ui_style::Hint {
                            text: tip.clone(),
                            theme: tip_theme.clone(),
                        })
                        .into()
                    })
                    .on_hover(cx.listener(move |s, over: &bool, _, cx| {
                        if !summary && s.epoch == epoch {
                            s.hover_item(i, *over, cx);
                        }
                    }))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |s, event, w, cx| {
                        if s.epoch == epoch && s.drag.is_none() {
                            if summary {
                                s.open_slice(i, w, cx)
                            } else {
                                s.click_item(i, None, None, None, event, w, cx)
                            }
                        }
                    })),
            );
        }

        let rest_used = rows.total.saturating_sub(shown_bytes);
        if rest_used > 0 {
            let rest_frac = (rest_used as f64 / denom as f64) as f32;
            if rest_frac >= 0.005 {
                bar = bar.child(
                    div()
                        .h_full()
                        .w(relative(rest_frac))
                        .min_w(px(2.))
                        .rounded(px(2.))
                        .bg(rgba((t.muted << 8) | if light { 0x55 } else { 0x68 })),
                );
            }
        }

        let other = physical_cap.map(|c| c.used_bytes - rows.total).unwrap_or(0);
        if other > 0 {
            let text = format!("{} {}", tr("其余已用空间"), format_size(other));
            let theme = t.clone();
            bar = bar.child(div().id("space-unattributed")
                .h_full().w(relative((other as f64 / denom as f64) as f32))
                .bg(rgb(t.muted))
                .tooltip(move |_, cx| cx.new(|_| ui_style::Hint {
                    text: text.clone(), theme: theme.clone(),
                }).into()));
        }

        let mut wrap = div()
            .w_full()
            .px(px(12.))
            .pt(px(1.))
            .pb(px(7.))
            .flex()
            .flex_col()
            .gap(px(4.));

        if let Some(cap) = drive_cap {
            let used_pct = percent(cap.used_bytes, cap.total_bytes);
            let mut cap_row = strip()
                .w_full()
                .justify_between()
                .text_size(px(t.details_font_size))
                .text_color(rgb(t.muted));
            cap_row = cap_row.child(
                div()
                    .whitespace_nowrap()
                    .child(format!("{} {} ({used_pct})", tr("已用"), format_size(cap.used_bytes))),
            );
            if width >= t.details_font_size * 66. && other > 0 {
                cap_row = cap_row.child(
                    strip().gap(px(5.)).whitespace_nowrap()
                        .child(div().size(px(7.)).rounded(px(2.)).bg(rgb(t.muted)))
                        .child(format!("{} {}", tr("其余已用空间"), format_size(other)))
                );
            }
            if width >= t.details_font_size * 30. {
                cap_row = cap_row.child(
                    div()
                        .whitespace_nowrap()
                        .child(format!("{} {}", tr("可用空间"), format_size(cap.free_bytes))),
                );
            }
            wrap = wrap.child(cap_row);
        }

        Some(wrap.child(bar))
    }

    fn top(&self, t: &ThemeSnapshot, width: f32, w: &Window, cx: &mut Context<Self>) -> Div {
        let mut head = div()
            .w_full()
            .flex_none()
            .flex()
            .flex_col()
            .border_b_1()
            .border_color(rgba((t.border << 8) | 0x66));
        let row_h = (t.font_size + 22.).clamp(36., 46.);

        let Some(tree) = &self.tree else {
            let icon_side = (t.font_size + 3.).clamp(16., 22.);
            let root_name = root_label(&self.path);
            let sw_anchor = self.switcher_anchor.clone();
            let sw_tip = tr("space.switch_target").to_owned();
            let sw_theme = t.clone();
            let bar = strip()
                .w_full()
                .h(px(row_h))
                .px(px(10.))
                .justify_between()
                .child(
                    div()
                        .id("space-scanning-switcher")
                        .relative()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .px(px(6.))
                        .py(px(3.))
                        .rounded(px(ui_style::CornerRadii::new(t).row))
                        .cursor_pointer()
                        .hover(|d| d.bg(ui_style::role_surface(t, ui_style::SurfaceRole::ControlHover)))
                        .child(ui_icons::navigation_directory(
                            drive_letter(&self.path),
                            icon_side,
                            t,
                        ))
                        .child(
                            div()
                                .max_w(px((width * 0.48).max(140.)))
                                .whitespace_nowrap()
                                .truncate()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(root_name),
                        )
                        .when(width >= 540., |d| d.child(target_hint(t)))
                        .child(ui_style::glyph(Glyph::ChevronDown, 10., t.muted))
                        .child(
                            canvas(
                                move |bounds, _, _| sw_anchor.set(Some(bounds)),
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .inset_0()
                            .size_full(),
                        )
                        .tooltip(move |_, cx| {
                            cx.new(|_| ui_style::Hint {
                                text: sw_tip.clone(),
                                theme: sw_theme.clone(),
                            })
                            .into()
                        })
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|s, _, w, cx| s.act(Act::Switcher, w, cx))),
                )
                .when(self.scanning(), |bar| bar.child(
                    strip()
                        .flex_none()
                        .gap(px(5.))
                        .child(self.tool(Act::OpenHub, width > 620., false, t, cx))
                        .child(self.tool(Act::Stop { card: false }, width > 410., false, t, cx)),
                ));
            return head.child(bar);
        };

        let center_w = self
            .region
            .map(|sz| (f32::from(sz.width) - layout::HORIZONTAL_PADDING).max(60.))
            .unwrap_or((width - layout::HORIZONTAL_PADDING).max(60.));
        let (_, narrow_auto) =
            layout::effective_arrangement(self.layout.kind, center_w, t.font_size, self.compact_list);
        let show_view_toggle =
            narrow_auto || matches!(self.layout.kind, Arrangement::Map | Arrangement::List);

        let font = ui_style::font(t);
        let seg_text_sz = t.details_font_size.max(12.);
        let measure = |key| {
            crate::ui_elided_label::tab_title_width(
                tr(key),
                seg_text_sz,
                font.clone(),
                rgb(t.text).into(),
                w,
            )
            .ceil()
        };
        let modes_w =
            measure("按目录") + measure("按类型") + measure("大文件") + 3. * 20. + 14.;
        let compact_modes_w =
            measure("按目录") + measure("按类型") + measure("大文件") + 3. * 14. + 14.;
        let options_lbl_w = measure("图表布局");
        let btn_unit = (t.font_size + 15.).clamp(28., 38.);
        let toggle_w = if show_view_toggle { btn_unit * 2. + 12. } else { 0. };
        let trailing_compact_w = toggle_w + btn_unit * 2. + (btn_unit + 14.) + 18.;
        let min_left_w = (t.font_size * 15.).max(185.);

        let single_row = width >= min_left_w + modes_w + trailing_compact_w + 24.;
        let single_row_compact =
            !single_row && width >= min_left_w + compact_modes_w + trailing_compact_w + 16.;
        let on_one_row = single_row || single_row_compact;
        // The optional captions share the space left by the location, size
        // and mandatory controls. Never clip a count in the middle of a number.
        let extra = width - min_left_w - modes_w - trailing_compact_w - 42.;
        let switch_w = measure("切换") + 10.;
        let show_switch = single_row && self.scope.dir == 0 && extra >= switch_w + 48.;
        let remaining = extra - if show_switch { switch_w } else { 0. };
        let mut show_options_label = single_row && remaining >= options_lbl_w + 42.;

        // Location + subtle Back chevron (ONLY when drilled down — never a dead grey ↑ at scan root!)
        let icon_side = (t.font_size + 3.).clamp(16., 22.);
        let root_name = root_label(&tree.root.path);
        let cur_full_path = tree.path(self.scope.dir).display().to_string();
        let cur_name = if self.scope.dir == 0 {
            root_name.clone()
        } else {
            tree.label(self.scope.dir)
        };
        let dir_icon: AnyElement = if self.scope.dir == 0 {
            ui_icons::navigation_directory(drive_letter(&tree.root.path), icon_side, t)
        } else {
            ui_icons::file_icon(&cur_name, true, icon_side).into_any_element()
        };

        let can_up = self.scope.up(tree).is_some();
        let mut loc = strip().flex_1().min_w_0().gap(px(6.));
        if can_up {
            let up_tip = format!("{} (Backspace)", tr("上一级"));
            let up_theme = t.clone();
            loc = loc.child(
                div()
                    .id("space-back-crumb")
                    .flex_none()
                    .size(px(26.))
                    .rounded(px(ui_style::CornerRadii::new(t).row))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|d| d.bg(ui_style::role_surface(t, ui_style::SurfaceRole::ControlHover)))
                    .child(ui_style::glyph(Glyph::Up, 13., t.muted))
                    .tooltip(move |_, cx| {
                        cx.new(|_| ui_style::Hint {
                            text: up_tip.clone(),
                            theme: up_theme.clone(),
                        })
                        .into()
                    })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|s, _, w, cx| s.act(Act::Up, w, cx))),
            );
        }

        // Clickable ancestor breadcrumb chain when drilled down
        if self.scope.dir != 0 && width >= 430. {
            let mut ancestors = Vec::new();
            let mut cursor = tree.parent(self.scope.dir);
            while cursor != 0 {
                ancestors.push(cursor);
                cursor = tree.parent(cursor);
            }
            ancestors.reverse();

            let root_tip = format!("{} · {}", tr("回到起点"), tree.root.path.display());
            let tip_theme = t.clone();
            let sw_anchor = self.switcher_anchor.clone();
            let sw_tip = tr("space.switch_target").to_owned();
            let sw_theme = t.clone();
            loc = loc
                .child(
                    div()
                        .id("space-target-chevron")
                        .relative()
                        .flex_none()
                        .size(px(24.))
                        .rounded(px(ui_style::CornerRadii::new(t).row))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .when(self.switcher_open, |d| {
                            d.bg(ui_style::role_surface(t, ui_style::SurfaceRole::ControlHover))
                        })
                        .hover(|d| d.bg(ui_style::role_surface(t, ui_style::SurfaceRole::ControlHover)))
                        .child(ui_style::glyph(Glyph::ChevronDown, 10., t.muted))
                        .child(
                            canvas(
                                move |bounds, _, _| sw_anchor.set(Some(bounds)),
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .inset_0()
                            .size_full(),
                        )
                        .tooltip(move |_, cx| {
                            cx.new(|_| ui_style::Hint {
                                text: sw_tip.clone(),
                                theme: sw_theme.clone(),
                            })
                            .into()
                        })
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|s, _, w, cx| s.act(Act::Switcher, w, cx))),
                )
                .child(
                    div()
                        .id("space-crumb-root")
                        .flex_none()
                        .max_w(px((width * 0.16).clamp(58., 128.)))
                        .px(px(5.))
                        .py(px(2.))
                        .rounded(px(ui_style::CornerRadii::new(t).row))
                        .cursor_pointer()
                        .text_color(rgb(t.muted))
                        .text_size(px(t.details_font_size.max(12.)))
                        .truncate()
                        .hover(|d| {
                            d.bg(ui_style::role_surface(t, ui_style::SurfaceRole::ControlHover))
                                .text_color(rgb(t.text))
                        })
                        .tooltip(move |_, cx| {
                            cx.new(|_| ui_style::Hint {
                                text: root_tip.clone(),
                                theme: tip_theme.clone(),
                            })
                            .into()
                        })
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|s, _, w, cx| s.act(Act::Root, w, cx)))
                        .child(root_name),
                )
                .child(ui_style::glyph(Glyph::ChevronRight, 10., t.muted));

            if ancestors.len() > 1 {
                loc = loc
                    .child(div().flex_none().text_color(rgb(t.muted)).child("…"))
                    .child(ui_style::glyph(Glyph::ChevronRight, 10., t.muted));
            }
            if let Some(&parent_id) = ancestors.last()
                && width >= 540.
            {
                let parent_name = tree.label(parent_id);
                let parent_tip = tree.path(parent_id).display().to_string();
                let tip_theme = t.clone();
                loc = loc
                    .child(
                        div()
                            .id(("space-crumb-dir", parent_id))
                            .flex_none()
                            .max_w(px((width * 0.15).clamp(54., 120.)))
                            .px(px(5.))
                            .py(px(2.))
                            .rounded(px(ui_style::CornerRadii::new(t).row))
                            .cursor_pointer()
                            .text_color(rgb(t.muted))
                            .text_size(px(t.details_font_size.max(12.)))
                            .truncate()
                            .hover(|d| {
                                d.bg(ui_style::role_surface(t, ui_style::SurfaceRole::ControlHover))
                                    .text_color(rgb(t.text))
                            })
                            .tooltip(move |_, cx| {
                                cx.new(|_| ui_style::Hint {
                                    text: parent_tip.clone(),
                                    theme: tip_theme.clone(),
                                })
                                .into()
                            })
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.query(
                                    Scope {
                                        dir: parent_id,
                                        ..s.scope.clone()
                                    },
                                    cx,
                                )
                            }))
                            .child(parent_name),
                    )
                    .child(ui_style::glyph(Glyph::ChevronRight, 10., t.muted));
            }
        }

        let mut title_font = font.clone();
        title_font.weight = FontWeight::SEMIBOLD;
        let cur_name_w = crate::ui_elided_label::tab_title_width(
            &cur_name,
            t.font_size,
            title_font,
            rgb(t.text).into(),
            w,
        )
        .ceil()
        .max(24.);
        let path_tip_theme = t.clone();
        let at_root = self.scope.dir == 0;
        let path_tip = if at_root {
            format!("{} · {}", cur_full_path, tr("space.switch_target"))
        } else {
            cur_full_path
        };
        let mut cur_loc = div()
            .id("space-current-location")
            .relative()
            .min_w_0()
            .flex_shrink()
            .flex()
            .items_center()
            .gap(px(5.))
            .overflow_hidden()
            .tooltip(move |_, cx| {
                cx.new(|_| ui_style::Hint {
                    text: path_tip.clone(),
                    theme: path_tip_theme.clone(),
                })
                .into()
            })
            .child(div().flex_none().child(dir_icon))
            .child(
                div()
                    .w(px(cur_name_w + 4.))
                    .min_w_0()
                    .flex_shrink()
                    .overflow_hidden()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(elided(cur_name, t, t.font_size, false)),
            );
        if at_root {
            let sw_anchor = self.switcher_anchor.clone();
            cur_loc = cur_loc
                .px(px(6.))
                .py(px(3.))
                .rounded(px(ui_style::CornerRadii::new(t).row))
                .cursor_pointer()
                .when(self.switcher_open, |d| {
                    d.bg(ui_style::role_surface(t, ui_style::SurfaceRole::ControlHover))
                })
                .hover(|d| d.bg(ui_style::role_surface(t, ui_style::SurfaceRole::ControlHover)))
                .when(show_switch, |d| d.child(target_hint(t)))
                .child(div().flex_none().child(ui_style::glyph(Glyph::ChevronDown, 10., t.muted)))
                .child(
                    canvas(
                        move |bounds, _, _| sw_anchor.set(Some(bounds)),
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0()
                    .size_full(),
                )
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|s, _, w, cx| s.act(Act::Switcher, w, cx)));
        }
        loc = loc.child(cur_loc);

        if let Some(ext) = &self.scope.extension {
            let ext_label = if ext.is_empty() {
                tr("无扩展名").to_owned()
            } else {
                ext.clone()
            };
            let clear_tip = tr("上一级").to_owned();
            let tip_theme = t.clone();
            let pill_bg = ui_style::blend(t.accent, t.panel, 0.14);
            let pill_ink = ui_style::color_math::readable(t.accent, pill_bg, 4.5);
            loc = loc.child(
                div()
                    .id("space-ext-pill")
                    .flex_none()
                    .max_w(px(110.))
                    .px(px(6.))
                    .py(px(1.5))
                    .rounded_full()
                    .bg(rgb(pill_bg))
                    .border_1()
                    .border_color(rgba((t.accent << 8) | 0x44))
                    .flex()
                    .items_center()
                    .gap(px(3.))
                    .cursor_pointer()
                    .text_size(px(t.details_font_size))
                    .text_color(rgb(pill_ink))
                    .font_weight(FontWeight::MEDIUM)
                    .child(div().min_w_0().truncate().child(ext_label))
                    .child(ui_style::glyph(Glyph::Close, 9., pill_ink))
                    .tooltip(move |_, cx| {
                        cx.new(|_| ui_style::Hint {
                            text: clear_tip.clone(),
                            theme: tip_theme.clone(),
                        })
                        .into()
                    })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|s, _, w, cx| s.act(Act::Up, w, cx))),
            );
        }

        if let Some(rows) = &self.rows {
            let metric_label = tr(if self.scope.disk && tree.physical {
                "磁盘占用"
            } else {
                "文件大小"
            });
            let mut summary_tip = format!(
                "{metric_label}: {} · {} {}",
                format_size(rows.total),
                tr("文件数"),
                format_count_commas(rows.count)
            );
            if !self.scope.is_subset() {
                summary_tip.push_str(&format!(
                    " · {} {}",
                    tr("文件夹数"),
                    format_count_commas(tree.counts(self.scope.dir).folders.into())
                ));
            }
            if tree.unreadable > 0 {
                if self.scope.dir == 0 && !self.scope.is_subset() {
                    summary_tip.push_str(&format!(" · {} {}", tr("不可读项目"), format_count_commas(tree.unreadable)));
                } else {
                    summary_tip.push_str(&format!(" · {}", tr("部分结果")));
                }
            }
            let tip_theme = t.clone();
            loc = loc.child(
                div()
                    .id(("space-total-pill", self.epoch))
                    .flex_none()
                    .pl(px(6.))
                    .whitespace_nowrap()
                    .text_size(px(t.font_size))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(ui_style::color_math::readable(t.accent, t.panel, 4.2)))
                    .child(format_size(rows.total))
                    .tooltip(move |_, cx| {
                        cx.new(|_| ui_style::Hint {
                            text: summary_tip.clone(),
                            theme: tip_theme.clone(),
                        })
                        .into()
                    }),
            );
            if single_row && !self.stale && remaining > 0. {
                let mut counts = format!("·  {} {}", tr("文件数"), format_count_commas(rows.count));
                if !self.scope.is_subset() {
                    counts.push_str(&format!(
                        " · {} {}",
                        tr("文件夹数"),
                        format_count_commas(tree.counts(self.scope.dir).folders.into())
                    ));
                }
                let counts_w = crate::ui_elided_label::tab_title_width(
                    &counts, t.details_font_size, font.clone(), rgb(t.muted).into(), w,
                ).ceil() + 12.;
                if counts_w <= remaining {
                    show_options_label &= counts_w + options_lbl_w + 26. <= remaining;
                    loc = loc.child(
                        div()
                            .flex_none()
                            .whitespace_nowrap()
                            .text_size(px(t.details_font_size))
                            .text_color(rgb(t.muted))
                            .child(counts),
                    );
                }
            }
        }

        let mut trailing = strip().flex_none().gap(px(5.));
        if on_one_row {
            trailing = trailing.child(self.mode_switcher(t, single_row_compact, cx));
            if show_view_toggle {
                trailing = trailing.child(self.compact_view_toggle(narrow_auto, t, cx));
            }
        }
        trailing = trailing
            .child(self.tool(Act::Filter, false, false, t, cx))
            .child(self.tool(Act::Scan, false, self.stale, t, cx))
            .child(self.options_trigger(show_options_label, t, cx));

        let primary_row = strip()
            .w_full()
            .h(px(row_h + 2.))
            .px(px(12.))
            .justify_between()
            .gap(px(10.))
            .child(loc)
            .child(trailing);
        head = head.child(primary_row);

        if !on_one_row {
            let sub_row = strip()
                .w_full()
                .px(px(12.))
                .pb(px(6.))
                .justify_between()
                .gap(px(6.))
                .child(self.mode_switcher(t, true, cx))
                .when(show_view_toggle, |d| {
                    d.child(self.compact_view_toggle(narrow_auto, t, cx))
                });
            head = head.child(sub_row);
        }

        if self.filter_open
            && let Some(input) = &self.filter_input
        {
            let filter_bar = strip()
                .w_full()
                .px(px(12.))
                .pb(px(6.))
                .gap(px(6.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h(px(30.))
                        .px(px(9.))
                        .rounded(px(ui_style::CornerRadii::new(t).control))
                        .border_1()
                        .border_color(rgba((t.accent << 8) | 0x66))
                        .bg(ui_style::surface(t, t.canvas))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(ui_style::glyph(Glyph::Search, 13., t.muted))
                        .child(div().flex_1().min_w_0().child(input.clone())),
                )
                .child(
                    div()
                        .id("space-filter-close")
                        .flex_none()
                        .size(px(28.))
                        .rounded(px(ui_style::CornerRadii::new(t).control))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(|d| d.bg(ui_style::role_surface(t, ui_style::SurfaceRole::ControlHover)))
                        .child(ui_style::glyph(Glyph::Close, 12., t.muted))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|s, _, w, cx| s.toggle_filter(false, w, cx))),
                );
            head = head.child(filter_bar);
        }

        if let Some(rows) = &self.rows
            && let Some(dist) = self.distribution_strip(tree, rows, t, width, cx)
        {
            head = head.child(dist);
        }

        if self.stale {
            let warn_ink = ui_style::status::warning(t, t.panel);
            let warn_bg = ui_style::blend(warn_ink, t.panel, 0.12);
            let banner = div()
                .id("space-stale-banner")
                .w_full()
                .px(px(10.))
                .py(px(4.))
                .bg(rgb(warn_bg))
                .border_t_1()
                .border_color(rgba((warn_ink << 8) | 0x44))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .cursor_pointer()
                .hover(|d| d.bg(rgb(ui_style::blend(warn_ink, t.panel, 0.18))))
                .child(
                    strip()
                        .flex_1()
                        .gap(px(6.))
                        .child(ui_style::glyph(Glyph::Refresh, 13., warn_ink))
                        .child(
                            elided(
                                tr("内容已变化，按 F5 重新扫描").to_owned(),
                                t,
                                t.details_font_size,
                                true,
                            )
                            .flex_1()
                            .text_color(rgb(warn_ink))
                            .font_weight(FontWeight::MEDIUM),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(px(t.details_font_size))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(warn_ink))
                        .child(tr("重新扫描")),
                )
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|s, _, w, cx| s.act(Act::Scan, w, cx)));
            head = head.child(banner);
        }

        head
    }

    fn center(
        &self,
        t: &ThemeSnapshot,
        width: f32,
        height: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut area = div()
            .w_full()
            .min_h_0()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .px(px(layout::HORIZONTAL_PADDING * 0.5))
            .py(px(8.))
            .overflow_hidden();

        if let Some(err) = self.error {
            let cancelled = err == scan::Failure::Cancelled.label();
            return area.child(
                edge(t)
                    .w(px((t.font_size * 28.).clamp(350., 460.)))
                    .max_w_full()
                    .px(px(24.))
                    .py(px(20.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .text_center()
                    .gap(px(10.))
                    .child(ui_style::glyph(
                        if cancelled { Glyph::SpaceMap } else { Glyph::Info },
                        30.,
                        t.muted,
                    ))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(t.font_size + 1.))
                            .child(tr(err)),
                    )
                    .child(
                        div()
                            .w_full()
                            .max_w(px(360.))
                            .truncate()
                            .text_size(px(t.details_font_size))
                            .text_color(rgb(t.muted))
                            .child(self.path.display().to_string()),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .when(width < t.font_size * 25., |d| d.flex_col())
                            .gap(px(8.))
                            .child(self.tool(Act::Scan, true, true, t, cx))
                            .child(self.tool(Act::OpenHub, true, false, t, cx)),
                    ),
            );
        }

        let Some(tree) = &self.tree else {
            let p = &self.progress;
            let started = self.scan_started;
            let theme = t.clone();
            let bar = div()
                .w_full()
                .flex_none()
                .h(px(4.))
                .rounded_full()
                .overflow_hidden()
                .bg(rgb(ui_style::blend(t.muted, t.panel, 0.16)))
                .child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, _, w, _| {
                            let width = f32::from(bounds.size.width);
                            if width <= 1. {
                                return;
                            }
                            if theme.reduce_motion || theme.animation_ms == 0 {
                                let bar = Bounds::new(
                                    bounds.origin,
                                    size(px(width * 0.45), bounds.size.height),
                                );
                                w.paint_quad(fill(bar, rgb(theme.accent)).corner_radii(px(2.)));
                                return;
                            }
                            w.request_animation_frame();
                            let phase = (started.elapsed().as_secs_f64() * 0.9).fract() as f32;
                            let seg_w = width * 0.36;
                            let x = -seg_w + phase * (width + seg_w);
                            let left = x.max(0.);
                            let right = (x + seg_w).min(width);
                            if right > left {
                                let bar = Bounds::new(
                                    point(bounds.left() + px(left), bounds.top()),
                                    size(px(right - left), bounds.size.height),
                                );
                                w.paint_quad(fill(bar, rgb(theme.accent)).corner_radii(px(2.)));
                            }
                        },
                    )
                    .size_full(),
                );

            // Fixed columns keep the cancel target stationary as counts grow.
            let compact = height < 325.;
            let narrow = width < t.font_size * 23.;
            let metric = |key, value: String| {
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(2.))
                    .whitespace_nowrap()
                    .child(div().text_size(px(t.details_font_size)).text_color(rgb(t.muted)).child(tr(key)))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(value))
            };
            let heading = strip()
                .w_full()
                .gap(px(8.))
                .when(!narrow, |d| d.child(ui_style::glyph(Glyph::SpaceMap, 19., t.accent)))
                .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(tr(p.heading())))
                .child(div().flex_none().text_color(rgb(t.muted)).child(format!("{:.1} s", started.elapsed().as_secs_f64())));
            return area.child(
                edge(t)
                    .w(px((t.font_size * 29.).clamp(368., 460.)))
                    .max_w_full()
                    .px(px(if narrow { 10. } else { 20. }))
                    .py(px(if compact { 10. } else { 18. }))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(if compact { 6. } else { 12. }))
                    .child(heading)
                    .when(!compact, |d| d.child(
                        div().w_full().truncate().text_size(px(t.details_font_size))
                            .text_color(rgb(t.muted))
                            .child(elided(self.path.display().to_string(), t, t.details_font_size, true)),
                    ))
                    .child(bar)
                    .child(
                        strip()
                            .w_full()
                            .when(narrow, |d| d.text_size(px(t.details_font_size)))
                            .child(metric("文件夹数", p.dirs.load(Ordering::Relaxed).to_string()))
                            .child(metric("文件数", p.files.load(Ordering::Relaxed).to_string()))
                            .child(metric("大小", format_size(p.bytes.load(Ordering::Relaxed)))),
                    )
                    .when_some(self.notice, |d,key| d.child(
                        div().max_w_full().truncate().text_size(px(t.details_font_size)).text_color(rgb(t.muted)).child(tr(key))
                    ))
                    .child(strip().max_w_full().gap(px(8.))
                        .when(cfg!(feature="native-search-default") && p.service_action().is_some(), |d| d.child(
                            self.tool(Act::Service, !narrow && width > t.font_size*26., false, t, cx)
                        ))
                        .child(self.tool(Act::Stop { card: true }, true, true, t, cx))),
            );
        };

        let Some(rows) = &self.rows else {
            return area
                .flex_col()
                .gap(px(8.))
                .text_color(rgb(t.muted))
                .child(ui_style::glyph(Glyph::SpaceMap, 26., t.accent))
                .child(tr("分析中…"));
        };

        if rows.is_empty() {
            let can_up = self.scope.up(tree).is_some();
            let cur_dir = tree.counts(self.scope.dir);
            let cur_name = if self.scope.dir == 0 {
                root_label(&tree.root.path)
            } else {
                tree.label(self.scope.dir)
            };
            let cur_path = tree.path(self.scope.dir);
            let truly_empty = self.scope.mode == Mode::Folders
                && self.scope.filter.is_empty()
                && cur_dir.files == 0
                && cur_dir.folders == 0
                && tree.unreadable == 0
                && tree.links == 0;
            let can_recycle_empty = truly_empty && self.scope.dir != 0 && cur_path.parent().is_some();
            let icon_el: AnyElement = if self.scope.dir == 0 {
                ui_icons::navigation_directory(drive_letter(&tree.root.path), 42., t)
            } else {
                ui_icons::file_icon(&cur_name, true, 42.).into_any_element()
            };
            let subtitle = tr(if !truly_empty {
                "没有可显示的文件"
            } else {
                "此文件夹为空"
            });
            return area.child(
                edge(t)
                    .min_w(px((t.font_size * 22.).clamp(260., 360.)))
                    .max_w(px(460.))
                    .px(px(28.))
                    .py(px(24.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .text_center()
                    .gap(px(10.))
                    .child(
                        div()
                            .size(px(58.))
                            .rounded(px(14.))
                            .bg(ui_style::surface(t, t.raised))
                            .border_1()
                            .border_color(rgba((t.border << 8) | 0x80))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon_el),
                    )
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(3.))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_size(px(t.font_size + 1.5))
                                    .child(cur_name),
                            )
                            .child(
                                div()
                                    .text_size(px(t.font_size))
                                    .text_color(rgb(t.muted))
                                    .child(subtitle),
                            )
                            .child(
                                elided(cur_path.display().to_string(), t, t.details_font_size, true)
                                    .w_full()
                                    .text_color(rgb(ui_style::blend(t.muted, t.panel, 0.78))),
                            ),
                    )
                    .child(
                        div()
                            .pt(px(4.))
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_center()
                            .gap(px(6.))
                            .when(can_up, |d| d.child(self.tool(Act::Up, true, true, t, cx)))
                            .child(self.tool(Act::Locate, true, !can_up, t, cx))
                            .when(can_recycle_empty, |d| {
                                d.child(self.tool(Act::Recycle, true, false, t, cx))
                            }),
                    ),
            );
        }

        let weak = cx.weak_entity();
        let known = self.region;
        area = area.relative().child(
            canvas(
                move |bounds, _, cx| {
                    if known != Some(bounds.size) {
                        let weak = weak.clone();
                        cx.defer(move |cx| {
                            let _ = weak.update(cx, |s, cx| {
                                if s.region != Some(bounds.size) {
                                    s.region = Some(bounds.size);
                                    cx.notify()
                                }
                            });
                        })
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        );

        let (raw_w, raw_h) = known
            .map(|s| (f32::from(s.width), f32::from(s.height)))
            .unwrap_or((width, (height - 84.).max(120.)));
        let (w, h) = ((raw_w - layout::HORIZONTAL_PADDING).max(60.), (raw_h - 16.).max(50.));
        let (kind, _) =
            layout::effective_arrangement(self.layout.kind, w, t.font_size, self.compact_list);

        if kind == Arrangement::List {
            return area.child(self.list(rows.len(), w, t, cx).size_full());
        }

        let (mut map_w, mut map_h) = (w, h);
        if kind != Arrangement::Map {
            let stack = kind == Arrangement::Stack;
            let avail = ((if stack { h } else { w }) - layout::DIVIDER_WIDTH).max(1.);
            let span = self.drag.map_or_else(|| self.layout.span(avail), |d| d.span);
            let list = self
                .list(rows.len(), if stack { w } else { span }, t, cx)
                .flex_none();
            if stack {
                area = area.flex_col().child(list.w_full().h(px(span)));
                map_h = (avail - span).max(1.);
            } else {
                area = area.child(list.w(px(span)).h_full());
                map_w = (avail - span).max(1.);
            }
            area = area.child(self.divider(avail, t, cx));
        }

        area = area.child(
            div()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .overflow_hidden()
                .when(kind == Arrangement::Stack, |d| d.w_full())
                .when(kind != Arrangement::Stack, |d| d.h_full())
                .child(self.mosaic(tree, rows, map_w, map_h, t, window, cx)),
        );
        // Keep the resize cursor and the readout above both panes, even if
        // a frame lags behind the pointer. The label stays inside the list.
        area.when_some(self.drag, |area, drag| {
            let stack = kind == Arrangement::Stack;
            area.child(div().absolute().inset_0().occlude()
                .cursor(if stack { CursorStyle::ResizeUpDown } else { CursorStyle::ResizeLeftRight })
                .child(div().absolute().right(px(if stack { 22. } else { map_w + 36. }))
                    .bottom(px(if stack { map_h + 30. } else { 18. }))
                    .rounded_full().px(px(10.)).py(px(3.))
                    .bg(rgb(t.accent)).text_color(rgb(t.on_accent))
                    .font_weight(FontWeight::SEMIBOLD).text_size(px(t.details_font_size))
                    .child(format!("{}  {}%", tr("列表比例"), drag.percent()))))
        })
    }

    fn bottom(&self, t: &ThemeSnapshot, width: f32, cx: &mut Context<Self>) -> Div {
        let (Some(tree), Some(rows)) = (&self.tree, &self.rows) else {
            return div();
        };
        let footer_h = (t.font_size + 20.).clamp(34., 44.);
        let icon_side = (t.details_font_size + 4.).clamp(15., 20.);

        let selected_idx = self.selected.filter(|&i| i < rows.len());
        let hovered_idx = self.hovered.filter(|&i| i < rows.len());
        let active_idx = selected_idx.or(hovered_idx);

        let mut bar = strip()
            .w_full()
            .px(px(8.))
            .h(px(footer_h))
            .flex_none()
            .border_t_1()
            .border_color(rgba((t.border << 8) | 0x66))
            .justify_between()
            .gap(px(8.));

        if let Some(key) = self.notice {
            return bar.child(
                strip()
                    .flex_1()
                    .gap(px(6.))
                    .child(ui_style::glyph(Glyph::Info, 14., t.accent))
                    .child(
                        elided(tr(key).to_owned(), t, t.details_font_size.max(12.), true)
                            .flex_1()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(ui_style::color_math::readable(t.accent, t.panel, 4.5))),
                    ),
            );
        }

        if let Some(i) = active_idx {
            let is_selected = selected_idx.is_some();
            let id = if is_selected { self.nested } else { self.peek }.or_else(|| rows.id(i));
            let kind = if id.is_none() { rows.kind(i) } else { None };
            let name =
                id.map_or_else(|| rows.name(tree, i), |n| tree.path(n).display().to_string());
            let bytes = id.map_or_else(
                || rows.bytes(tree, &self.scope, i),
                |n| tree.get(n).bytes(self.scope.disk),
            );
            let color = tint(rows.color_index(tree, i), t);
            let icon = item_icon(tree, id, kind, icon_side, color, t.panel);

            let info = strip()
                .flex_1()
                .gap(px(6.))
                .child(div().flex_none().child(icon))
                .child(
                    elided(name, t, t.details_font_size.max(12.), true)
                        .flex_1()
                        .when(is_selected, |d| d.font_weight(FontWeight::MEDIUM)),
                )
                .child(
                    div()
                        .flex_none()
                        .whitespace_nowrap()
                        .text_size(px(t.details_font_size))
                        .text_color(rgb(t.muted))
                        .child(format!("{} · {}", format_size(bytes), percent(bytes, rows.total))),
                );
            bar = bar.child(info);

            if is_selected {
                let actionable = self.actionable();
                let is_file = id.is_some_and(|n| !tree.get(n).folder());
                let can_recycle = id.is_some_and(|n| tree.path(n).parent().is_some());
                let show_locate_text = width > t.font_size * 44.;
                let show_other_text = width > t.font_size * 72.;
                let more_anchor = self.more_anchor.clone();
                let more_btn = div()
                    .relative()
                    .flex_none()
                    .child(self.tool(Act::MoreMenu, false, false, t, cx))
                    .child(
                        canvas(
                            move |bounds, _, _| more_anchor.set(Some(bounds)),
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0()
                        .size_full(),
                    );
                let controls = strip()
                    .flex_none()
                    .gap(px(3.))
                    .when(actionable && is_file, |d| {
                        d.child(self.tool(Act::Preview, show_other_text, false, t, cx))
                    })
                    .when(actionable, |d| {
                        d.child(self.tool(Act::Locate, show_locate_text, true, t, cx))
                            .child(self.tool(Act::Collect, show_other_text, false, t, cx))
                    })
                    .when(actionable && can_recycle, |d| {
                        d.child(self.tool(Act::Recycle, show_other_text, false, t, cx))
                    })
                    .when(actionable, |d| d.child(more_btn))
                    .child(self.tool(Act::ClearSelection, false, false, t, cx));
                bar = bar.child(controls);
            }
            return bar;
        }

        // Idle scan metadata strip (no disabled file action clutter).
        let mut detail = Vec::new();
        if tree.mft {
            detail.push("NTFS · MFT".into());
        } else if cfg!(feature="native-search-default") && self.progress.service_action().is_some() {
            bar = bar.child(self.tool(Act::Service, width > t.font_size * 32., false, t, cx));
        }
        if let Some(cap) = tree.capacity
            && tree.root.path.parent().is_none()
            && self.scope.dir == 0 && !self.scope.is_subset()
        {
            detail.push(format!(
                "{} {} · {} {}",
                tr("已用"),
                format_size(cap.used_bytes),
                tr("可用空间"),
                format_size(cap.free_bytes)
            ));
            if !cap.quota_limited && tree.physical && tree.get(0).disk < cap.used_bytes {
                detail.push(format!(
                    "{} {}",
                    tr("其余已用空间"),
                    format_size(cap.used_bytes - tree.get(0).disk)
                ));
            }
        }
        if self.scope.dir == 0 && !self.scope.is_subset() {
            for (key, n) in [("跳过的链接", tree.links), ("硬链接去重", tree.shared)] {
                if n > 0 {
                    detail.push(format!("{} {n}", tr(key)));
                }
            }
        }
        if let Some(other) = rows.alternate_total.filter(|&bytes| bytes != rows.total) {
            detail.push(format!(
                "{} {}",
                tr(if self.scope.disk {
                    "文件大小"
                } else {
                    "磁盘占用"
                }),
                format_size(other)
            ));
        }
        let time = if tree.elapsed.as_millis() < 1000 {
            format!("{:.1} ms", tree.elapsed.as_secs_f32() * 1000.)
        } else {
            format!("{:.2} s", tree.elapsed.as_secs_f32())
        };
        detail.push(format!("{} {}", tr("已用时间"), time));

        bar = bar.child(
            elided(detail.join("  ·  "), t, t.details_font_size, true)
                .flex_1()
                .text_color(rgb(t.muted)),
        );
        // The full type breakdown stays in the Types view. Use only spare
        // space here. Hover, selection and error messages take priority.
        if !rows.legend.is_empty() && !self.stale && width > t.font_size * 46. {
            let mut remaining = width * 0.49;
            let epoch = self.epoch;
            for (i, kind) in rows.legend.iter().enumerate() {
                let label = if kind.is_empty() { tr("无扩展名") } else { kind.as_str() };
                remaining -= approx_text_width(label, t.details_font_size) + 36.;
                if remaining < 0. { break; }
                let color = tint(view::extension_color(kind), t);
                let kind = kind.clone();
                bar = bar.child(
                    strip().id(("space-type-key", i)).flex_none().gap(px(4.))
                        .px(px(4.)).py(px(2.)).rounded(px(4.)).cursor_pointer()
                        .text_size(px(t.details_font_size)).text_color(rgb(t.text))
                        .hover(|d| d.bg(rgba((color << 8) | 0x20)))
                        .child(div().size(px(10.)).rounded(px(3.))
                            .border_1().border_color(rgba((color << 8) | 0xac))
                            .bg(rgb(ui_style::blend(color, t.panel, 0.40))))
                        .child(label.to_owned())
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if s.epoch == epoch {
                                s.query(Scope {
                                    mode: Mode::Types,
                                    extension: Some(kind.clone()),
                                    ..s.scope.clone()
                                }, cx);
                            }
                        })),
                );
            }
        }
        if self.scope.dir == 0 && !self.scope.is_subset() && tree.unreadable > 0 {
            let warn = ui_style::status::warning(t, t.panel);
            bar = bar.child(
                div()
                    .flex_none()
                    .px(px(6.))
                    .py(px(1.5))
                    .rounded_full()
                    .bg(rgb(ui_style::blend(warn, t.panel, 0.13)))
                    .text_size(px(t.details_font_size))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(warn))
                    .whitespace_nowrap()
                    .child(format!("{} {}", tr("不可读项目"), tree.unreadable)),
            );
        }
        bar
    }
}

impl Render for Analyzer {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme.read(cx).clone();
        let known = self.viewport;
        let weak = cx.weak_entity();
        let divider_page = weak.clone();
        let viewport = known.unwrap_or(w.viewport_size());
        let width = f32::from(viewport.width);
        let height = f32::from(viewport.height);

        div()
            .id("space-analysis-page")
            .relative()
            .child(
                canvas(
                    move |bounds, _, cx| {
                        if known != Some(bounds.size) {
                            let weak = weak.clone();
                            cx.defer(move |cx| {
                                let _ = weak.update(cx, |s, cx| {
                                    if s.viewport != Some(bounds.size) {
                                        s.viewport = Some(bounds.size);
                                        cx.notify()
                                    }
                                });
                            });
                        }
                    },
                    move |_, _, window, _| Self::track_divider(divider_page, window),
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, cx.listener(|s, _, w, _| w.focus(&s.focus)))
            .text_color(rgb(t.text))
            .font(ui_style::font(&t))
            .text_size(px(t.font_size))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                match e.keystroke.key.as_str() {
                    "escape" if !s.dismiss_transient(w, cx) => return,
                    "escape" => {}
                    "f" if e.keystroke.modifiers.control => s.toggle_filter(true, w, cx),
                    _ if s.filter_focused(w, cx) => return,
                    // Parent and history use the user's Browser key bindings.
                    "up" | "down" if e.keystroke.modifiers.alt => return,
                    "f5" => {
                        if s.choosing {
                            s.refresh_drives(cx);
                        } else {
                            s.settings_open = false;
                            s.switcher_open = false;
                            s.motion.borrow_mut().snap();
                            s.start(cx);
                        }
                    }
                    "0" if e.keystroke.modifiers.control => s.use_layout(Layout::default(), cx),
                    "m" if e.keystroke.modifiers.control => {
                        let cw = s
                            .region
                            .map(|sz| (f32::from(sz.width) - layout::HORIZONTAL_PADDING).max(60.))
                            .unwrap_or(600.);
                        let (_, narrow) = layout::effective_arrangement(
                            s.layout.kind,
                            cw,
                            s.theme.read(cx).font_size,
                            s.compact_list,
                        );
                        if narrow {
                            s.compact_list = !s.compact_list;
                            s.motion.borrow_mut().snap();
                            cx.notify();
                        } else {
                            s.use_layout(
                                Layout {
                                    kind: if s.layout.kind == Arrangement::Map {
                                        Arrangement::Side
                                    } else {
                                        Arrangement::Map
                                    },
                                    ..s.layout
                                },
                                cx,
                            )
                        }
                    }
                    key @ ("up" | "down" | "home" | "end" | "pageup" | "pagedown")
                        if !e.keystroke.modifiers.alt && !e.keystroke.modifiers.platform => {
                        let height = f32::from(s.scroll.0.borrow().base_handle.bounds().size.height);
                        let page = (height / row_height(&s.scope, s.theme.read(cx))).floor() as usize;
                        let n = s.rows.as_ref().map_or(0, Rows::len);
                        let Some(next) = super::interaction::move_selection(key, s.selected, n, page) else {
                            return;
                        };
                        s.hovered = None;
                        s.peek = None;
                        s.notice = None;
                        s.selected = Some(next);
                        s.nested = None;
                        let strategy = if matches!(key, "home" | "pageup" | "up") {
                            ScrollStrategy::Top
                        } else {
                            ScrollStrategy::Bottom
                        };
                        s.scroll.scroll_to_item(next, strategy);
                        cx.notify()
                    }
                    "enter" => {
                        let Some(i) = s.selected else { return };
                        s.activate(i, cx)
                    }
                    "space" => {
                        if s.actionable()
                            && s.tree.as_ref().is_some_and(|t| !t.get(s.target()).folder())
                        {
                            let id = s.target();
                            s.invoke_file_action(id, FileAction::Preview, cx);
                        } else {
                            return;
                        }
                    }
                    "delete" => {
                        if s.actionable()
                            && s.selected.is_some()
                            && s.tree
                                .as_ref()
                                .is_some_and(|t| t.path(s.target()).parent().is_some())
                        {
                            let id = s.target();
                            s.invoke_file_action(id, FileAction::Recycle, cx);
                        } else {
                            return;
                        }
                    }
                    "c" if e.keystroke.modifiers.control && e.keystroke.modifiers.shift => {
                        s.copy(false, cx)
                    }
                    "c" if e.keystroke.modifiers.control => {
                        if s.actionable() && s.selected.is_some() {
                            let id = s.target();
                            s.invoke_file_action(id, FileAction::CopyFile, cx);
                        } else {
                            s.copy(false, cx);
                        }
                    }
                    "x" if e.keystroke.modifiers.control => {
                        if s.actionable() && s.selected.is_some() {
                            let id = s.target();
                            s.invoke_file_action(id, FileAction::CutFile, cx);
                        } else {
                            return;
                        }
                    }
                    _ => return,
                }
                cx.stop_propagation()
            }))
            .when(self.choosing, |d| d.child(self.picker_hub(&t, width, cx)))
            .when(!self.choosing, |d| {
                d.child(self.top(&t, width, w, cx))
                    .child(self.center(&t, width, height, w, cx))
                    .child(self.bottom(&t, width, cx))
                    .children(self.options_popover(&t, w, cx))
                    .children(self.switcher_popover(&t, w, cx))
            })
    }
}

#[cfg(test)]
mod cell_tests {
    #[test]
    fn compact_cells_keep_names_before_secondary_text() {
        use super::{fits_tile_name, tile_detail};
        assert!(fits_tile_name(32., 24., 12.));
        assert!(!fits_tile_name(14., 70., 12.));
        assert!(!fits_tile_name(80., 14., 12.));
        assert!(tile_detail(1024, 2048, 18., 12.).is_none());
        assert!(tile_detail(1024, 2048, 240., 12.).unwrap().contains("50"));
    }
}

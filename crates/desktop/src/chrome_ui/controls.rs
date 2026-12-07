use crate::{ui_catalog::Glyph, ui_style};
use fm_contracts::ThemeSnapshot;
use gpui::{prelude::*, *};
#[path="pane_diagram.rs"]
mod pane_diagram;
#[path="search_scope_folder.rs"]
mod search_scope_folder;
#[path="destination_glyphs.rs"]
mod destination_glyphs;
#[path="search_mode_glyph.rs"]
mod search_mode_glyph;

/// Fallback for an unhandled Tab at the Browser root. Descendants (inputs,
/// popovers, dialogs) keep first refusal; this does not bind Enter or Space.
pub fn route_tab(event: &KeyDownEvent, window: &mut Window, cx: &mut App) -> bool {
    let modifiers = event.keystroke.modifiers;
    if event.keystroke.key != "tab" || modifiers.control || modifiers.alt || modifiers.platform {
        return false;
    }
    if modifiers.shift { window.focus_prev(); } else { window.focus_next(); }
    cx.stop_propagation();
    true
}

/// Draw window caption and pin controls with the same crisp optical size and hairline stroke.
pub(crate) fn caption_icon(glyph: Glyph, ink: u32) -> Div {
    div().size(px(10.)).flex_none().child(canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let p = |x, y| point(bounds.left() + px(x), bounds.top() + px(y));
            match glyph {
                Glyph::Maximize => {
                    let frame = Bounds::new(p(0.6, 0.6), size(px(8.8), px(8.8)));
                    window.paint_quad(
                        fill(frame, transparent_black())
                            .corner_radii(px(1.8))
                            .border_widths(px(1.15))
                            .border_color(rgb(ink)),
                    );
                    return;
                }
                Glyph::RestoreWindow => {
                    // Front window frame (bottom-left)
                    let front = Bounds::new(p(0.6, 2.4), size(px(7.0), px(7.0)));
                    window.paint_quad(
                        fill(front, transparent_black())
                            .corner_radii(px(1.5))
                            .border_widths(px(1.15))
                            .border_color(rgb(ink)),
                    );
                    // Back window top-right corner
                    let mut back = PathBuilder::stroke(px(1.15));
                    back.move_to(p(2.6, 2.4));
                    back.line_to(p(2.6, 1.5));
                    back.curve_to(p(3.5, 0.6), p(2.6, 0.6));
                    back.line_to(p(8.5, 0.6));
                    back.curve_to(p(9.4, 1.5), p(9.4, 0.6));
                    back.line_to(p(9.4, 6.5));
                    back.curve_to(p(8.5, 7.4), p(9.4, 7.4));
                    back.line_to(p(7.6, 7.4));
                    if let Ok(path) = back.build() {
                        window.paint_path(path, rgb(ink));
                    }
                    return;
                }
                Glyph::Pin => {
                    // Clean minimalist 45-degree pushpin centered optically inside 10x10
                    // matching Maximize (0.6..9.4) and Close (1.25..8.75) on weight and clarity.
                    let mut path = PathBuilder::stroke(px(1.2));
                    // Rounded pin top bar
                    path.move_to(p(5.8, 1.0));
                    path.line_to(p(9.0, 4.2));
                    // Tapered pin stem sides
                    path.move_to(p(6.4, 1.6));
                    path.line_to(p(4.2, 3.8));
                    path.move_to(p(8.4, 3.6));
                    path.line_to(p(6.2, 5.8));
                    // Crisp flanged collar
                    path.move_to(p(3.2, 2.8));
                    path.line_to(p(7.2, 6.8));
                    // Sharp needle down-left
                    path.move_to(p(5.2, 4.8));
                    path.line_to(p(1.4, 8.6));
                    if let Ok(path) = path.build() {
                        window.paint_path(path, rgb(ink));
                    }
                    return;
                }
                _ => {}
            }
            let mut path = PathBuilder::stroke(px(1.15));
            match glyph {
                Glyph::Minimize => {
                    path.move_to(p(0.7, 5.));
                    path.line_to(p(9.3, 5.));
                }
                Glyph::Close => {
                    path.move_to(p(1.25, 1.25));
                    path.line_to(p(8.75, 8.75));
                    path.move_to(p(8.75, 1.25));
                    path.line_to(p(1.25, 8.75));
                }
                _ => return,
            }
            if let Ok(path) = path.build() {
                window.paint_path(path, rgb(ink));
            }
        },
    ).size_full())
}

/// Existing glyphs always use ui_style::glyph. Only missing catalog identities
/// are extended here, using the same Fluent font, sizing, ink and slot metrics.
#[derive(Clone, Copy, Debug)]
pub enum Icon {
    Shared(Glyph),
    Home,
    Picture,
    Download,
    Dot(u32),
    Drive,
    SidebarDrive(Option<char>),
    Tag,
    Cloud,
    RecycleBin,
    Tools,
    FolderSize,
    Hidden,
    Collection,
    Bookmark,
    BookmarkFolder,
    FavoriteStar,
    FavoriteStarFill,
    BookmarkOverflow,
    CollectionMore,
    Shortcut,
    Compress,
    Terminal,
    RightPane,
    Details,
    List,
    Tree,
    SearchFolder { filled: bool },
    SearchContent(fm_settings::search_preferences::GlobalSearchMode),
    SinglePane,
    NewWindow,
    SplitVertical,
    PaneLayout(usize),
    SplitHorizontal,
    File { name: &'static str, directory: bool },
}
impl From<Glyph> for Icon {
    fn from(value: Glyph) -> Self {
        Self::Shared(value)
    }
}
impl Icon {
    pub fn render(self, t: &ThemeSnapshot, side: f32, ink: u32) -> Div {
        if let Self::Shared(icon) = self {
            return ui_style::glyph(icon, side, ink).size(px(side)).line_height(px(side))
                .font_weight(FontWeight::NORMAL);
        }
        if let Self::SearchContent(mode) = self {
            return search_mode_glyph::render(mode, side);
        }
        if let Self::SearchFolder { filled } = self {
            let edge = ui_style::blend(t.accent, t.text, 0.65);
            let face = ui_style::blend(t.accent, t.panel, 0.75);
            return search_scope_folder::render(side, edge, filled.then_some(face));
        }
        if let Self::BookmarkOverflow = self {
            return div().size(px(side)).relative().flex_none()
                .child(div().absolute().left_0().top(px(side * 0.15))
                    .child(ui_style::glyph(Glyph::ChevronRight, side * 0.7, ink)
                        .size(px(side * 0.7)).line_height(px(side * 0.7))))
                .child(div().absolute().left(px(side * 0.3)).top(px(side * 0.15))
                    .child(ui_style::glyph(Glyph::ChevronRight, side * 0.7, ink)
                        .size(px(side * 0.7)).line_height(px(side * 0.7))));
        }
        if matches!(self, Self::SplitVertical | Self::PaneLayout(_)) {
            let layout = if let Self::PaneLayout(index) = self { index } else { 1 };
            // All layout choices share the existing glyph slot, outline and stroke.
            return div().size(px(side)).flex_none().child(canvas(
                |bounds,_,_|bounds,
                move |_,bounds,window,_| {
                    let outer=Bounds::new(point(bounds.left()+px(side*0.025),bounds.top()+px(side*0.075)),
                        size(px(side*0.95),px(side*0.85)));
                    window.paint_quad(fill(outer,transparent_black()).corner_radii(px(side*0.1))
                        .border_widths(px(1.)).border_color(rgb(ink)));
                    let inner=Bounds::new(point(outer.left()+px(1.),outer.top()+px(1.)),
                        size((outer.size.width-px(2.)).max(px(0.)),(outer.size.height-px(2.)).max(px(0.))));
                    for &(x1,y1,x2,y2) in pane_diagram::dividers(layout) {
                        let vertical=x1==x2;
                        let divider=Bounds::new(
                            point(inner.left()+inner.size.width*x1-if vertical {px(0.5)} else {px(0.)},
                                inner.top()+inner.size.height*y1-if vertical {px(0.)} else {px(0.5)}),
                            size(if vertical {px(1.)} else {inner.size.width*(x2-x1)},
                                if vertical {inner.size.height*(y2-y1)} else {px(1.)}));
                        window.paint_quad(fill(divider,rgb(ink)));
                    }
                },
            ).size_full());
        }
        if let Self::RightPane = self {
            // A narrow filled side panel differs from the symmetric split-window icon.
            return div().size(px(side)).flex_none().child(canvas(
                |bounds,_,_|bounds,
                move |_,bounds,window,_| {
                    let outer=Bounds::new(point(bounds.left()+px(side*0.025),bounds.top()+px(side*0.075)),
                        size(px(side*0.95),px(side*0.85)));
                    window.paint_quad(fill(outer,transparent_black()).corner_radii(px(side*0.1))
                        .border_widths(px(1.)).border_color(rgb(ink)));
                    let panel=Bounds::new(point(outer.left()+outer.size.width*0.66,outer.top()+px(2.)),
                        size((outer.size.width*0.34-px(2.)).max(px(1.)),(outer.size.height-px(4.)).max(px(1.))));
                    window.paint_quad(fill(panel,rgb(ink)).corner_radii(px(side*0.035)));
                },
            ).size_full());
        }
        use destination_glyphs::Destination;
        let destination = match self {
            Self::Home => Some(Destination::Home),
            Self::Cloud => Some(Destination::Cloud),
            Self::RecycleBin => Some(Destination::Recycle),
            Self::Tools => Some(Destination::Tools),
            _ => None,
        };
        if let Some(symbol) = destination {
            return destination_glyphs::render(symbol, side, t);
        }
        if matches!(self, Self::Drive | Self::SidebarDrive(_)) {
            let letter = match self { Self::SidebarDrive(letter) => letter, _ => None };
            // A low drive enclosure: a sloped lid, a separate front face and one
            // status light. The drive letter belongs on the lid, not in a badge.
            let lid_ink = rgb(ui_style::blend(t.accent, t.text, 0.68));
            let lid_fill = rgb(ui_style::blend(t.accent, t.panel, 0.23));
            let front_fill = rgb(ui_style::blend(t.accent, t.panel, 0.50));
            let label_ink = rgb(ui_style::blend(t.accent, t.text, 0.33));
            let lamp = rgb(t.accent);
            return div().relative().size(px(side)).flex_none().child(canvas(
                |bounds,_,_|bounds,
                move |_,bounds,window,_| {
                    let p = |x:f32,y:f32| point(bounds.left()+px(side*x),bounds.top()+px(side*y));
                    let front=Bounds::new(p(0.045,0.57),size(px(side*0.91),px(side*0.28)));
                    window.paint_quad(fill(front,front_fill).corner_radii(px(side*0.10))
                        .border_widths(px(1.)).border_color(lid_ink));
                    for stroke in [false,true] {
                        let mut lid=if stroke {PathBuilder::stroke(px(1.))} else {PathBuilder::fill()};
                        lid.move_to(p(0.23,0.14));lid.line_to(p(0.77,0.14));
                        lid.curve_to(p(0.84,0.20),p(0.82,0.14));
                        lid.line_to(p(0.945,0.58));
                        lid.curve_to(p(0.90,0.65),p(0.975,0.65));
                        lid.line_to(p(0.10,0.65));
                        lid.curve_to(p(0.055,0.58),p(0.025,0.65));
                        lid.line_to(p(0.16,0.20));
                        lid.curve_to(p(0.23,0.14),p(0.18,0.14));lid.close();
                        if let Ok(path)=lid.build() {if stroke {window.paint_path(path,lid_ink)} else {window.paint_path(path,lid_fill)}}
                    }
                    let light=Bounds::new(p(0.76,0.72),size(px(side*0.055),px(side*0.055)));
                    window.paint_quad(fill(light,lamp).corner_radii(px(side*0.03)));
                    let slot=Bounds::new(p(0.15,0.735),size(px(side*0.25),px(0.8)));
                    window.paint_quad(fill(slot,lid_ink));
                    if letter.is_none() {
                        let platter=Bounds::new(p(0.37,0.28),size(px(side*0.26),px(side*0.26)));
                        window.paint_quad(fill(platter,transparent_black()).corner_radii(px(side*0.13))
                            .border_widths(px(1.)).border_color(lid_ink));
                    }
                },
            ).size_full()).when_some(letter, |d, letter| d.child(
                div().absolute().left_0().top(px(side*0.135)).w_full().h(px(side*0.49))
                    .flex().items_center().justify_center().font(ui_style::font(t))
                    .text_size(px(side*0.44)).font_weight(FontWeight::SEMIBOLD)
                    .line_height(px(side*0.49)).text_color(label_ink).child(letter.to_string())));
        }
        if let Self::NewWindow = self {
            // A single window plus a corner plus sign reads as create/open a new window.
            let surface=ui_style::surface(t,t.canvas);
            return div().size(px(side)).flex_none().child(canvas(
                |bounds,_,_|bounds,
                move|_,bounds,window,_|{
                    let frame=Bounds::new(point(bounds.left()+px(side*0.06),bounds.top()+px(side*0.21)),size(px(side*0.72),px(side*0.70)));
                    window.paint_quad(fill(frame,transparent_black()).corner_radii(px(side*0.09)).border_widths(px(1.)).border_color(rgb(ink)));
                    window.paint_quad(fill(Bounds::new(point(frame.left()+px(1.),frame.top()+px(side*0.19)),size(frame.size.width-px(2.),px(1.))),rgb(ink)));
                    let c=point(bounds.left()+px(side*0.77),bounds.top()+px(side*0.22));let arm=px(side*0.18);
                    window.paint_quad(fill(Bounds::new(point(c.x-arm-px(1.),c.y-arm-px(1.)),size(arm*2.+px(2.),arm*2.+px(2.))),surface));
                    window.paint_quad(fill(Bounds::new(point(c.x-arm,c.y-px(0.6)),size(arm*2.,px(1.2))),rgb(ink)));
                    window.paint_quad(fill(Bounds::new(point(c.x-px(0.6),c.y-arm),size(px(1.2),arm*2.)),rgb(ink)));
                },
            ).size_full());
        }
        if let Self::CollectionMore = self {
            return div().size(px(side)).child(canvas(|b,_,_|b,move|_,b,w,_|{
                let radius=side*0.075;for dy in [-0.25,0.,0.25]{let center=point(b.center().x,b.center().y+px(side*dy));w.paint_quad(fill(Bounds::new(point(center.x-px(radius),center.y-px(radius)),size(px(radius*2.),px(radius*2.))),rgb(ink)).corner_radii(px(radius)));}
            }).size_full());
        }
        if let Self::Dot(color) = self {
            return div()
                .size(px(side))
                .flex()
                .items_center()
                .justify_center()
                .child(div().size(px(14.)).rounded_full().bg(rgb(color)));
        }
        if let Self::File { name, directory } = self {
            return div()
                .size(px(side))
                .flex_shrink_0()
                .child(crate::ui_icons::file_icon(name, directory, side));
        }
        if let Self::BookmarkFolder = self {
            return div().relative().size(px(side)).flex_none().flex().items_center().justify_center()
                .child(crate::ui_icons::bundled_file_icon("", true, side))
                .child(div().absolute().right_0().bottom_0().size(px(side * 0.5)).rounded(px(side / 6.))
                    .bg(rgb(t.accent)).flex().items_center().justify_center()
                    .child(ui_style::glyph(Glyph::Pin, side * 7. / 18., t.on_accent)));
        }
        if let Self::FolderSize = self {
            return div()
                .relative()
                .size(px(side))
                .child(ui_style::glyph(Glyph::Folder, side * 0.88, ink)
                    .size(px(side * 0.88)).line_height(px(side * 0.88)))
                .child(
                    div()
                        .absolute()
                        .right_0()
                        .bottom_0()
                        .size(px(side * 0.58))
                        .rounded_full()
                        .bg(ui_style::surface(t, t.panel))
                        .child(ui_style::glyph(Glyph::Info, side * 0.58, ink)
                            .size(px(side * 0.58)).line_height(px(side * 0.58))),
                );
        }
        let code = match self {
            Self::Picture => "\u{e91b}",
            Self::Download => "\u{e896}",
            Self::Drive => "\u{eda2}",
            Self::Tag => "\u{e8ec}",
            Self::FolderSize => "\u{e8b7}",
            Self::Hidden => "\u{ed1a}",
            Self::Collection => "\u{e7b8}",
            Self::Bookmark => "\u{e8a4}",
            Self::FavoriteStar => "\u{e734}",
            Self::FavoriteStarFill => "\u{e735}",
            Self::Shortcut => "\u{e8a7}",
            Self::Compress => "\u{f012}",
            Self::Terminal => "\u{e756}",
            Self::Details => "\u{e8fd}",
            Self::List => "\u{ea37}",
            Self::Tree => "\u{e8a0}",
            Self::SinglePane => "\u{e737}",
            Self::SplitHorizontal => "\u{e8a5}",
            Self::Home | Self::Cloud | Self::RecycleBin | Self::Tools | Self::SearchFolder { .. } | Self::SearchContent(_) | Self::CollectionMore | Self::Shared(_) | Self::File { .. } | Self::Dot(_) | Self::BookmarkFolder | Self::BookmarkOverflow | Self::SplitVertical | Self::PaneLayout(_) | Self::RightPane | Self::SidebarDrive(_) | Self::NewWindow => unreachable!(),
        };
        let _ = t;
        div()
            .size(px(side)).line_height(px(side))
            .font_family("Segoe Fluent Icons")
            .text_size(px(side))
            .font_weight(FontWeight::NORMAL)
            .text_color(rgb(ink))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .child(code)
    }
}

pub fn icon_slot(icon: Icon, t: &ThemeSnapshot) -> Div {
    let m = super::metrics(t);
    div()
        .size(px(m.glyph_slot))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .child(icon.render(t, m.command_icon_size, t.text))
}

/// A flat control, ready for the host's semantic wrapper and captured command.
/// Disabled controls intentionally have no pointer affordance; host callbacks
/// must also gate invocation, as Browser::command_button already does.
pub fn action(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    icon: Icon,
    show_label: bool,
    enabled: bool,
    selected: bool,
    t: &ThemeSnapshot,
) -> Stateful<Div> {
    action_with_emphasis(id,label,icon,show_label,enabled,selected,false,t)
}
pub fn action_with_emphasis(id: impl Into<ElementId>, label: impl Into<SharedString>, icon: Icon,
    show_label: bool, enabled: bool, selected: bool, primary: bool, t: &ThemeSnapshot) -> Stateful<Div> {
    action_with_pending(id,label,icon,show_label,enabled,selected,primary,false,t)
}
/// Pending changes presentation only. The host keeps the command disabled until
/// the new directory identity is accepted; no pointer or hover affordance is added.
pub fn action_with_pending(id: impl Into<ElementId>, label: impl Into<SharedString>, icon: Icon,
    show_label: bool, enabled: bool, selected: bool, primary: bool, pending: bool,
    t: &ThemeSnapshot) -> Stateful<Div> {
    action_with_pending_tooltip(id,label,icon,show_label,enabled,selected,primary,pending,true,t)
}
/// The Browser supplies its own rich tooltip for selected actions. Register
/// exactly one builder while retaining the same control and command semantics.
pub(crate) fn action_with_pending_tooltip(id: impl Into<ElementId>, label: impl Into<SharedString>, icon: Icon,
    show_label: bool, enabled: bool, selected: bool, primary: bool, pending: bool,
    component_tooltip: bool, t: &ThemeSnapshot) -> Stateful<Div> {
    action_face(id, label, Some(icon), show_label, enabled, selected, primary, pending, component_tooltip, t)
}

pub(crate) fn action_face(id: impl Into<ElementId>, label: impl Into<SharedString>, icon: Option<Icon>,
    show_label: bool, enabled: bool, selected: bool, primary: bool, pending: bool,
    component_tooltip: bool, t: &ThemeSnapshot) -> Stateful<Div> {
    let m = super::metrics(t);
    let id = id.into();
    let nav = matches!(&id, ElementId::Name(name) if matches!(name.as_ref(), "back" | "forward" | "up" | "refresh"));
    let icon_size = if nav {super::ChromeRoles::TOOLBAR_ICON - 2.} else {super::ChromeRoles::TOOLBAR_ICON};
    let emphasized=primary && (enabled || pending);
    use ui_style::button::{Face, Tone};
    let tone = if primary { Tone::Primary } else if selected { Tone::Selected } else { Tone::Quiet };
    let mut face = Face::new(t, tone, enabled);
    if matches!(&id, ElementId::Name(name) if matches!(name.as_ref(), "new-tab" | "approved-tab-picker")) {
        face.hover = ui_style::blend(t.accent, t.canvas, 0.16);
    }
    let ink = if emphasized && pending { ui_style::color_math::readable(t.on_accent, t.accent, 4.5) } else { face.ink };
    let hint = label.into();
    let theme = t.clone();
    let tooltip = hint.to_string();
    face.feedback(div()
        .id(id)
        .h(px(super::ChromeRoles::TOOLBAR_CONTROL))
        .min_w(px(super::action_min_width(t)))
        .flex_shrink_0()
        .px(px(m.gap * 0.75))
        .rounded(px(m.control_radius))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(m.gap * 0.75))
        .text_size(px(super::ChromeRoles::TOOLBAR_LABEL))
        .line_height(px(super::ChromeRoles::TOOLBAR_CONTROL))
        .text_color(rgb(ink))
        .when(emphasized, |d|d.bg(rgb(t.accent)))
        .when(selected && !primary, |d| d.bg(ui_style::surface(t, face.fill))))
        .children(icon.map(|icon| div().size(px(super::ChromeRoles::TOOLBAR_ICON_SLOT))
            .flex_none().flex().items_center().justify_center().child(icon.render(t, icon_size, ink))))
        .when(show_label, |d| d.child(hint))
        .when(component_tooltip, |d| d.tooltip(move |_, cx| {
            cx.new(|_| ui_style::Hint {
                text: tooltip.clone(),
                theme: theme.clone(),
            })
            .into()
        }))
}

/// One fixed action slot and ink size for every sidebar group heading.
pub fn sidebar_heading_action(id: impl Into<ElementId>, glyph: Glyph, label: impl Into<String>, t: &ThemeSnapshot) -> Stateful<Div> {
    let m = super::metrics(t);
    let side = m.control_height;
    let theme = t.clone();
    let label = label.into();
    div().id(id).size(px(side)).flex_none().flex().items_center().justify_center().cursor_pointer()
        .rounded(px(m.control_radius)).hover(|d|d.bg(rgb(t.selected)))
        .tooltip(move |_, cx| cx.new(|_| ui_style::Hint { text: label.clone(), theme: theme.clone() }).into())
        .child(ui_style::glyph(glyph,12.,t.muted).size(px(12.)).line_height(px(12.)))
}
pub fn separator(t: &ThemeSnapshot) -> Div {
    div()
        .flex_shrink_0()
        .w(px(1.))
        .h(px(super::metrics(t).control_height * 0.6))
        .mx(px(t.gap * 0.5))
        .bg(rgb(t.border))
}

pub fn type_badge(
    name: &str,
    directory: bool,
    label: impl Into<SharedString>,
    t: &ThemeSnapshot,
) -> Div {
    let (fill, ink) = ui_style::type_badge_colors(t, name, directory);
    let m = super::metrics(t);
    div()
        .h(px((t.details_font_size * 1.5 + 4.).ceil().max(30.)))
        .w(px(78.))
        .flex_shrink_0()
        .px(px(m.gap))
        .rounded(px(m.badge_radius.min(m.control_radius)))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(t.details_font_size))
        .bg(ui_style::surface(t, fill))
        .text_color(rgb(ink))
        .child(label.into())
}

#[cfg(test)]
mod tooltip_registration_tests {
    use super::*;
    use ::core::prelude::v1::test;
    #[test]
    fn host_tooltips_replace_component_registration_without_duplicate_builder() {
        let theme = fm_settings::Preferences::default().theme(1);
        for (id, icon) in [("new-file-window",Icon::NewWindow),("split-workspace",Icon::SplitVertical),("folder-size-menu",Icon::FolderSize)] {
            let _control = action_with_pending_tooltip(id,id,icon,true,true,false,false,false,false,&theme)
                .tooltip(|_,_| panic!("construction must not execute the host tooltip builder"));
        }
    }
    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected="calling tooltip more than once on the same element is not supported")]
    fn default_component_still_registers_its_tooltip() {
        let theme = fm_settings::Preferences::default().theme(1);
        let _control = action_with_pending("default-tooltip","default",Icon::NewWindow,true,true,false,false,false,&theme)
            .tooltip(|_,_| panic!("construction must not execute tooltip builder"));
    }
}

pub(crate) fn toolbar_action_face(id: &'static str, label: String, glyph: Glyph, show_icon: bool,
    show_label: bool, enabled: bool, checked: bool, pending: bool, t: &ThemeSnapshot) -> Stateful<Div> {
    let icon = show_icon.then(|| match id {
        "collection" => Icon::Collection,
        "preview-pane" => Icon::RightPane,
        "new-file-window" => Icon::NewWindow,
        "split-workspace" => Icon::SplitVertical,
        "folder-size-menu" => Icon::FolderSize,
        _ => glyph.into(),
    });
    action_face(id, label, icon, show_label, enabled, checked, id == "toolbar-new-folder", pending,
        !matches!(id, "new-file-window" | "split-workspace" | "folder-size-menu"), t)
        .when(id == "toolbar-new-folder", |d| d.gap(px(super::metrics(t).gap)).mr(px(4.)))
        .when(matches!(id, "back" | "forward" | "up" | "refresh" | "search" | "new-tab"), |d| d.min_w(px(super::metrics(t).control_height)))
        .when(id == "split-workspace" || (show_label && matches!(id, "toolbar-new-folder" | "sort-menu" | "view-menu" | "filter-menu")), |d|
            d.child(ui_style::glyph(Glyph::ChevronDown, super::ChromeRoles::CHEVRON,
                if id == "toolbar-new-folder" && (enabled || pending) { t.on_accent } else { t.muted })))
}

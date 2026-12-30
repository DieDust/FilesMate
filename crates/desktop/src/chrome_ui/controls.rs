use crate::{ui_catalog::Glyph, ui_style};
use fm_contracts::ThemeSnapshot;
use gpui::{prelude::*, *};
#[path="pane_diagram.rs"]
mod pane_diagram;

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

/// Keep the native caption slot and inset the artwork optically within it.
pub(crate) fn caption_icon(glyph: Glyph, ink: u32) -> Div {
    ui_style::glyph(glyph, 12., ink).size(px(10.))
}

/// Commands share artwork. Only live data (drive letters, file types, custom
/// colours and pane arrangements) needs additional rendering here.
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
        if crate::ui_icons::locations::enabled(t) {
            use crate::ui_icons::locations::{ShellLocation, icon};
            match self {
                Self::Home => return icon(ShellLocation::Home, Glyph::Home, side, ink),
                Self::RecycleBin => return icon(ShellLocation::RecycleBin, Glyph::Recycle, side, ink),
                Self::SearchFolder { filled: false } | Self::BookmarkFolder => {
                    return Self::File { name: "", directory: true }.render(t, side, ink);
                }
                Self::Drive => return icon(ShellLocation::Drive, Glyph::Drive, side, ink),
                _ => {}
            }
        }
        if let Self::SearchFolder { filled } = self {
            let glyph = if filled { Glyph::FolderTree } else { Glyph::Folder };
            return ui_style::glyph(glyph, side, ui_style::blend(t.accent, t.text, 0.65));
        }
        if let Self::PaneLayout(layout) = self {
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
        if let Self::SidebarDrive(letter) = self {
            let edge = ink;
            let label_ink = rgb(ink);
            return ui_style::glyph(Glyph::Drive, side, edge).relative().when_some(letter, |d, letter| d.child(
                div().absolute().left_0().top(px(side*0.125)).w_full().h(px(side*0.44))
                    .flex().items_center().justify_center().font(ui_style::font(t))
                    .text_size(px(side*0.39)).font_weight(FontWeight::SEMIBOLD)
                    .line_height(px(side*0.44)).text_color(label_ink).child(letter.to_string())));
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
        let glyph = match self {
            Self::Shared(glyph) => glyph,
            Self::Home => Glyph::Home,
            Self::Cloud => Glyph::Cloud,
            Self::RecycleBin => Glyph::Recycle,
            Self::Tools => Glyph::Tools,
            Self::Drive => Glyph::Drive,
            Self::NewWindow => Glyph::NewWindow,
            Self::Picture => Glyph::Picture,
            Self::Download => Glyph::Download,
            Self::Tag => Glyph::Tag,
            Self::FolderSize => Glyph::FolderSize,
            Self::Hidden => Glyph::Hidden,
            Self::Collection => Glyph::Collection,
            Self::CollectionMore => Glyph::MoreVertical,
            Self::Bookmark => Glyph::Bookmark,
            Self::BookmarkFolder => Glyph::BookmarkFolder,
            Self::BookmarkOverflow => Glyph::Overflow,
            Self::FavoriteStar => Glyph::Star,
            Self::FavoriteStarFill => Glyph::StarFill,
            Self::Shortcut => Glyph::Shortcut,
            Self::Compress => Glyph::Compress,
            Self::Terminal => Glyph::Terminal,
            Self::Details => Glyph::Details,
            Self::List => Glyph::List,
            Self::Tree => Glyph::Tree,
            Self::RightPane => Glyph::RightPane,
            Self::SinglePane => Glyph::SinglePane,
            Self::SplitVertical => Glyph::SplitVertical,
            Self::SplitHorizontal => Glyph::SplitHorizontal,
            Self::SearchContent(mode) => {
                use fm_settings::search_preferences::GlobalSearchMode;
                match mode {
                    GlobalSearchMode::Files => Glyph::Folder,
                    GlobalSearchMode::Text => Glyph::Document,
                    GlobalSearchMode::Both => Glyph::FolderText,
                }
            }
            Self::SearchFolder { .. } | Self::File { .. }
            | Self::Dot(_) | Self::PaneLayout(_) | Self::SidebarDrive(_) => unreachable!(),
        };
        ui_style::glyph(glyph, side, ink)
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
    let command = if t.explorer && icon.is_some() {
        ui_style::explorer::command(&id, icon_size, if enabled { t.text } else { t.disabled }, enabled, t)
    } else { None };
    let primary = primary && !t.explorer;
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
            .flex_none().flex().items_center().justify_center()
            .child(command.unwrap_or_else(|| icon.render(t, icon_size, ink)))))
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
    show_label: bool, enabled: bool, checked: bool, pending: bool, primary_new: bool, t: &ThemeSnapshot) -> Stateful<Div> {
    let icon = show_icon.then(|| match id {
        "collection" => Icon::Collection,
        "preview-pane" => Icon::RightPane,
        "new-file-window" => Icon::NewWindow,
        "split-workspace" => Icon::SplitVertical,
        "folder-size-menu" => Icon::FolderSize,
        _ => glyph.into(),
    });
    action_face(id, label, icon, show_label, enabled, checked, primary_new && id == "toolbar-new-folder", pending,
        !matches!(id, "new-file-window" | "split-workspace" | "folder-size-menu"), t)
        .when(id == "toolbar-new-folder", |d| d.gap(px(super::metrics(t).gap)).mr(px(4.)))
        .when(t.explorer && id == "toolbar-new-folder", |d| d.relative().child(
            div().absolute().right(px(-2.)).top(px(5.)).w(px(1.)).h(px(20.))
                .bg(rgb(ui_style::explorer::divider(t)))))
        .when(matches!(id, "back" | "forward" | "up" | "refresh" | "search" | "new-tab"), |d| d.min_w(px(super::metrics(t).control_height)))
        .when(id == "split-workspace" || (show_label && matches!(id, "toolbar-new-folder" | "sort-menu" | "view-menu" | "filter-menu")), |d|
            d.child(ui_style::glyph(Glyph::ChevronDown, super::ChromeRoles::CHEVRON,
                if primary_new && id == "toolbar-new-folder" && !t.explorer && (enabled || pending) { t.on_accent } else { t.muted })))
}

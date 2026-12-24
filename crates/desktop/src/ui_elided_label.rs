//! Single-line labels measured against their final layout width, not intrinsic text width.
use gpui::{prelude::*, *};
#[path = "search_spans.rs"]
pub(crate) mod spans;
#[path="search_ink70.rs"]
mod search_ink;
pub(crate) use search_ink::SearchInk;

pub(crate) fn limit_tab_title(caption: &str, limit: Option<u8>) -> std::borrow::Cow<'_, str> {
    match limit.filter(|limit| *limit > 0).and_then(|limit| caption.char_indices().nth(usize::from(limit))) {
        Some((end, _)) => format!("{}…", &caption[..end]).into(),
        None => caption.into(),
    }
}

/// A split view occupies one top tab. Divide its character limit in visual
/// order, independently of focus, and preserve the ordinary ellipsis convention.
pub(crate) fn split_tab_title(name: &str, limit: Option<u8>, index: usize, count: usize) -> std::borrow::Cow<'_, str> {
    let Some(total) = limit.filter(|&v| v > 0).map(usize::from) else { return name.into() };
    if count < 2 { return limit_tab_title(name, limit); }
    let share = total / count + usize::from(index < total % count);
    // Zero here is an exhausted share, distinct from the automatic setting.
    if share == 0 && !name.is_empty() { return "…".into(); }
    limit_tab_title(name, Some(share as u8))
}

#[cfg(test)]
mod tab_title_tests {
    use super::{limit_tab_title, split_tab_title};

    #[test]
    fn a_split_tab_shares_one_limit_in_stable_visual_order() {
        for count in 2..=4 {
            for limit in 1..=64 {
                let original = "設".repeat(70);
                let lengths: Vec<_> = (0..count).map(|index| {
                    let text = split_tab_title(&original, Some(limit), index, count);
                    text.strip_suffix('…').unwrap().chars().count()
                }).collect();
                assert_eq!(lengths.iter().sum::<usize>(), usize::from(limit));
                assert!(lengths.windows(2).all(|pair| pair[0] >= pair[1] && pair[0] - pair[1] <= 1));
            }
        }
        assert_eq!(split_tab_title("资料与图标", Some(10), 0, 3), "资料与图…");
        assert_eq!(split_tab_title("Library", Some(10), 1, 3), "Lib…");
        assert_eq!(split_tab_title("短", Some(10), 2, 3), "短");
        assert_eq!(split_tab_title("Library", Some(1), 1, 2), "…");
        assert_eq!(split_tab_title("Library", Some(0), 1, 2), "Library");
        assert_eq!(split_tab_title("Library", None, 3, 4), "Library");
    }

    #[test]
    fn automatic_and_explicit_limits_keep_whole_chinese_characters() {
        assert_eq!(limit_tab_title("资料", None), "资料");
        assert_eq!(limit_tab_title("资料", Some(0)), "资料");
        assert_eq!(limit_tab_title("资料", Some(2)), "资料");
        assert_eq!(limit_tab_title("资料库", Some(2)), "资料…");
        assert_eq!(limit_tab_title("Video", Some(3)), "Vid…");
    }

    #[test]
    fn long_tab_title_counts_characters_before_measuring_width() {
        let caption = "史".repeat(70);
        assert_eq!(limit_tab_title(&caption, Some(64)), format!("{}…", "史".repeat(64)));
        assert_eq!(limit_tab_title(&caption, Some(0)), caption);
    }
}

pub(crate) fn tab_title_width(caption: &str, size: f32, font: Font, color: Hsla, w: &Window) -> f32 {
    let run = TextRun {
        len: caption.len(), font, color, background_color: None,
        underline: None, strikethrough: None,
    };
    f32::from(w.text_system().shape_line(caption.to_owned().into(), px(size), &[run], None).width)
}

pub(crate) fn excerpt_card(theme:&fm_contracts::ThemeSnapshot)->Div {
    div().min_w_0().rounded(px(crate::ui_style::CornerRadii::new(theme).row)).bg(Hsla::from(rgb(theme.accent)).opacity(0.065)).px(px(6.)).py(px(1.))
}

#[derive(Clone, Copy)]
pub enum Elide { Middle, Tail, Directory, Timestamp }
#[path="quick_directory_label.rs"]
pub(crate) mod directory_label;
pub struct ElidedLabel { search: SearchInk, painted_ranges: Vec<std::ops::Range<usize>>, text: SharedString, font_size: f32, mode: Elide, right_aligned: bool, centered_ink: bool, name_hit: Option<(crate::item_interaction::NameHit, usize)>, hit_end: usize, name_hover: bool, inherit_line_height: bool, clipped_tooltip: Option<fm_contracts::ThemeSnapshot> }
pub fn label(text: impl Into<SharedString>, font_size: f32, mode: Elide) -> ElidedLabel {
    ElidedLabel { search: Default::default(), painted_ranges: Vec::new(), text: text.into(), font_size, mode, right_aligned: false, centered_ink: false, name_hit: None, hit_end: 0, name_hover: false, inherit_line_height: false, clipped_tooltip: None }
}
impl ElidedLabel {
    pub(crate) fn with_search_matches(mut self, ranges:Vec<std::ops::Range<usize>>, color:Hsla)->Self { self.search=SearchInk::new(ranges,color);self }
    /// Match an existing text row without changing every other label's default.
    pub fn with_inherited_line_height(mut self) -> Self { self.inherit_line_height = true; self }
    pub fn with_name_hit(mut self, hit: crate::item_interaction::NameHit, name_bytes: usize) -> Self {
        self.name_hit = Some((hit, name_bytes)); self
    }
    pub fn with_name_hover(mut self, enabled: bool) -> Self { self.name_hover = enabled; self }
    pub fn with_clipped_tooltip(mut self, theme: Option<&fm_contracts::ThemeSnapshot>) -> Self {
        self.clipped_tooltip = theme.cloned();
        self
    }
    pub fn align_right(mut self) -> Self { self.right_aligned=true; self.centered_ink=false; self }
    /// Only compact badges opt in; file-name and right-aligned labels keep their origins.
    pub fn align_center_ink(mut self) -> Self { self.right_aligned=false; self.centered_ink=true; self }
    fn origin(&self, bounds: Bounds<Pixels>, line: &ShapedLine) -> Point<Pixels> {
        if self.centered_ink {
            let ink_height=(line.ascent+line.descent).max(px(1.));
            point(bounds.left()+(bounds.size.width-line.width)/2.,
                bounds.top()+(bounds.size.height-ink_height)/2.)
        } else if self.right_aligned { point((bounds.right()-line.width).max(bounds.left()), bounds.top()) }
        else { bounds.origin }
    }
    fn shape_line(&mut self, bounds: Bounds<Pixels>, w: &mut Window) -> ShapedLine {
        let style = w.text_style();
        let font = style.font();
        let color = style.color;
        let shape = |value: SharedString, w: &mut Window| {
            let run = TextRun { len: value.len(), font: font.clone(), color,
                background_color: None, underline: None, strikethrough: None };
            w.text_system().shape_line(value, px(self.font_size), &[run], None)
        };
        self.painted_ranges.clear();
        let full = shape(self.text.clone(), w);
        // A details column can extend beyond a narrow pane. Elide file names
        // against the same visible edge that clips their paint and hit regions.
        let limit = if self.name_hit.is_some() || matches!(self.mode,Elide::Directory) {
            bounds.size.width.min((w.content_mask().bounds.right() - bounds.left()).max(px(0.)))
        } else { bounds.size.width }.max(px(0.));
        if full.width <= limit {
            self.hit_end = self.name_hit.as_ref().map_or(0, |(_, len)| (*len).min(self.text.len()));
            self.painted_ranges.clone_from(&self.search.ranges);
            return full;
        }
        // In a column narrower than the ellipsis itself, paint no partial glyph.
        if self.centered_ink && shape("\u{2026}".into(), w).width > limit {
            self.hit_end=0; return shape("".into(), w);
        }
        if matches!(self.mode, Elide::Directory) {
            let chosen=directory_label::shortened(&self.text,|value|shape(value.to_owned().into(),w).width<=limit);
            return shape(chosen.into(),w);
        }
        let mut text = self.text.as_ref();
        if matches!(self.mode, Elide::Timestamp) {
            if let Some((clock_minutes, _)) = text.rsplit_once(':') {
                if let Some((date, _)) = clock_minutes.split_once(' ') {
                    let minutes = shape(clock_minutes.to_owned().into(), w);
                    if minutes.width <= limit { return minutes; }
                    let date_line = shape(date.to_owned().into(), w);
                    if date_line.width <= limit { return date_line; }
                    text = date;
                }
            }
        }
        let chars: Vec<char> = text.chars().collect();
        let candidate = |keep: usize| -> SharedString {
            match self.mode {
                Elide::Tail | Elide::Timestamp => format!("{}\u{2026}", chars[..keep].iter().collect::<String>()).into(),
                Elide::Middle | Elide::Directory => {
                    let first = keep * 3 / 5;
                    let last = keep - first;
                    format!("{}\u{2026}{}", chars[..first].iter().collect::<String>(),
                        chars[chars.len()-last..].iter().collect::<String>()).into()
                }
            }
        };
        let mut low = 0;
        let mut high = chars.len();
        while low < high {
            let mid = (low + high + 1) / 2;
            if shape(candidate(mid), w).width <= limit { low = mid; } else { high = mid - 1; }
        }
        let (prefix, suffix) = match self.mode {
            Elide::Tail | Elide::Timestamp => (low, 0),
            Elide::Middle | Elide::Directory => (low * 3 / 5, low - low * 3 / 5),
        };
        self.hit_end = self.name_hit.as_ref().map_or(0, |(_, len)|
            fm_contracts::item_interaction::elided_name_prefix_end(&self.text, *len, prefix, suffix));
        let displayed=candidate(low);
        if self.search.ranges.is_empty(){return shape(displayed,w);}
        let lead=chars[..prefix].iter().map(|c|c.len_utf8()).sum::<usize>();
        let tail=self.text.len()-chars[chars.len()-suffix..].iter().map(|c|c.len_utf8()).sum::<usize>();
        self.painted_ranges=spans::project(&self.search.ranges,&[(0..lead,0),(tail..self.text.len(),lead+"…".len())]);
        shape(displayed,w)
    }
}
pub(crate) fn clipped_file_name_hint(text: String, theme: &fm_contracts::ThemeSnapshot,
    bounds: Bounds<Pixels>, w: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let bounds = bounds.intersect(&w.content_mask().bounds);
    if cx.has_active_drag() || bounds.size.width <= px(0.) || bounds.size.height <= px(0.) {
        return None;
    }
    let theme = theme.clone();
    let mut hint = div().id("clipped-file-name").size_full().tooltip(move |_, cx| {
        cx.new(|_| crate::ui_style::Hint { text: text.clone(), theme: theme.clone() }).into()
    }).into_any_element();
    hint.prepaint_as_root(bounds.origin, bounds.size.map(AvailableSpace::Definite), w, cx);
    Some(hint)
}

impl IntoElement for ElidedLabel {
    type Element = Self;
    fn into_element(self) -> Self { self }
}
impl Element for ElidedLabel {
    type RequestLayoutState = ();
    type PrepaintState = (ShapedLine, Vec<Hitbox>, Option<AnyElement>);
    fn id(&self) -> Option<ElementId> { None }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> { None }
    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, w: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.min_size.width = px(0.).into();
        let height = if self.inherit_line_height {
            w.text_style().line_height.to_pixels(px(self.font_size).into(), w.rem_size())
        } else { px((self.font_size * 1.5).ceil()) };
        style.size.height = height.into();
        (w.request_layout(style, [], cx), ())
    }
    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), w: &mut Window, cx: &mut App) -> Self::PrepaintState {
        let line = self.shape_line(bounds, w);
        let hitboxes = if let Some((hit, _)) = &self.name_hit {
            crate::item_interaction::record_name_hit(hit, bounds,
                [Bounds::new(self.origin(bounds, &line), size(line.x_for_index(self.hit_end), bounds.size.height))], w);
            crate::item_interaction::name_hover_hitboxes(self.name_hover, hit, w)
        } else { Vec::new() };
        let hint = self.clipped_tooltip.as_ref().and_then(|theme| {
            (line.text != self.text).then(|| clipped_file_name_hint(self.text.to_string(), theme, bounds, w, cx))
        }).flatten();
        (line, hitboxes, hint)
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), state: &mut Self::PrepaintState, w: &mut Window, cx: &mut App) {
        let (line, hitboxes, hint) = state;
        if let Some(hint) = hint { hint.paint(w, cx); }
        let origin = self.origin(bounds, line);
        let paint_height=if self.centered_ink {(line.ascent+line.descent).max(px(1.))}else{bounds.size.height};
        self.search.paint(line,&self.painted_ranges,origin,paint_height,w);
        line.paint(origin, paint_height, w, cx).ok();
        if crate::item_interaction::name_hovered(hitboxes, w) {
            crate::item_interaction::paint_name_underline(line, origin, bounds.size.height, self.hit_end, bounds, w);
        }
    }
}

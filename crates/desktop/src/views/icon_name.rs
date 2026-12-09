//! View-specific two-line filename drawing, using the inherited shared font and color.
use gpui::{prelude::*, *};
pub struct IconName {
    search: crate::ui_elided_label::SearchInk,
    name: String,
    is_dir: bool,
    font_size: f32,
    height: f32,
    name_hit: Option<crate::item_interaction::NameHit>,
    name_hover: bool,
    clipped_tooltip: Option<fm_contracts::ThemeSnapshot>,
}
pub fn label(name: String, is_dir: bool, font_size: f32, height: f32) -> IconName {
    IconName {
        search: Default::default(),
        name,
        is_dir,
        font_size,
        height,
        name_hit: None,
        name_hover: false,
        clipped_tooltip: None,
    }
}
impl IconName {
    pub(crate) fn with_search_matches(mut self,ranges:Vec<std::ops::Range<usize>>,color:Hsla)->Self {
        self.search=crate::ui_elided_label::SearchInk::new(ranges,color);self
    }
    pub fn with_name_hover(mut self, enabled: bool) -> Self { self.name_hover = enabled; self }
    pub fn with_clipped_tooltip(mut self, theme: Option<&fm_contracts::ThemeSnapshot>) -> Self {
        self.clipped_tooltip = theme.cloned();
        self
    }
    pub fn with_name_hit(mut self, hit: crate::item_interaction::NameHit) -> Self {
        self.name_hit = Some(hit); self
    }
}
impl IntoElement for IconName {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}
impl Element for IconName {
    type RequestLayoutState = ();
    type PrepaintState = (Vec<(ShapedLine,Vec<std::ops::Range<usize>>)>, Vec<Hitbox>, Option<AnyElement>);
    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        w: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.min_size.width = px(0.).into();
        style.size.height = px(self.height).into();
        (w.request_layout(style, [], cx), ())
    }
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        w: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let style = w.text_style();
        let font = style.font();
        let color = style.color;
        let shape = |text: &str, w: &mut Window| {
            w.text_system().shape_line(
                text.to_owned().into(),
                px(self.font_size),
                &[TextRun {
                    len: text.len(),
                    font: font.clone(),
                    color,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                }],
                None,
            )
        };
        let lines = super::name_layout::two_lines_mapped(
            &self.name,
            self.is_dir,
            f32::from(bounds.size.width),
            |s| f32::from(shape(s, w).width),
        );
        let shown = lines.iter().map(|part| part.prefix + part.suffix).sum::<usize>();
        let hint = self.clipped_tooltip.as_ref().and_then(|theme| {
            (shown < self.name.len()).then(|| crate::ui_elided_label::clipped_file_name_hint(
                self.name.clone(), theme, bounds, w, cx))
        }).flatten();
        let mut start=0;
        let lines: Vec<_> = lines.into_iter().filter(|l|!l.text.is_empty()).map(|l| {
            if self.search.ranges.is_empty() {return (shape(&l.text,w),Vec::new());}
            let end=self.name.len();
            let ranges=crate::ui_elided_label::spans::project(&self.search.ranges,&[
                (start..start+l.prefix,0),(end-l.suffix..end,l.text.len()-l.suffix)]);
            start+=l.prefix;
            (shape(&l.text,w), ranges)
        }).collect();
        let height = px(self.height / 2.);
        let hitboxes = if let Some(hit) = &self.name_hit {
            crate::item_interaction::record_name_hit(hit, bounds, lines.iter().enumerate().map(|(index, (line,_))| {
                Bounds::new(point(bounds.left() + (bounds.size.width - line.width).max(px(0.)) / 2.,
                    bounds.top() + height * index), size(line.width, height))
            }), w);
            crate::item_interaction::name_hover_hitboxes(self.name_hover, hit, w)
        } else { Vec::new() };
        (lines, hitboxes, hint)
    }
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        state: &mut Self::PrepaintState,
        w: &mut Window,
        cx: &mut App,
    ) {
        let height = px(self.height / 2.);
        let (lines, hitboxes, hint) = state;
        if let Some(hint) = hint { hint.paint(w, cx); }
        let hovered = crate::item_interaction::name_hovered(hitboxes, w);
        for (index, (line,ranges)) in lines.iter_mut().enumerate() {
            let origin = point(
                bounds.left() + (bounds.size.width - line.width).max(px(0.)) / 2.,
                bounds.top() + height * index,
            );
            self.search.paint(line,ranges,origin,height,w);
            line.paint(origin, height, w, cx).ok();
            if hovered {
                crate::item_interaction::paint_name_underline(line, origin, height, line.len(), bounds, w);
            }
        }
    }
}

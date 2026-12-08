//! Shared inert source reader. Uses shaped glyph widths, never a byte/ASCII estimate.
use super::{body_style, markdown_view::colors};
use gpui::{prelude::*, *};
#[path="text_reader_policy.rs"] pub(crate) mod policy;
#[path="text_find_model.rs"] pub(crate) mod find_model;
#[path="text_find_ui.rs"] pub(crate) mod find_ui;
#[path="markdown239_landmarks.rs"] pub(super) mod markdown239_landmarks;
#[path="text_vertical_rail.rs"] mod vertical_rail;
#[path="text_reader_line.rs"] mod line_content;
#[path="text_reader_menu.rs"] mod selection_menu;
pub(crate) use policy::{is_markdown, is_standalone_code};
use fm_contracts::ThemeSnapshot;
use fm_application::preview_model::markdown::CodeToken;
use std::{cell::{Cell, RefCell}, rc::Rc};

#[derive(Clone)] pub(crate) struct Binding {pub session:u64,pub file:fm_contracts::LocatedFile,pub frame:crate::semantic::Frame,pub parent:u64}
#[derive(Clone)] struct WeakBinding {session:u64,file:fm_contracts::LocatedFile,frame:std::rc::Weak<RefCell<crate::semantic::FrameData>>,parent:u64}
impl WeakBinding {fn upgrade(&self)->Option<Binding>{Some(Binding{session:self.session,file:self.file.clone(),frame:self.frame.upgrade()?,parent:self.parent})}}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]struct Selection{anchor:usize,focus:usize}
pub(crate) struct State {
    pub(crate) scroll: ScrollHandle,
    pub(crate) generation: u64,
    source: std::sync::Arc<str>,
    document:u64,
    pub(crate) active:bool,
    binding:Option<WeakBinding>,
    node_base:u64,
    vertical:ScrollHandle,
    body_focus:Option<FocusHandle>,open_focus:Option<FocusHandle>,vertical_focus:Option<FocusHandle>,
    vertical_grab:Rc<Cell<Option<f32>>>,horizontal_grab:Rc<Cell<Option<f32>>>,
    markdown239:Option<Rc<RefCell<markdown239_landmarks::Landmarks>>>,
    find:find_ui::Search,
    selection:Option<Selection>,dragging:bool,
    menu: Option<selection_menu::Menu>,
    size: f32,
    wrap: bool,
    width: f32,
    lines: Vec<policy::Line>,
    line_widths:Vec<f32>,height_prefix:Vec<f32>,layout_width:f32,viewport_probe:Rc<Cell<f32>>,
}
impl Default for State {
    fn default() -> Self { Self {scroll:Default::default(),generation:1,source:std::sync::Arc::from(""),document:1,active:false,binding:None,node_base:(1<<44)|(crate::next()<<5),vertical:Default::default(),body_focus:None,open_focus:None,vertical_focus:None,vertical_grab:Rc::new(Cell::new(None)),horizontal_grab:Rc::new(Cell::new(None)),markdown239:None,find:Default::default(),selection:None,dragging:false,menu:None,size:0.,wrap:true,width:0.,lines:Vec::new(),line_widths:Vec::new(),height_prefix:vec![0.],layout_width:0.,viewport_probe:Rc::new(Cell::new(0.))} }
}
pub(crate) type Shared = Rc<RefCell<State>>;
impl State {
    pub(crate) fn reset(&mut self) {
        self.markdown239=None;
        self.size=0.;self.generation=self.generation.wrapping_add(1);self.document=self.document.wrapping_add(1);self.deactivate();
        self.scroll=ScrollHandle::new();self.vertical=ScrollHandle::new();self.find=Default::default();self.selection=None;self.dragging=false;self.horizontal_grab.set(None);self.vertical_grab.set(None);self.height_prefix=vec![0.];self.layout_width=0.;
        self.source = "".into();
        self.lines = Vec::new();
        self.line_widths = Vec::new();
    }
    pub(crate) fn stop_find(&mut self){self.find=Default::default();self.deactivate();}
    pub(super) fn deactivate(&mut self) {
        self.active = false;
        self.menu = None;
    }
    fn selected_text(&self) -> Option<&str> {
        let selection = self.selection?;
        policy::selected_text(&self.source, selection.anchor, selection.focus)
    }
    fn select_all(&mut self) {
        self.selection = Some(Selection { anchor: 0, focus: self.source.len() });
        self.dragging = false;
    }
    pub(crate) fn find_is_open(&self) -> bool { self.find.open }
    pub(super) fn line_count(&self) -> usize { self.lines.len() }
    pub(super) fn char_count(&self) -> usize { self.source.chars().count() }
    pub(crate) fn scroll_to_top(&self) { self.set_y(0.); }
    pub(crate) fn scroll_to_bottom(&self) {
        let max = f32::from(self.vertical.max_offset().height).max(0.);
        self.set_y(f64::from(max));
    }
    pub(crate) fn scroll_ratio(&self) -> (f32, bool) {
        let max = f32::from(self.vertical.max_offset().height).max(0.);
        if max <= 1. { return (0., false); }
        let y = (-f32::from(self.vertical.offset().y)).clamp(0., max);
        ((y / max).clamp(0., 1.), true)
    }
    pub(crate) fn set_scroll_ratio(&self, ratio: f32) {
        let max = f32::from(self.vertical.max_offset().height).max(0.);
        if max > 0. {
            self.set_y(f64::from(max * ratio.clamp(0., 1.)));
        }
    }
    pub(crate) fn scroll_step(&self, direction: f32) {
        let max = f32::from(self.vertical.max_offset().height).max(0.);
        if max <= 0. { return; }
        let viewport = f32::from(self.vertical.bounds().size.height).max(160.);
        let step = (viewport * 0.35).max(self.size.max(14.) * 4.);
        let current = (-f32::from(self.vertical.offset().y)).clamp(0., max);
        self.set_y(f64::from((current + direction * step).clamp(0., max)));
    }
    pub(crate) fn body_is_focused(&self, w: &Window) -> bool {
        self.body_focus.as_ref().is_some_and(|focus| focus.is_focused(w))
    }
    pub(crate)fn markdown_heading239(&self,source:&str,preferred:Option<usize>)->Option<usize>{let m=self.markdown239.as_ref()?.borrow();if m.source()!=source{return None}m.resolve(-f32::from(self.vertical.offset().y),f32::from(self.vertical.max_offset().height),preferred)}
    pub(super) fn top_source_byte(&self, source: &str) -> Option<usize> {
        if self.source.as_ref() != source { return None; }
        let y = -f32::from(self.vertical.offset().y);
        let row = self.height_prefix.partition_point(|offset| *offset <= y).saturating_sub(1);
        self.lines.get(row.min(self.lines.len().saturating_sub(1))).map(|line| line.start())
    }
    pub(crate)fn scroll_to_byte239(&self,source:&str,byte:usize,w:&mut Window,cx:&mut App)->bool{
        if self.source.as_ref()!=source||byte>source.len()||!source.is_char_boundary(byte){return false;}
        let Some(index)=self.lines.partition_point(|line| line.start() <= byte).checked_sub(1)else{return false};let target=self.height_prefix.get(index).copied().unwrap_or(0.);self.vertical.set_offset(point(px(0.),px(-target)));w.refresh();cx.refresh_windows();true
    }
    pub(crate) fn set_y(&self,value:f64)->bool{
        if !value.is_finite(){return false;}let max=f32::from(self.vertical.max_offset().height).max(0.);self.vertical.set_offset(point(px(0.),px(-(value as f32).clamp(0.,max))));true
    }
    pub(crate) fn set(&self, value:f64) -> bool {
        let old=self.scroll.offset();
        let Some(x)=policy::offset(value,f32::from(self.scroll.max_offset().width),self.wrap)else{return false;};
        self.scroll.set_offset(point(px(x),old.y));true
    }
    fn bind(&mut self,binding:Binding){if self.binding.as_ref().is_some_and(|old|old.session!=binding.session||old.file!=binding.file){self.reset();}self.binding=Some(WeakBinding{session:binding.session,file:binding.file,frame:Rc::downgrade(&binding.frame),parent:binding.parent});}
    fn sync(&mut self,source:&str,size:f32,wrap:bool,viewport_width:f32,gap:f32,compact:bool,w:&mut Window) {
        let viewport_width=if viewport_width.is_finite(){viewport_width.max(1.)}else{1.};
        let changed=self.source.as_ref()!=source;let size_changed=self.size!=size;let wrap_changed=self.wrap!=wrap;
        if !changed && !size_changed && !wrap_changed && (self.layout_width-viewport_width).abs()<1. {return;}
        let handles_changed=changed||size_changed||wrap_changed;
        if handles_changed{self.generation=self.generation.wrapping_add(1);self.scroll=ScrollHandle::new();self.vertical=ScrollHandle::new();self.horizontal_grab.set(None);self.vertical_grab.set(None);}
        if changed {self.document=self.document.wrapping_add(1);self.find=Default::default();self.selection=None;self.dragging=false;self.menu=None;}
        if changed || self.lines.is_empty() {
            self.lines = policy::lines(source);
            self.source = std::sync::Arc::from(source);
        }
        if changed || size_changed {
            self.line_widths = self.lines.iter().map(|line| policy::estimated_width(line.text(source), size)).collect();
            self.size = size;
        }
        if !wrap && handles_changed {
            self.width = if self.lines.len() > 2048 {
                self.line_widths.iter().copied().fold(0.0, f32::max)
            } else {
                self.lines.iter().map(|line| {
                    let text = line.text(source);
                    let run = TextRun{len:text.len(),font:gpui::font("Consolas"),color:rgb(0).into(),background_color:None,underline:None,strikethrough:None};
                    f32::from(w.text_system().shape_line(text.to_owned().into(), px(size), &[run], None).width)
                }).fold(0.0, f32::max)
            };
        }
        let gutter=if compact {0.} else {(self.lines.len().to_string().len() as f32*size*0.65+gap).max(28.)};
        let wrap_width=(viewport_width-gutter-gap*if compact {1.2} else {4.}).max(1.);
        self.height_prefix=policy::line_height_prefix(&self.line_widths,wrap_width,size*1.6,wrap);
        self.layout_width=viewport_width;self.wrap=wrap;
    }
}
#[derive(Clone)]
pub(super) struct FindMatches {
    pub hits: Rc<[std::ops::Range<usize>]>,
    pub active: Option<usize>,
    pub jump: Option<usize>,
}

pub(super) fn bind_rendered_find(
    shared: &Shared, binding: Binding, source: Option<&std::sync::Arc<str>>,
    theme: &ThemeSnapshot, cx: &mut App,
) -> (FindMatches, FocusHandle) {
    let focus = {
        let mut state = shared.borrow_mut();
        state.bind(binding);
        state.active = true;
        if let Some(source) = source.filter(|source| !std::sync::Arc::ptr_eq(source, &state.source)) {
            state.source = source.clone();
            state.find.needs_restart = state.find.open;
        }
        state.body_focus.get_or_insert_with(|| cx.focus_handle()).clone()
    };
    find_ui::ensure(shared, theme, cx);
    let mut state = shared.borrow_mut();
    let matches = FindMatches { hits: state.find.hits.clone(), active: state.find.active, jump: state.find.jump.take() };
    (matches, focus)
}

pub(crate) fn render(source:&str,tokens:&[CodeToken],theme:&ThemeSnapshot,wrap:bool,shared:&Shared,w:&mut Window,cx:&mut App,binding:Binding)->Div {
    let prose = binding.file.path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("txt"));
    if prose {
        let mut reader_theme = theme.clone();
        reader_theme.details_font_size = theme.details_font_size.max(theme.font_size * 1.04);
        render239(source,tokens,&reader_theme,wrap,shared,w,cx,binding,None,false)
    } else {
        render239(source,tokens,theme,wrap,shared,w,cx,binding,None,false)
    }
}
pub(crate) fn render_quick(source:&str,theme:&ThemeSnapshot,shared:&Shared,w:&mut Window,cx:&mut App,binding:Binding)->Div {
    render239(source,&[],theme,true,shared,w,cx,binding,None,true)
}
pub(crate) fn render_markdown239(source:&str,tokens:&[CodeToken],theme:&ThemeSnapshot,wrap:bool,shared:&Shared,w:&mut Window,cx:&mut App,binding:Binding,targets:&[(usize,usize)])->Div {render239(source,tokens,theme,wrap,shared,w,cx,binding,Some(targets),false)}
fn render239(source:&str,tokens:&[CodeToken],theme:&ThemeSnapshot,wrap:bool,shared:&Shared,w:&mut Window,cx:&mut App,binding:Binding,targets:Option<&[(usize,usize)]>,compact:bool)->Div {
    let fill = theme.panel;
    let palette = colors::surface(theme, fill);
    let theme = &palette;
    let gutter_divider = rgba((theme.border << 8) | 0x66);
    let internet_shortcut=binding.file.path.extension().and_then(|ext|ext.to_str()).is_some_and(|ext|ext.eq_ignore_ascii_case("url"));
    let shortcut_url=internet_shortcut.then(||policy::internet_shortcut_url(source)).flatten();
    let measured_width={let state=shared.borrow();f32::from(state.vertical.bounds().size.width)};
    let viewport_width=if measured_width>1.{measured_width}else{f32::from(w.viewport_size().width)};
    {let mut state=shared.borrow_mut();state.bind(binding.clone());state.sync(source,theme.details_font_size,wrap,viewport_width,theme.gap,compact,w);state.viewport_probe.set(viewport_width);state.active=true;
        if state.body_focus.is_none(){state.body_focus=Some(cx.focus_handle());}if state.open_focus.is_none(){state.open_focus=Some(cx.focus_handle());}if state.vertical_focus.is_none(){state.vertical_focus=Some(cx.focus_handle());}}
    let measured239={let mut s=shared.borrow_mut();match targets{
        None=>{s.markdown239=None;None},Some(targets)=>{
            if !s.markdown239.as_ref().is_some_and(|m|m.borrow().matches(source,targets)){s.markdown239=Some(Rc::new(RefCell::new(markdown239_landmarks::Landmarks::new(s.source.clone(),targets))));}
            let m=s.markdown239.as_ref().unwrap().clone();let starts=s.lines.iter().map(|line|line.start()).collect::<Vec<_>>();let frame=m.borrow_mut().begin(s.generation,&starts);Some((m,frame,s.vertical.clone()))
        }
    }};
    find_ui::ensure(shared,theme,cx);
    let mut state=shared.borrow_mut();
    let size=theme.details_font_size;
    let gutter=if compact {0.} else {(state.lines.len().to_string().len() as f32*size*0.65+theme.gap+10.).max(38.)};
    let prose = !compact && binding.file.path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("txt"));
    let font = if compact || prose { crate::ui_style::font(theme) } else { gpui::font("Consolas") };
    let dark=colors::dark_surface(fill);
    let mut rows=div().min_w_full().flex().flex_col().flex_shrink_0()
        .when(wrap,|d|d.w_full()).when(!wrap,|d|d.w(px(state.width+gutter+theme.gap*5.+2.)))
        .font(font.clone()).text_size(px(size)).line_height(px(size * if prose { 1.72 } else { 1.64 })).text_color(rgb(theme.text))
        .px(px(theme.gap*if compact {0.75} else {1.25})).pt(px(theme.gap*if compact {0.5} else {1.1}))
        .pb(px(body_style::hud_clearance(theme)));
    if let Some(byte)=state.find.jump.take(){if let Some(index)=state.lines.partition_point(|line|line.start()<=byte).checked_sub(1){let target=state.height_prefix.get(index).copied().unwrap_or(0.);state.vertical.set_offset(point(px(0.),px(-target)));}}
    let line_count=state.lines.len();
    let scroll_y=(-f32::from(state.vertical.offset().y)).max(0.);
    let viewport_height=f32::from(state.vertical.bounds().size.height);
    let visible=if measured239.is_some(){0..line_count}else if viewport_height>0.{policy::visible_rows(&state.height_prefix,scroll_y,viewport_height,12)}else{0..line_count.min(160)};
    let before=state.height_prefix.get(visible.start).copied().unwrap_or(0.);
    let total=state.height_prefix.last().copied().unwrap_or(0.);
    let after=(total-state.height_prefix.get(visible.end).copied().unwrap_or(total)).max(0.);
    if before>0.{rows=rows.child(div().w_full().h(px(before)).flex_none());}
    for index in visible.clone() {
        let row=state.lines[index];
        let line=row.text(&state.source);
        let start=&row.start();
        let line_end=start+line.len();
        let first_token=tokens.partition_point(|token|token.range.end<=*start);
        let last_token=tokens.partition_point(|token|token.range.start<line_end);
        let syntax=tokens[first_token..last_token].iter().filter_map(|token| {
            let begin=token.range.start.max(*start);let end=token.range.end.min(start+line.len());
            (begin<end).then(||(begin-start..end-start,HighlightStyle{
                color:Some(rgb(colors::readable(if dark{token.dark}else{token.light},fill,4.5)).into()),
                font_weight:(if dark{token.dark_bold}else{token.bold}).then_some(FontWeight::BOLD),
                font_style:(if dark{token.dark_italic}else{token.italic}).then_some(FontStyle::Italic),..Default::default()}))
        }).collect::<Vec<_>>();
        let first=state.find.hits.partition_point(|hit|hit.end<=*start);
        let last=state.find.hits.partition_point(|hit|hit.start<line_end);
        let matches=state.find.hits[first..last].iter().map(|hit|hit.start.max(*start)-start..hit.end.min(line_end)-start).collect::<Vec<_>>();
        let selected=state.selection.and_then(|selection|policy::selected_range(state.source.as_ref(),selection.anchor,selection.focus))
            .and_then(|range|{let begin=range.start.max(*start);let end=range.end.min(line_end);(begin<end).then_some(begin-*start..end-*start)});
        let links=if internet_shortcut {
            shortcut_url.as_ref().filter(|range|range.start>=*start&&range.end<=line_end)
                .map(|range|vec![range.start-*start..range.end-*start]).unwrap_or_default()
        }else{policy::http_links(line)};
        let syntax_ranges=syntax.iter().map(|(range,_)|range.clone()).collect::<Vec<_>>();
        let segments=find_model::segments(line.len(),&syntax_ranges,&matches,selected.as_ref(),&links);
        let text_color=theme.text;
        let active_local = state.find.active.and_then(|a| a.checked_sub(first)).filter(|&i| i < matches.len());
        let runs=segments.into_iter().map(|segment|{
            let active=segment.hit.is_some_and(|hit|state.find.active==Some(first+hit));
            let mut font=font.clone();let mut color=segment.syntax.map_or_else(||rgb(text_color).into(),|index|syntax[index].1.color.unwrap_or(rgb(text_color).into()));
            if segment.link.is_some(){color=rgb(theme.accent).into();}
            if active{font.weight=FontWeight::SEMIBOLD;}
            if let Some(syntax_index)=segment.syntax{if syntax[syntax_index].1.font_weight==Some(FontWeight::BOLD){font.weight=FontWeight::BOLD;}if syntax[syntax_index].1.font_style==Some(FontStyle::Italic){font.style=FontStyle::Italic;}}
            // Search hits are rendered as crisp vertically-inset rounded highlight pills behind the text
            // so consecutive matching lines never merge into a solid wall.
            TextRun{len:segment.range.len(),font,color,background_color:if segment.selected{Some(rgba((theme.accent<<8)|0x99).into())}else{None},
                underline:segment.link.map(|_|UnderlineStyle{thickness:px(1.),color:Some(color),wavy:false}),strikethrough:None}
        }).collect::<Vec<_>>();
        let text=line_content::styled_line(line,runs,rgb(text_color).into());let layout=text.layout().clone();
        let landmarks=measured239.as_ref().and_then(|(m,frame,scroll)|m.borrow().line(index).map(|blocks|(m.clone(),*frame,scroll.clone(),blocks.to_vec())));
        let row_start=*start;let down_text:std::sync::Arc<str>=line.into();let move_text=down_text.clone();let row_links=links.clone();let down_state=shared.clone();let move_state=shared.clone();let up_state=shared.clone();let out_state=shared.clone();
        let hl_layout=layout.clone();let hl_matches=matches;let hl_accent=theme.accent;
        let down_layout=layout.clone();let move_layout=layout;let down_focus=state.body_focus.as_ref().unwrap().clone();let row_height=(state.height_prefix[index+1]-state.height_prefix[index]).max(size*1.6);
        rows=rows.child(div().id(("text-reader-line",index)).relative()
            .when_some(landmarks,|row,(model,frame,scroll,blocks)|row.child(canvas(move|bounds,_,_|{let top=f32::from(bounds.top()-scroll.bounds().top()-scroll.offset().y);model.borrow_mut().record(frame,&blocks,top);},|_,_,_,_|{}).absolute().top_0().left_0().size_full()))
            .w_full().min_w_0().min_h(px(row_height)).flex().items_start().flex_shrink_0().gap(px(theme.gap * 1.15))
            .when(!compact, |d| d.child(div().w(px(gutter)).flex_shrink_0().pr(px(10.)).text_right()
                .font_family("Consolas").text_size(px((size - 1.).max(11.5)))
                .border_r_1().border_color(gutter_divider)
                .text_color(rgba((theme.muted << 8) | 0xb0)).child((index+1).to_string())))
            .child(div().relative().flex_1().min_w_0().when(wrap,|d|d.whitespace_normal()).when(!wrap,|d|d.whitespace_nowrap()).cursor_text().track_focus(&down_focus)
                .when(!hl_matches.is_empty(), |d| {
                    let hit_fill = rgba((hl_accent << 8) | if dark { 0x38 } else { 0x2a });
                    let active_fill = rgba((hl_accent << 8) | if dark { 0x6c } else { 0x4e });
                    let active_border = rgba((hl_accent << 8) | if dark { 0xd8 } else { 0xc8 });
                    d.child(
                        canvas(
                            |_, _, _| (),
                            move |_, _, window, _| {
                                let lh = f32::from(hl_layout.line_height());
                                if lh <= 1. {
                                    return;
                                }
                                let text_bounds = hl_layout.bounds();
                                let v_inset = (lh * 0.14).clamp(2.5, 4.0);
                                let pill_h = (lh - v_inset * 2.).max(11.);
                                let radius = px(4.5);
                                let h_pad = 2.0_f32;
                                let paint_pill = |window: &mut Window, x0: f32, x1: f32, y: f32, is_active: bool| {
                                    if x1 <= x0 + 0.5 {
                                        return;
                                    }
                                    let rect = Bounds::new(
                                        point(px(x0), px(y + v_inset)),
                                        gpui::size(px(x1 - x0), px(pill_h)),
                                    );
                                    if is_active {
                                        window.paint_quad(
                                            gpui::fill(rect, active_fill)
                                                .corner_radii(radius)
                                                .border_widths(px(1.))
                                                .border_color(active_border),
                                        );
                                    } else {
                                        window.paint_quad(gpui::fill(rect, hit_fill).corner_radii(radius));
                                    }
                                };
                                for (i, range) in hl_matches.iter().enumerate() {
                                    let Some(p0) = hl_layout.position_for_index(range.start) else { continue; };
                                    let Some(p1) = hl_layout.position_for_index(range.end) else { continue; };
                                    let is_active = active_local == Some(i);
                                    let y0 = f32::from(p0.y);
                                    let y1 = f32::from(p1.y);
                                    if (y1 - y0).abs() <= 1.5 {
                                        paint_pill(window, f32::from(p0.x) - h_pad, f32::from(p1.x) + h_pad, y0, is_active);
                                    } else {
                                        paint_pill(window, f32::from(p0.x) - h_pad, f32::from(text_bounds.right()), y0, is_active);
                                        let mut y = y0 + lh;
                                        while y + 1.5 < y1 {
                                            paint_pill(window, f32::from(text_bounds.left()), f32::from(text_bounds.right()), y, is_active);
                                            y += lh;
                                        }
                                        paint_pill(window, f32::from(text_bounds.left()), f32::from(p1.x) + h_pad, y1, is_active);
                                    }
                                }
                            },
                        )
                        .absolute()
                        .inset_0(),
                    )
                })
                .on_mouse_down(MouseButton::Left,move|event,w,cx|{
                    w.focus(&down_focus);let byte=policy::clamp_byte(&down_text,down_layout.index_for_position(event.position).unwrap_or_else(|index|index));
                    if event.modifiers.control||event.modifiers.platform{if let Some(range)=row_links.iter().find(|range|range.contains(&byte)){let url=&down_text[range.clone()];if policy::safe_http_url(url){cx.open_url(url);}cx.stop_propagation();return;}}
                    let absolute=row_start+byte;let mut state=down_state.borrow_mut();state.selection=Some(Selection{anchor:absolute,focus:absolute});state.dragging=true;drop(state);cx.refresh_windows();cx.stop_propagation();
                })
                .on_mouse_move(move|event,_,cx|{if event.pressed_button!=Some(MouseButton::Left)||!move_state.borrow().dragging{return;}let byte=policy::clamp_byte(&move_text,move_layout.index_for_position(event.position).unwrap_or_else(|index|index));if let Some(selection)=move_state.borrow_mut().selection.as_mut(){selection.focus=row_start+byte;}cx.refresh_windows();cx.stop_propagation();})
                .on_mouse_up(MouseButton::Left,move|_,_,_|up_state.borrow_mut().dragging=false)
                .on_mouse_up_out(MouseButton::Left,move|_,_,_|out_state.borrow_mut().dragging=false)
                .child(text)));
    }
    if after>0.{rows=rows.child(div().w_full().h(px(after)).flex_none());}
    let vertical=state.vertical.clone();let vertical_measure=vertical.clone();let horizontal=state.scroll.clone();let horizontal_wheel=horizontal.clone();let viewport_probe=state.viewport_probe.clone();let focus=state.body_focus.as_ref().unwrap().clone();let pointer=focus.clone();drop(state);
    let key_state=shared.clone();
    let menu_state = shared.clone();
    let cancel_menu = shared.clone();
    let menu_theme = theme.clone();
    let reader = div().bg(rgb(fill))
        .relative().min_w_0().min_h_0().w_full().flex_1().flex().flex_col().overflow_hidden()
        .track_focus(&focus)
        .capture_action(move |_: &crate::CancelTask, w, cx| {
            if selection_menu::dismiss(&cancel_menu, w, cx) { cx.stop_propagation(); }
        })
        .on_key_down(move|e,w,cx|{if reader_key(&key_state,e,w,cx){cx.stop_propagation();}else if !compact {find_ui::key(&key_state,e,w,cx);}})
        .on_mouse_down(MouseButton::Right, move |event, w, cx| {
            if menu_state.borrow().selected_text().is_some() {
                selection_menu::open(&menu_state, event.position, &menu_theme, w, cx);
                cx.stop_propagation();
            }
        })
        .child(div().flex().w_full().flex_1().min_w_0().min_h_0().overflow_hidden()
            .child(div().id("text-reader-vertical").flex_1().min_w_0().min_h_0().h_full().overflow_y_scroll().overflow_x_hidden().track_scroll(&vertical)
                .on_mouse_down(MouseButton::Left,move|_,w,_|w.focus(&pointer))
                .child(div().id("source-reader-horizontal").min_w_0().w_full().overflow_x_scroll().track_scroll(&horizontal)
                    .on_scroll_wheel(move|event,_,cx|{
                        let delta=event.delta.pixel_delta(px(40.));let mods=event.modifiers;
                        if mods.control||mods.alt||mods.platform{return;}
                        match policy::wheel_axis(f32::from(delta.x),f32::from(delta.y),mods.shift){
                            Some(policy::WheelAxis::Vertical)=>{
                                let value=(-f32::from(vertical.offset().y)-f32::from(delta.y)).clamp(0.,f32::from(vertical.max_offset().height).max(0.));
                                vertical.set_offset(point(px(0.),px(-value)));cx.refresh_windows();cx.stop_propagation();
                            }
                            Some(policy::WheelAxis::Horizontal)=>{
                                let change=if delta.x==px(0.){delta.y}else{delta.x};
                                let value=(-f32::from(horizontal_wheel.offset().x)-f32::from(change)).clamp(0.,f32::from(horizontal_wheel.max_offset().width).max(0.));
                                horizontal_wheel.set_offset(point(px(-value),horizontal_wheel.offset().y));cx.refresh_windows();cx.stop_propagation();
                            }
                            None=>{}
                        }
                    }).child(rows)))
            .child(vertical_rail::render(shared.clone(),&binding,theme,cx)))
        .child(canvas(|_,_,_|{},move|_,_,_,cx|{
            let measured=f32::from(vertical_measure.bounds().size.width);let previous=viewport_probe.get();
            if measured>1.&&(measured-previous).abs()>1.{viewport_probe.set(measured);cx.defer(|cx|cx.refresh_windows());}
        }).absolute().top_0().left_0().size_full())
        .children(selection_menu::overlay(shared, w));
    div().bg(rgb(fill)).size_full().min_w_0().min_h_0().flex_1().flex().flex_col()
        .child(reader)
}

/// The same actual horizontal handle is used by mouse, keyboard and public UIA.
/// Host places this at the viewport bottom, independently of vertical text height.
pub(crate) fn rail(state:Shared,id:u64,route:crate::semantic::Route,focus:FocusHandle,frame:&crate::semantic::Frame,
    theme:&ThemeSnapshot,notify:Rc<dyn Fn(&mut App)>)->crate::semantic::Semantic {
    let handle=state.borrow().scroll.clone();let maximum=f32::from(handle.max_offset().width).max(0.);
    let value=(-f32::from(handle.offset().x)).clamp(0.,maximum);
    let bounds=Rc::new(Cell::new(Bounds::<Pixels>::default()));let measured=bounds.clone();let pressed=bounds.clone();
    let grab=state.borrow().horizontal_grab.clone();let paint_grab=grab.clone();let press_grab=grab.clone();
    let paint_handle=handle.clone();let key_state=state.clone();let press_state=state.clone();
    let paint_notify=notify.clone();let press_notify=notify.clone();let key_notify=notify.clone();
    let key_focus=focus.clone();let mouse_focus=focus.clone();let theme=theme.clone();
    let rail=div().id(("text-reader-horizontal-rail",id)).w_full().min_w_0().h(px(12.)).flex_none().track_focus(&focus)
        .child(canvas(move|b,_,_|measured.set(b),move|b,_,w,cx|{
            let max=f32::from(paint_handle.max_offset().width).max(0.);
            if (max-maximum).abs()>0.5 {let update=paint_notify.clone();cx.defer(move|cx|update(cx));}
            let width=f32::from(b.size.width);
            let geometry=crate::scrollbar::Geometry::new(width,width+max);let left=geometry.thumb_top(-f32::from(paint_handle.offset().x));
            let height=crate::scrollbar::animated_width("text-horizontal-rail-width",b,paint_grab.get().is_some(),theme.animation_ms,theme.reduce_motion,w);
            let alpha=crate::scrollbar::opacity("reader-horizontal-fade",b,f32::from(paint_handle.offset().x),max,paint_grab.get().is_some(),theme.reduce_motion,w,cx);
            w.paint_quad(fill(b,crate::scrollbar::ink(theme.raised,alpha)));
            w.paint_quad(fill(Bounds::new(point(b.left()+px(left),b.top()+(b.size.height-px(height))/2.),size(px(geometry.thumb),px(height))),crate::scrollbar::ink(theme.muted,alpha)).corner_radii(px(height/2.)));
            let drag=paint_grab.clone();let scroll=paint_handle.clone();let update=paint_notify.clone();
            w.on_mouse_event(move|e:&MouseMoveEvent,phase,_,cx|{
                if phase!=DispatchPhase::Capture{return;}let Some(offset)=drag.get()else{return;};
                if e.pressed_button!=Some(MouseButton::Left){drag.set(None);return;}
                let maximum=f32::from(scroll.max_offset().width).max(0.);let g=crate::scrollbar::Geometry::new(width,width+maximum);
                let x=g.scroll_at(f32::from(e.position.x-b.left())-offset);
                scroll.set_offset(point(px(-x),scroll.offset().y));update(cx);cx.stop_propagation();
            });
            let drag=paint_grab.clone();w.on_mouse_event(move|_:&MouseUpEvent,phase,_,_|{if phase==DispatchPhase::Capture{drag.set(None);}});
        }).size_full())
        .on_mouse_down(MouseButton::Left,move|e,w,cx|{
            let b=pressed.get();let s=press_state.borrow();let maximum=f32::from(s.scroll.max_offset().width).max(0.);
            let width=f32::from(b.size.width);let g=crate::scrollbar::Geometry::new(width,width+maximum);
            let position=f32::from(e.position.x-b.left());let left=g.thumb_top(-f32::from(s.scroll.offset().x));
            let offset=if position>=left&&position<=left+g.thumb{position-left}else{g.thumb/2.};press_grab.set(Some(offset));
            s.set(g.scroll_at(position-offset)as f64);w.focus(&mouse_focus);press_notify(cx);cx.stop_propagation();
        })
        .on_key_down(move|e:&KeyDownEvent,w,cx|{
            if !key_focus.is_focused(w){return;}let s=key_state.borrow();let old=-f32::from(s.scroll.offset().x);
            let value=match e.keystroke.key.as_str(){"left"=>old-40.,"right"=>old+40.,"home"=>0.,"end"=>f32::from(s.scroll.max_offset().width),_=>return};
            s.set(value as f64);key_notify(cx);cx.stop_propagation();
        });
    crate::semantic::element(rail,id,1,fm_platform_windows::accessibility::Role::Slider,
        "文本水平滚动条",Some(route),Some(focus),frame).numeric(value as f64,0.,maximum as f64)
}

pub(crate) const NODE_BASE:u64=6_000_000;
pub(crate) fn supported(path:&std::path::Path)->bool {
    matches!(path.extension().and_then(|s|s.to_str()).unwrap_or("").to_ascii_lowercase().as_str(),
        "txt" | "log" | "nfo" | "rst" | "rtf" | "gz" | "csv" | "tsv" | "md" | "markdown" | "mdown"
        | "json" | "jsonc" | "xml" | "yaml" | "yml" | "toml" | "ini" | "cfg" | "conf" | "lock"
        | "rs" | "py" | "js" | "cjs" | "mjs" | "ts" | "tsx" | "jsx" | "c" | "cpp" | "cc"
        | "h" | "hpp" | "cs" | "java" | "kt" | "go" | "sh" | "bash" | "cmd" | "bat" | "ps1" | "psm1"
        | "rb" | "php" | "lua" | "swift" | "dart" | "zig" | "proto" | "graphql" | "sql"
        | "css" | "scss" | "less" | "htm" | "html" | "svelte" | "vue"
        | "xlsx" | "xlsm" | "xltx" | "xltm")
}

pub(crate) fn type_label(path:&std::path::Path,source:bool)->&'static str {fm_settings::localization::tr(policy::type_label(path,source))}

fn reader_key(state: &Shared, event: &KeyDownEvent, w: &Window, cx: &mut App) -> bool {
    let mut state = state.borrow_mut();
    if !state.active || !state.body_is_focused(w) { return false; }
    let mods = event.keystroke.modifiers;
    let key = event.keystroke.key.as_str();
    if mods.control || mods.platform {
        match key {
            "a" => state.select_all(),
            "c" => {
                let Some(text) = state.selected_text() else { return false; };
                cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
            }
            _ => return false,
        }
    } else if !mods.modified() {
        let y = -f32::from(state.vertical.offset().y);
        let page = f32::from(state.vertical.bounds().size.height);
        let target = match key {
            "up" => y - state.size * 1.6,
            "down" => y + state.size * 1.6,
            "pageup" => y - page,
            "pagedown" => y + page,
            "home" => 0.,
            "end" => f32::from(state.vertical.max_offset().height),
            _ => return false,
        };
        state.set_y(f64::from(target));
    } else {
        return false;
    }
    drop(state);
    cx.refresh_windows();
    true
}

/// All text-search controls and the vertical rail use the same public host route.
pub(crate) fn semantic(inner:impl IntoElement,kind:find_ui::Kind,label:&str,focus:FocusHandle,binding:&Binding,state:&Shared)->crate::semantic::Semantic {
    let s=state.borrow();let generation=(!matches!(kind,find_ui::Kind::Open)).then_some(s.generation);let id=s.node_base+kind as u64;drop(s);
    crate::semantic::element(inner,id,binding.parent,match kind{find_ui::Kind::Query=>fm_platform_windows::accessibility::Role::TextInput,find_ui::Kind::Vertical=>fm_platform_windows::accessibility::Role::Slider,_=>fm_platform_windows::accessibility::Role::Button},label,
        Some(crate::semantic::Route::TextReader{session:binding.session,file:binding.file.clone(),generation,state:state.clone(),kind}),Some(focus),&binding.frame)
}
pub(crate) fn open_button(state:Shared,binding:Binding,theme:&ThemeSnapshot,cx:&App)->AnyElement {
    let label = fm_settings::localization::tr("preview.find.label");
    let hint = format!("{label} · Ctrl+F");
    let hint_theme = theme.clone();
    if state.borrow().open_focus.is_none(){state.borrow_mut().open_focus=Some(cx.focus_handle());}
    let focus=state.borrow().open_focus.as_ref().unwrap().clone();let pointer=focus.clone();let keyboard=focus.clone();let click=state.clone();let key=state.clone();
    let open = state.borrow().find.open;
    let face = crate::ui_style::button::Face::new(
        theme,
        if open { crate::ui_style::button::Tone::Selected } else { crate::ui_style::button::Tone::Quiet },
        true,
    );
    let icon_color = if open {
        colors::readable(theme.accent, face.fill, 4.5)
    } else {
        face.ink
    };
    let row = face.feedback(div().id(("text-find-open",state.borrow().node_base)).size(px(28.)).flex_shrink_0().flex().items_center().justify_center().rounded(px(crate::ui_style::CornerRadii::new(theme).control))
        .when(open, |d| d.bg(rgb(face.fill)))
        .text_color(rgb(icon_color))
        .track_focus(&focus).tab_stop(true))
        .on_mouse_down(MouseButton::Left,move|_,w,_|w.focus(&pointer))
        .on_click(move|event,w,cx|{if !event.is_keyboard(){find_ui::native(&click,find_ui::Kind::Open,fm_platform_windows::accessibility::Action::Click,None,w,cx);}cx.stop_propagation();})
        .on_key_down(move|event,w,cx|{if keyboard.is_focused(w)&&!event.is_held&&!event.keystroke.modifiers.modified()&&matches!(event.keystroke.key.as_str(),"enter"|"space"){find_ui::native(&key,find_ui::Kind::Open,fm_platform_windows::accessibility::Action::Click,None,w,cx);cx.stop_propagation();}})
        .child(crate::ui_style::glyph_inherited(crate::ui_catalog::Glyph::Search, 13.))
        .tooltip({ let hint = hint.clone(); move |_, cx| cx.new(|_| crate::ui_style::Hint { text: hint.clone(), theme: hint_theme.clone() }).into() });
    semantic(row,find_ui::Kind::Open,&hint,focus,&binding,&state).into_any_element()
}

pub(crate) fn find_editor(state: &Shared) -> Option<AnyElement> {
    let state = state.borrow();
    state.find.controls.clone().filter(|_| state.find.open).map(IntoElement::into_any_element)
}

pub(crate) fn find_tools(state: &Shared, binding: Binding, theme: &ThemeSnapshot, cx: &App) -> AnyElement {
    find_editor(state).unwrap_or_else(|| open_button(state.clone(), binding, theme, cx))
}

pub(crate) fn find_bar(state: &Shared, theme: &ThemeSnapshot) -> Option<AnyElement> {
    Some(super::common_header::type_toolbar(theme, Some(find_editor(state)?), None)
        .h_auto().min_h(px(crate::input::PREVIEW_FIND_HEIGHT + 8.)).py(px(4.)).into_any_element())
}

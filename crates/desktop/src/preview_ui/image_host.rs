//! Real image/animation actions owned by the independent preview session.
use super::{PreviewWindow, PaneMode, body_style, image_tools};
use crate::semantic;
use fm_contracts::ThemeSnapshot;
use gpui::{prelude::*, *};
use std::{rc::Rc, sync::Arc, time::{Duration,Instant}};

impl PreviewWindow {
    pub(super) fn start_animation_clock(&mut self,cx:&mut Context<Self>) {
        self.animation_task=None;
        if !self.image_animated || !self.animation_playback.playing || self.mode!=PaneMode::Preview {return;}
        let file=self.file.clone();let generation=self.load_generation;
        self.animation_task=Some(cx.spawn(async move |owner,cx| {
            let mut previous=Instant::now();let mut was_visible=owner.update(cx,|s,_|super::animation_visible::visible(s.hwnd)).unwrap_or(false);
            loop {
                let wait=owner.update(cx,|s,_|if super::animation_visible::visible(s.hwnd){s.animation_playback.next_delay_ms()}else{250}).unwrap_or(250);
                Timer::after(Duration::from_millis(wait)).await;
                let now=Instant::now();let elapsed=now.duration_since(previous).as_millis().min(u128::from(u64::MAX))as u64;previous=now;
                let(keep,shown)=owner.update(cx,|s,cx| {
                    if s.file!=file || s.load_generation!=generation || !s.available || !s.image_animated
                        || s.mode!=PaneMode::Preview || !s.animation_playback.playing {return(false,false);}
                    let visible=super::animation_visible::visible(s.hwnd);if visible&&was_visible{let frame=s.animation_playback.frame();let time=s.animation_playback.position_ms/250;s.animation_playback.advance(elapsed);if frame!=s.animation_playback.frame()||time!=s.animation_playback.position_ms/250||!s.animation_playback.playing{cx.notify();}}
                    (s.animation_playback.playing,visible)
                }).unwrap_or((false,false));was_visible=shown;
                if !keep {break;}
            }
        }));
    }
    pub(super) fn set_image_zoom_percent(&mut self, percent: u16, cx: &mut Context<Self>) {
        if !self.available || self.mode != PaneMode::Preview || self.image.is_none() || self.media.is_some() || self.pdf_page_size.is_some() {
            return;
        }
        let target = (f32::from(percent) / 100.).clamp(0.25, 4.0);
        self.image_zoom = target;
        self.image_detail.fit = false;
        self.image_pan.borrow_mut().cancel_drag();
        self.image_detail.cancel_pending();
        self.image_detail.layer.borrow_mut().wanted = None;
        self.schedule_image_resolution(cx);
        cx.notify();
    }
    pub(super) fn step_image_zoom_percent(&mut self, delta: i16, cx: &mut Context<Self>) {
        let current = (self.image_actual_zoom() * 100.).round().clamp(25., 400.) as i16;
        let next = (current + delta).clamp(25, 400) as u16;
        self.set_image_zoom_percent(next, cx);
    }
    pub(super) fn image_action(&mut self,action:image_tools::Action,cx:&mut Context<Self>) {
        if !self.available || self.mode!=PaneMode::Preview || self.image.is_none() || self.media.is_some() || self.pdf_page_size.is_some() {return;}
        use image_tools::Action;
        if self.image_pixel_dimensions().is_some() && matches!(action,Action::ZoomOut|Action::ResetZoom|Action::ZoomIn){
            let zoom=self.image_actual_zoom();self.image_zoom=match action{Action::ZoomOut=>(zoom/1.25).max(self.image_min_zoom()),Action::ResetZoom=>1.,Action::ZoomIn=>(zoom*1.25).min(16.),_=>unreachable!()};
            self.image_detail.fit=false;self.image_pan.borrow_mut().cancel_drag();self.schedule_image_resolution(cx);cx.notify();return;
        }
        match action {
            Action::Fit => {
                self.image_detail.fit = true;
                self.image_zoom = 1.;
                self.image_pan.borrow_mut().reset();
            }
            Action::ZoomOut=>self.image_zoom=(self.image_zoom/1.25).max(0.25),
            Action::ResetZoom=>self.image_zoom=1.,
            Action::ZoomIn=>self.image_zoom=(self.image_zoom*1.25).min(4.),
            Action::TogglePlaying if self.image_animated=>{
                self.animation_playback.toggle_playing();
                self.start_animation_clock(cx);
            }
            Action::SeekTo(fraction) if self.image_animated=>self.animation_playback.seek(fraction),
            Action::ToggleLoop if self.image_animated=>self.animation_playback.toggle_loop(),
            Action::StepFrame(forward) if self.image_animated => {
                self.animation_playback.step_frame(forward);
                self.animation_task = None;
            }
            _=>return,
        }
        if !self.image_animated {self.image_pan.borrow_mut().cancel_drag();self.schedule_image_resolution(cx);}
        cx.notify();
    }
    pub(super) fn image_controls(&self,theme:&ThemeSnapshot,frame:&semantic::Frame,cx:&mut Context<Self>)->(Vec<AnyElement>, Option<AnyElement>, Option<Div>) {
        let weak=cx.entity().downgrade();let file=self.file.clone();let generation=self.load_generation;
        let run:image_tools::OnAction=Rc::new(move|action,w,cx|{let _=weak.update(cx,|s,cx|{
            if s.file==file && s.load_generation==generation {let index=match action{image_tools::Action::ZoomOut=>0,image_tools::Action::ResetZoom=>1,image_tools::Action::ZoomIn=>2,image_tools::Action::TogglePlaying=>3,image_tools::Action::SeekTo(_)=>4,image_tools::Action::ToggleLoop=>5,image_tools::Action::Fit=>6,image_tools::Action::StepFrame(false)=>7,image_tools::Action::StepFrame(true)=>8};w.focus(&s.image_focus[index]);s.image_action(action,cx);}
        });});
        let mut decorate=|visual:Stateful<Div>,state:image_tools::ControlState| {
            use image_tools::Kind;
            let id=match state.kind {Kind::ZoomOut=>120,Kind::Zoom=>121,Kind::ZoomIn=>122,Kind::PlayPause=>123,Kind::Timeline=>124,Kind::Loop=>125,Kind::Elapsed=>126,Kind::Duration=>127,Kind::Metadata=>169,Kind::PreviousFrame=>171,Kind::NextFrame=>172};
            let enabled=state.enabled;let timeline=state.kind==Kind::Timeline;
            let focus=match id {120..=125=>Some(self.image_focus[(id-120)as usize].clone()),
                171..=172=>Some(self.image_focus[(id-164)as usize].clone()),_=>None};
            let interactive=focus.is_some();
            let mut visual=visual;
            if let Some(focus)=&focus {
                let keyboard=focus.clone();let action=state.action;let run=run.clone();
                visual=visual.track_focus(focus).tab_stop(enabled)
                    .on_mouse_down(MouseButton::Left,{let focus=focus.clone();move|_,w,_|w.focus(&focus)})
                    .on_key_down(move|event:&KeyDownEvent,w,cx|{
                        if enabled && keyboard.is_focused(w) && !event.is_held && !event.keystroke.modifiers.modified()
                            && matches!(event.keystroke.key.as_str(),"enter"|"space") {
                            if let Some(action)=action {run(action,w,cx);cx.stop_propagation();}
                        }
                    });
            }
            let mut control=semantic::element(visual,id,1,
                if timeline {fm_platform_windows::accessibility::Role::Slider}
                else if interactive {fm_platform_windows::accessibility::Role::Button}
                else {fm_platform_windows::accessibility::Role::Label},state.label,
                interactive.then_some(semantic::Route::Preview),focus,frame).disabled(!enabled);
            if timeline {control=control.numeric(state.value.unwrap_or(0.),0.,1.);}
            if matches!(state.kind,Kind::Loop|Kind::PlayPause) {control=control.checked(state.selected);}
            control.into_any_element()
        };
        let tr=fm_settings::localization::tr;
        let transport = self.image_animated.then(|| {
            image_tools::animation_transport(theme,image_tools::AnimationState{
                frame: self.animation_playback.frame(), frames: self.animation_playback.frame_count(),
                playing:self.animation_playback.playing,elapsed_ms:self.animation_playback.position_ms,
                duration_ms:Some(self.animation_playback.duration_ms),looping:self.animation_playback.looping,enabled:self.available,
            },image_tools::AnimationLabels{play:tr("播放").into(),pause:tr("暂停").into(),timeline:tr("preview.animation.timeline").into(),loop_playback:tr("preview.animation.loop").into()},
                &self.image_gesture,self.pdf_viewport.is_some_and(|v|v.width < 430.),run.clone(),&mut decorate)
        });
        let native_pixels = self.image_pixel_dimensions().is_some();
        let zoom = if self.image_animated { self.image_zoom } else { self.image_actual_zoom() };
        let minimum = if self.image_animated { 0.25 } else { self.image_min_zoom() };
        let maximum = if native_pixels { 16. } else { 4. };
        let details = self.image_source_caption().or_else(|| {
            super::information_card::image_dimensions(&self.text).map(|(width, height)| {
                let dimensions = format!("{width} × {height}");
                (dimensions.clone(), dimensions)
            })
        });
        let (tools, metadata_footer) = image_tools::image_vertical_capsule(theme, image_tools::ImageState {
            native_pixels,
            zoom, enabled: self.available,
            can_zoom_out: zoom > minimum, can_zoom_in: zoom < maximum,
        }, image_tools::ImageLabels {
            zoom_out: tr("preview.image.zoom_out").into(), reset_zoom: tr("preview.image.reset_zoom").into(),
            zoom_in: tr("preview.image.zoom_in").into(),
        }, details, run.clone(), &mut decorate);
        (tools, metadata_footer, transport)
    }
    pub(super) fn image_picture(&self,image:Arc<RenderImage>,width:f32,height:f32,frame:&semantic::Frame,cx:&mut Context<Self>)->AnyElement {
        let theme = self.theme.read(cx).clone();
        let width = width.max(0.);
        let height = height.max(0.);
        let inset = body_style::inset(&theme).min(width.min(height) * 0.25);
        let holding = self.held_image.is_some();
        let held_geometry = self.held_image.as_ref().and_then(|held| held.geometry.map(|geometry| (geometry, held.zoom)));
        let held_detail = self.held_image.as_ref().and_then(|held| held.detail.clone());
        let frame_index = self.held_image.as_ref().map_or_else(
            || if self.image_animated { self.animation_playback.frame().min(image.frame_count().saturating_sub(1)) } else { 0 },
            |held| held.frame,
        );
        use super::image_pan::{Point as PanPoint,Size as PanSize};
        let raster=image.size(frame_index);let raster=PanSize{width:raster.width.0 as f32,height:raster.height.0 as f32};
        let native_source=self.image_detail.source.clone();let layout_source=native_source.clone();let paint_source=native_source.clone();
        let exact_size = self.image_pixel_dimensions().map(|(width, height)| PanSize { width: width as f32, height: height as f32 });
        let layout_layer=self.image_detail.layer.clone();let paint_layer=self.image_detail.layer.clone();let fit_mode=self.image_detail.fit;
        let bounds=Rc::new(std::cell::Cell::new(Bounds::<Pixels>::default()));let measure_bounds=bounds.clone();let down_bounds=bounds.clone();let wheel_bounds=bounds.clone();let paint_bounds=bounds.clone();
        let layout_pan=self.image_pan.clone();let paint_pan=self.image_pan.clone();let zoom_field=self.image_zoom;let file=self.file.clone();let generation=self.load_generation;
        let layout_file=file.clone();let down_file=file.clone();let wheel_file=file.clone();let paint_file=file.clone();let owner=cx.entity().downgrade();let layout_owner=owner.clone();
        let frame_border = rgba((theme.border << 8) | 0x88);
        let frame_shadow = crate::ui_style::elevation::control(&theme);
        let viewport=div()
            .id("preview-image-viewport").relative().size_full().flex_shrink_0().overflow_hidden()
            .bg(rgb(theme.canvas))
            .on_scroll_wheel(cx.listener(move|s,event:&ScrollWheelEvent,_,cx|{
                if s.file!=wheel_file||s.load_generation!=generation||!s.available||s.mode!=PaneMode::Preview{return;}
                let delta=event.delta.pixel_delta(px(40.));let m=event.modifiers;
                // Consistent rule:
                // - Plain wheel (no modifiers): always switch previous/next image (never trapped in zoom mode after Ctrl+wheel).
                // - Ctrl + wheel: always zoom in/out around the cursor.
                if !m.control && !m.platform && !m.alt && !m.shift {
                    let y = f32::from(delta.y);
                    if y.abs() >= 1. {
                        let now = Instant::now();
                        let ready = s.image_wheel_switch_at.is_none_or(|t| now.duration_since(t) >= Duration::from_millis(140));
                        if ready {
                            let forward = y < 0.;
                            if s.navigation_reason(forward).is_none() {
                                s.image_wheel_switch_at = Some(now);
                                s.navigate_file(forward, cx);
                            }
                        }
                        cx.stop_propagation();
                    }
                    return;
                }
                if !m.control || holding { return; }
                let current=s.image_actual_zoom();
                let maximum=if s.image_pixel_dimensions().is_some(){16.}else{4.};
                let Some(zoom)=super::image_wheel::target(current,s.image_min_zoom(),maximum,[f32::from(delta.x),f32::from(delta.y)],super::image_wheel::Modifiers{control:m.control,alt:m.alt,shift:m.shift,platform:m.platform})else{return;};
                cx.stop_propagation();
                s.zoom_pill.pulse_expand_app(cx);
                if (zoom-current).abs()<f32::EPSILON{return;}
                let b=wheel_bounds.get();s.image_pan.borrow_mut().zoom_at(PanPoint{x:f32::from(event.position.x-b.left()),y:f32::from(event.position.y-b.top())},zoom);
                s.image_zoom=zoom;s.image_detail.fit=false;s.image_detail.cancel_pending();s.image_detail.layer.borrow_mut().wanted=None;s.schedule_image_resolution(cx);cx.notify();
            }))
            .on_mouse_down(MouseButton::Left,cx.listener({let down_file=down_file.clone();let down_bounds=down_bounds.clone();move|s,event:&MouseDownEvent,w,cx|{
                if holding||s.file!=down_file||s.load_generation!=generation||!s.available||s.mode!=PaneMode::Preview{return;}
                let bounds=down_bounds.get();let local=PanPoint{x:f32::from(event.position.x-bounds.left()),y:f32::from(event.position.y-bounds.top())};
                if s.image_pan.borrow_mut().begin(local){w.focus(&s.focus);super::record(serde_json::json!({"event":"image_pan_gesture","phase":"begin","file":s.file,"generation":generation,"pointer":[local.x,local.y]}));cx.stop_propagation();}
            }}))
            .on_mouse_down(MouseButton::Middle,cx.listener(move|s,event:&MouseDownEvent,w,cx|{
                if holding||s.file!=down_file||s.load_generation!=generation||!s.available||s.mode!=PaneMode::Preview{return;}
                let bounds=down_bounds.get();let local=PanPoint{x:f32::from(event.position.x-bounds.left()),y:f32::from(event.position.y-bounds.top())};
                if s.image_pan.borrow_mut().begin(local){w.focus(&s.focus);cx.stop_propagation();}
            }))
            .on_mouse_down(MouseButton::Right,cx.listener(|s,event:&MouseDownEvent,w,cx|{
                s.open_preview_menu_at(Some(event.position), w, cx);
                cx.stop_propagation();
            }))
            .child(canvas(move|bounds,w,cx|{
                measure_bounds.set(bounds);let viewport=PanSize{width:f32::from(bounds.size.width),height:f32::from(bounds.size.height)};let dpi=w.scale_factor();
                if let Some((geometry, zoom)) = held_geometry {
                    return Some((geometry, zoom, dpi));
                }
                let zoom = exact_size.filter(|_| fit_mode).map_or(zoom_field, |source|
                    (viewport.width * dpi / source.width).min(viewport.height * dpi / source.height)
                        .min(1.).max(f32::MIN_POSITIVE));
                let mut result = if let Some(source) = exact_size {
                    layout_pan.borrow_mut().layout_native(viewport, source, zoom, dpi)
                } else { layout_pan.borrow_mut().layout(viewport, raster, zoom) };
                if let Some((g,changed))=result{
                    if exact_size.is_some()&&(zoom-1.).abs()<0.00001{
                        let origin=PanPoint{x:((f32::from(bounds.left())+g.origin.x)*dpi).round()/dpi-f32::from(bounds.left()),y:((f32::from(bounds.top())+g.origin.y)*dpi).round()/dpi-f32::from(bounds.top())};
                        if let Some(snapped)=layout_pan.borrow_mut().snap_origin(origin){result=Some((snapped,changed||snapped.origin!=g.origin));}
                    }
                }
                if let Some((g,changed))=result{
                    if changed{super::record(serde_json::json!({"event":"image_viewport_layout","file":layout_file,"generation":generation,"native_source":layout_source.is_some(),"zoom_actual":if layout_source.is_some(){Some(zoom)}else{None},"zoom_relative_to_fit":if layout_source.is_none(){Some(zoom)}else{None},"dpi_scale":dpi,"canvas_origin":[f32::from(bounds.left()),f32::from(bounds.top())],"viewport":[g.viewport.width,g.viewport.height],"image":[g.image.width,g.image.height],"origin":[g.origin.x,g.origin.y],"source_raster":[raster.width,raster.height]}));}
                    if let Some(source)=&layout_source{
                        let mut layer=layout_layer.borrow_mut();let previous_error=layer.plan_error.take();let viewport_changed=layer.viewport!=Some((viewport.width,viewport.height,dpi));layer.viewport=Some((viewport.width,viewport.height,dpi));
                        match fm_application::image_preview::visible(source,[viewport.width,viewport.height],[g.origin.x,g.origin.y],zoom,dpi){
                            Ok(view)=>{let new=layer.wanted.as_ref()!=Some(&view);if new{layer.wanted=Some(view.clone());}drop(layer);
                                if new||viewport_changed||previous_error.is_some(){let owner=layout_owner.clone();let file=layout_file.clone();cx.defer(move|cx|{let _=owner.update(cx,|s,cx|{if s.file==file&&s.load_generation==generation&&s.mode==PaneMode::Preview{s.request_image_detail(view,cx);cx.notify();}});});}
                            }
                            Err(error)=>{let message=error.to_string();let update=previous_error.as_ref()!=Some(&message);layer.plan_error=Some(message.clone());drop(layer);if update{super::record(serde_json::json!({"event":"image_region_plan_failed","file":layout_file,"generation":generation,"error":message}));let owner=layout_owner.clone();cx.defer(move|cx|{let _=owner.update(cx,|_,cx|cx.notify());});}}
                        }
                    }
                }
                result.map(|(g,_)|(g,zoom,dpi))
            },move|_,geometry,w,_|{
                let Some((g,zoom,dpi))=geometry.as_ref().copied()else{return;};let bounds=paint_bounds.get();
                let moving=paint_pan.clone();let move_bounds=paint_bounds.clone();let move_file=paint_file.clone();let move_owner=owner.clone();
                w.on_mouse_event(move|event:&MouseMoveEvent,phase,_,cx|{
                    if phase!=DispatchPhase::Capture||!moving.borrow().dragging(){return;}
                    let bounds=move_bounds.get();let local=PanPoint{x:f32::from(event.position.x-bounds.left()),y:f32::from(event.position.y-bounds.top())};
                    let held = matches!(event.pressed_button, Some(MouseButton::Left | MouseButton::Middle));
                    let _=move_owner.update(cx,|s,cx|{if s.file!=move_file||s.load_generation!=generation||s.mode!=PaneMode::Preview||!s.available{return;}if s.image_pan.borrow_mut().move_to(local,held){cx.notify();}cx.stop_propagation();});
                });
                let ending=paint_pan.clone();let end_bounds=paint_bounds.clone();let end_file=paint_file.clone();let end_owner=owner.clone();
                w.on_mouse_event(move|event:&MouseUpEvent,phase,_,cx|{
                    if phase!=DispatchPhase::Capture||!matches!(event.button, MouseButton::Left | MouseButton::Middle)||!ending.borrow().dragging(){return;}
                    let bounds=end_bounds.get();let local=PanPoint{x:f32::from(event.position.x-bounds.left()),y:f32::from(event.position.y-bounds.top())};
                    let _=end_owner.update(cx,|s,cx|{if s.file!=end_file||s.load_generation!=generation{return;}let mut pan=s.image_pan.borrow_mut();pan.move_to(local,true);pan.cancel_drag();let geometry=pan.geometry();drop(pan);if let Some(g)=geometry{super::record(serde_json::json!({"event":"image_pan_gesture","phase":"end","file":s.file,"generation":generation,"origin":[g.origin.x,g.origin.y]}));}s.image_detail.force=true;s.image_detail.layer.borrow_mut().wanted=None;cx.notify();cx.stop_propagation();});
                });
                let painted=Bounds::new(point(bounds.left()+px(g.origin.x),bounds.top()+px(g.origin.y)),size(px(g.image.width),px(g.image.height)));
                let framed = painted.size.width <= bounds.size.width + px(1.) && painted.size.height <= bounds.size.height + px(1.);
                let corners = if framed { Corners::all(px(6.)) } else { Corners::default() };
                if framed {
                    w.paint_shadows(painted, corners, &[frame_shadow]);
                }
                let cached = held_detail.clone().or_else(|| {
                    let layer = paint_layer.borrow();
                    layer.ready.as_ref().filter(|cached|
                        !layer.base_covers_view && Some(&cached.view.source) == paint_source.as_ref()
                    ).cloned()
                });
                if let Some(cached)=cached{
                    let region=cached.view.region;let scale=zoom/dpi;
                    let mut tile=Bounds::new(point(painted.left()+px(region.x as f32*scale),painted.top()+px(region.y as f32*scale)),size(px(region.width as f32*scale),px(region.height as f32*scale)));
                    if (zoom-1.).abs()<0.00001 {
                        tile=Bounds::new(point(px(super::image_pan::device_origin(f32::from(tile.left()),dpi)),px(super::image_pan::device_origin(f32::from(tile.top()),dpi))),size(px(super::image_pan::device_extent(region.width,dpi)),px(super::image_pan::device_extent(region.height,dpi))));
                    }
                    // Base and region must not alpha-composite the same source twice.
                    let strips=[Bounds::new(painted.origin,size(painted.size.width,tile.top()-painted.top())),Bounds::new(point(painted.left(),tile.bottom()),size(painted.size.width,painted.bottom()-tile.bottom())),Bounds::new(point(painted.left(),tile.top()),size(tile.left()-painted.left(),tile.size.height)),Bounds::new(point(tile.right(),tile.top()),size(painted.right()-tile.right(),tile.size.height))];
                    for strip in strips{if strip.size.width>px(0.)&&strip.size.height>px(0.){w.with_content_mask(Some(ContentMask{bounds:strip}),|w|{let _=w.paint_image(painted,corners,image.clone(),frame_index,false);});}}
                    let _=w.paint_image(tile,if framed && tile == painted { corners } else { Corners::default() },cached.image,0,false);
                }else{let _=w.paint_image(painted,corners,image.clone(),frame_index,false);}
                if framed {
                    w.paint_quad(fill(painted, transparent_black()).corner_radii(px(6.)).border_widths(px(1.)).border_color(frame_border));
                }
            }).w_full().h_full());
        let can_prev = self.navigation_reason(false).is_none();
        let can_next = self.navigation_reason(true).is_none();
        let edge_arrow = |forward: bool, theme: &ThemeSnapshot, cx: &mut Context<Self>| {
            let group_name: SharedString = if forward { "image-nav-next".into() } else { "image-nav-prev".into() };
            let icon = if forward { super::floating_capsule::CapsuleIcon::Right } else { super::floating_capsule::CapsuleIcon::Left };
            let tip = if forward { fm_settings::localization::tr("下一张图片 (→ / ↓ / 滚轮)") } else { fm_settings::localization::tr("上一张图片 (← / ↑ / 滚轮)") };
            let hint_theme = theme.clone();
            let hover_border = rgba((theme.accent << 8) | 0x88);
            let btn = div()
                .id(if forward { "preview-image-edge-next" } else { "preview-image-edge-prev" })
                .size(px(38.))
                .rounded_full()
                .border_1()
                .border_color(super::floating_capsule::pill_border(theme, false))
                .bg(super::floating_capsule::pill_fill(theme))
                .shadow(super::floating_capsule::pill_shadows(theme, true))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .opacity(0.)
                .group_hover(group_name.clone(), |s| s.opacity(0.96))
                .hover(move |s| s.opacity(1.).border_color(hover_border))
                .occlude()
                .tooltip(move |_, cx| cx.new(|_| crate::ui_style::Hint { text: tip.to_owned(), theme: hint_theme.clone() }).into())
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |s, event: &ClickEvent, _, cx| {
                    if !event.is_keyboard() { s.navigate_file(forward, cx); }
                    cx.stop_propagation();
                }))
                .child(super::floating_capsule::vector_glyph(icon, theme.text));
            div()
                .group(group_name)
                .absolute()
                .top_0()
                .bottom_0()
                .when(!forward, |d| d.left_0().pl(px(14.)).justify_start())
                .when(forward, |d| d.right_0().pr(px(62.)).justify_end())
                .w(px(if forward { 112. } else { 76. }))
                .flex()
                .items_center()
                .child(btn)
        };
        let viewport = viewport
            .when(can_prev, |d| d.child(edge_arrow(false, &theme, cx)))
            .when(can_next, |d| d.child(edge_arrow(true, &theme, cx)));
        let label=if native_source.is_some(){fm_settings::localization::format("图片预览画布 · {:.2}% · {}", &[("0:.2", format!("{:.2}", self.image_actual_zoom()*100.)), ("1", (if self.image_detail.current(){fm_settings::localization::tr("细节已就绪")}else{fm_settings::localization::tr("细节读取中")}).to_string())])}else{fm_settings::localization::tr("图片预览画布，可按住左键或中键平移").into()};
        body_style::workspace(&theme).w(px(width)).h(px(height)).flex_shrink_0().p(px(inset))
            .child(semantic::element(viewport,170,1,fm_platform_windows::accessibility::Role::Image,label,None,None,frame))
            .into_any_element()
    }

}

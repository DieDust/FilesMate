//! Shared GPUI media surface for main/search panels and independent preview cards.
use crate::{next, record, semantic};
use fm_application::{Event, Runtime, RuntimeWake, Session};
use fm_contracts::*;
use gpui::{prelude::*, *};
use std::sync::Arc;
#[path = "media_presentation.rs"]
mod presentation;
#[path = "audio_waveform_pcm.rs"]
mod pcm;
#[path = "audio_waveform_mf_stream.rs"]
mod waveform_mf_stream;
#[path = "audio_waveform_worker.rs"]
mod waveform;
pub(crate) use waveform::change_time as file_change_time;
#[path = "audio_waveform_mf.rs"]
mod waveform_mf;
#[path = "audio_preview_ui.rs"]
mod audio_ui;
pub(crate) use audio_ui::{audio_default_size, is_audio_file};
pub fn waveform_worker() -> i32 { waveform::worker() }
pub struct MediaView {
    file: LocatedFile,
    theme: Entity<ThemeSnapshot>,
    runtime: Runtime,
    events: crate::preview_window::event_pump::EventPump,
    event_task: Option<Task<()>>,
    session: Session,
    handle: Option<fm_application::MediaHandle>,
    status: Option<MediaStatus>,
    video_details: Option<MediaStatus>,
    probing: bool,
    probe_attempted: bool,
    image: Option<Arc<RenderImage>>,
    volume: f64,
    muted: bool,
    message: String,
    frame: Option<semantic::Frame>,
    frames: u64,
    focus: Vec<FocusHandle>,
    command_renderer: Option<crate::preview_window::CommandRenderer>,
    bounds: std::rc::Rc<std::cell::RefCell<Option<Bounds<Pixels>>>>,
    draft_seek: Option<u64>,
    pending_seek: Option<PendingSeek>,
    viewport_height: Option<f32>,
    transport_height: Option<f32>,
    compact_transport: bool,
    waveform: Option<Arc<pcm::Waveform>>,
    waveform_task: Option<Task<()>>,
    waveform_cancel: Cancel,
    waveform_generation: u64,
    waveform_started: bool,
    waveform_message: String,
    looping: bool,
    active: bool,
    source_version: Option<(u64,u64)>,
    source_native_version: Option<waveform::SourceStamp>,
    source_poll_task: Option<Task<()>>,
    source_poll_cancel: Cancel,
    source_poll_generation: u64,
    source_poll_needs_reload: bool,
}

#[derive(Clone, Copy)]
struct PendingSeek {
    sequence: u64,
    position_ms: u64,
}

impl PendingSeek {
    fn acknowledged(self, status: &MediaStatus) -> bool {
        status.phase == MediaPhase::Failed || status.command_sequence >= self.sequence
    }
}

impl MediaView {
    pub fn new(file: LocatedFile, theme: Entity<ThemeSnapshot>, cx: &mut Context<Self>) -> Self {
        cx.on_release(|s, cx| {
            s.cancel_source_poll();
            s.cancel_waveform();
            s.event_task = None;
            s.session.cancel(Lane::Preview);
            s.handle = None;
            if let Some(image) = s.image.take() {
                cx.drop_image(image, None);
            }
        })
        .detach();
        cx.observe(&theme, |_, _, cx| cx.notify()).detach();
        let runtime = Runtime::new();
        let events = crate::preview_window::event_pump::EventPump::new(&runtime);
        let mut listener = runtime.event_listener();
        let event_task = cx.spawn(async move |s, cx| {
            while listener.wait().await == RuntimeWake::Activity {
                if s.update(cx, Self::drain_events).is_err() {
                    break;
                }
            }
        });
        Self {
            session: Session::new(next(), file.path.clone()),
            file,
            theme,
            runtime,
            events,
            event_task: Some(event_task),
            handle: None,
            status: None,
            video_details: None,
            probing: false,
            probe_attempted: false,
            image: None,
            volume: 0.5,
            muted: false,
            message: String::new(),
            frame: None,
            frames: 0,
            focus: (0..9).map(|_| cx.focus_handle()).collect(),
            command_renderer: None,
            bounds: Default::default(),
            draft_seek: None,
            pending_seek: None,
            viewport_height: None,
            transport_height: None,
            compact_transport: false,
            waveform: None,
            waveform_task: None,
            waveform_cancel: Cancel::default(),
            waveform_generation: 0,
            waveform_started: false,
            waveform_message: String::new(),
            looping: false,
            active: true,
            source_version: None,
            source_native_version: None,
            source_poll_task: None,
            source_poll_cancel: Cancel::default(),
            source_poll_generation: 0,
            source_poll_needs_reload: false,
        }
    }
    fn drain_events(&mut self, cx: &mut Context<Self>) {
        let mut dirty = false;
        while let Ok(event) = self.runtime.rx.try_recv() {
            if let Event::Media {
                ticket,
                status,
                pixels,
            } = event
            {
                if !self.session.accepts(ticket)
                    || self.handle.as_ref().is_none_or(|h| h.cancel.is_cancelled())
                {
                    continue;
                }
                if status.width > 0 && status.height > 0 &&
                    !matches!(status.phase, MediaPhase::Opening | MediaPhase::Failed)
                    && self.video_details.as_ref().is_none_or(|old|
                        old.width != status.width || old.height != status.height
                        || old.duration_ms != status.duration_ms || old.has_audio != status.has_audio
                        || (old.encoding.is_none() && status.encoding.is_some()))
                {
                    self.video_details = Some(status.clone());
                }
                if self.probing {
                    if status.phase != MediaPhase::Opening {
                        self.session.cancel(Lane::Preview);
                        self.handle = None;
                        self.probing = false;
                        dirty = true;
                    }
                    continue;
                }
                if let Some(pixels) = pixels {
                    if let Some(old) = self.image.take() {
                        cx.drop_image(old, None);
                    }
                    self.image = Some(crate::preview_window::render_image(pixels));
                    self.frames += 1;
                }
                if self.status.as_ref().is_none_or(|old| {
                    old.phase != status.phase
                        || old.command_sequence != status.command_sequence
                        || old.position_ms / 1000 != status.position_ms / 1000
                }) {
                    record(
                        serde_json::json!({"event":"media_status","ticket":ticket,"file":self.file,"status":status,"accepted_frames":self.frames}),
                    );
                }
                self.volume = status.volume;
                self.muted = status.muted;
                self.message = status.error.clone().unwrap_or_default();
                if self.pending_seek.is_some_and(|seek| seek.acknowledged(&status)) {
                    self.pending_seek = None;
                }
                let restart = self.active && self.looping && status.phase == MediaPhase::Ended
                    && self.status.as_ref().is_none_or(|old| old.phase != MediaPhase::Ended);
                self.status = Some(status);
                if restart {
                    if let Some(handle) = &self.handle {
                        if let Err(error) = handle.command(MediaCommand::Play) { self.message = error; }
                    }
                    record(serde_json::json!({"event":"audio_loop_restart","file":self.file,"seamless":false}));
                }
                dirty = true;
            }
        }
        if self
            .handle
            .as_ref()
            .is_some_and(|h| h.cancel.is_cancelled())
        {
            self.session.cancel(Lane::Preview);
            self.handle = None;
            self.status = None;
            self.probing = false;
            self.draft_seek = None;
            self.pending_seek = None;
            self.message = fm_settings::localization::tr("播放已停止").into();
            dirty = true;
        }
        if dirty {
            cx.notify();
        }
    }
    pub fn attach<T: 'static>(
        slot: &mut Option<Entity<Self>>,
        file: Option<&LocatedFile>,
        theme: &Entity<ThemeSnapshot>,
        cx: &mut Context<T>,
    ) -> bool {
        let Some(file) = file.filter(|f| fm_application::is_media(&f.path)) else {
            if let Some(old) = slot.take() {
                old.update(cx, |m, cx| m.deactivate(cx));
            }
            return false;
        };
        if slot.as_ref().is_some_and(|v| v.read(cx).file == *file) {
            return false;
        }
        if let Some(old) = slot.take() {
            old.update(cx, |m, cx| m.deactivate(cx));
        }
        let file = file.clone();
        let theme = theme.clone();
        let entity = cx.new(|cx| Self::new(file, theme, cx));
        cx.observe(&entity, |_, _, cx| cx.notify()).detach();
        *slot = Some(entity);
        true
    }
    pub fn set_command_renderer(
        &mut self,
        renderer: crate::preview_window::CommandRenderer,
        cx: &mut Context<Self>,
    ) {
        self.command_renderer = Some(renderer);
        cx.notify();
    }
    /// Withdraw a completed signal as soon as the owner observes a newer source.
    /// No filesystem operation runs on the UI thread and no old completion can win.
    pub fn observe_source_version(&mut self,version:Option<(u64,u64)>,cx:&mut Context<Self>) {
        let Some(version)=version else {return;};
        // An active audio card owns a controlled native stamp. Cached owner
        // information can remain old while pinned, and must not roll it back.
        if self.audio_only() && self.compact_transport && self.waveform_started {
            self.source_version=Some(version);return;
        }
        if self.source_version.is_some_and(|old|old!=version) {
            self.video_details = None;
            self.probe_attempted = false;
            self.cancel_waveform();
            self.waveform=None;
            self.stop(cx);
            self.waveform_message="文件已变化，正在重新读取…".into();
            record(serde_json::json!({"event":"audio_source_version_changed","file":self.file,"version":version,"old_result_withdrawn":true}));
        }
        self.source_version=Some(version);
    }
    pub fn pause_for_information(&mut self, cx: &mut Context<Self>) {
        self.active = false;
        self.draft_seek = None;
        self.cancel_source_poll();
        self.cancel_waveform();
        self.waveform = None;
        if self
            .handle
            .as_ref()
            .is_some_and(|handle| handle.command(MediaCommand::Pause).is_err())
        {
            self.stop(cx);
        }
        if !self.audio_only() && self.video_details.is_none() && self.handle.is_none() && !self.probe_attempted {
            self.probe_attempted = true;
            self.probing = self.start_media(false).is_ok();
            cx.notify();
        }
    }
    pub(crate) fn video_information(&self) -> (Option<&MediaStatus>, bool) {
        (self.video_details.as_ref(), self.probing)
    }
    fn start_media(&mut self, play: bool) -> Result<(), String> {
        let (ticket, cancel) = self.session.begin(Lane::Preview);
        self.runtime.media(self.file.clone(), ticket, cancel, self.volume, self.muted, play)
            .map(|handle| self.handle = Some(handle))
    }
    pub fn deactivate(&mut self, cx: &mut Context<Self>) {
        self.active = false;
        self.cancel_source_poll();
        self.cancel_waveform();
        if self.handle.is_some() {
            self.stop(cx);
        }
    }
    pub fn poster(&mut self, image: Option<Arc<RenderImage>>, cx: &mut Context<Self>) {
        if self.handle.is_none() {
            if let Some(old) = self.image.take() {
                cx.drop_image(old, None);
            }
            self.image = image;
            cx.notify();
        }
    }
    pub fn stop(&mut self, cx: &mut Context<Self>) {
        self.active = false;
        self.session.cancel(Lane::Preview);
        self.draft_seek = None;
        self.pending_seek = None;
        self.handle = None;
        self.status = None;
        self.probing = false;
        self.message = fm_settings::localization::tr("播放已停止").into();
        self.events.notify();
        record(
            serde_json::json!({"event":"media_stop","file":self.file,"accepted_frames":self.frames}),
        );
        cx.notify();
    }
    pub fn command(&mut self, which: u8, cx: &mut Context<Self>) {
        if which == 8 {
            self.looping = !self.looping;
            record(serde_json::json!({"event":"audio_loop_mode","file":self.file,"enabled":self.looping,"seamless":false}));
            cx.notify();
            return;
        }
        if which == 0 {
            if self.probing { self.stop(cx); }
            self.active = true;
        }
        if which == 6 {
            self.stop(cx);
            return;
        }
        if matches!(which, 1 | 2) {
            if let Some(reason) = self.seek_disabled_reason() {
                self.message = reason.into();
                cx.notify();
            } else if let Some(status) = &self.status {
                let position = self.seek_position_override().unwrap_or(status.position_ms);
                let ms = if which == 1 { position.saturating_sub(5000) }
                    else { position.saturating_add(5000).min(status.duration_ms) };
                self.seek_ms(ms, cx);
            }
            return;
        }
        let command = match which {
            0 => {
                if self
                    .status
                    .as_ref()
                    .is_some_and(|s| s.phase == MediaPhase::Playing)
                {
                    MediaCommand::Pause
                } else {
                    MediaCommand::Play
                }
            }
            3 => MediaCommand::Volume((self.volume - 0.1).max(0.0)),
            4 => MediaCommand::Volume((self.volume + 0.1).min(1.0)),
            5 => MediaCommand::Mute(!self.muted),
            _ => return,
        };
        if self
            .status
            .as_ref()
            .is_some_and(|s| s.phase == MediaPhase::Failed)
        {
            self.handle = None;
            self.status = None;
            self.pending_seek = None;
        }
        let result = if let Some(handle) = &self.handle {
            handle.command(command.clone())
        } else {
            match command {
                MediaCommand::Play => {
                    self.frames = 0;
                    self.message = fm_settings::localization::tr("正在打开媒体…").into();
                    self.start_media(true)
                }
                MediaCommand::Mute(v) => {
                    self.muted = v;
                    Ok(())
                }
                MediaCommand::Volume(v) => {
                    self.volume = v;
                    Ok(())
                }
                _ => Err(fm_settings::localization::tr("请先播放媒体，再调整播放位置").into()),
            }
        };
        if let Err(e) = result {
            self.message = e;
        }
        self.events.notify();
        record(
            serde_json::json!({"event":"media_command","file":self.file,"command":command,"message":self.message}),
        );
        cx.notify();
    }
    fn seek_disabled_reason(&self) -> Option<&'static str> {
        let Some(status) = &self.status else {
            return Some(fm_settings::localization::tr("播放媒体后可调整播放位置"));
        };
        if status.phase == MediaPhase::Opening {
            return Some(fm_settings::localization::tr("媒体正在打开，暂时不能跳转"));
        }
        if status.phase == MediaPhase::Failed {
            return Some(fm_settings::localization::tr("媒体播放失败，暂时不能跳转"));
        }
        if self
            .handle
            .as_ref()
            .is_none_or(|handle| handle.cancel.is_cancelled())
        {
            return Some(fm_settings::localization::tr("媒体会话已停止，暂时不能跳转"));
        }
        if !status.can_seek {
            return Some(fm_settings::localization::tr("当前媒体不支持跳转"));
        }
        if status.duration_ms == 0 {
            return Some(fm_settings::localization::tr("媒体时长尚未就绪，暂时不能跳转"));
        }
        None
    }
    pub fn focus_enabled(&self, index: usize) -> bool {
        if self.compact_transport && self.audio_only() && matches!(index, 1..=4 | 6) { return false; }
        if index == 8 { return self.compact_transport && self.audio_only(); }
        !matches!(index, 1 | 2 | 7) || self.seek_disabled_reason().is_none()
    }
    pub fn focus(&self, index: usize) -> FocusHandle {
        self.focus[index].clone()
    }
    pub fn seek_seconds(&mut self, seconds: f64, cx: &mut Context<Self>) {
        if self.seek_disabled_reason().is_some() {
            self.message = fm_settings::localization::tr("媒体尚未准备好跳转").into();
            cx.notify();
            return;
        }
        let duration = self.status.as_ref().map(|s| s.duration_ms).unwrap_or(0);
        if !seconds.is_finite() || seconds < 0.0 || seconds > duration as f64 / 1000.0 {
            self.message = fm_settings::localization::tr("播放位置超出有效时长").into();
            cx.notify();
            return;
        }
        self.seek_ms((seconds * 1000.0).round() as u64, cx);
    }
    fn seek_ms(&mut self, ms: u64, cx: &mut Context<Self>) {
        if self.seek_disabled_reason().is_some() {
            return;
        }
        if let Some(handle) = &self.handle {
            match handle.seek(ms) {
                Ok(sequence) => self.pending_seek = Some(PendingSeek { sequence, position_ms: ms }),
                Err(error) => self.message = error,
            }
        } else {
            self.message = fm_settings::localization::tr("请先播放媒体").into();
        }
        record(serde_json::json!({"event":"media_seek","file":self.file,"milliseconds":ms}));
        cx.notify();
    }
    fn seek_position_override(&self) -> Option<u64> {
        // Keep the released position visible while older playback events drain.
        self.draft_seek.or_else(|| self.pending_seek.map(|seek| seek.position_ms))
    }

    fn finish_seek(&mut self, x: Pixels, cx: &mut Context<Self>) {
        if self.draft_seek.take().is_none() {
            return;
        }
        if let Some(ms) = self.position_at(x) {
            self.seek_ms(ms, cx);
        } else {
            cx.notify();
        }
        cx.stop_propagation();
    }
    fn position_at(&self, x: Pixels) -> Option<u64> {
        if self.seek_disabled_reason().is_some() {
            return None;
        }
        let status = self
            .status
            .as_ref()
            .filter(|s| s.can_seek && s.duration_ms > 0)?;
        let b = (*self.bounds.borrow())?;
        let width = f32::from(b.size.width);
        if width <= 0.0 {
            return None;
        }
        Some(
            (((f32::from(x) - f32::from(b.left())) / width).clamp(0.0, 1.0) as f64
                * status.duration_ms as f64)
                .round() as u64,
        )
    }
    fn timeline(&self, frame: &semantic::Frame, cx: &mut Context<Self>) -> semantic::Semantic {
        let t = self.theme.read(cx).clone();
        let (position, duration) = self
            .status
            .as_ref()
            .map(|s| (self.seek_position_override().unwrap_or(s.position_ms), s.duration_ms))
            .unwrap_or((0, 0));
        let ratio = if duration > 0 {
            position as f32 / duration as f32
        } else {
            0.0
        };
        let compact=self.compact_transport;
        let timeline_height = if compact { transport_button_edge(&t) } else { t.row_height };
        let bounds = self.bounds.clone();
        let focus = self.focus[7].clone();
        let thumb_focus = focus.clone();
        let audio_focus = compact && self.audio_only();
        let focus_visibility = frame.borrow().focus_visibility.clone();
        let reason = self.seek_disabled_reason();
        let enabled = reason.is_none();
        let label = reason
            .map(|reason| fm_settings::localization::format("播放位置（秒） · {reason}", &[("reason", format!("{}", reason))]))
            .unwrap_or_else(|| fm_settings::localization::tr("播放位置（秒）").into());
        semantic::element(
            div()
                .id("media-timeline")
                .w_full()
                .min_w_0()
                .h(px(timeline_height))
                .border_1()
                .border_color(gpui::transparent_black())
                .rounded(px(crate::ui_style::CornerRadii::new(&t).control))
                .flex_shrink_0()
                .when(enabled, |d| {
                    d.track_focus(&focus)
                        .cursor_pointer()
                })
                .child(
                    canvas(
                        move |b, _, _| *bounds.borrow_mut() = Some(b),
                        move |b, _, w, _| {
                            // Keep the full row as the hit target, but paint a transport
                            // rail rather than a progress-bar-sized filled rectangle.
                            let rail_height = px(if compact { 5. } else { 4. });
                            let rail = Bounds::new(
                                point(b.left(), b.top() + (b.size.height - rail_height) / 2.),
                                size(b.size.width, rail_height),
                            );
                            w.paint_quad(
                                fill(rail, crate::ui_style::surface(&t, t.border))
                                    .corner_radii(rail_height / 2.),
                            );
                            let played = Bounds::new(
                                rail.origin,
                                size(rail.size.width * ratio.clamp(0.0, 1.0), rail_height),
                            );
                            w.paint_quad(
                                fill(played, rgb(if enabled { t.accent } else { t.muted }))
                                    .corner_radii(rail_height / 2.),
                            );
                            if enabled {
                                let thumb = px(12.);
                                let x = (b.size.width * ratio.clamp(0., 1.) - thumb / 2.)
                                    .max(px(0.))
                                    .min((b.size.width - thumb).max(px(0.)));
                                if audio_focus && thumb_focus.is_focused(w)
                                    && focus_visibility.as_ref().is_none_or(|state|state.keyboard.get()) {
                                    let ring=thumb+px(6.);
                                    w.paint_quad(outline(Bounds::new(point(b.left()+x-px(3.),
                                        b.top()+(b.size.height-ring)/2.),size(ring,ring)),rgb(t.focus),BorderStyle::default())
                                        .border_widths(px(1.25)).corner_radii(ring/2.));
                                }
                                w.paint_quad(
                                    fill(
                                        Bounds::new(
                                            point(
                                                b.left() + x,
                                                b.top() + (b.size.height - thumb) / 2.,
                                            ),
                                            size(thumb, thumb),
                                        ),
                                        rgb(t.accent),
                                    )
                                    .corner_radii(thumb / 2.),
                                );
                            }
                        },
                    )
                    .size_full(),
                )
                .when(enabled, |d| {
                    d.on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|s, e: &MouseDownEvent, w, cx| {
                            if s.seek_disabled_reason().is_some() {
                                return;
                            }
                            s.draft_seek = s.position_at(e.position.x);
                            w.focus(&s.focus[7]);
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    )
                    .on_mouse_move(cx.listener(|s, e: &MouseMoveEvent, _, cx| {
                        if s.draft_seek.is_some() && e.pressed_button == Some(MouseButton::Left) {
                            s.draft_seek = s.position_at(e.position.x);
                            cx.notify();
                            cx.stop_propagation();
                        }
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|s, e: &MouseUpEvent, _, cx| {
                            s.finish_seek(e.position.x, cx);
                        }),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|s, e: &MouseUpEvent, _, cx| {
                            s.finish_seek(e.position.x, cx);
                        }),
                    )
                    .on_key_down(cx.listener(|s, e: &KeyDownEvent, _, cx| {
                        match e.keystroke.key.as_str() {
                            "enter" | "space" => {
                                if !e.is_held {
                                    s.command(0, cx);
                                }
                            }
                            "left" => s.command(1, cx),
                            "right" => s.command(2, cx),
                            "home" => s.seek_ms(0, cx),
                            "end" => {
                                if let Some(status) = &s.status {
                                    s.seek_ms(status.duration_ms, cx);
                                }
                            }
                            _ => return,
                        }
                        cx.stop_propagation();
                    }))
                }),
            88,
            1,
            fm_platform_windows::accessibility::Role::Slider,
            label,
            Some(semantic::Route::MediaSeek),
            Some(focus),
            frame,
        )
        .segment_focus(compact && !self.audio_only())
        .focus_outline(!audio_focus)
        .numeric(position as f64 / 1000.0, 0.0, duration as f64 / 1000.0)
        .disabled(!enabled)
    }
    pub fn element(entity: &Entity<Self>, frame: &semantic::Frame, cx: &mut App) -> AnyElement {
        Self::element_in_viewport(entity, frame, None, cx)
    }
    /// Presentation only: the owner knows the space left after its own chrome.
    pub fn element_in_viewport(
        entity: &Entity<Self>,
        frame: &semantic::Frame,
        height: Option<f32>,
        cx: &mut App,
    ) -> AnyElement {
        Self::element_with_presentation(entity,frame,height,false,cx)
    }
    /// Independent preview cards use the same real controls in a compact layout.
    pub fn element_in_preview(entity:&Entity<Self>,frame:&semantic::Frame,height:Option<f32>,cx:&mut App)->AnyElement {
        Self::element_with_presentation(entity,frame,height,true,cx)
    }
    fn element_with_presentation(entity:&Entity<Self>,frame:&semantic::Frame,height:Option<f32>,compact:bool,cx:&mut App)->AnyElement {
        entity.update(cx, |s, _| {
            s.frame = Some(frame.clone());
            s.viewport_height = height;
            if s.compact_transport!=compact {s.transport_height=None;}
            s.compact_transport=compact;
        });
        entity.clone().into_any_element()
    }
    fn button(
        &self,
        id: u64,
        label: &str,
        which: u8,
        frame: &semantic::Frame,
        cx: &mut Context<Self>,
    ) -> semantic::Semantic {
        let t = self.theme.read(cx).clone();
        let focus = self.focus[which as usize].clone();
        let reason = if matches!(which, 1 | 2) {
            self.seek_disabled_reason()
        } else {
            None
        };
        let enabled = reason.is_none();
        let checked = match which {
            0 => self
                .status
                .as_ref()
                .is_some_and(|status| status.phase == MediaPhase::Playing),
            5 => self.muted,
            _ => false,
        };
        use crate::ui_catalog::{self, CommandId, CommandState, Glyph};
        let identity = match which {
            0 => {
                if checked {
                    CommandId::Pause
                } else {
                    CommandId::Play
                }
            }
            1 => CommandId::SeekBackward,
            2 => CommandId::SeekForward,
            3 => CommandId::VolumeDown,
            4 => CommandId::VolumeUp,
            5 => {
                if checked {
                    CommandId::Unmute
                } else {
                    CommandId::Mute
                }
            }
            _ => CommandId::Stop,
        };
        let presentation =
            ui_catalog::resolve(identity, CommandState::enabled(enabled).checked(checked));
        let primary = self.compact_transport && which == 0;
        let ink = if !enabled { t.muted } else if primary { t.on_accent } else { t.text };
        let icon_size = t.details_font_size.max(15.);
        let body = if self.compact_transport {
            let body = div().flex().items_center().justify_center().gap(px(t.gap * 0.4));
            match which {
                0 => body.child(playback_icon(checked, ink)),
                1 | 2 => body.child(seek_icon(which == 2, ink))
                    .child(div().text_size(px(t.details_font_size)).child("5")),
                3 => body.child(div().text_size(px(icon_size)).child("−")),
                4 => body.child(crate::ui_style::glyph(Glyph::Add, icon_size, ink)),
                _ => match presentation.spec.icon {
                    Some(icon) => body.child(crate::ui_style::glyph(icon, icon_size, ink)),
                    None => body.child(presentation.spec.label),
                },
            }
        } else if matches!(which, 1..=4) {
            div().child(label.to_owned())
        } else {
            crate::ui_style::command_content(&presentation, false, &t)
        };
        let label = presentation.spec.label.to_owned();
        let semantic_label = reason
            .map(|reason| format!("{label} · {reason}"))
            .unwrap_or_else(|| label.clone());
        let hint = semantic_label.clone();
        let hint_theme = t.clone();
        let metrics = crate::ui_style::Metrics::new(&t);
        let edge = if self.compact_transport { transport_button_edge(&t) } else { metrics.control_height };
        semantic::element(
            div()
                .id(("media-button", id))
                .font(crate::ui_style::font(&t))
                .px(px(t.gap * 0.75))
                .min_w(px(edge))
                .min_h(px(edge))
                .text_size(px(t.details_font_size))
                .flex()
                .items_center()
                .justify_center()
                .max_w_full()
                .flex_shrink_0()
                .border_1()
                .border_color(gpui::transparent_black())
                .rounded(px(crate::ui_style::CornerRadii::new(&t).control))
                .when(primary, |d| d.bg(crate::ui_style::surface(&t, t.accent)))
                .when(which == 5 && checked, |d| {
                    d.bg(crate::ui_style::surface(&t, t.selected))
                })
                .text_color(rgb(ink))
                .child(body)
                .tooltip(move |_, cx| {
                    cx.new(|_| crate::ui_style::Hint {
                        text: hint.clone(),
                        theme: hint_theme.clone(),
                    })
                    .into()
                })
                .when(enabled, |d| {
                    d.hover(|s| s.bg(if primary {
                        crate::ui_style::surface(&t, crate::ui_style::blend(t.on_accent, t.accent, 0.12))
                    } else { crate::ui_style::command_hover_surface(&t, checked) }))
                        .cursor_pointer()
                        .track_focus(&focus)
                        .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
                            if e.is_keyboard() {
                                cx.stop_propagation();
                                return;
                            }
                            w.focus(&s.focus[which as usize]);
                            s.command(which, cx);
                            cx.stop_propagation();
                        }))
                        .on_key_down(cx.listener(move |s, e: &KeyDownEvent, _, cx| {
                            if e.keystroke.key == "enter" || e.keystroke.key == "space" {
                                if !e.is_held {
                                    s.command(which, cx);
                                }
                                cx.stop_propagation();
                            }
                        }))
                }),
            id,
            1,
            fm_platform_windows::accessibility::Role::Button,
            semantic_label,
            Some(semantic::Route::Media(which)),
            Some(focus),
            frame,
        )
        .segment_focus(self.compact_transport)
        .when(matches!(which, 0 | 5), |element| element.checked(checked))
        .disabled(!enabled)
    }
}
impl Drop for MediaView {
    fn drop(&mut self) {
        self.cancel_source_poll();
        self.cancel_waveform();
        self.session.cancel(Lane::Preview);
        self.handle = None;
    }
}
pub(crate) fn clock(ms: u64) -> String {
    format!("{}:{:02}", ms / 60000, (ms / 1000) % 60)
}

pub(crate) fn transport_button_edge(theme: &ThemeSnapshot) -> f32 {
    crate::preview_window::common_header::metrics(theme).action_edge.max(30.)
}

fn seek_icon(forward: bool, ink: u32) -> impl IntoElement {
    canvas(|_, _, _| (), move |bounds, _, window, _| {
        let x = |value: f32| if forward { value } else { 16. - value };
        let mut path = PathBuilder::stroke(px(1.7));
        for start in [2., 8.] {
            path.move_to(bounds.origin + point(px(x(start)), px(3.5)));
            path.line_to(bounds.origin + point(px(x(start + 5.)), px(8.)));
            path.line_to(bounds.origin + point(px(x(start)), px(12.5)));
        }
        if let Ok(path) = path.build() {
            window.paint_path(path, rgb(ink));
        }
    }).size(px(16.))
}

pub(crate) fn playback_icon(playing: bool, ink: u32) -> impl IntoElement {
    canvas(|_, _, _| (), move |bounds, _, window, _| {
        let origin = bounds.origin;
        if playing {
            for x in [3., 10.] {
                window.paint_quad(fill(Bounds::new(origin + point(px(x), px(2.)), size(px(3.), px(12.))), rgb(ink))
                    .corner_radii(px(1.)));
            }
        } else {
            let mut path = PathBuilder::fill();
            path.move_to(origin + point(px(4.), px(2.)));
            path.line_to(origin + point(px(14.), px(8.)));
            path.line_to(origin + point(px(4.), px(14.)));
            path.close();
            if let Ok(path) = path.build() {
                window.paint_path(path, rgb(ink));
            }
        }
    }).size(px(16.))
}

impl Render for MediaView {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.seek_disabled_reason().is_some() {
            self.draft_seek = None;
            if [1, 2, 7]
                .into_iter()
                .any(|index| self.focus[index].is_focused(w))
            {
                w.focus(&self.focus[0]);
            }
        }
        let t = self.theme.read(cx).clone();
        if self.compact_transport && self.audio_only() {
            self.active = true;
            self.ensure_waveform(cx);
            return self.render_audio(w, cx).into_any_element();
        }
        let frame = self.frame.clone().unwrap_or_else(|| semantic::frame(0, t.clone()));
        let playing = self
            .status
            .as_ref()
            .is_some_and(|s| s.phase == MediaPhase::Playing);
        let timeline = self
            .status
            .as_ref()
            .map(|s| {
                format!(
                    "{} / {} · {}",
                    clock(self.seek_position_override().unwrap_or(s.position_ms)),
                    clock(s.duration_ms),
                    match s.phase {
                        MediaPhase::Opening => fm_settings::localization::tr("正在打开"),
                        MediaPhase::Paused => fm_settings::localization::tr("已暂停"),
                        MediaPhase::Playing => fm_settings::localization::tr("播放中"),
                        MediaPhase::Ended => fm_settings::localization::tr("已结束"),
                        MediaPhase::Failed => fm_settings::localization::tr("无法播放"),
                    }
                )
            })
            .unwrap_or_else(|| fm_settings::localization::tr("点击播放以加载媒体").into());
        let volume_percent = (self.volume * 100.0).round() as u32;
        let volume = fm_settings::localization::format("音量 {}%", &[("0", volume_percent.to_string())]);
        let status_label = if self
            .status
            .as_ref()
            .is_some_and(|s| s.phase == MediaPhase::Failed)
        {
            fm_settings::localization::format("{timeline} · 无法播放此文件，请确认文件可读取且格式受支持。", &[("timeline", format!("{}", timeline))])
        } else if self.status.is_none() && fm_settings::localization::is_text("播放已停止", &self.message) {
            self.message.clone()
        } else {
            format!("{timeline} {}", self.message)
        };
        let failed = self
            .status
            .as_ref()
            .is_some_and(|s| s.phase == MediaPhase::Failed);
        let audio_only = self.audio_only();
        let transport_inset = t.gap * 0.25;
        let compact_notice = if failed { Some(status_label.clone()) }
            else if !self.message.is_empty() && !fm_settings::localization::is_text("媒体已停止", &self.message) {
                Some(self.message.clone())
            } else { None };
        let picture_height = if audio_only {88.} else { self
            .viewport_height
            .map(|height| {
                let transport_height = self.transport_height.unwrap_or(
                    crate::ui_style::Metrics::new(&t).control_height * 2.
                        + t.row_height + t.details_font_size * 2. + t.gap * 2.);
                presentation::picture_height(height, transport_height, t.gap)
            })
            // Reserve the same visual area before/after the first video frame.
            .unwrap_or(if audio_only {88.} else {t.row_height * 6.}) };
        let name = self
            .file
            .path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let measure = cx.entity().downgrade();
        let measured_transport = self.transport_height;
        let transport = div()
            .relative()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap(px(t.gap * 0.5))
            .when(!self.compact_transport, |d| d.child(
                canvas(
                    move |bounds, _, cx| {
                        let height = f32::from(bounds.size.height);
                        if height <= 0.
                            || measured_transport.is_some_and(|old| (old - height).abs() <= 0.5)
                        {
                            return;
                        }
                        let measure = measure.clone();
                        cx.defer(move |cx| {
                            let _ = measure.update(cx, |s, cx| {
                                if height > 0.
                                    && s.transport_height
                                        .is_none_or(|old| (old - height).abs() > 0.5)
                                {
                                    s.transport_height = Some(height);
                                    cx.notify();
                                }
                            });
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            ));
        let transport=if self.compact_transport {
            let (position,duration)=presentation::clocks(self.status.as_ref(),self.seek_position_override());
            let clock_label=|id,value:String|semantic::element(div().flex_shrink_0()
                .font(crate::ui_style::font(&t)).text_size(px(t.details_font_size)).text_color(rgb(t.muted))
                .child(value.clone()),id,1,fm_platform_windows::accessibility::Role::Label,value,None,None,&frame);
            let timeline = div().min_w_0().flex().items_center().gap(px(t.gap * 0.6))
                .child(clock_label(180,position))
                .child(div().flex_1().min_w_0().child(self.timeline(&frame,cx)))
                .child(clock_label(181,duration));
            let playback = div().flex().flex_none().items_center().gap(px(t.gap * 0.25))
                    .child(self.button(80,if playing {fm_settings::localization::tr("\u{6682}\u{505c}")}else{fm_settings::localization::tr("\u{64ad}\u{653e}")},0,&frame,cx))
                    .child(self.button(81,fm_settings::localization::tr("\u{2212}5 \u{79d2}"),1,&frame,cx))
                    .child(self.button(82,fm_settings::localization::tr("+5 \u{79d2}"),2,&frame,cx))
                    .child(self.button(86,fm_settings::localization::tr("\u{505c}\u{6b62}"),6,&frame,cx));
            let volume_controls = div().flex().flex_none().items_center().gap(px(t.gap*0.25)).px(px(t.gap*0.25))
                    .rounded(px(crate::ui_style::CornerRadii::new(&t).control))
                    .bg(crate::ui_style::surface(&t, t.canvas))
                    .child(self.button(85,if self.muted {fm_settings::localization::tr("\u{53d6}\u{6d88}\u{9759}\u{97f3}")}else{fm_settings::localization::tr("\u{9759}\u{97f3}")},5,&frame,cx))
                    .child(self.button(83,"\u{2212}",3,&frame,cx))
                    .child(semantic::element(div().min_w(px(34.)).text_center()
                        .text_color(rgb(t.muted)).child(format!("{volume_percent}%")), 188, 1,
                        fm_platform_windows::accessibility::Role::Label, volume.clone(), None, None, &frame))
                    .child(self.button(84,"+",4,&frame,cx));
            let minimum = (t.details_font_size * 10. + transport_button_edge(&t) * 7. + 108.).max(470.);
            let commands = div().w_full().min_w_0().flex().items_center().justify_between().gap(px(t.gap));
            let transport = if f32::from(w.viewport_size().width) >= minimum {
                transport.child(commands.child(playback).child(timeline.flex_1()).child(volume_controls))
            } else {
                transport.child(timeline.w_full()).child(commands.child(playback).child(volume_controls))
            };
            transport.when_some(compact_notice, |d, notice| d.child(semantic::element(div().w_full().min_w_0()
                .text_color(rgb(if failed {t.danger}else{t.muted})).child(notice.clone()),
                87,1,fm_platform_windows::accessibility::Role::Label,notice,None,None,&frame)))
        } else { transport
            .child(self.timeline(&frame, cx))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(t.gap * 0.5))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(t.gap * 0.5))
                            .child(self.button(
                                80,
                                if playing { fm_settings::localization::tr("暂停") } else { fm_settings::localization::tr("播放") },
                                0,
                                &frame,
                                cx,
                            ))
                            .child(self.button(81, fm_settings::localization::tr("−5 秒"), 1, &frame, cx))
                            .child(self.button(82, fm_settings::localization::tr("+5 秒"), 2, &frame, cx))
                            .child(self.button(86, fm_settings::localization::tr("停止"), 6, &frame, cx)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(t.gap * 0.5))
                            .items_center()
                            .child(self.button(
                                85,
                                if self.muted { fm_settings::localization::tr("取消静音") } else { fm_settings::localization::tr("静音") },
                                5,
                                &frame,
                                cx,
                            ))
                            .child(self.button(83, "−", 3, &frame, cx))
                            .child(div().text_color(rgb(t.muted)).child(volume))
                            .child(self.button(84, "+", 4, &frame, cx)),
                    ),
            )
            .child(semantic::element(
                div()
                    .min_w_0()
                    .w_full()
                    .text_color(rgb(if failed { t.danger } else { t.muted }))
                    .child(status_label.clone()),
                87,
                1,
                fm_platform_windows::accessibility::Role::Label,
                status_label.clone(),
                None,
                None,
                &frame,
            )) };
        let transport = if self.compact_transport {
            crate::preview_window::body_style::panel(div(), &t, t.raised)
                .w_full().min_w_0().flex_shrink_0().px(px(t.gap * 0.5)).py(px(transport_inset))
                .child(transport)
        } else {
            transport
        };
        (if self.compact_transport {
            crate::preview_window::body_style::workspace(&t)
        } else {
            div()
        })
            .w_full()
            .min_w_0()
            .when(self.compact_transport, |d| d.flex_1().min_h_0())
            .when(!self.compact_transport, |d| d.flex_shrink_0())
            .px(px(t.gap))
            .py(px(t.gap * 0.5))
            .flex()
            .flex_col()
            .gap(px(t.gap * 0.5))
            .text_color(rgb(t.text))
            .font(crate::ui_style::font(&t))
            .text_size(px(t.details_font_size))
            .line_height(relative(1.35))
            .child(
                div()
                    .w_full()
                    .when(!self.compact_transport, |d| d.h(px(picture_height)).flex_shrink_0())
                    .when(self.compact_transport, |d| {
                        crate::preview_window::body_style::panel(d.flex_1().min_h_0(), &t,
                            crate::ui_style::blend(t.canvas, t.text, 0.08))
                    })
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(t.gap))
                    .when(audio_only,|d|d.flex_row().justify_start().px(px(t.gap)))
                    .when_some(self.image.clone(), |d, image| {
                        d.child(img(image).size_full().object_fit(ObjectFit::Contain))
                    })
                    .when(self.image.is_none(), |d| {
                        d.child(crate::ui_icons::file_icon(&name, false, t.gap * 7.))
                            .when(!self.compact_transport, |d| d.child(
                                div().flex_1().min_w_0().when(!audio_only, |d| d.w_full().text_center())
                                    .text_color(rgb(t.muted)).child(crate::ui_elided_label::label(
                                        name, t.details_font_size, crate::ui_elided_label::Elide::Middle,
                                    )),
                            ))
                    }),
            )
            .child(transport)
            .into_any_element()
    }
}

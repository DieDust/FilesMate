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
#[cfg(test)]
#[path = "media_preview_tests.rs"]
mod media_preview_tests;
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
    pending_volume: Option<(f64, std::time::Instant)>,
    volume_bounds: std::rc::Rc<std::cell::RefCell<Option<Bounds<Pixels>>>>,
    dragging_volume: std::rc::Rc<std::cell::Cell<bool>>,
    message: String,
    frame: Option<semantic::Frame>,
    frames: u64,
    focus: Vec<FocusHandle>,
    command_renderer: Option<crate::preview_window::CommandRenderer>,
    bounds: std::rc::Rc<std::cell::RefCell<Option<Bounds<Pixels>>>>,
    draft_seek: Option<u64>,
    pending_seek: Option<PendingSeek>,
    viewport_width: Option<f32>,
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
            pending_volume: None,
            volume_bounds: Default::default(),
            dragging_volume: Default::default(),
            message: String::new(),
            frame: None,
            frames: 0,
            focus: (0..10).map(|_| cx.focus_handle()).collect(),
            command_renderer: None,
            bounds: Default::default(),
            draft_seek: None,
            pending_seek: None,
            viewport_width: None,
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
                let volume_locked = self.dragging_volume.get()
                    || self.pending_volume.is_some_and(|(target, deadline)| {
                        (status.volume - target).abs() >= 0.015
                            && std::time::Instant::now() < deadline
                    });
                if !volume_locked {
                    self.pending_volume = None;
                    self.volume = status.volume;
                    self.muted = status.muted;
                } else if self
                    .pending_volume
                    .is_some_and(|(target, _)| (status.volume - target).abs() < 0.015)
                {
                    self.pending_volume = None;
                }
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
        if self.audio_only() && self.waveform_started {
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
        if which == 3 {
            self.set_volume((self.volume - 0.1).max(0.0), cx);
            return;
        }
        if which == 4 {
            self.set_volume((self.volume + 0.1).min(1.0), cx);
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
            5 => {
                self.pending_volume = None;
                self.muted = !self.muted;
                MediaCommand::Mute(self.muted)
            }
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
        if index == 9 {
            return true;
        }
        if self.audio_only() && matches!(index, 1..=4 | 6) {
            return false;
        }
        if index == 8 {
            return self.audio_only();
        }
        if !self.audio_only() && matches!(index, 3 | 4) {
            return false;
        }
        !matches!(index, 1 | 2 | 7) || self.seek_disabled_reason().is_none()
    }
    pub fn focus(&self, index: usize) -> FocusHandle {
        self.focus[index].clone()
    }
    #[cfg(test)]
    pub(crate) fn volume(&self) -> f64 {
        self.volume
    }
    #[cfg(test)]
    pub(crate) fn is_muted(&self) -> bool {
        self.muted
    }
    #[cfg(test)]
    pub(crate) fn volume_bounds(&self) -> Option<Bounds<Pixels>> {
        *self.volume_bounds.borrow()
    }
    pub fn set_volume(&mut self, value: f64, cx: &mut Context<Self>) {
        if !value.is_finite() {
            return;
        }
        let clamped = value.clamp(0.0, 1.0);
        let unmute = clamped > 0.0 && self.muted;
        if unmute {
            self.muted = false;
        }
        self.volume = clamped;
        self.pending_volume = Some((
            clamped,
            std::time::Instant::now() + std::time::Duration::from_millis(260),
        ));
        if let Some(handle) = &self.handle {
            if unmute {
                if let Err(error) = handle.command(MediaCommand::Mute(false)) {
                    self.message = error;
                }
            }
            if let Err(error) = handle.command(MediaCommand::Volume(clamped)) {
                self.message = error;
            }
        }
        self.events.notify();
        record(serde_json::json!({
            "event": "media_volume",
            "file": self.file,
            "volume": clamped,
            "muted": self.muted
        }));
        cx.notify();
    }
    fn volume_from_bounds(bounds: Bounds<Pixels>, x: Pixels) -> Option<f64> {
        let inset = 6.0_f32;
        let usable = f32::from(bounds.size.width) - inset * 2.0;
        if usable <= 1.0 {
            let width = f32::from(bounds.size.width);
            if width <= 0.0 {
                return None;
            }
            return Some(f64::from(
                ((f32::from(x) - f32::from(bounds.left())) / width).clamp(0.0, 1.0),
            ));
        }
        Some(f64::from(
            ((f32::from(x) - (f32::from(bounds.left()) + inset)) / usable).clamp(0.0, 1.0),
        ))
    }
    fn volume_label(&self) -> String {
        let percent = (self.volume * 100.0).round() as u32;
        if self.muted {
            format!(
                "{} · {}",
                fm_settings::localization::tr("preview.audio.muted"),
                fm_settings::localization::format("音量 {}%", &[("0", percent.to_string())])
            )
        } else {
            fm_settings::localization::format("音量 {}%", &[("0", percent.to_string())])
        }
    }
    fn volume_slider(
        &self,
        fill_width: bool,
        frame: &semantic::Frame,
        cx: &mut Context<Self>,
    ) -> semantic::Semantic {
        let t = self.theme.read(cx).clone();
        let effective_ratio = if self.muted {
            0.0_f32
        } else {
            self.volume.clamp(0.0, 1.0) as f32
        };
        let label = self.volume_label();
        let tooltip_media = cx.entity();
        let tooltip_theme = t.clone();
        let height = transport_button_edge(&t);
        let bounds = self.volume_bounds.clone();
        let dragging = self.dragging_volume.clone();
        let paint_dragging = dragging.clone();
        let paint_bounds = bounds.clone();
        let owner = cx.entity().downgrade();
        let focus = self.focus[9].clone();
        let thumb_focus = focus.clone();
        let focus_visibility = frame.borrow().focus_visibility.clone();
        let muted = self.muted;
        let is_dragging = self.dragging_volume.get();
        semantic::element(
            div()
                .id("media-volume-slider")
                .when(fill_width, |d| d.flex_1().min_w(px(56.)).max_w(px(180.)))
                .when(!fill_width, |d| d.w(px(82.)).flex_none())
                .h(px(height))
                .rounded(px(crate::ui_style::CornerRadii::new(&t).control))
                .cursor_pointer()
                .track_focus(&focus)
                .tooltip(move |_, cx| {
                    cx.new(|cx| VolumeHint {
                        media: tooltip_media.clone(),
                        theme: tooltip_theme.clone(),
                        _sub: cx.observe(&tooltip_media, |_, _, cx| cx.notify()),
                    })
                    .into()
                })
                .child(
                    canvas(
                        move |b, _, _| *bounds.borrow_mut() = Some(b),
                        move |b, _, w, _| {
                            if paint_dragging.get() {
                                let move_drag = paint_dragging.clone();
                                let move_bounds = paint_bounds.clone();
                                let move_owner = owner.clone();
                                w.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                                    if phase != DispatchPhase::Capture || !move_drag.get() {
                                        return;
                                    }
                                    if e.pressed_button == Some(MouseButton::Left) {
                                        if let Some(target) = (*move_bounds.borrow())
                                            .and_then(|rect| Self::volume_from_bounds(rect, e.position.x))
                                        {
                                            let _ = move_owner
                                                .update(cx, |s, cx| s.set_volume(target, cx));
                                        }
                                    } else {
                                        move_drag.set(false);
                                    }
                                    cx.stop_propagation();
                                });
                                let up_drag = paint_dragging.clone();
                                let up_bounds = paint_bounds.clone();
                                let up_owner = owner.clone();
                                w.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                                    if phase != DispatchPhase::Capture
                                        || e.button != MouseButton::Left
                                        || !up_drag.replace(false)
                                    {
                                        return;
                                    }
                                    if let Some(target) = (*up_bounds.borrow())
                                        .and_then(|rect| Self::volume_from_bounds(rect, e.position.x))
                                    {
                                        let _ =
                                            up_owner.update(cx, |s, cx| s.set_volume(target, cx));
                                    } else {
                                        let _ = up_owner.update(cx, |_, cx| cx.notify());
                                    }
                                    cx.stop_propagation();
                                });
                            }
                            let inset = px(6.);
                            let track_w = (b.size.width - inset * 2.).max(px(1.));
                            let rail_h = px(4.);
                            let rail_y = b.top() + (b.size.height - rail_h) / 2.;
                            let rail = Bounds::new(point(b.left() + inset, rail_y), size(track_w, rail_h));
                            w.paint_quad(
                                fill(rail, crate::ui_style::surface(&t, t.border))
                                    .corner_radii(rail_h / 2.),
                            );
                            let fill_color = rgb(if muted { t.muted } else { t.accent });
                            let filled_w = track_w * effective_ratio.clamp(0.0, 1.0);
                            if filled_w > px(0.5) {
                                w.paint_quad(
                                    fill(Bounds::new(rail.origin, size(filled_w, rail_h)), fill_color)
                                        .corner_radii(rail_h / 2.),
                                );
                            }
                            let thumb_d = px(if is_dragging { 12. } else { 11. });
                            let thumb_cx = b.left() + inset + track_w * effective_ratio.clamp(0.0, 1.0);
                            let thumb_origin = point(
                                thumb_cx - thumb_d / 2.,
                                b.top() + (b.size.height - thumb_d) / 2.,
                            );
                            if thumb_focus.is_focused(w)
                                && focus_visibility
                                    .as_ref()
                                    .is_none_or(|state| state.keyboard.get())
                            {
                                let ring = thumb_d + px(6.);
                                w.paint_quad(
                                    outline(
                                        Bounds::new(
                                            point(
                                                thumb_cx - ring / 2.,
                                                b.top() + (b.size.height - ring) / 2.,
                                            ),
                                            size(ring, ring),
                                        ),
                                        rgb(t.focus),
                                        BorderStyle::default(),
                                    )
                                    .border_widths(px(1.25))
                                    .corner_radii(ring / 2.),
                                );
                            }
                            let halo_d = thumb_d + px(2.);
                            w.paint_quad(
                                fill(
                                    Bounds::new(
                                        point(
                                            thumb_cx - halo_d / 2.,
                                            b.top() + (b.size.height - halo_d) / 2.,
                                        ),
                                        size(halo_d, halo_d),
                                    ),
                                    rgb(t.raised),
                                )
                                .corner_radii(halo_d / 2.),
                            );
                            w.paint_quad(
                                fill(Bounds::new(thumb_origin, size(thumb_d, thumb_d)), fill_color)
                                    .corner_radii(thumb_d / 2.),
                            );
                        },
                    )
                    .size_full(),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|s, e: &MouseDownEvent, w, cx| {
                        s.dragging_volume.set(true);
                        w.focus(&s.focus[9]);
                        let target = (*s.volume_bounds.borrow())
                            .and_then(|rect| Self::volume_from_bounds(rect, e.position.x));
                        if let Some(target) = target {
                            s.set_volume(target, cx);
                        } else {
                            cx.notify();
                        }
                        cx.stop_propagation();
                    }),
                )
                .on_mouse_move(cx.listener(|s, e: &MouseMoveEvent, _, cx| {
                    if s.dragging_volume.get() && e.pressed_button == Some(MouseButton::Left) {
                        let target = (*s.volume_bounds.borrow())
                            .and_then(|rect| Self::volume_from_bounds(rect, e.position.x));
                        if let Some(target) = target {
                            s.set_volume(target, cx);
                        }
                        cx.stop_propagation();
                    }
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|s, e: &MouseUpEvent, _, cx| {
                        if s.dragging_volume.replace(false) {
                            let target = (*s.volume_bounds.borrow())
                                .and_then(|rect| Self::volume_from_bounds(rect, e.position.x));
                            if let Some(target) = target {
                                s.set_volume(target, cx);
                            } else {
                                cx.notify();
                            }
                            cx.stop_propagation();
                        }
                    }),
                )
                .on_scroll_wheel(cx.listener(|s, e: &ScrollWheelEvent, _, cx| {
                    let delta_y = f32::from(e.delta.pixel_delta(px(40.)).y);
                    if delta_y.abs() > 0.1 {
                        let step = if delta_y > 0.0 { 0.05 } else { -0.05 };
                        let base = if s.muted { 0.0 } else { s.volume };
                        s.set_volume((base + step).clamp(0.0, 1.0), cx);
                        cx.stop_propagation();
                    }
                }))
                .on_key_down(cx.listener(|s, e: &KeyDownEvent, _, cx| {
                    match e.keystroke.key.as_str() {
                        "left" | "down" => s.set_volume((s.volume - 0.05).max(0.0), cx),
                        "right" | "up" => s.set_volume((s.volume + 0.05).min(1.0), cx),
                        "home" => s.set_volume(0.0, cx),
                        "end" => s.set_volume(1.0, cx),
                        "enter" | "space" => {
                            if !e.is_held {
                                s.command(5, cx);
                            }
                        }
                        _ => return,
                    }
                    cx.stop_propagation();
                })),
            89,
            1,
            fm_platform_windows::accessibility::Role::Slider,
            label,
            Some(semantic::Route::MediaVolume),
            Some(focus),
            frame,
        )
        .focus_outline(false)
        .numeric(if self.muted { 0.0 } else { self.volume }, 0.0, 1.0)
    }
    pub(super) fn volume_control(
        &self,
        fill_width: bool,
        frame: &semantic::Frame,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = self.theme.read(cx).clone();
        div()
            .flex()
            .when(fill_width, |d| d.flex_1().min_w_0())
            .when(!fill_width, |d| d.flex_none())
            .items_center()
            .gap(px(t.gap * 0.35))
            .pl(px(2.))
            .pr(px(6.))
            .rounded(px(crate::ui_style::CornerRadii::new(&t).control))
            .bg(crate::ui_style::surface(&t, t.canvas))
            .child(self.button(
                85,
                if self.muted {
                    fm_settings::localization::tr("取消静音")
                } else {
                    fm_settings::localization::tr("静音")
                },
                5,
                frame,
                cx,
            ))
            .child(self.volume_slider(fill_width, frame, cx))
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
        let timeline_height = transport_button_edge(&t);
        let bounds = self.bounds.clone();
        let focus = self.focus[7].clone();
        let thumb_focus = focus.clone();
        let audio_focus = self.audio_only();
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
                            let rail_height = px(4.5);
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
        .segment_focus(!self.audio_only())
        .focus_outline(!audio_focus)
        .numeric(position as f64 / 1000.0, 0.0, duration as f64 / 1000.0)
        .disabled(!enabled)
    }
    #[allow(dead_code)]
    pub fn element(entity: &Entity<Self>, frame: &semantic::Frame, cx: &mut App) -> AnyElement {
        Self::element_in_viewport(entity, frame, None, cx)
    }
    /// Presentation only: the owner knows the space left after its own chrome.
    #[allow(dead_code)]
    pub fn element_in_viewport(
        entity: &Entity<Self>,
        frame: &semantic::Frame,
        height: Option<f32>,
        cx: &mut App,
    ) -> AnyElement {
        Self::element_with_presentation(entity, frame, None, height, false, cx)
    }
    /// Right sidebar inspector supplies both logical width and height for responsive controls.
    pub fn element_in_inspector(
        entity: &Entity<Self>,
        frame: &semantic::Frame,
        width: f32,
        height: f32,
        cx: &mut App,
    ) -> AnyElement {
        Self::element_with_presentation(entity, frame, Some(width), Some(height), false, cx)
    }
    /// Independent preview cards use the same real controls in a compact layout.
    pub fn element_in_preview(entity:&Entity<Self>,frame:&semantic::Frame,height:Option<f32>,cx:&mut App)->AnyElement {
        Self::element_with_presentation(entity,frame,None,height,true,cx)
    }
    fn element_with_presentation(entity:&Entity<Self>,frame:&semantic::Frame,width:Option<f32>,height:Option<f32>,compact:bool,cx:&mut App)->AnyElement {
        entity.update(cx, |s, _| {
            s.frame = Some(frame.clone());
            s.viewport_width = width;
            s.viewport_height = height;
            if s.compact_transport!=compact {s.transport_height=None;}
            s.compact_transport=compact;
        });
        entity.clone().into_any_element()
    }
    fn button(
        &self,
        id: u64,
        _label: &str,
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
        let primary = which == 0;
        let ink = if !enabled { t.muted } else if primary { t.on_accent } else { t.text };
        let icon_size = t.details_font_size.max(15.);
        let body = {
            let body = div().flex().items_center().justify_center().gap(px(t.gap * 0.4));
            match which {
                0 => body.child(playback_icon(checked, ink)),
                1 | 2 => body.child(seek_icon(which == 2, ink))
                    .child(div().text_size(px(t.details_font_size)).child("5")),
                3 => body.child(div().text_size(px(icon_size)).child("−")),
                4 => body.child(crate::ui_style::glyph(Glyph::Add, icon_size, ink)),
                5 => {
                    let glyph = if self.muted || self.volume <= 0.001 {
                        Glyph::Mute
                    } else {
                        Glyph::Volume
                    };
                    body.child(crate::ui_style::glyph(glyph, icon_size, ink))
                }
                _ => match presentation.spec.icon {
                    Some(icon) => body.child(crate::ui_style::glyph(icon, icon_size, ink)),
                    None => body.child(presentation.spec.label),
                },
            }
        };
        let label = presentation.spec.label.to_owned();
        let semantic_label = reason
            .map(|reason| format!("{label} · {reason}"))
            .unwrap_or_else(|| label.clone());
        let hint = semantic_label.clone();
        let hint_theme = t.clone();
        let edge = transport_button_edge(&t);
        semantic::element(
            div()
                .id(("media-button", id))
                .font(crate::ui_style::font(&t))
                .px(px(if matches!(which, 1 | 2) { t.gap * 0.65 } else { t.gap * 0.5 }))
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

struct VolumeHint {
    media: Entity<MediaView>,
    theme: ThemeSnapshot,
    _sub: Subscription,
}

impl Render for VolumeHint {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let text = self.media.read(cx).volume_label();
        let t = &self.theme;
        div()
            .px(px((t.gap * 1.1).max(8.)))
            .py(px((t.gap * 0.55).max(4.)))
            .rounded(px(crate::ui_style::CornerRadii::new(t).control))
            .border_1()
            .border_color(rgb(t.border))
            .bg(crate::ui_style::role_surface(t, crate::ui_style::SurfaceRole::Floating))
            .shadow(crate::ui_style::elevation::shadows(
                t,
                crate::ui_style::elevation::Elevation::Popover,
            ))
            .font(crate::ui_style::font(t))
            .text_size(px(t.details_font_size))
            .text_color(rgb(t.text))
            .whitespace_nowrap()
            .child(text)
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
        if self.audio_only() {
            self.active = true;
            self.ensure_waveform(cx);
            return self.render_audio(w, cx).into_any_element();
        }
        let frame = self.frame.clone().unwrap_or_else(|| semantic::frame(0, t.clone()));
        let available_width = self
            .viewport_width
            .unwrap_or_else(|| f32::from(w.viewport_size().width));
        let playing = self
            .status
            .as_ref()
            .is_some_and(|s| s.phase == MediaPhase::Playing);
        let failed = self
            .status
            .as_ref()
            .is_some_and(|s| s.phase == MediaPhase::Failed);
        let timeline_summary = self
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
            .unwrap_or_default();
        let notice = if failed {
            Some(fm_settings::localization::format(
                "{timeline} · 无法播放此文件，请确认文件可读取且格式受支持。",
                &[("timeline", timeline_summary)],
            ))
        } else if !self.message.is_empty()
            && !fm_settings::localization::is_text("媒体已停止", &self.message)
            && !fm_settings::localization::is_text("播放已停止", &self.message)
        {
            Some(self.message.clone())
        } else {
            None
        };
        let name = self
            .file
            .path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let (position, duration) =
            presentation::clocks(self.status.as_ref(), self.seek_position_override());
        let clock_label = |id, value: String| {
            semantic::element(
                div()
                    .flex_shrink_0()
                    .font(crate::ui_style::font(&t))
                    .text_size(px(t.details_font_size))
                    .text_color(rgb(t.muted))
                    .child(value.clone()),
                id,
                1,
                fm_platform_windows::accessibility::Role::Label,
                value,
                None,
                None,
                &frame,
            )
        };
        let timeline_row = div()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(t.gap * 0.55))
            .child(clock_label(180, position))
            .child(div().flex_1().min_w_0().child(self.timeline(&frame, cx)))
            .child(clock_label(181, duration));
        let playback = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(t.gap * 0.25))
            .child(self.button(
                80,
                if playing {
                    fm_settings::localization::tr("暂停")
                } else {
                    fm_settings::localization::tr("播放")
                },
                0,
                &frame,
                cx,
            ))
            .child(self.button(81, fm_settings::localization::tr("−5 秒"), 1, &frame, cx))
            .child(self.button(82, fm_settings::localization::tr("+5 秒"), 2, &frame, cx))
            .child(self.button(86, fm_settings::localization::tr("停止"), 6, &frame, cx));
        let wide_single_row = available_width >= 520.;
        let stacked_narrow = available_width < 360.;
        let transport_inner = div()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap(px(t.gap * 0.45));
        let transport_inner = if wide_single_row {
            let volume_controls = self.volume_control(false, &frame, cx);
            transport_inner.child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(t.gap * 0.75))
                    .child(playback)
                    .child(timeline_row.flex_1())
                    .child(volume_controls),
            )
        } else if !stacked_narrow {
            let volume_controls = self.volume_control(false, &frame, cx);
            transport_inner.child(timeline_row.w_full()).child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(t.gap * 0.5))
                    .child(playback)
                    .child(volume_controls),
            )
        } else {
            let volume_controls = self.volume_control(true, &frame, cx);
            transport_inner
                .child(timeline_row.w_full())
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(playback),
                )
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .child(volume_controls),
                )
        };
        let transport_inner = transport_inner.when_some(notice, |d, notice| {
            d.child(semantic::element(
                div()
                    .w_full()
                    .min_w_0()
                    .text_size(px((t.details_font_size - 0.5).max(11.5)))
                    .text_color(rgb(if failed { t.danger } else { t.muted }))
                    .child(notice.clone()),
                87,
                1,
                fm_platform_windows::accessibility::Role::Label,
                notice,
                None,
                None,
                &frame,
            ))
        });
        let transport = crate::preview_window::body_style::panel(div(), &t, t.raised)
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .px(px(if stacked_narrow { t.gap * 0.65 } else { t.gap * 0.75 }))
            .py(px(if stacked_narrow { t.gap * 0.55 } else { t.gap * 0.4 }))
            .child(transport_inner);
        let stage_bg = if crate::ui_style::color_math::dark_surface(t.canvas) {
            crate::ui_style::blend(0x090b0f, t.canvas, 0.55)
        } else {
            crate::ui_style::blend(t.text, t.canvas, 0.07)
        };
        let play_hint = fm_settings::localization::tr("播放");
        let stage = crate::preview_window::body_style::panel(
            div()
                .w_full()
                .flex_1()
                .min_w_0()
                .min_h(px(if self.compact_transport { 140. } else { 150. })),
            &t,
            stage_bg,
        )
        .id("media-video-stage")
        .overflow_hidden()
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(|s, e: &ClickEvent, _, cx| {
            if !e.is_keyboard() {
                s.command(0, cx);
            }
            cx.stop_propagation();
        }))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(t.gap * 0.8))
        .when_some(self.image.clone(), |d, image| {
            d.child(img(image).size_full().object_fit(ObjectFit::Contain))
        })
        .when(self.image.is_none(), |d| {
            let icon_size = if stacked_narrow {
                (t.gap * 5.5).clamp(38., 52.)
            } else {
                (t.gap * 7.).clamp(48., 64.)
            };
            d.px(px(t.gap))
                .child(crate::ui_icons::file_icon(&name, false, icon_size))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .px(px(12.))
                        .py(px(5.))
                        .rounded_full()
                        .bg(crate::ui_style::surface(&t, t.accent))
                        .text_color(rgb(t.on_accent))
                        .text_size(px(t.details_font_size))
                        .font_weight(FontWeight::MEDIUM)
                        .child(playback_icon(false, t.on_accent))
                        .child(play_hint),
                )
        });
        let pad_x = if self.compact_transport {
            t.gap
        } else {
            (t.gap * 0.9).max(8.)
        };
        let pad_y = if self.compact_transport {
            t.gap * 0.65
        } else {
            (t.gap * 0.9).max(8.)
        };
        crate::preview_window::body_style::workspace(&t)
            .w_full()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .px(px(pad_x))
            .py(px(pad_y))
            .flex()
            .flex_col()
            .gap(px(t.gap * 0.75))
            .text_color(rgb(t.text))
            .font(crate::ui_style::font(&t))
            .text_size(px(t.details_font_size))
            .line_height(relative(1.35))
            .child(stage)
            .child(transport)
            .into_any_element()
    }
}

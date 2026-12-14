//! Reference-based audio card. Signal bars always come from verified PCM bins.
use super::*;
use crate::preview_window::body_style;
use fm_settings::localization::{self, tr};
use std::{sync::{atomic::{AtomicUsize, Ordering}, mpsc}, time::Duration};

static SUPERVISORS: AtomicUsize = AtomicUsize::new(0);
struct Supervisor;
impl Drop for Supervisor { fn drop(&mut self) { SUPERVISORS.fetch_sub(1, Ordering::AcqRel); } }

fn waveform_error(error:&str)->String {
    let label=if error.starts_with("[unsupported]") { fm_settings::localization::tr("此格式的波形尚未支持") }
        else if error.starts_with("[budget]") { fm_settings::localization::tr("波形读取已达到资源上限") }
        else if error.starts_with("[changed]") { fm_settings::localization::tr("文件已变化，请重新打开预览") }
        else if error.starts_with("[cancelled]") { fm_settings::localization::tr("波形读取已取消") }
        else if error.starts_with("[busy]") { fm_settings::localization::tr("波形读取繁忙，请稍后重新打开") }
        else { fm_settings::localization::tr("无法读取此文件的波形") };
    if error.starts_with("[read]") {
        let detail=error.split_once(']').map_or(error,|(_,detail)|detail.trim());
        format!("{label} · {}",detail.chars().take(240).collect::<String>())
    } else {label.to_owned()}
}

pub(crate) fn is_audio_file(path: &std::path::Path) -> bool {
    matches!(path.extension().and_then(|extension| extension.to_str()).unwrap_or_default().to_ascii_lowercase().as_str(),
        "wav" | "mp3" | "flac" | "m4a" | "aac" | "wma" | "ogg")
}

impl MediaView {
    pub(crate) fn audio_only(&self) -> bool {
        is_audio_file(&self.file.path)
    }
    pub(super) fn cancel_waveform(&mut self) {
        let previous_generation=self.waveform_generation;
        self.waveform_cancel.cancel();
        self.waveform_generation=self.waveform_generation.wrapping_add(1);
        record(serde_json::json!({"event":"audio_waveform_revoked","file":self.file,
            "previous_generation":previous_generation,"generation":self.waveform_generation,
            "had_task":self.waveform_task.is_some()}));
        self.waveform_task=None;
        self.waveform_started=false;
    }
    pub(super) fn cancel_source_poll(&mut self) {
        self.source_poll_cancel.cancel();
        self.source_poll_generation=self.source_poll_generation.wrapping_add(1);
        self.source_poll_task=None;
    }
    /// Foreground timer only schedules/receives bounded work. Source opening and
    /// metadata are performed by the existing job-limited worker, never render.
    fn ensure_source_poll(&mut self,cx:&mut Context<Self>) {
        if self.source_poll_task.is_some() {return;}
        self.source_poll_cancel=Cancel::default();
        let cancel=self.source_poll_cancel.clone();
        let file=self.file.clone();let generation=self.source_poll_generation;
        self.source_poll_task=Some(cx.spawn(async move |entity,cx| {
            loop {
                Timer::after(Duration::from_secs(2)).await;
                if cancel.is_cancelled() {break;}
                // A skipped busy tick does not spawn a waiter or withdraw data.
                if SUPERVISORS.fetch_update(Ordering::AcqRel,Ordering::Acquire,|n|(n<4).then_some(n+1)).is_err() {continue;}
                let permit=Supervisor;
                let file=file.clone();let worker_file=file.clone();let worker_cancel=cancel.clone();
                let (send,receive)=mpsc::sync_channel(1);
                if let Err(error)=std::thread::Builder::new().name("audio-source-probe".into()).stack_size(256*1024).spawn(move|| {
                    let _permit=permit;
                    let _=send.send(waveform::source_version(&worker_file,&worker_cancel));
                }) {
                    record(serde_json::json!({"event":"audio_source_probe_start_failed","file":file,"reason":error.to_string()}));
                    continue;
                }
                loop {
                    Timer::after(Duration::from_millis(25)).await;
                    if cancel.is_cancelled() {return;}
                    let result=match receive.try_recv() {
                        Ok(result)=>result,
                        Err(mpsc::TryRecvError::Empty)=>continue,
                        Err(mpsc::TryRecvError::Disconnected)=>Err("[read] source probe supervisor disconnected".into()),
                    };
                    let accepted=entity.update(cx,|view,cx| {
                        if view.source_poll_generation!=generation || view.source_poll_cancel.is_cancelled() || view.file!=file {return false;}
                        let mut should_notify = false;
                        match result {
                            Ok(stamp)=> {
                                let changed=view.source_native_version.is_none_or(|old|old!=stamp) || view.source_poll_needs_reload;
                                view.source_native_version=Some(stamp);view.source_poll_needs_reload=false;
                                if changed {
                                    // Revoke admission before clearing the displayed signal.
                                    view.cancel_waveform();view.waveform=None;view.stop(cx);
                                    view.waveform_message=fm_settings::localization::tr("文件已变化，正在重新读取…").into();
                                    record(serde_json::json!({"event":"audio_source_probe_changed","file":view.file,
                                        "source_stamp":stamp.json(),
                                        "generation":view.waveform_generation,"old_result_withdrawn":true}));
                                    view.ensure_waveform(cx);
                                    should_notify = true;
                                }
                            }
                            Err(error) if error.starts_with("[busy]") || error.starts_with("[cancelled]")=>{},
                            Err(error)=> {
                                if !view.source_poll_needs_reload || view.waveform.is_some() || view.waveform_task.is_some() {
                                    view.cancel_waveform();view.waveform=None;view.stop(cx);
                                }
                                view.source_poll_needs_reload=true;
                                // Do not rerun decode in every render while unreadable.
                                view.waveform_started=true;
                                view.waveform_message=waveform_error(&error);
                                record(serde_json::json!({"event":"audio_source_probe_failed","file":view.file,
                                    "reason":error,"old_result_withdrawn":true}));
                                should_notify = true;
                            }
                        }
                        if should_notify { cx.notify(); }
                        true
                    });
                    if !matches!(accepted,Ok(true)) {return;}
                    break;
                }
            }
        }));
    }
    pub(super) fn ensure_waveform(&mut self,cx:&mut Context<Self>) {
        self.ensure_source_poll(cx);
        if self.waveform_started { return; }
        self.waveform_started=true;
        self.waveform=None;
        if SUPERVISORS.fetch_update(Ordering::AcqRel,Ordering::Acquire,|n|(n<4).then_some(n+1)).is_err() {
            self.source_poll_needs_reload=true;
            self.waveform_message=fm_settings::localization::tr("波形后台任务繁忙，请稍后重新打开").into();return;
        }
        let permit=Supervisor;
        self.waveform_cancel=Cancel::default();
        let cancel=self.waveform_cancel.clone();
        let file=self.file.clone();let generation=self.waveform_generation;
        let (send,receive)=mpsc::sync_channel(1);
        self.waveform_message=fm_settings::localization::tr("正在读取真实波形…").into();
        record(serde_json::json!({"event":"audio_waveform_requested","file":file,"generation":generation}));
        let spawn=std::thread::Builder::new().name("audio-waveform-supervisor".into()).stack_size(256*1024).spawn(move|| {
            let _permit=permit;
            let mut result=Err("[busy] worker slot unavailable".to_owned());
            for _ in 0..20 {
                if cancel.is_cancelled() {result=Err("[cancelled] before worker admission".into());break;}
                result=waveform::analyze_versioned(&file,&cancel);
                if !result.as_ref().is_err_and(|error|error.starts_with("[busy]")) {break;}
                std::thread::sleep(Duration::from_millis(25));
            }
            let _=send.send(result);
        });
        if let Err(error)=spawn {self.source_poll_needs_reload=true;self.waveform_message=fm_settings::localization::format("无法启动波形后台读取 · {error}", &[("error", error.to_string())]);return;}
        self.waveform_task=Some(cx.spawn(async move |entity,cx| {
            loop {
                Timer::after(Duration::from_millis(25)).await;
                let result=match receive.try_recv() {
                    Ok(result)=>result,
                    Err(mpsc::TryRecvError::Empty)=>continue,
                    Err(mpsc::TryRecvError::Disconnected)=>Err("[read] waveform supervisor disconnected".into()),
                };
                let _=entity.update(cx,|view,cx| {
                    if view.waveform_generation!=generation || view.waveform_cancel.is_cancelled() {return;}
                    match result {
                        Ok(verified) if verified.waveform.complete=> {
                            let wave=verified.waveform;
                            view.source_native_version=Some(verified.source);
                            view.source_poll_needs_reload=false;
                            record(serde_json::json!({"event":"audio_waveform_ready","file":view.file,"generation":generation,
                                "source_stamp":verified.source.json(),
                                "sample_rate":wave.metadata.sample_rate,"channels":wave.metadata.channels,
                                "bits":wave.metadata.bits_per_sample,"frames":wave.metadata.frame_count,
                                "bins":wave.bins.len(),"bytes_read":wave.bytes_read,"complete":wave.complete}));
                            view.waveform=Some(Arc::new(wave));view.waveform_message.clear();
                        }
                        Ok(_)=>view.waveform_message=fm_settings::localization::tr("波形未完整读取").into(),
                        Err(error)=> {
                            if error.starts_with("[busy]") {view.source_poll_needs_reload=true;}
                            record(serde_json::json!({"event":"audio_waveform_unavailable","file":view.file,"generation":generation,"reason":error}));
                            view.waveform_message=waveform_error(&error);
                        }
                    }
                    cx.notify();
                });
                break;
            }
        }));
    }
    pub(super) fn render_audio(&mut self,w:&mut Window,cx:&mut Context<Self>)->AnyElement {
        let t=self.theme.read(cx).clone();let common=crate::preview_window::common_header::metrics(&t);
        let frame=self.frame.clone().unwrap_or_else(||semantic::frame(0,t.clone()));
        let available_width = self.viewport_width.unwrap_or_else(|| f32::from(w.viewport_size().width));
        let available_height = self.viewport_height.unwrap_or_else(|| f32::from(w.viewport_size().height));
        let has_queue = self.playlist.len() > 1;
        let ultra_narrow = available_width < 360.;
        let narrow = available_width < if has_queue { 580. } else { 520. };
        let sidebar = !self.compact_transport;
        let playlist_expanded = self.playlist.expanded;
        let compact_playlist_host = sidebar && playlist_expanded && available_height < 480.;
        let inset = if compact_playlist_host {
            (t.gap * 0.65).max(6.)
        } else if sidebar {
            (t.gap * 0.9).max(8.)
        } else {
            body_style::inset(&t)
        };
        let small_font=common.mode_font;
        let duration=self.status.as_ref().filter(|s|s.duration_ms>0).map(|s|s.duration_ms)
            .or_else(||self.waveform.as_ref().map(|wave|wave.display_duration_ms())).unwrap_or(0);
        let position=self.seek_position_override().or_else(||self.status.as_ref().map(|s|s.position_ms)).unwrap_or(0);
        let ratio=self.waveform.as_ref().map(|wave|wave.played_ratio(position))
            .unwrap_or_else(||if duration>0 {(position as f32/duration as f32).clamp(0.,1.)}else{0.});
        let elapsed=presentation::audio_elapsed(position);
        let total=if duration>0 {presentation::format_ms(duration)}else{"—".into()};
        let silent=self.waveform.as_ref().is_some_and(|wave|wave.bins.iter().filter(|b|b.frames>0).all(|b|b.minimum==0&&b.maximum==0));
        let metadata=self.waveform.as_ref().map(|wave| {
            let m = wave.metadata;
            let channels = match m.channels {
                1 => tr("preview.audio.mono").to_owned(),
                2 => tr("preview.audio.stereo").to_owned(),
                count => localization::format("preview.audio.channels", &[("count", count.to_string())]),
            };
            let khz=if m.sample_rate%1000==0 {format!("{}",m.sample_rate/1000)}else{format!("{:.1}",m.sample_rate as f64/1000.)};
            let extension=self.file.path.extension().unwrap_or_default().to_string_lossy().to_uppercase();
            // MF produces PCM16 for analysis. That is not the original bit depth
            // of compressed files; only the direct PCM WAV decoder attests it.
            let depth=if extension=="WAV" {format!(" / {} bit",m.bits_per_sample)}else{String::new()};
            format!("{extension} · {khz} kHz{depth} · {channels}")
        }).unwrap_or_else(||self.file.path.extension().unwrap_or_default().to_string_lossy().to_uppercase());
        let failed=self.status.as_ref().is_some_and(|s|s.phase==MediaPhase::Failed);
        let mut footer = metadata.clone();
        if silent {
            footer.push_str(" · ");
            footer.push_str(tr("preview.audio.silent"));
        }
        if failed {
            footer.push_str(" · ");
            footer.push_str(&localization::format("preview.audio.failed", &[("reason", self.message.clone())]));
        } else if self.muted {
            footer.push_str(" · ");
            footer.push_str(tr("preview.audio.muted"));
        }
        let clock=|id,value:String|semantic::element(div().flex_shrink_0().text_size(px(small_font)).text_color(rgb(t.muted))
            .child(value.clone()),id,1,fm_platform_windows::accessibility::Role::Label,value,None,None,&frame);
        let playing=self.status.as_ref().is_some_and(|s|s.phase==MediaPhase::Playing);
        let transport_buttons = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(t.gap * 0.25))
            .when(has_queue, |d| d.child(self.track_step_button(false, &frame, cx)))
            .child(self.button(80, if playing { tr("暂停") } else { tr("播放") }, 0, &frame, cx))
            .when(has_queue, |d| d.child(self.track_step_button(true, &frame, cx)));
        let transport = if ultra_narrow {
            let progress_row = div().w_full().min_w_0().h(px(transport_button_edge(&t))).flex_shrink_0()
                .flex().items_center().gap(px(t.gap * 0.45))
                .child(clock(180, elapsed))
                .child(div().flex_1().min_w_0().child(self.timeline(&frame, cx)))
                .child(clock(181, total));
            let controls_row = div().w_full().min_w_0().min_h(px(transport_button_edge(&t))).flex_shrink_0()
                .flex().items_center().justify_between().gap(px(t.gap * 0.35))
                .child(transport_buttons)
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(t.gap * 0.25))
                        .child(self.play_mode_button(false, &frame, cx))
                        .child(self.playlist_toggle_button(available_width >= 275., &frame, cx)),
                );
            let volume_row = div().w_full().min_w_0().flex_shrink_0().flex().items_center()
                .child(self.volume_control(true, &frame, cx));
            div().w_full().min_w_0().flex_shrink_0().flex().flex_col().gap(px(t.gap * 0.45))
                .child(progress_row)
                .child(controls_row)
                .child(volume_row)
        } else if narrow {
            let progress_row = div().w_full().min_w_0().h(px(transport_button_edge(&t))).flex_shrink_0()
                .flex().items_center().gap(px(t.gap * 0.5))
                .child(clock(180, elapsed))
                .child(div().flex_1().min_w_0().child(self.timeline(&frame, cx)))
                .child(clock(181, total));
            let controls_row = div().w_full().min_w_0().min_h(px(transport_button_edge(&t))).flex_shrink_0()
                .flex().items_center().justify_between().gap(px(t.gap * 0.45))
                .child(transport_buttons)
                .child(self.volume_control(true, &frame, cx))
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(t.gap * 0.3))
                        .child(self.play_mode_button(false, &frame, cx))
                        .child(self.playlist_toggle_button(true, &frame, cx)),
                );
            div().w_full().min_w_0().flex_shrink_0().flex().flex_col().gap(px(t.gap * 0.5))
                .child(progress_row)
                .child(controls_row)
        } else {
            div().w_full().min_w_0().h(px(transport_button_edge(&t))).flex_shrink_0().flex().items_center().gap(px(t.gap * 0.45))
                .child(transport_buttons)
                .child(clock(180, elapsed))
                .child(div().flex_1().min_w_0().child(self.timeline(&frame, cx)))
                .child(clock(181, total))
                .child(self.volume_control(false, &frame, cx))
                .child(self.play_mode_button(available_width >= 660., &frame, cx))
                .child(self.playlist_toggle_button(true, &frame, cx))
        };
        let wave=self.waveform.clone();let color=t.accent;let unplayed=rgba((t.muted<<8)|0x55);
        let graph=if let Some(wave)=wave {
            let label=fm_settings::localization::format("真实 PCM16 波形 · {} 帧 · {} 声道 · {} bins", &[("0", (wave.metadata.frame_count).to_string()), ("1", (wave.metadata.channels).to_string()), ("2", (wave.bins.len()).to_string())]);
            semantic::element(div().w_full().flex_1().min_h_0().overflow_hidden().child(canvas(|_,_,_|(),move|b,_,window,_| {
                let width=f32::from(b.size.width);let height=f32::from(b.size.height);
                let count=(width/6.).floor().max(1.)as usize;let count=count.min(wave.bins.len());
                let step=width/count as f32;let bar=(step*0.43).clamp(1.,3.);
                for i in 0..count {
                    let bins=&wave.bins[i*wave.bins.len()/count..((i+1)*wave.bins.len()/count).max(i*wave.bins.len()/count+1)];
                    let covered=bins.iter().any(|b|b.frames>0);if !covered {continue;}
                    let minimum=bins.iter().filter(|b|b.frames>0).map(|b|b.minimum).min().unwrap_or(0)as f32/32768.;
                    let maximum=bins.iter().filter(|b|b.frames>0).map(|b|b.maximum).max().unwrap_or(0)as f32/32768.;
                    let top=height*(0.5-maximum*0.5);let bottom=height*(0.5-minimum*0.5);
                    let ink=if (i as f32+0.5)/count as f32<=ratio {rgb(color).into()}else{unplayed};
                    window.paint_quad(fill(Bounds::new(point(b.left()+px(i as f32*step),b.top()+px(top)),
                        size(px(bar),px((bottom-top).max(1.)))),ink).corner_radii(px(bar/2.)));
                }
            }).size_full()),185,1,fm_platform_windows::accessibility::Role::Image,label,None,None,&frame).into_any_element()
        } else {
            semantic::element(div().w_full().flex_1().min_h_0().flex().items_center().justify_center().overflow_hidden()
                .text_color(rgb(t.muted)).text_size(px(small_font)).child(self.waveform_message.clone()),185,1,
                fm_platform_windows::accessibility::Role::Label,self.waveform_message.clone(),None,None,&frame).into_any_element()
        };
        let sidebar_header = (sidebar && !compact_playlist_host).then(|| {
            let name = self.file.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            div()
                .w_full()
                .min_w_0()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(t.gap * 0.9))
                .child(crate::ui_icons::file_icon(&name, false, 36.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .min_w_0()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(t.text))
                                .child(crate::ui_elided_label::label(
                                    name,
                                    t.details_font_size,
                                    crate::ui_elided_label::Elide::Middle,
                                )),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .text_size(px((small_font - 0.5).max(11.)))
                                .text_color(rgb(t.muted))
                                .child(crate::ui_elided_label::label(
                                    metadata.clone(),
                                    (small_font - 0.5).max(11.),
                                    crate::ui_elided_label::Elide::Tail,
                                )),
                        ),
                )
        });
        let playlist_drawer = self.render_playlist_panel(sidebar, cx);
        let playlist_open = playlist_drawer.is_some();
        let show_wave = !(compact_playlist_host && available_height < 430.);
        let wave_box = show_wave.then(|| {
            div()
                .w_full()
                .when(compact_playlist_host, |d| d.h(px(40.)).flex_none())
                .when(sidebar && playlist_open && !compact_playlist_host, |d| d.h(px(76.)).flex_none())
                .when(sidebar && !playlist_open, |d| d.flex_1().min_h(px(64.)).max_h(px(196.)))
                .when(!sidebar, |d| d.flex_1().min_h(px(44.)))
                .rounded(px(crate::ui_style::CornerRadii::new(&t).control))
                .bg(rgb(crate::ui_style::blend(t.canvas, t.raised, 0.55)))
                .px(px(t.gap * 0.75))
                .py(px(t.gap * 0.5))
                .flex()
                .flex_col()
                .child(graph)
        });
        let player = body_style::paper(div(), &t, t.raised)
            .w_full()
            .when(!sidebar, |d| d.flex_1().min_h(px(116.)))
            .when(sidebar && playlist_open, |d| d.flex_none())
            .when(sidebar && !playlist_open, |d| d.flex_1().min_h_0().max_h(px(360.)))
            .min_w_0()
            .flex()
            .flex_col()
            .p(px(if compact_playlist_host {
                (t.gap * 0.7).max(6.)
            } else if narrow {
                t.gap
            } else {
                t.gap * 1.25
            }))
            .gap(px(if compact_playlist_host {
                (t.gap * 0.45).max(4.)
            } else if narrow {
                t.gap * 0.85
            } else {
                t.gap
            }))
            .children(sidebar_header)
            .children(wave_box)
            .child(transport);
        body_style::workspace(&t).w_full().flex_1().min_w_0().min_h_0().overflow_hidden().flex().flex_col()
            .font(crate::ui_style::font(&t)).text_size(px(small_font)).text_color(rgb(t.text))
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .min_h_0()
                    .flex_1()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .gap(px(if compact_playlist_host { (t.gap * 0.55).max(5.) } else { t.gap * 0.75 }))
                    .p(px(inset))
                    .child(player)
                    .children(playlist_drawer),
            )
            .child(crate::preview_window::common_header::footer_bar(&t)
                .child(semantic::element(div().flex_1().min_w_0().overflow_hidden().text_color(rgb(if failed{t.danger}else{t.muted}))
                    .child(crate::ui_elided_label::label(footer.clone(),small_font,crate::ui_elided_label::Elide::Middle)),183,1,
                    fm_platform_windows::accessibility::Role::Label,footer,None,None,&frame))
            )
            .into_any_element()
    }
}

pub(crate) fn audio_default_size(theme: &ThemeSnapshot) -> Size<Pixels> {
    let header = crate::preview_window::common_header::metrics(theme);
    let waveform = (theme.details_font_size * 3.5).max(48.);
    let height = header.title_height + header.footer_height + transport_button_edge(theme) + waveform
        + body_style::inset(theme) * 2. + theme.gap * 3.5 + 14.;
    size(px((header.title_height / 0.062).max(580.)), px(height.max(202.)))
}

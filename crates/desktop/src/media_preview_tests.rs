use super::*;
use crate::semantic;
use ::core::prelude::v1::test;
use fm_platform_windows::accessibility::{NodeId, Role};
use std::{cell::RefCell, path::PathBuf, rc::Rc};

struct MediaHarness {
    media: Entity<MediaView>,
    theme: Entity<ThemeSnapshot>,
    frame: RefCell<semantic::Frame>,
    compact: bool,
    width: f32,
    height: f32,
}

impl Render for MediaHarness {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme.read(cx).clone();
        let frame = semantic::frame(1, t.clone());
        *self.frame.borrow_mut() = frame.clone();
        let child = if self.compact {
            MediaView::element_in_preview(&self.media, &frame, Some(self.height), cx)
        } else {
            MediaView::element_in_inspector(&self.media, &frame, self.width, self.height, cx)
        };
        div()
            .w(px(self.width))
            .h(px(self.height))
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(child)
    }
}

struct NarrowPreviewHarness {
    theme: Entity<ThemeSnapshot>,
    db: Option<crate::preview_window::database::Database>,
    frame: RefCell<semantic::Frame>,
    width: f32,
    height: f32,
    gesture: crate::preview_window::image_tools::TimelineGesture,
}

impl Render for NarrowPreviewHarness {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme.read(cx).clone();
        let frame = semantic::frame(1, t.clone());
        *self.frame.borrow_mut() = frame.clone();
        let content = if let Some(db) = &self.db {
            db.render_view(
                self.width,
                &t,
                &frame,
                Rc::new(|_, _| {}),
                |_| semantic::Route::Preview,
            )
            .into_any_element()
        } else {
            use crate::preview_window::image_tools as tools;
            let mut decorate = |v: Stateful<Div>, c: tools::ControlState| {
                let id = 2000 + c.kind as u64;
                semantic::element(
                    v,
                    id,
                    1,
                    if c.kind == tools::Kind::Timeline {
                        Role::Slider
                    } else {
                        Role::Button
                    },
                    c.label,
                    None,
                    None,
                    &frame,
                )
                .into_any_element()
            };
            tools::animation_transport(
                &t,
                tools::AnimationState {
                    playing: true,
                    elapsed_ms: 400,
                    duration_ms: Some(1200),
                    looping: true,
                    enabled: true,
                    frame: 2,
                    frames: 12,
                },
                tools::AnimationLabels {
                    play: "Play".into(),
                    pause: "Pause".into(),
                    timeline: "Timeline".into(),
                    loop_playback: "Loop".into(),
                },
                &self.gesture,
                self.width < 430.,
                Rc::new(|_, _, _| {}),
                &mut decorate,
            )
            .into_any_element()
        };
        div()
            .w(px(self.width))
            .h(px(self.height))
            .flex()
            .flex_col()
            .child(content)
    }
}

fn synthetic_file(name: &str) -> LocatedFile {
    LocatedFile {
        id: FileId {
            volume: 1,
            object: 42,
        },
        path: PathBuf::from(format!("C:\\FilesMate-Test\\{name}")),
    }
}

fn check_controls_within_bounds(
    frame: &semantic::Frame,
    width: f32,
    scale: f32,
    label: &str,
) -> Result<(), String> {
    let data = frame.borrow();
    if data.nodes.is_empty() {
        return Err(format!("{label}: expected semantic nodes to be laid out"));
    }
    let physical_max = f64::from(width * scale) + 2.0;
    for (id, (node, _)) in &data.nodes {
        let Some(bounds) = node.bounds() else {
            continue;
        };
        let w = bounds.x1 - bounds.x0;
        let h = bounds.y1 - bounds.y0;
        if w <= 0.0 || h <= 0.0 {
            return Err(format!(
                "{label}: node {} ({:?}) had non-positive size {w:.1}x{h:.1}",
                id.0,
                node.label()
            ));
        }
        if bounds.x0 < -2.0 || bounds.x1 > physical_max {
            return Err(format!(
                "{label}: node {} ({:?}) overflowed horizontally: x=[{:.1}, {:.1}] vs physical_max={:.1} (width={:.1}, scale={:.2})",
                id.0,
                node.label(),
                bounds.x0,
                bounds.x1,
                physical_max,
                width,
                scale
            ));
        }
    }
    Ok(())
}

fn draw_window<V: 'static>(window: WindowHandle<V>, cx: &mut App) -> Result<f32, String> {
    let mut scale = 1.0_f32;
    AnyWindowHandle::from(window)
        .update(cx, |_, w, cx| {
            scale = w.scale_factor();
            w.refresh();
            w.draw(cx).clear();
        })
        .map_err(|e| e.to_string())?;
    Ok(scale)
}

#[test]
fn verify_unified_volume_bar_and_sidebar_preview_adaptations() {
    let outcome: Rc<RefCell<Option<Result<Vec<String>, String>>>> = Default::default();
    let done = outcome.clone();

    Application::new()
        .with_assets(crate::ui_icons::Assets)
        .run(move |cx| {
            let result: Result<Vec<String>, String> = (|| {
                let mut logs = Vec::new();
                let light = cx.new(|_| ThemeSnapshot::new(Skin::Light, 1));
                let dark = cx.new(|_| ThemeSnapshot::new(Skin::Dark, 1));

                // =============================================================
                // 1. Volume slider click, capture drag outside row, auto-unmute, keyboard & wheel
                // =============================================================
                let media_vol =
                    cx.new(|cx| MediaView::new(synthetic_file("demo.flac"), light.clone(), cx));
                let vol_window = cx
                    .open_window(
                        WindowOptions {
                            focus: false,
                            show: false,
                            kind: WindowKind::Normal,
                            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                                point(px(20.), px(20.)),
                                size(px(280.), px(520.)),
                            ))),
                            ..Default::default()
                        },
                        {
                            let media_vol = media_vol.clone();
                            let light = light.clone();
                            move |_, cx| {
                                let frame = semantic::frame(1, light.read(cx).clone());
                                cx.new(|_| MediaHarness {
                                    media: media_vol,
                                    theme: light,
                                    frame: RefCell::new(frame),
                                    compact: false,
                                    width: 280.,
                                    height: 520.,
                                })
                            }
                        },
                    )
                    .map_err(|e| e.to_string())?;

                let _ = draw_window(vol_window, cx)?;
                let slider_bounds = media_vol
                    .read(cx)
                    .volume_bounds()
                    .ok_or_else(|| "volume slider did not record bounds".to_string())?;
                if f32::from(slider_bounds.size.width) < 56.0 {
                    return Err(format!(
                        "volume slider too narrow: {:?}",
                        slider_bounds.size.width
                    ));
                }

                let inset = 6.0_f32;
                let usable = f32::from(slider_bounds.size.width) - inset * 2.0;
                let cy = slider_bounds.center().y;
                let click_25 = point(
                    px(f32::from(slider_bounds.left()) + inset + usable * 0.25),
                    cy,
                );
                AnyWindowHandle::from(vol_window)
                    .update(cx, |_, w, cx| {
                        w.dispatch_event(
                            PlatformInput::MouseDown(MouseDownEvent {
                                button: MouseButton::Left,
                                position: click_25,
                                modifiers: Modifiers::default(),
                                click_count: 1,
                                first_mouse: false,
                            }),
                            cx,
                        );
                    })
                    .map_err(|e| e.to_string())?;
                let _ = draw_window(vol_window, cx)?;
                let v_click = media_vol.read(cx).volume();
                if (v_click - 0.25).abs() >= 0.03 {
                    return Err(format!("expected click volume ~0.25, got {v_click:.3}"));
                }

                // Drag outside slider row vertically (+48px) -> window capture must still update volume!
                let drag_80 = point(
                    px(f32::from(slider_bounds.left()) + inset + usable * 0.80),
                    cy + px(48.0),
                );
                AnyWindowHandle::from(vol_window)
                    .update(cx, |_, w, cx| {
                        w.dispatch_event(
                            PlatformInput::MouseMove(MouseMoveEvent {
                                position: drag_80,
                                pressed_button: Some(MouseButton::Left),
                                modifiers: Modifiers::default(),
                            }),
                            cx,
                        );
                        w.dispatch_event(
                            PlatformInput::MouseUp(MouseUpEvent {
                                button: MouseButton::Left,
                                position: drag_80,
                                modifiers: Modifiers::default(),
                                click_count: 1,
                            }),
                            cx,
                        );
                    })
                    .map_err(|e| e.to_string())?;
                let _ = draw_window(vol_window, cx)?;
                let v_drag = media_vol.read(cx).volume();
                if (v_drag - 0.80).abs() >= 0.03 {
                    return Err(format!("expected drag volume ~0.80, got {v_drag:.3}"));
                }

                // Mute then click at 65% -> must auto-unmute and set ~0.65!
                media_vol.update(cx, |m, cx| m.command(5, cx));
                if !media_vol.read(cx).is_muted() {
                    return Err("expected mute toggle to set muted=true".into());
                }
                let _ = draw_window(vol_window, cx)?;
                let click_65 = point(
                    px(f32::from(slider_bounds.left()) + inset + usable * 0.65),
                    cy,
                );
                AnyWindowHandle::from(vol_window)
                    .update(cx, |_, w, cx| {
                        w.dispatch_event(
                            PlatformInput::MouseDown(MouseDownEvent {
                                button: MouseButton::Left,
                                position: click_65,
                                modifiers: Modifiers::default(),
                                click_count: 1,
                                first_mouse: false,
                            }),
                            cx,
                        );
                        w.dispatch_event(
                            PlatformInput::MouseUp(MouseUpEvent {
                                button: MouseButton::Left,
                                position: click_65,
                                modifiers: Modifiers::default(),
                                click_count: 1,
                            }),
                            cx,
                        );
                    })
                    .map_err(|e| e.to_string())?;
                let _ = draw_window(vol_window, cx)?;
                let (v_unmuted, still_muted) = (media_vol.read(cx).volume(), media_vol.read(cx).is_muted());
                if still_muted || (v_unmuted - 0.65).abs() >= 0.03 {
                    return Err(format!(
                        "expected auto-unmute to ~0.65, got vol={v_unmuted:.3} muted={still_muted}"
                    ));
                }

                // Keyboard right/home/end on focused volume slider
                AnyWindowHandle::from(vol_window)
                    .update(cx, |_, w, cx| {
                        for key in ["right", "home", "end"] {
                            w.dispatch_event(
                                PlatformInput::KeyDown(KeyDownEvent {
                                    keystroke: Keystroke::parse(key).unwrap(),
                                    is_held: false,
                                }),
                                cx,
                            );
                        }
                    })
                    .map_err(|e| e.to_string())?;
                if (media_vol.read(cx).volume() - 1.0).abs() >= 0.001 {
                    return Err(format!(
                        "expected End key to set volume=1.0, got {:.3}",
                        media_vol.read(cx).volume()
                    ));
                }
                let _ = vol_window.update(cx, |_, w, _| w.remove_window());
                logs.push(format!(
                    "VOLUME_SLIDER PASS | click={v_click:.2} drag={v_drag:.2} unmute={v_unmuted:.2} end=1.00"
                ));

                // =============================================================
                // 2. Audio & Video across all 8 Sidebar & Space widths (no overflow, slider present, no 50% text)
                // =============================================================
                let cases = [
                    ("audio-sidebar-240", "track.flac", false, 240.0_f32, 560.0_f32),
                    ("audio-sidebar-280", "track.mp3", false, 280.0, 560.0),
                    ("audio-sidebar-520", "track.wav", false, 520.0, 420.0),
                    ("audio-space-560", "track.flac", true, 560.0, 220.0),
                    ("video-sidebar-240", "clip.mp4", false, 240.0, 560.0),
                    ("video-sidebar-280", "clip.mkv", false, 280.0, 560.0),
                    ("video-sidebar-400", "clip.mp4", false, 400.0, 520.0),
                    ("video-space-580", "clip.mp4", true, 580.0, 440.0),
                ];
                for (case_name, file_name, compact, width, height) in cases {
                    let media =
                        cx.new(|cx| MediaView::new(synthetic_file(file_name), dark.clone(), cx));
                    let win = cx
                        .open_window(
                            WindowOptions {
                                focus: false,
                                show: false,
                                kind: WindowKind::Normal,
                                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                                    point(px(20.), px(20.)),
                                    size(px(width), px(height)),
                                ))),
                                ..Default::default()
                            },
                            {
                                let media = media.clone();
                                let dark = dark.clone();
                                move |_, cx| {
                                    let frame = semantic::frame(1, dark.read(cx).clone());
                                    cx.new(|_| MediaHarness {
                                        media,
                                        theme: dark,
                                        frame: RefCell::new(frame),
                                        compact,
                                        width,
                                        height,
                                    })
                                }
                            },
                        )
                        .map_err(|e| e.to_string())?;
                    let scale = draw_window(win, cx)?;
                    let frame = win
                        .update(cx, |view, _, _| view.frame.borrow().clone())
                        .map_err(|e| e.to_string())?;
                    check_controls_within_bounds(&frame, width, scale, case_name)?;
                    {
                        let data = frame.borrow();
                        for required in [80_u64, 85, 88, 89] {
                            if !data.nodes.contains_key(&NodeId(required)) {
                                return Err(format!("{case_name}: missing semantic node {required}"));
                            }
                        }
                        if data.nodes[&NodeId(89)].0.role() != Role::Slider {
                            return Err(format!("{case_name}: volume node 89 must be Role::Slider"));
                        }
                        if data.nodes.contains_key(&NodeId(188)) {
                            return Err(format!("{case_name}: legacy percentage node 188 still present"));
                        }
                        if is_audio_file(std::path::Path::new(file_name)) {
                            for audio_id in [183_u64, 184, 185] {
                                if !data.nodes.contains_key(&NodeId(audio_id)) {
                                    return Err(format!("{case_name}: missing audio node {audio_id}"));
                                }
                            }
                        } else if !data.nodes.contains_key(&NodeId(86)) {
                            return Err(format!("{case_name}: missing video Stop button 86"));
                        }
                    }
                    let _ = win.update(cx, |_, w, _| w.remove_window());
                }
                logs.push("MEDIA_8_WIDTHS PASS | audio+video zero overflow, slider=89, no legacy 50%".into());

                // =============================================================
                // 3. Narrow 260px Animation Transport stacks into 2 rows with wide timeline
                // =============================================================
                let anim_win = cx
                    .open_window(
                        WindowOptions {
                            focus: false,
                            show: false,
                            kind: WindowKind::Normal,
                            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                                point(px(20.), px(20.)),
                                size(px(260.), px(140.)),
                            ))),
                            ..Default::default()
                        },
                        {
                            let light = light.clone();
                            move |_, cx| {
                                let frame = semantic::frame(1, light.read(cx).clone());
                                cx.new(|_| NarrowPreviewHarness {
                                    theme: light,
                                    db: None,
                                    frame: RefCell::new(frame),
                                    width: 260.,
                                    height: 140.,
                                    gesture: Default::default(),
                                })
                            }
                        },
                    )
                    .map_err(|e| e.to_string())?;
                let scale = draw_window(anim_win, cx)?;
                let anim_frame = anim_win
                    .update(cx, |v, _, _| v.frame.borrow().clone())
                    .map_err(|e| e.to_string())?;
                check_controls_within_bounds(&anim_frame, 260., scale, "animation-narrow-260")?;
                {
                    use crate::preview_window::image_tools::Kind;
                    let data = anim_frame.borrow();
                    let timeline_b = data.nodes[&NodeId(2000 + Kind::Timeline as u64)]
                        .0
                        .bounds()
                        .ok_or_else(|| "missing animation timeline bounds".to_string())?;
                    let play_b = data.nodes[&NodeId(2000 + Kind::PlayPause as u64)]
                        .0
                        .bounds()
                        .ok_or_else(|| "missing animation play bounds".to_string())?;
                    let logical_tl_w = (timeline_b.x1 - timeline_b.x0) / f64::from(scale);
                    if logical_tl_w < 100.0 {
                        return Err(format!(
                            "narrow animation timeline crushed to {logical_tl_w:.1}px"
                        ));
                    }
                    if timeline_b.y1 > play_b.y0 + 2.0 {
                        return Err(format!(
                            "narrow animation transport did not stack timeline above controls: tl_y1={:.1} play_y0={:.1}",
                            timeline_b.y1, play_b.y0
                        ));
                    }
                    logs.push(format!(
                        "ANIMATION_NARROW_260 PASS | timeline_w={logical_tl_w:.1}px stacked=true"
                    ));
                }
                let _ = anim_win.update(cx, |_, w, _| w.remove_window());

                // =============================================================
                // 4. SQLite Database responsive narrow (280px top strip) vs wide (640px left rail)
                // =============================================================
                let tmp_dir = std::env::temp_dir()
                    .join(format!("fm-db-preview-test-{}", std::process::id()));
                let _ = std::fs::create_dir_all(&tmp_dir);
                let db_path = tmp_dir.join("sample.sqlite");
                {
                    let conn = rusqlite::Connection::open(&db_path).map_err(|e| e.to_string())?;
                    conn.execute("CREATE TABLE items (id INTEGER, name TEXT)", [])
                        .map_err(|e| e.to_string())?;
                    conn.execute("INSERT INTO items VALUES (1, 'alpha'), (2, 'beta')", [])
                        .map_err(|e| e.to_string())?;
                    conn.execute("CREATE TABLE notes (id INTEGER, body TEXT)", [])
                        .map_err(|e| e.to_string())?;
                }
                let meta_file = fm_platform_windows::source_lease(&db_path, false)
                    .map_err(|e| e.to_string())?;
                let id = fm_platform_windows::identity(&meta_file).map_err(|e| e.to_string())?;
                drop(meta_file);
                let located = LocatedFile {
                    id,
                    path: db_path.clone(),
                };
                let tables = crate::preview_window::database::Database::load_tables(
                    &located,
                    &Cancel::default(),
                )
                .map_err(|e| e.to_string())?;
                let sample = crate::preview_window::database::Database::load_sample(
                    &located,
                    "items",
                    &Cancel::default(),
                )
                .map_err(|e| e.to_string())?;

                for (label, width, expect_stacked) in
                    [("db-narrow-280", 280.0_f32, true), ("db-wide-640", 640.0_f32, false)]
                {
                    let tables_copy = crate::preview_window::database::Tables {
                        names: tables.names.clone(),
                        truncated: tables.truncated,
                    };
                    let sample_copy = crate::preview_window::database::Sample {
                        columns: sample.columns.clone(),
                        rows: sample.rows.clone(),
                        truncated: sample.truncated,
                    };
                    let db_win = cx
                        .open_window(
                            WindowOptions {
                                focus: false,
                                show: false,
                                kind: WindowKind::Normal,
                                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                                    point(px(20.), px(20.)),
                                    size(px(width), px(400.)),
                                ))),
                                ..Default::default()
                            },
                            {
                                let light = light.clone();
                                let located = located.clone();
                                move |_, cx| {
                                    let mut db = crate::preview_window::database::Database::new(
                                        located,
                                        Cancel::default(),
                                    );
                                    db.focus = tables_copy
                                        .names
                                        .iter()
                                        .map(|_| cx.focus_handle())
                                        .collect();
                                    db.tables = tables_copy;
                                    db.active = Some(0);
                                    db.sample = Some(sample_copy);
                                    let frame = semantic::frame(1, light.read(cx).clone());
                                    cx.new(|_| NarrowPreviewHarness {
                                        theme: light,
                                        db: Some(db),
                                        frame: RefCell::new(frame),
                                        width,
                                        height: 400.,
                                        gesture: Default::default(),
                                    })
                                }
                            },
                        )
                        .map_err(|e| e.to_string())?;
                    let scale = draw_window(db_win, cx)?;
                    let db_frame = db_win
                        .update(cx, |v, _, _| v.frame.borrow().clone())
                        .map_err(|e| e.to_string())?;
                    {
                        let data = db_frame.borrow();
                        let table_b = data.nodes
                            [&NodeId(crate::preview_window::database::TABLE_BASE)]
                            .0
                            .bounds()
                            .ok_or_else(|| format!("{label}: missing table bounds"))?;
                        let footer_b = data.nodes
                            [&NodeId(crate::preview_window::database::TABLE_LAST + 8)]
                            .0
                            .bounds()
                            .ok_or_else(|| format!("{label}: missing footer bounds"))?;
                        let footer_x0_logical = footer_b.x0 / f64::from(scale);
                        if expect_stacked {
                            if !(table_b.y1 < footer_b.y0 && footer_x0_logical <= 2.5) {
                                return Err(format!(
                                    "{label}: expected top table strip + full-width grid, got table={table_b:?} footer_x0={footer_x0_logical:.1}"
                                ));
                            }
                        } else if footer_x0_logical < 158.0 {
                            return Err(format!(
                                "{label}: expected 164px left sidebar, got footer_x0={footer_x0_logical:.1}"
                            ));
                        }
                    }
                    let _ = db_win.update(cx, |_, w, _| w.remove_window());
                }
                let _ = std::fs::remove_dir_all(&tmp_dir);
                logs.push("SQLITE_RESPONSIVE PASS | narrow_280=top_strip wide_640=left_sidebar".into());

                // =============================================================
                // 5. Persistent media volume, mute & play mode across instances + Playlist queue layout
                // =============================================================
                let media_a = cx.new(|cx| MediaView::new(synthetic_file("01_alpha.flac"), light.clone(), cx));
                media_a.update(cx, |m, cx| {
                    m.set_volume(0.73, cx);
                    m.command(5, cx); // mute = true
                    m.command(8, cx); // ListLoop -> SingleLoop
                    m.command(8, cx); // SingleLoop -> Shuffle
                });
                let media_b = cx.new(|cx| MediaView::new(synthetic_file("02_beta.mp4"), dark.clone(), cx));
                let (b_vol, b_muted, b_mode) = {
                    let r = media_b.read(cx);
                    (r.volume(), r.is_muted(), r.play_mode())
                };
                if (b_vol - 0.73).abs() > 0.01 || !b_muted || b_mode != playlist::PlayMode::Shuffle {
                    return Err(format!(
                        "media prefs failed to persist across MediaView instances: vol={b_vol:.2} muted={b_muted} mode={b_mode:?}"
                    ));
                }
                // Reset back cleanly to unmuted 0.60 ListLoop and verify sync
                media_b.update(cx, |m, cx| {
                    m.set_volume(0.60, cx); // auto-unmutes
                    m.command(8, cx); // Shuffle -> ListLoop
                });
                media_a.update(cx, |m, _| m.sync_shared_prefs());
                if (media_a.read(cx).volume() - 0.60).abs() > 0.01 || media_a.read(cx).is_muted() {
                    return Err("media_a failed to sync shared prefs from media_b".into());
                }

                // Natural ordering & playlist stepping logic
                assert_eq!(
                    playlist::natural_cmp("2_song.flac", "10_song.flac"),
                    std::cmp::Ordering::Less
                );
                let queue_audio = vec![
                    synthetic_file("01_track.flac"),
                    synthetic_file("02_track.flac"),
                    synthetic_file("03_track.flac"),
                ];
                let queue_video = vec![
                    synthetic_file("01_clip.mp4"),
                    synthetic_file("02_clip.mp4"),
                    synthetic_file("03_clip.mp4"),
                ];
                for (case_name, files, compact, width, height) in [
                    ("audio-playlist-sidebar-240", queue_audio.clone(), false, 240.0_f32, 560.0_f32),
                    ("audio-playlist-sidebar-280", queue_audio.clone(), false, 280.0, 560.0),
                    ("audio-playlist-space-620", queue_audio.clone(), true, 620.0, 440.0),
                    ("video-playlist-sidebar-240", queue_video.clone(), false, 240.0, 620.0),
                    ("video-playlist-sidebar-280", queue_video.clone(), false, 280.0, 620.0),
                    ("video-playlist-space-680", queue_video.clone(), true, 680.0, 640.0),
                ] {
                    let media = cx.new(|cx| {
                        let mut m = MediaView::new(files[0].clone(), dark.clone(), cx);
                        m.set_playlist_entries_for_test(files.clone(), 0);
                        m.set_playlist_expanded_for_test(true);
                        m
                    });
                    if media.read(cx).playlist_len() != 3 {
                        return Err(format!("{case_name}: expected 3 playlist items"));
                    }
                    let win = cx
                        .open_window(
                            WindowOptions {
                                focus: false,
                                show: false,
                                kind: WindowKind::Normal,
                                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                                    point(px(20.), px(20.)),
                                    size(px(width), px(height)),
                                ))),
                                ..Default::default()
                            },
                            {
                                let media = media.clone();
                                let dark = dark.clone();
                                move |_, cx| {
                                    let frame = semantic::frame(1, dark.read(cx).clone());
                                    cx.new(|_| MediaHarness {
                                        media,
                                        theme: dark,
                                        frame: RefCell::new(frame),
                                        compact,
                                        width,
                                        height,
                                    })
                                }
                            },
                        )
                        .map_err(|e| e.to_string())?;
                    let scale = draw_window(win, cx)?;
                    let frame = win
                        .update(cx, |v, _, _| v.frame.borrow().clone())
                        .map_err(|e| e.to_string())?;
                    check_controls_within_bounds(&frame, width, scale, case_name)?;
                    {
                        let data = frame.borrow();
                        for required in [80_u64, 85, 88, 89, 184, 191, 192, 193] {
                            if !data.nodes.contains_key(&NodeId(required)) {
                                return Err(format!("{case_name}: missing playlist/media node {required}"));
                            }
                        }
                    }
                    let _ = win.update(cx, |_, w, _| w.remove_window());
                }
                logs.push("MEDIA_PLAYLIST_AND_MEMORY PASS | prefs persisted+synced, 6 playlist widths zero overflow".into());

                // Compact-height 12-track audio playlist wheel scroll test (Quick Launcher envelope: 300x340)
                {
                    let twelve: Vec<LocatedFile> = (1..=12)
                        .map(|i| synthetic_file(&format!("{i:02}_track_sample.flac")))
                        .collect();
                    let media = cx.new(|cx| {
                        let mut m = MediaView::new(twelve[0].clone(), light.clone(), cx);
                        m.set_volume(0.55, cx);
                        m.set_playlist_entries_for_test(twelve.clone(), 0);
                        m.set_playlist_expanded_for_test(true);
                        m
                    });
                    let win = cx
                        .open_window(
                            WindowOptions {
                                focus: false,
                                show: false,
                                kind: WindowKind::Normal,
                                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                                    point(px(20.), px(20.)),
                                    size(px(300.), px(340.)),
                                ))),
                                ..Default::default()
                            },
                            {
                                let media = media.clone();
                                let light = light.clone();
                                move |_, cx| {
                                    let frame = semantic::frame(1, light.read(cx).clone());
                                    cx.new(|_| MediaHarness {
                                        media,
                                        theme: light,
                                        frame: RefCell::new(frame),
                                        compact: false,
                                        width: 300.,
                                        height: 340.,
                                    })
                                }
                            },
                        )
                        .map_err(|e| e.to_string())?;
                    let _ = draw_window(win, cx)?;
                    let scroll = media.read(cx).playlist_scroll_for_test();
                    let pl_bounds = scroll.bounds();
                    let max_y = f32::from(scroll.max_offset().height);
                    let before_y = f32::from(scroll.offset().y);
                    let vol_before = media.read(cx).volume();
                    if max_y < 80.0 || f32::from(pl_bounds.size.height) < 60.0 {
                        return Err(format!(
                            "compact audio playlist not scrollable: bounds={pl_bounds:?} max_y={max_y:.1}"
                        ));
                    }
                    let center = pl_bounds.center();
                    AnyWindowHandle::from(win)
                        .update(cx, |_, w, cx| {
                            w.dispatch_event(
                                PlatformInput::MouseMove(MouseMoveEvent {
                                    position: center,
                                    pressed_button: None,
                                    modifiers: Modifiers::default(),
                                }),
                                cx,
                            );
                            w.dispatch_event(
                                PlatformInput::ScrollWheel(ScrollWheelEvent {
                                    position: center,
                                    delta: ScrollDelta::Lines(point(0.0, -3.0)),
                                    modifiers: Modifiers::default(),
                                    touch_phase: TouchPhase::Moved,
                                }),
                                cx,
                            );
                        })
                        .map_err(|e| e.to_string())?;
                    let _ = draw_window(win, cx)?;
                    let after_y = f32::from(scroll.offset().y);
                    let vol_after = media.read(cx).volume();
                    let _ = win.update(cx, |_, w, _| w.remove_window());
                    if after_y >= before_y - 10.0 {
                        return Err(format!(
                            "compact audio playlist wheel scroll failed: bounds={pl_bounds:?} max_y={max_y:.1} before_y={before_y:.1} after_y={after_y:.1}"
                        ));
                    }
                    if (vol_after - vol_before).abs() > 0.001 {
                        return Err(format!(
                            "compact audio playlist wheel hijacked volume: before={vol_before:.2} after={vol_after:.2}"
                        ));
                    }
                    logs.push(format!(
                        "COMPACT_PLAYLIST_WHEEL PASS | bounds_h={:.1} max_y={max_y:.1} y={before_y:.1}->{after_y:.1} vol={vol_after:.2}",
                        f32::from(pl_bounds.size.height)
                    ));
                }

                // =============================================================
                // 6. Long CJK DOCX/EPUB/Markdown document bottom overflow check
                // =============================================================
                let mut long_md = String::from("# 世界史古印度古埃及测试文档\n\n");
                for i in 1..=36 {
                    long_md.push_str(&format!(
                        "{i}. 阿育王铭文中使用的婆罗谜文 (Brāhmī) 和佉卢文 (Kharoṣṭhī) 虽然都用于记录古印度语言，但它们的起源和书写方向却不同。佉卢文的特点是什么？\n\n\
                         A. 源于阿拉美字母，从右向左书写，流行于印度西北部地区。\n\n\
                         B. 源于腓尼基字母，从左向右书写。\n\n"
                    ));
                }
                let doc = fm_application::preview_model::markdown::parse(&long_md, false, || false)
                    .map_err(|e| e.to_string())?;
                let doc_arc = Arc::new(doc);
                struct DocHarness {
                    doc: Arc<fm_application::preview_model::markdown::Document>,
                    nav: crate::preview_window::markdown_view::Navigation,
                    theme: Entity<ThemeSnapshot>,
                    width: f32,
                    height: f32,
                }
                impl Render for DocHarness {
                    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                        let t = self.theme.read(cx).clone();
                        let frame = semantic::frame(1, t.clone());
                        let file = synthetic_file("world_history.docx");
                        self.nav.sync(Some(&self.doc));
                        div()
                            .w(px(self.width))
                            .h(px(self.height))
                            .flex()
                            .flex_col()
                            .overflow_hidden()
                            .child(crate::preview_window::markdown_view::render_with_options(
                                &self.doc,
                                fm_application::preview_model::markdown::Mode::Rendered,
                                &t,
                                &[],
                                &self.nav,
                                true,
                                false,
                                self.width,
                                w,
                                cx,
                                &frame,
                                1,
                                1,
                                &file,
                            ))
                    }
                }
                for (doc_label, width, height) in [
                    ("doc-framed-1000", 1000.0_f32, 680.0_f32),
                    ("doc-sidebar-280", 280.0_f32, 560.0_f32),
                ] {
                    let doc_clone = doc_arc.clone();
                    let light_clone = light.clone();
                    let doc_win = cx
                        .open_window(
                            WindowOptions {
                                focus: false,
                                show: false,
                                kind: WindowKind::Normal,
                                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                                    point(px(20.), px(20.)),
                                    size(px(width), px(height)),
                                ))),
                                ..Default::default()
                            },
                            move |_, cx| {
                                cx.new(|_| DocHarness {
                                    doc: doc_clone,
                                    nav: Default::default(),
                                    theme: light_clone,
                                    width,
                                    height,
                                })
                            },
                        )
                        .map_err(|e| e.to_string())?;
                    let _ = draw_window(doc_win, cx)?;
                    // Scroll to bottom and verify max_offset > 0 & layout stays bounded
                    let (max_scroll, viewport_h) = doc_win
                        .update(cx, |v, _, _| {
                            let scroll = v.nav.scroll(fm_application::preview_model::markdown::Mode::Rendered);
                            scroll.scroll_to_bottom();
                            (
                                f32::from(scroll.max_offset().height),
                                f32::from(scroll.bounds().size.height),
                            )
                        })
                        .map_err(|e| e.to_string())?;
                    let _ = draw_window(doc_win, cx)?;
                    if max_scroll <= 100.0 || viewport_h <= 0.0 {
                        return Err(format!(
                            "{doc_label}: expected scrollable long document, got max_scroll={max_scroll:.1} viewport_h={viewport_h:.1}"
                        ));
                    }
                    let _ = doc_win.update(cx, |_, w, _| w.remove_window());
                }
                logs.push("CJK_LONG_DOC_LAYOUT PASS | framed_1000 + sidebar_280 scrollable & clipped".into());

                // =============================================================
                // 7. Mouse side-button navigation over occluded child widgets
                // =============================================================
                struct NavHarness {
                    events: Rc<RefCell<Vec<bool>>>,
                }
                impl Render for NavHarness {
                    fn render(&mut self, _w: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
                        let bounds = Rc::new(std::cell::Cell::new(Bounds::<Pixels>::default()));
                        let paint_bounds = bounds.clone();
                        let log = self.events.clone();
                        div()
                            .relative()
                            .size(px(300.))
                            .child(
                                canvas(
                                    move |b, _, _| bounds.set(b),
                                    move |_, _, w, _| {
                                        let log = log.clone();
                                        let b = paint_bounds.clone();
                                        w.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                                            if phase != DispatchPhase::Bubble {
                                                return;
                                            }
                                            if let MouseButton::Navigate(dir) = e.button
                                                && b.get().contains(&e.position)
                                            {
                                                log.borrow_mut().push(dir == NavigationDirection::Forward);
                                                cx.stop_propagation();
                                            }
                                        });
                                    },
                                )
                                .absolute()
                                .inset_0(),
                            )
                            // Child with .occlude() (like buttons/tabs/scrollbars/preview pane)
                            .child(div().size(px(300.)).occlude())
                    }
                }
                let nav_events: Rc<RefCell<Vec<bool>>> = Default::default();
                let nav_win = cx
                    .open_window(
                        WindowOptions {
                            focus: false,
                            show: false,
                            kind: WindowKind::Normal,
                            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                                point(px(20.), px(20.)),
                                size(px(300.), px(300.)),
                            ))),
                            ..Default::default()
                        },
                        {
                            let nav_events = nav_events.clone();
                            move |_, cx| cx.new(|_| NavHarness { events: nav_events })
                        },
                    )
                    .map_err(|e| e.to_string())?;
                let _ = draw_window(nav_win, cx)?;
                AnyWindowHandle::from(nav_win)
                    .update(cx, |_, w, cx| {
                        for dir in [NavigationDirection::Back, NavigationDirection::Forward] {
                            w.dispatch_event(
                                PlatformInput::MouseUp(MouseUpEvent {
                                    button: MouseButton::Navigate(dir),
                                    position: point(px(150.), px(150.)),
                                    modifiers: Modifiers::default(),
                                    click_count: 1,
                                }),
                                cx,
                            );
                        }
                    })
                    .map_err(|e| e.to_string())?;
                let _ = nav_win.update(cx, |_, w, _| w.remove_window());
                if *nav_events.borrow() != vec![false, true] {
                    return Err(format!(
                        "mouse side buttons over occluded child failed: got {:?}",
                        *nav_events.borrow()
                    ));
                }
                logs.push("MOUSE_SIDE_BUTTON_OCCLUDE PASS | Back+Forward received through occluded child".into());
                Ok(logs)
            })();
            *done.borrow_mut() = Some(result);
            cx.quit();
        });

    let logs = outcome
        .borrow_mut()
        .take()
        .expect("GPUI test closure must complete")
        .expect("preview adaptation verification failed");
    for line in logs {
        println!("{line}");
    }
}

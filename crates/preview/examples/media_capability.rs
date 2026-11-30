//! Actual native playback/frame capability probe, not shipped as a product dependency.
use fm_platform_windows::media_preview::Player;
use std::{
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = std::env::args_os()
        .skip(1)
        .map(PathBuf::from)
        .collect::<Vec<_>>();
    if args.len() != 2 {
        return Err("expected explicit fixture file and evidence PNG path".into());
    }
    let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()?;
    let file = args[0].canonicalize()?;
    if !file.starts_with(project.join("samples").canonicalize()?)
        || !args[1]
            .parent()
            .ok_or("evidence parent")?
            .canonicalize()?
            .starts_with(project.join("evidence").canonicalize()?)
    {
        return Err("probe must stay in the private fixture/evidence".into());
    }
    let located = fm_platform_windows::locate(&file)?;
    let mut player = Player::open(&located, 0.5, true)?;
    player.play()?;
    let start = Instant::now();
    let mut hashes = std::collections::HashSet::new();
    let mut frames = 0usize;
    let mut saved = false;
    while start.elapsed() < Duration::from_millis(1600) {
        let state = player.state()?;
        if let Some(e) = state.error {
            return Err(e.into());
        }
        if let Some(frame) = player.frame()? {
            frames += 1;
            hashes.insert(frame.bgra.iter().fold(14695981039346656037u64, |h, b| {
                (h ^ *b as u64).wrapping_mul(1099511628211)
            }));
            if !saved {
                let mut rgba = frame.bgra;
                for pixel in rgba.chunks_exact_mut(4) {
                    pixel.swap(0, 2);
                }
                image::RgbaImage::from_raw(frame.width, frame.height, rgba)
                    .ok_or("invalid frame length")?
                    .save(&args[1])?;
                saved = true;
            }
        }
        thread::park_timeout(Duration::from_millis(15));
    }
    let playing = player.state()?;
    if !playing.opened
        || !playing.playing
        || playing.position_ms < 500
        || playing.duration_ms < 7000
    {
        return Err(format!("native timeline did not advance: {playing:?}").into());
    }
    if playing.width > 0 && (frames < 3 || hashes.len() < 3) {
        return Err("no verified changing native video frames".into());
    }
    player.pause()?;
    let before = player.state()?.position_ms;
    thread::park_timeout(Duration::from_millis(150));
    let paused = player.state()?;
    if paused.playing || paused.position_ms.abs_diff(before) > 100 {
        return Err("native pause did not hold timeline".into());
    }
    player.seek(4000)?;
    player.play()?;
    thread::park_timeout(Duration::from_millis(400));
    player.pause()?;
    let seeked = player.state()?;
    if !(3950..4800).contains(&seeked.position_ms) {
        return Err("native seek did not reach accepted position".into());
    }
    player.volume(0.25)?;
    if player.volume(f64::NAN).is_ok() {
        return Err("invalid volume accepted".into());
    }
    if player.seek(u64::MAX).is_ok() {
        return Err("invalid seek accepted".into());
    }
    let state = player.state()?;
    drop(player);
    fm_platform_windows::verify(&located)?;
    // Opening DELETE access without setting a disposition does not change the file.
    // It proves the decoder no longer retains a share-deny-delete handle.
    let released = fm_platform_windows::source_lease(&located.path, true)?;
    if fm_platform_windows::identity(&released)? != located.id {
        return Err("released identity changed".into());
    }
    drop(released);
    println!(
        "{}",
        serde_json::to_string_pretty(
            &serde_json::json!({"status":"Passed","source":located,"kind":"actual WinRT MediaPlayer and D3D11 frame capability; muted, no GUI","source_width":state.width,"source_height":state.height,"has_audio":state.has_audio,"duration_ms":state.duration_ms,"seek_position_ms":seeked.position_ms,"frames":frames,"distinct_frame_hashes":hashes.len(),"volume":state.volume,"muted":state.muted,"released":true})
        )?
    );
    Ok(())
}

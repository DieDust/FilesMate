//! Factual compact-media labels and sizing; no decoder, I/O or playback state.
use fm_contracts::{MediaPhase, MediaStatus};
#[path = "preview_ui/image_tools_model.rs"]
mod time;
pub(super) fn format_ms(milliseconds:u64)->String { time::time_label(milliseconds) }
pub(super) fn audio_elapsed(milliseconds:u64)->String {
    format!("{:02}:{:02}",milliseconds/60000,(milliseconds/1000)%60)
}

fn loaded(status: Option<&MediaStatus>) -> Option<&MediaStatus> {
    status.filter(|s| !matches!(s.phase, MediaPhase::Opening | MediaPhase::Failed))
}

pub(super) fn clocks(status: Option<&MediaStatus>, draft_seek: Option<u64>) -> (String, String) {
    let Some(status) = loaded(status) else { return ("\u{2014}".into(), "\u{2014}".into()); };
    let position = draft_seek.unwrap_or(status.position_ms);
    let elapsed = time::time_label(position);
    let total = if status.duration_ms > 0 { time::time_label(status.duration_ms) } else { "\u{2014}".into() };
    (elapsed, total)
}

#[allow(dead_code)]
pub(super) fn picture_height(viewport: f32, transport: f32, gap: f32) -> f32 {
    (viewport - transport - gap * 1.5).max(0.)
}

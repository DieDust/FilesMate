//! Motion, progress metrics, and localized feedback state for emptying the Recycle Bin.
//! Pure presentation state only; completion is strictly driven by Coordinator terminals.
use fm_contracts::ThemeSnapshot;
use fm_recycle_bin::{EmptyProgress, ErrorKind, Failure};
use fm_settings::localization::{format, tr};
use std::time::{Duration, Instant};

pub(super) const COMPLETED_DISPLAY: Duration = Duration::from_millis(4500);
pub(super) const CANCEL_NOTICE_DISPLAY: Duration = Duration::from_millis(4000);
pub(super) const ELAPSED_THRESHOLD: Duration = Duration::from_millis(1200);

#[derive(Clone, Debug, PartialEq)]
pub enum EmptyFeedback {
    Emptying {
        operation: u64,
        started_at: Instant,
        initial_items: u64,
        initial_bytes: u64,
        partial: bool,
        progress: Option<EmptyProgress>,
        last_elapsed_sec: u64,
    },
    Completed {
        operation: u64,
        finished_at: Instant,
        removed_items: u64,
        removed_bytes: u64,
        partial: bool,
    },
    ConfirmationCancelled {
        at: Instant,
    },
    Failed {
        operation: u64,
        failure: Failure,
    },
}

impl EmptyFeedback {
    pub fn is_emptying(&self) -> bool {
        matches!(self, Self::Emptying { .. })
    }

    pub fn is_completed(&self) -> bool {
        matches!(self, Self::Completed { .. })
    }

    pub fn is_failed(&self) -> bool {
        matches!(self, Self::Failed { .. })
    }

    pub fn is_confirmation_cancelled(&self) -> bool {
        matches!(self, Self::ConfirmationCancelled { .. })
    }

    pub fn failure(&self) -> Option<&Failure> {
        match self {
            Self::Failed { failure, .. } => Some(failure),
            _ => None,
        }
    }

    /// Returns whether the feedback expired (should be cleared) or advanced a visible elapsed second.
    pub fn tick(&mut self, now: Instant) -> TickResult {
        match self {
            Self::Emptying {
                started_at,
                last_elapsed_sec,
                ..
            } => {
                let secs = now.saturating_duration_since(*started_at).as_secs();
                if secs != *last_elapsed_sec {
                    *last_elapsed_sec = secs;
                    TickResult::Updated
                } else {
                    TickResult::Unchanged
                }
            }
            Self::Completed { finished_at, .. } => {
                if now.saturating_duration_since(*finished_at) >= COMPLETED_DISPLAY {
                    TickResult::Expired
                } else {
                    TickResult::Unchanged
                }
            }
            Self::ConfirmationCancelled { at } => {
                if now.saturating_duration_since(*at) >= CANCEL_NOTICE_DISPLAY {
                    TickResult::Expired
                } else {
                    TickResult::Unchanged
                }
            }
            Self::Failed { .. } => TickResult::Unchanged,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TickResult {
    Unchanged,
    Updated,
    Expired,
}

pub fn motion_enabled(theme: &ThemeSnapshot) -> bool {
    !theme.reduce_motion && theme.animation_ms > 0
}

/// Returns a bounded determinate fill ratio in `0.06..=0.96` while emptying is in flight.
/// Never returns `1.0` before the system result actually completes.
pub fn progress_ratio(
    initial_items: u64,
    initial_bytes: u64,
    progress: Option<EmptyProgress>,
) -> Option<f32> {
    let step = progress?;
    let total_items = step.total_items.max(initial_items);
    let total_bytes = step.total_bytes.max(initial_bytes);
    let item_ratio = (total_items > 0 && step.completed_items > 0)
        .then(|| step.completed_items.min(total_items) as f32 / total_items as f32);
    let byte_ratio = (total_bytes > 0 && step.completed_bytes > 0)
        .then(|| step.completed_bytes.min(total_bytes) as f32 / total_bytes as f32);
    let best = match (item_ratio, byte_ratio) {
        (Some(a), Some(b)) => a.max(b),
        (Some(a), None) => a,
        (None, Some(b)) => b,
        (None, None) => return None,
    };
    Some(best.clamp(0.06, 0.96))
}

/// Computes `(left_fraction, width_fraction)` for a smooth Fluent-style indeterminate capsule.
pub fn indeterminate_capsule(phase: f32) -> (f32, f32) {
    let t = if phase.is_finite() {
        phase.rem_euclid(1.0)
    } else {
        0.0
    };
    // Smooth cubic ease-in-out glide across [-0.34, 1.0], slightly expanding in the middle.
    let eased = if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    };
    let width = 0.28 + 0.14 * (std::f32::consts::PI * t).sin();
    let left = -width + (1.0 + width) * eased;
    (left, width)
}

/// Computes subtle badge halo alpha (`0x18..=0x3a`) for a calm breathing pulse.
pub fn halo_alpha(phase: f32) -> u32 {
    let t = if phase.is_finite() {
        phase.rem_euclid(1.0)
    } else {
        0.0
    };
    let wave = 0.5 - 0.5 * (std::f32::consts::TAU * t).cos();
    (0x18 as f32 + wave * (0x3a - 0x18) as f32).round() as u32
}

pub fn emptying_texts(
    initial_items: u64,
    initial_bytes: u64,
    partial: bool,
    progress: Option<EmptyProgress>,
    elapsed: Duration,
    format_size: impl Fn(u64) -> String,
) -> (String, Option<String>) {
    let primary = if let Some(step) = progress {
        let total_items = step.total_items.max(if partial { 0 } else { initial_items });
        let total_bytes = step.total_bytes.max(initial_bytes);
        if total_items > 0 && step.completed_items > 0 {
            if total_bytes > 0 {
                format(
                    "已清理 {done} / {total} 项 · {done_size} / {total_size}",
                    &[
                        ("done", step.completed_items.min(total_items).to_string()),
                        ("total", total_items.to_string()),
                        ("done_size", format_size(step.completed_bytes.min(total_bytes))),
                        ("total_size", format_size(total_bytes)),
                    ],
                )
            } else {
                format(
                    "已清理 {done} / {total} 项",
                    &[
                        ("done", step.completed_items.min(total_items).to_string()),
                        ("total", total_items.to_string()),
                    ],
                )
            }
        } else if !partial && total_items > 0 {
            format(
                "正在永久删除 {count} 个项目…",
                &[("count", total_items.to_string())],
            )
        } else {
            tr("正在永久清空所有驱动器的回收站…").into()
        }
    } else if !partial && initial_items > 0 {
        format(
            "正在永久删除 {count} 个项目…",
            &[("count", initial_items.to_string())],
        )
    } else {
        tr("正在永久清空所有驱动器的回收站…").into()
    };

    let elapsed_hint = (elapsed >= ELAPSED_THRESHOLD).then(|| {
        let seconds = elapsed.as_secs().max(1);
        format("已用时 {seconds} 秒", &[("seconds", seconds.to_string())])
    });

    (primary, elapsed_hint)
}

pub fn completed_subtitle(
    removed_items: u64,
    removed_bytes: u64,
    partial: bool,
    format_size: impl Fn(u64) -> String,
) -> String {
    if partial || removed_items == 0 {
        tr("回收站当前为空").into()
    } else if removed_bytes > 0 {
        format(
            "已永久清理 {count} 个项目 · {size}",
            &[
                ("count", removed_items.to_string()),
                ("size", format_size(removed_bytes)),
            ],
        )
    } else {
        format(
            "已永久清理 {count} 个项目",
            &[("count", removed_items.to_string())],
        )
    }
}

pub fn failure_title(failure: &Failure) -> &'static str {
    if failure.kind == ErrorKind::Cancelled {
        tr("已取消清空回收站")
    } else {
        tr("清空回收站失败")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fm_settings::localization::{Language, lookup};

    #[test]
    fn progress_ratio_never_claims_complete_before_system_terminal() {
        assert_eq!(progress_ratio(2, 100, None), None);
        assert_eq!(
            progress_ratio(
                2,
                100,
                Some(EmptyProgress {
                    completed_items: 0,
                    total_items: 2,
                    completed_bytes: 0,
                    total_bytes: 100
                })
            ),
            None
        );
        let mid = progress_ratio(
            10,
            1000,
            Some(EmptyProgress {
                completed_items: 5,
                total_items: 10,
                completed_bytes: 400,
                total_bytes: 1000,
            }),
        )
        .unwrap();
        assert!((mid - 0.5).abs() < 0.001);
        let capped = progress_ratio(
            10,
            1000,
            Some(EmptyProgress {
                completed_items: 10,
                total_items: 10,
                completed_bytes: 1000,
                total_bytes: 1000,
            }),
        )
        .unwrap();
        assert!(capped <= 0.96);
    }

    #[test]
    fn indeterminate_and_halo_curves_stay_bounded_and_respect_reduce_motion() {
        for i in 0..=100 {
            let phase = i as f32 / 100.0;
            let (left, width) = indeterminate_capsule(phase);
            assert!(width >= 0.27 && width <= 0.43);
            assert!(left >= -0.45 && left <= 1.05);
            let alpha = halo_alpha(phase);
            assert!((0x18..=0x3a).contains(&alpha));
        }
        assert_eq!(indeterminate_capsule(f32::NAN).1, 0.28);
        let mut theme = ThemeSnapshot::new(fm_contracts::Skin::Light, 1);
        theme.reduce_motion = false;
        theme.animation_ms = 140;
        assert!(motion_enabled(&theme));
        theme.reduce_motion = true;
        assert!(!motion_enabled(&theme));
        theme.reduce_motion = false;
        theme.animation_ms = 0;
        assert!(!motion_enabled(&theme));
    }

    #[test]
    fn all_new_recycle_empty_keys_exist_in_all_four_languages() {
        let keys = [
            "回收站已清空",
            "清空回收站失败",
            "已取消清空回收站",
            "正在永久删除 {count} 个项目…",
            "正在永久清空所有驱动器的回收站…",
            "已清理 {done} / {total} 项",
            "已清理 {done} / {total} 项 · {done_size} / {total_size}",
            "已永久清理 {count} 个项目",
            "已永久清理 {count} 个项目 · {size}",
            "已用时 {seconds} 秒",
            "回收站当前为空",
            "删除可能已部分生效，列表已同步或可手动刷新核对。",
        ];
        for lang in Language::ALL {
            for key in keys {
                assert!(
                    lookup(lang, key).is_some(),
                    "missing key {key} in {}",
                    lang.tag()
                );
            }
        }
    }

    #[test]
    fn tick_tracks_elapsed_seconds_and_expires_transient_states() {
        let t0 = Instant::now();
        let mut emptying = EmptyFeedback::Emptying {
            operation: 1,
            started_at: t0,
            initial_items: 50,
            initial_bytes: 1024,
            partial: false,
            progress: None,
            last_elapsed_sec: 0,
        };
        assert_eq!(emptying.tick(t0 + Duration::from_millis(500)), TickResult::Unchanged);
        assert_eq!(emptying.tick(t0 + Duration::from_millis(1200)), TickResult::Updated);
        assert_eq!(emptying.tick(t0 + Duration::from_millis(1500)), TickResult::Unchanged);

        let mut completed = EmptyFeedback::Completed {
            operation: 1,
            finished_at: t0,
            removed_items: 2,
            removed_bytes: 47,
            partial: false,
        };
        assert_eq!(completed.tick(t0 + Duration::from_secs(2)), TickResult::Unchanged);
        assert_eq!(completed.tick(t0 + COMPLETED_DISPLAY), TickResult::Expired);

        let mut failed = EmptyFeedback::Failed {
            operation: 1,
            failure: Failure::new(ErrorKind::Permission, "denied"),
        };
        assert_eq!(failed.tick(t0 + Duration::from_secs(600)), TickResult::Unchanged);
    }
}

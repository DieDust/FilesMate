//! View-independent completed-click policy. No I/O, selection mutation or scrolling.
use crate::{FileId, RowId, Ticket};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemOpeningMode {
    #[default]
    #[serde(alias = "DoubleClick")]
    DoubleClick,
    #[serde(alias = "SingleClick")]
    SingleClick,
    #[serde(alias = "NameClick")]
    NameClick,
}
impl ItemOpeningMode {
    pub const ALL: [Self; 3] = [Self::DoubleClick, Self::SingleClick, Self::NameClick];
    pub fn label(self) -> &'static str {
        match self {
            Self::DoubleClick => "双击打开",
            Self::SingleClick => "单击打开",
            Self::NameClick => "单击名称打开",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ItemKey {
    pub ticket: Ticket,
    pub query_generation: u64,
    pub row: RowId,
    pub file: FileId,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SelectionModifiers {
    pub control: bool,
    pub shift: bool,
    pub alt: bool,
    pub command: bool,
}
impl SelectionModifiers {
    pub fn any(self) -> bool {
        self.control || self.shift || self.alt || self.command
    }
}
#[derive(Clone, Copy, Debug)]
pub struct ClickTiming {
    pub interval_ms: u64,
    pub tolerance_x: f32,
    pub tolerance_y: f32,
}
impl Default for ClickTiming {
    fn default() -> Self {
        Self {
            interval_ms: 500,
            tolerance_x: 4.,
            tolerance_y: 4.,
        }
    }
}
#[derive(Clone, Copy, Debug)]
pub struct ItemClick {
    pub key: ItemKey,
    pub mode: ItemOpeningMode,
    pub name_hit: bool,
    pub available: bool,
    pub selected_alone: bool,
    pub modifiers: SelectionModifiers,
    pub click_count: usize,
    pub time_ms: u64,
    pub position: [f32; 2],
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PendingRename {
    pub key: ItemKey,
    pub token: u64,
    pub deadline_ms: u64,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClickDecision {
    pub open: bool,
    pub rename: Option<PendingRename>,
}

/// Filename is the leading substring; status suffixes must not become name hits.
/// Returns the byte end of the filename in prefix + ellipsis + suffix output.
pub fn elided_name_prefix_end(
    text: &str,
    name_bytes: usize,
    prefix: usize,
    suffix: usize,
) -> usize {
    let chars: Vec<_> = text.chars().collect();
    let name_chars = text
        .char_indices()
        .take_while(|(byte, _)| *byte < name_bytes)
        .count();
    let prefix = prefix.min(chars.len());
    let suffix = suffix.min(chars.len().saturating_sub(prefix));
    if name_chars <= prefix {
        return chars[..name_chars].iter().map(|c| c.len_utf8()).sum();
    }
    let suffix_start = chars.len() - suffix;
    chars[..prefix].iter().map(|c| c.len_utf8()).sum::<usize>()
        + '\u{2026}'.len_utf8()
        + chars[suffix_start..name_chars.min(chars.len()).max(suffix_start)]
            .iter()
            .map(|c| c.len_utf8())
            .sum::<usize>()
}
#[derive(Clone, Default)]
pub struct ItemClickTracker {
    previous: Option<ItemClick>,
    opened: Option<ItemClick>,
    pending: Option<PendingRename>,
    sequence: u64,
}
impl ItemClickTracker {
    /// An unsuccessful press leaves the completed-click path untouched.
    pub fn accept_double_press(&mut self, press: ItemClick, timing: ClickTiming) -> bool {
        if press.mode != ItemOpeningMode::DoubleClick || press.click_count != 2 {
            return false;
        }
        let mut candidate = self.clone();
        if !candidate.click(press, timing).open {
            return false;
        }
        *self = candidate;
        true
    }

    /// A pointer-down cancels delayed rename before the next mouse-up arrives.
    pub fn cancel_pending(&mut self) {
        self.pending = None;
    }
    /// Navigation/selection/settings changes invalidate click history, but retain
    /// the last opening gesture to suppress its second half after navigation.
    pub fn cancel_context(&mut self) {
        self.pending = None;
        self.previous = None;
    }
    pub fn click(&mut self, click: ItemClick, timing: ClickTiming) -> ClickDecision {
        self.cancel_pending();
        let mut decision = ClickDecision::default();
        if !click.available
            || click.modifiers.any()
            || click.click_count == 0
            || click.position.iter().any(|p| !p.is_finite())
        {
            self.previous = None;
            return decision;
        }
        let close = |earlier: ItemClick| {
            click
                .time_ms
                .checked_sub(earlier.time_ms)
                .is_some_and(|ms| ms <= timing.interval_ms)
                && (click.position[0] - earlier.position[0]).abs() <= timing.tolerance_x
                && (click.position[1] - earlier.position[1]).abs() <= timing.tolerance_y
        };
        if self.opened.is_some_and(close) {
            self.previous = None;
            return decision;
        }
        if click.mode == ItemOpeningMode::NameClick && !click.name_hit {
            self.previous = None;
            return decision;
        }
        let previous = self
            .previous
            .filter(|p| p.key == click.key && p.mode == click.mode);
        let double = previous.is_some_and(close);
        // Native click counts are authoritative for repeated clicks; stable identity
        // and elapsed-time checks also prevent double-clicking a newly arrived row.
        decision.open = match click.mode {
            ItemOpeningMode::DoubleClick => click.click_count >= 2 && double,
            ItemOpeningMode::SingleClick | ItemOpeningMode::NameClick => click.click_count == 1,
        };
        if decision.open {
            self.opened = Some(click);
            self.previous = None;
            return decision;
        }
        if click.mode == ItemOpeningMode::DoubleClick
            && click.click_count == 1
            && click.name_hit
            && click.selected_alone
            && previous.is_some_and(|p| {
                click
                    .time_ms
                    .checked_sub(p.time_ms)
                    .is_some_and(|ms| ms > timing.interval_ms)
            })
        {
            self.sequence = self.sequence.wrapping_add(1);
            let pending = PendingRename {
                key: click.key,
                token: self.sequence,
                deadline_ms: click
                    .time_ms
                    .saturating_add(timing.interval_ms)
                    .saturating_add(1),
            };
            self.pending = Some(pending);
            decision.rename = Some(pending);
        }
        self.previous = Some(click);
        decision
    }
    /// The host must recheck current identity, single selection and current mode.
    pub fn finish_rename(
        &mut self,
        pending: PendingRename,
        now_ms: u64,
        current: Option<ItemKey>,
        mode: ItemOpeningMode,
        selected_alone: bool,
    ) -> bool {
        if self.pending != Some(pending) {
            return false;
        }
        if now_ms < pending.deadline_ms {
            return false;
        }
        self.pending = None;
        if current == Some(pending.key) && mode == ItemOpeningMode::DoubleClick && selected_alone {
            self.previous = None;
            true
        } else {
            false
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewTrigger {
    Space {
        held: bool,
        modified: bool,
        text_input: bool,
    },
    DetailsButton,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewCommand {
    ToggleCard,
    ToggleDetails,
}
pub fn preview_command(trigger: PreviewTrigger) -> Option<PreviewCommand> {
    match trigger {
        PreviewTrigger::Space {
            held: false,
            modified: false,
            text_input: false,
        } => Some(PreviewCommand::ToggleCard),
        PreviewTrigger::DetailsButton => Some(PreviewCommand::ToggleDetails),
        _ => None,
    }
}
/// Snapshot/effect helper, not a persisted mutually exclusive preview mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PreviewVisibility {
    pub card: bool,
    pub details: bool,
}
impl PreviewVisibility {
    pub fn apply(&mut self, command: PreviewCommand) {
        match command {
            PreviewCommand::ToggleCard => self.card = !self.card,
            PreviewCommand::ToggleDetails => self.details = !self.details,
        }
    }
}

#[cfg(test)]
#[path = "item_interaction_tests.rs"]
mod tests;

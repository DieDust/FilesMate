//! One-shot target completion. No state or receipt here authorizes source deletion.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Completion {
    Synchronous,
    Ended { result: i32, effect: u32 },
    DesktopMoveVerified,
    CopyEffectsVerified,
    TimedOut,
    WaitingCancelled,
    ProtocolError,
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct AsyncState {
    enabled: bool,
    started: bool,
    terminal: Option<Completion>,
}

impl AsyncState {
    pub(super) fn enabled(self) -> bool { self.enabled }
    pub(super) fn started(self) -> bool { self.started }
    pub(super) fn terminal(self) -> Option<Completion> { self.terminal }
    pub(super) fn in_operation(self) -> bool { self.started && self.terminal.is_none() }

    pub(super) fn set_mode(&mut self, enabled: bool) -> Result<(), ()> {
        if self.started || self.terminal.is_some() { return Err(()); }
        self.enabled = enabled;
        Ok(())
    }

    pub(super) fn start(&mut self, reserved: bool) -> Result<(), ()> {
        if reserved || !self.enabled || self.started || self.terminal.is_some() {
            if self.terminal.is_none() { self.terminal = Some(Completion::ProtocolError); }
            return Err(());
        }
        self.started = true;
        Ok(())
    }

    pub(super) fn end(&mut self, result: i32, effect: u32, reserved: bool) -> Result<(), ()> {
        if !self.in_operation() {
            if self.terminal.is_none() { self.terminal = Some(Completion::ProtocolError); }
            return Err(());
        }
        if reserved || !matches!(effect, 0 | 1 | 2 | 4) {
            self.terminal = Some(Completion::ProtocolError);
            return Err(());
        }
        self.terminal = Some(Completion::Ended { result, effect });
        Ok(())
    }

    /// Timeout/cancellation is local abandonment, not target cancellation. A
    /// later callback cannot rewrite the outcome already delivered to the UI.
    pub(super) fn seal(&mut self, completion: Completion) -> Completion {
        *self.terminal.get_or_insert(completion)
    }
}

pub(super) fn cancelled(result: i32) -> bool {
    matches!(result as u32, 0x80004004 | 0x800704c7 | 0x800703e3 | 0x00040101)
}

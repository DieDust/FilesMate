//! Called once from the shared SystemReport consumer; never drives an operation.
use super::*;

pub(crate) const RECORD_HISTORY: &str = "record_open_history";
pub(crate) fn records_history(home: &fm_settings::workspace_policy::home::HomePreferences) -> bool {
    home.extensions.get(RECORD_HISTORY).and_then(serde_json::Value::as_bool).unwrap_or(true)
}
impl OperationHub {
    pub(crate) fn accept_home_open(&mut self, report: &SystemReport, cx: &mut Context<Self>) {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default().as_millis().min(u128::from(u64::MAX)) as u64;
        shared_preferences::entity(cx).update(cx, |state, cx| {
            if !state.sidebar_writable() || !records_history(&state.prefs.workspace.home) { return; }
            let mut home = state.prefs.workspace.home.clone();
            match home.record_success(report, now) {
                Ok(true) => state.change(move |prefs| prefs.workspace.home = home, cx),
                // A reference budget or save problem must not alter the open receipt.
                Ok(false) => {},
                Err(error) => record(serde_json::json!({"event":"home_recent_reference_skipped", "reason":error})),
            }
        });
    }
}

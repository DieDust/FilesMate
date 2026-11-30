//! Thin adapter to the owning Runtime's shared wake handle. No local timer or queue.
use fm_application::{Runtime, RuntimeWakeHandle};
use std::sync::Arc;

#[derive(Clone)]
pub struct EventPump {
    wake: RuntimeWakeHandle,
}
impl EventPump {
    pub fn new(runtime: &Runtime) -> Self {
        Self {
            wake: runtime.wake_handle(),
        }
    }
    pub fn attach_accessibility(&self, bridge: &mut fm_platform_windows::accessibility::Bridge) {
        let wake = self.wake.clone();
        bridge.set_wake_callback(Arc::new(move || wake.notify()));
    }
    pub fn notify(&self) {
        self.wake.notify();
    }
    pub fn wake_handle(&self) -> RuntimeWakeHandle { self.wake.clone() }
}

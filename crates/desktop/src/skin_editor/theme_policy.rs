//! Consume GPUI's existing Windows appearance read/notification; never modify system settings.
use super::super::State;
pub use fm_settings::skin::theme_policy::{SystemAppearance, ThemePolicy};
use gpui::{App, Context, Entity, Subscription, Window, WindowAppearance};

pub fn appearance(value: WindowAppearance) -> SystemAppearance {
    match value {
        WindowAppearance::Light | WindowAppearance::VibrantLight => SystemAppearance::Light,
        WindowAppearance::Dark | WindowAppearance::VibrantDark => SystemAppearance::Dark,
    }
}
/// Keep this subscription for the owning window's lifetime, not just the settings tab.
/// Each callback updates transient shared tokens only; it does not queue profile writes.
pub fn observe(preferences: Entity<State>, window: &Window, cx: &mut App) -> Subscription {
    preferences.update(cx, |state, cx| {
        state.system_appearance_changed(appearance(window.appearance()), cx)
    });
    window.observe_window_appearance(move |window, cx| {
        preferences.update(cx, |state, cx| {
            state.system_appearance_changed(appearance(window.appearance()), cx)
        });
    })
}
impl State {
    pub fn theme_policy(&self) -> ThemePolicy {
        self.prefs.theme_policy()
    }
    /// Save the requested policy; OS notifications only update effective runtime tokens.
    pub fn set_theme_policy(&mut self, policy: ThemePolicy, cx: &mut Context<Self>) {
        let current = Some(appearance(cx.window_appearance()));
        let appearance_changed = self.system_appearance != current;
        self.system_appearance = current;
        if self.theme_policy() == policy {
            if appearance_changed && policy == ThemePolicy::System {
                self.publish_theme(cx);
                cx.notify();
            }
            return;
        }
        if !self.collection_writable {
            self.notice = "This settings profile is read-only; theme policy was not changed".into();
            cx.notify();
            return;
        }
        match fm_settings::skin::theme_policy::queue_policy(&self.prefs, self.revision, policy, &self.tx) {
            Ok(snapshot) => {
                self.prefs = snapshot.preferences;
                self.revision = snapshot.revision;
                self.notice = fm_settings::localization::tr("正在保存主题策略").into();
                if crate::record_enabled() {
                    crate::record(super::super::settings_event(self.revision, &self.prefs));
                }
                self.publish_theme(cx);
            }
            Err(error) => self.notice = error,
        }
        cx.notify();
    }
    pub fn system_appearance_changed(
        &mut self,
        appearance: SystemAppearance,
        cx: &mut Context<Self>,
    ) {
        if self.system_appearance == Some(appearance) {
            return;
        }
        self.system_appearance = Some(appearance);
        if self.theme_policy() == ThemePolicy::System {
            self.publish_theme(cx);
            cx.notify();
        }
    }
    pub fn select_builtin_skin(
        &mut self,
        id: fm_settings::skin::builtin_skins::BuiltinSkinId,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        match id {
            fm_settings::skin::builtin_skins::BuiltinSkinId::Original => {
                self.reset_skin_defaults(cx)
            }
            _ => self.commit_skin(Some(fm_settings::skin::builtin_skins::document(id)), cx),
        }
    }
}

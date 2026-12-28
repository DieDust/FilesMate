//! Present the same eject result on Home, in the operation center and on the notification card.
use super::*;
use fm_settings::localization::{format as localize, tr};
use locations::eject::{Failure, Rejection, Target};

type Outcome = Result<(), Failure>;

fn message(result: Option<Outcome>) -> String {
    let key = match result {
        None => "drive.eject.working",
        Some(Ok(())) => "drive.eject.done",
        Some(Err(Failure::Changed)) => "drive.eject.changed",
        Some(Err(Failure::OwnedBusy(_))) => "drive.eject.owned_busy",
        Some(Err(Failure::Windows { code, reason, .. })) => match reason {
            Rejection::PendingClose => "drive.eject.pending",
            Rejection::InUse => "drive.eject.busy",
            Rejection::Unsupported => "drive.eject.unsupported",
            Rejection::DeviceOrDriver => "drive.eject.driver",
            Rejection::Power => "drive.eject.power",
            Rejection::Denied => "drive.eject.denied",
            Rejection::Disconnected => "drive.eject.changed",
            Rejection::Other => {
                return localize("drive.eject.refused", &[("code", code.to_string())]);
            }
        },
    };
    tr(key).to_string()
}

fn diagnostic(usb_parent: bool, result: Outcome) -> serde_json::Value {
    let (stage, code, veto) = match result {
        Ok(()) => ("windows", Some(0), None),
        Err(Failure::Changed) => ("validation", None, None),
        Err(Failure::OwnedBusy(stage)) => (stage, None, None),
        Err(Failure::Windows { code, veto, .. }) => ("windows", Some(code), veto),
    };
    serde_json::json!({
        "event": if result.is_ok() { "shell_drive_eject_done" } else { "shell_drive_eject_rejected" },
        "target": if usb_parent { "usb_storage" } else { "disk" },
        "stage": stage, "cm_status": code, "veto_type": veto,
    })
}

impl Browser {
    pub(crate) fn eject_drive(&mut self, path: PathBuf, target: Target, cx: &mut Context<Self>) {
        if self.workspace_policy.home.ejecting {
            return;
        }
        self.workspace_policy.home.ejecting = true;
        let usb_parent = target.uses_usb_parent();
        self.show_eject_status(&path, None, cx);
        let root = path.clone();
        let task = cx.background_executor().spawn(async move {
            locations::eject::request(
                &root,
                &target,
                fm_application::lertaro_query::release_native_readers_on,
            )
        });
        cx.spawn(async move |host, cx| {
            let result = task.await;
            record(diagnostic(usb_parent, result));
            let _ = host.update(cx, |host, cx| {
                host.workspace_policy.home.ejecting = false;
                if matches!(
                    result,
                    Ok(())
                        | Err(Failure::Changed)
                        | Err(Failure::Windows {
                            reason: Rejection::Disconnected,
                            ..
                        })
                ) {
                    host.refresh_home(cx);
                }
                host.show_eject_status(&path, Some(result), cx);
            });
        })
        .detach();
    }

    fn show_eject_status(&mut self, path: &Path, result: Option<Outcome>, cx: &mut Context<Self>) {
        let text = message(result);
        let title = format!("{} · {}", tr("drive.eject"), path.display());
        self.workspace_policy.home.message = text.clone();
        self.operations.update(cx, |hub, cx| {
            hub.terminal_message = None;
            hub.delete_feedback
                .eject_status(title, text.clone(), result.map(|r| r.is_ok()));
            hub.message = text;
            cx.notify();
        });
        cx.notify();
    }
}

#[cfg(test)]
#[path = "home_eject_tests.rs"]
mod tests;

//! Current user's launchable packaged apps, kept separate from file results.
use super::native::Apartment;
use super::{MAX_ENTRIES, MAX_NODES, MAX_SOURCE_BYTES, Report};
use fm_contracts::Cancel;
use std::{collections::BTreeSet, time::Instant};
use windows::{
    Win32::{
        System::Com::{CLSCTX_LOCAL_SERVER, CoCreateInstance, CoTaskMemFree},
        UI::Shell::{
            AO_NONE, ApplicationActivationManager, BHID_EnumItems, FOLDERID_AppsFolder,
            IApplicationActivationManager, IEnumShellItems, IShellItem, KF_FLAG_DEFAULT,
            SHCreateItemFromParsingName, SHGetKnownFolderItem, SIGDN, SIGDN_NORMALDISPLAY,
            SIGDN_PARENTRELATIVEPARSING,
        },
    },
    core::{HSTRING, PCWSTR},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct App {
    pub id: String,
    pub label: String,
}

impl App {
    /// Some Windows display names are localized while users type the product name.
    pub fn package_name(&self) -> &str {
        self.id.split_once('_').map_or("", |(name, _)| name)
    }
}

// AppsFolder also lists Win32 shortcuts, URLs and virtual objects. Only admit
// package-family!application identifiers, never Shell paths or command lines.
pub(crate) fn valid_id(id: &str) -> bool {
    let Some((family, app)) = id.split_once('!') else {
        return false;
    };
    let Some((name, publisher)) = family.split_once('_') else {
        return false;
    };
    let component = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'))
    };
    id.len() <= 130
        && component(name)
        && component(app)
        && publisher.len() == 13
        && publisher.bytes().all(|b| b.is_ascii_alphanumeric())
}

fn display(item: &IShellItem, flag: SIGDN) -> Option<String> {
    let value = unsafe { item.GetDisplayName(flag) }.ok()?;
    if value.is_null() {
        return None;
    }
    let result = unsafe { value.to_string() }.ok();
    unsafe { CoTaskMemFree(Some(value.0.cast())) };
    result
}

/// Only look up a single app on activation or icon demand. No user-entered
/// search text or filesystem paths are passed to the Shell.
pub(crate) fn item_for_id(id: &str) -> Option<IShellItem> {
    if !valid_id(id) {
        return None;
    }
    let path = HSTRING::from(format!(r"shell:AppsFolder\{id}"));
    let item: IShellItem = unsafe { SHCreateItemFromParsingName(&path, None) }.ok()?;
    (display(&item, SIGDN_PARENTRELATIVEPARSING)?.as_str() == id).then_some(item)
}

fn visit(
    cancel: &Cancel,
    deadline: Instant,
    mut accept: impl FnMut(App) -> bool,
) -> Result<(), String> {
    if cancel.is_cancelled() || Instant::now() >= deadline {
        return Err("AppsFolder scan cancelled or timed out".into());
    }
    let root: IShellItem =
        unsafe { SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None) }
            .map_err(|e| e.to_string())?;
    let items: IEnumShellItems =
        unsafe { root.BindToHandler(None, &BHID_EnumItems) }.map_err(|e| e.to_string())?;
    for _ in 0..MAX_NODES {
        if cancel.is_cancelled() || Instant::now() >= deadline {
            return Err("AppsFolder scan cancelled or timed out".into());
        }
        let mut slot = [None];
        unsafe { items.Next(&mut slot, None) }.map_err(|e| e.to_string())?;
        let Some(item) = slot[0].take() else {
            return Ok(());
        };
        let Some(id) = display(&item, SIGDN_PARENTRELATIVEPARSING).filter(|id| valid_id(id)) else {
            continue;
        };
        let Some(label) = display(&item, SIGDN_NORMALDISPLAY).filter(|name| {
            !name.trim().is_empty() && name.len() <= 1024 && !name.chars().any(char::is_control)
        }) else {
            continue;
        };
        if !accept(App { id, label }) {
            return Ok(());
        }
    }
    Err("AppsFolder node budget exceeded".into())
}

pub fn discover(cancel: &Cancel) -> Report {
    let mut report = Report::default();
    if cancel.is_cancelled() {
        return report;
    }
    let deadline = Instant::now() + super::DISCOVERY_BUDGET;
    let Ok(_sta) = Apartment::new() else {
        report.scan_issue("AppsFolder initialization failed");
        return report;
    };
    let mut seen = BTreeSet::new();
    let mut bytes = 0;
    let result = visit(cancel, deadline, |app| {
        if !seen.insert(app.id.to_ascii_lowercase()) {
            return true;
        }
        bytes += app.id.len() + app.label.len();
        if report.packaged.len() >= MAX_ENTRIES || bytes > MAX_SOURCE_BYTES {
            report.scan_issue("AppsFolder application budget exceeded");
            return false;
        }
        report.packaged.push(app);
        true
    });
    if let Err(error) = result {
        report.scan_issue(error);
    }
    report
}

#[derive(Debug)]
pub enum OpenError {
    Changed,
    Failed(String),
}

/// Run on a dedicated STA thread. A stale display row cannot activate an
/// arbitrary URI, a different application in the same package, or a removed app.
pub fn activate(app: &App, cancel: &Cancel) -> Result<(), OpenError> {
    if !valid_id(&app.id) || cancel.is_cancelled() {
        return Err(OpenError::Changed);
    }
    let _sta = Apartment::new().map_err(OpenError::Failed)?;
    let item = item_for_id(&app.id).ok_or(OpenError::Changed)?;
    if display(&item, SIGDN_NORMALDISPLAY).as_ref() != Some(&app.label) || cancel.is_cancelled() {
        return Err(OpenError::Changed);
    }
    let manager: IApplicationActivationManager =
        unsafe { CoCreateInstance(&ApplicationActivationManager, None, CLSCTX_LOCAL_SERVER) }
            .map_err(|e| OpenError::Failed(e.to_string()))?;
    if cancel.is_cancelled() {
        return Err(OpenError::Changed);
    }
    unsafe { manager.ActivateApplication(&HSTRING::from(&app.id), PCWSTR::null(), AO_NONE) }
        .map(|_| ())
        .map_err(|e| OpenError::Failed(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_package_app_ids_can_be_activated() {
        for id in [
            "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App",
            "Acme.Pack-a_123456789abcd!Editor.Main",
        ] {
            assert!(valid_id(id));
        }
        for id in [
            "",
            "file.exe",
            "name!App",
            "x_123456789abcd!",
            "x_123456789abcd!App!Other",
            r"C:\a_123456789abcd!App",
            "x_123456789abcd!App /test",
            "x_123456789abcd!App\0",
        ] {
            assert!(!valid_id(id));
        }
    }

    #[test]
    fn cancelled_discovery_and_open_do_not_contact_shell() {
        let cancel = Cancel::default();
        cancel.cancel();
        let result = discover(&cancel);
        assert!(result.packaged.is_empty());
        let app = App {
            id: "Acme.Test_123456789abcd!App".into(),
            label: "Example".into(),
        };
        assert!(matches!(activate(&app, &cancel), Err(OpenError::Changed)));
    }

    #[test]
    #[ignore = "live Windows launcher verification, never launches an installed app"]
    fn live_packaged_list() {
        let start = Instant::now();
        let result = discover(&Cancel::default());
        eprintln!(
            "AppsFolder count={} elapsed={:?}",
            result.packaged.len(),
            start.elapsed()
        );
        let _sta = Apartment::new().unwrap();
        let app = result
            .packaged
            .iter()
            .find(|a| a.package_name() == "Microsoft.WindowsCalculator")
            .unwrap();
        let item = item_for_id(&app.id).unwrap();
        assert_eq!(
            display(&item, SIGDN_NORMALDISPLAY).as_ref(),
            Some(&app.label)
        );
        let stale = App {
            id: "FilesMate.Missing_123456789abcd!App".into(),
            label: "QA".into(),
        };
        assert!(matches!(
            activate(&stale, &Cancel::default()),
            Err(OpenError::Changed)
        ));
    }
}

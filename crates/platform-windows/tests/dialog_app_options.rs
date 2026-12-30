//! Opt-in Windows desktop regression. Run with the FilesMate helper closed:
//! cargo test -p fm-platform-windows --test dialog_app_options -- --ignored
#![cfg(windows)]
use fm_platform_windows::dialog_companion::{self as dialog, app_options};
use std::{
    process::{Child, Command},
    thread,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoUninitialize,
        },
        UI::{
            Shell::{
                CDCS_VISIBLE, FOS_DONTADDTORECENT, FOS_NOCHANGEDIR, FileOpenDialog, FileSaveDialog,
                IFileDialog, IFileDialogCustomize,
            },
            WindowsAndMessaging::FindWindowW,
        },
    },
    core::{HSTRING, Interface, w},
};

const CHILD: &str = "FM_TEST_NATIVE_OPTIONS_CHILD";

fn title(pid: u32, mode: &str) -> HSTRING {
    let action = if mode.starts_with("open") {
        "Open"
    } else {
        "Save As"
    };
    HSTRING::from(format!("FilesMate QA {pid} - {action}"))
}

fn fixture(mode: &str) -> windows::core::Result<()> {
    let custom = !mode.ends_with("plain");
    let class = if mode.starts_with("open") {
        FileOpenDialog
    } else {
        FileSaveDialog
    };
    unsafe {
        let d: IFileDialog = CoCreateInstance(&class, None, CLSCTX_INPROC_SERVER)?;
        d.SetTitle(&title(std::process::id(), mode))?;
        d.SetOptions(d.GetOptions()? | FOS_DONTADDTORECENT | FOS_NOCHANGEDIR)?;
        d.SetFileName(w!("Sample.test"))?;
        let controls: IFileDialogCustomize = d.cast()?;
        if custom {
            controls.AddRadioButtonList(101)?;
            controls.AddControlItem(101, 1, w!("Save as"))?;
            controls.AddControlItem(101, 2, w!("Save a copy"))?;
            controls.SetSelectedControlItem(101, 1)?;
            controls.AddCheckButton(102, w!("Include references"), false)?;
            controls.AddCheckButton(103, w!("Disabled"), false)?;
            controls.SetControlState(103, CDCS_VISIBLE)?;
            if mode == "affix" {
                controls.AddRadioButtonList(105)?;
                controls.AddControlItem(105, 4, w!("Add prefix"))?;
                controls.AddControlItem(105, 5, w!("Add suffix"))?;
                controls.SetSelectedControlItem(105, 4)?;
                controls.AddEditBox(106, w!(""))?;
            }
            controls.AddPushButton(104, w!("Advanced"))?;
        }
        assert_eq!(d.Show(None).unwrap_err().code().0 as u32, 0x800704C7);
        if custom {
            assert_eq!(controls.GetSelectedControlItem(101)?, 2);
            assert!(controls.GetCheckButtonState(102)?.as_bool());
            assert!(!controls.GetCheckButtonState(103)?.as_bool());
            if mode == "affix" {
                assert_eq!(controls.GetSelectedControlItem(105)?, 5);
            }
        }
    }
    Ok(())
}

struct Owner(Child);
impl Drop for Owner {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

fn exercise(mode: &str) {
    let mut child = Owner(
        Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "native_options_round_trip"])
            .env(CHILD, mode)
            .spawn()
            .unwrap(),
    );
    let pid = child.0.id();
    let deadline = Instant::now() + Duration::from_secs(20);
    let raw = loop {
        assert!(child.0.try_wait().unwrap().is_none() && Instant::now() < deadline);
        thread::sleep(Duration::from_millis(40));
        if let Ok(hwnd) = unsafe { FindWindowW(w!("#32770"), &title(pid, mode)) } {
            let raw = hwnd.0 as isize;
            if dialog::is_dialog_from_process(raw, pid) && dialog::classify_dialog(raw).is_some() {
                break raw;
            }
        }
    };
    assert!(app_options::read(raw, pid).is_none());
    assert!(dialog::cloak_dialog(raw));
    assert!(app_options::read(raw, 0).is_none());
    let expected = if mode == "affix" { 6 } else { 4 };
    let data = loop {
        let data = app_options::read(raw, pid).unwrap();
        if (mode.ends_with("plain") && !data.more) || data.choices.len() >= expected {
            break data;
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(40));
    };
    if mode.ends_with("plain") {
        assert!(data.choices.is_empty() && !data.more);
    } else {
        assert!(data.more && data.choices.len() == expected);
        assert_eq!(data.single_radio_list(), mode != "affix");
        let find = |label: &str| data.choices.iter().find(|c| c.label == label).unwrap();
        let disabled = find("Disabled");
        assert!(!disabled.enabled && app_options::activate(raw, pid, disabled).is_none());
        let mut changes = vec!["Save a copy", "Include references"];
        if mode == "affix" {
            let prefix = find("Add prefix");
            let suffix = find("Add suffix");
            assert!(prefix.checked && !suffix.checked);
            assert!(prefix.shares_row_with(suffix));
            assert!(!prefix.shares_row_with(find("Save a copy")));
            changes.push("Add suffix");
        }
        for label in changes {
            let choice = find(label);
            assert!(!choice.checked);
            let updated = app_options::activate(raw, pid, choice).unwrap_or_else(|| {
                panic!(
                    "unconfirmed {choice:?}, current state {:?}",
                    app_options::read(raw, pid)
                )
            });
            assert!(
                updated
                    .choices
                    .iter()
                    .any(|v| v.label == label && v.checked)
            );
            assert!(app_options::activate(raw, pid, choice).is_none());
        }
    }
    assert!(dialog::is_dialog_from_process(raw, pid));
    dialog::cancel_dialog(raw);
    loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            assert!(status.success());
            break;
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(40));
    }
}

#[test]
#[ignore = "interactive desktop, opens and cancels five native test dialogs"]
fn native_options_round_trip() {
    if let Ok(mode) = std::env::var(CHILD) {
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let result = fixture(&mode);
        unsafe { CoUninitialize() };
        result.unwrap();
        return;
    }
    exercise("plain");
    exercise("custom");
    exercise("affix");
    exercise("open-plain");
    exercise("open");
}

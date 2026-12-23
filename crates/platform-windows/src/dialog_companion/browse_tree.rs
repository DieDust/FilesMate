//! SHBrowseForFolder can have only a tree. BFFM_SETSELECTION uses a
//! process-local pointer, so use the shell's accessible controls instead.
use super::{
    ExternalDialogKind, IDOK, classify_dialog, is_dialog_from_process, trigger_dialog_ok,
    window_class,
};
use std::{
    path::Path,
    thread,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::HWND,
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                CoTaskMemFree, CoUninitialize,
            },
            Variant::VARIANT,
        },
        UI::{
            Accessibility::{
                CUIAutomation8, IUIAutomation2, IUIAutomationElement,
                IUIAutomationExpandCollapsePattern, IUIAutomationSelectionItemPattern,
                TreeScope_Children, UIA_ExpandCollapsePatternId, UIA_NamePropertyId,
                UIA_SelectionItemPatternId, UIA_TreeItemControlTypeId,
            },
            Input::KeyboardAndMouse::IsWindowEnabled,
            Shell::{IShellItem, SHCreateItemFromParsingName, SIGDN_NORMALDISPLAY},
            WindowsAndMessaging::{FindWindowExW, GetDlgItem, IsWindowVisible},
        },
    },
    core::{HSTRING, w},
};

pub(super) fn tree(dialog: HWND) -> Option<HWND> {
    if let Ok(host) = unsafe {
        FindWindowExW(
            Some(dialog),
            None,
            w!("SHBrowseForFolder ShellNameSpace Control"),
            None,
        )
    } {
        return unsafe { FindWindowExW(Some(host), None, w!("SysTreeView32"), None) }.ok();
    }
    // Without BIF_NEWDIALOGSTYLE the shell puts the tree directly in
    // the dialog. Don't claim arbitrary dialogs that happen to have trees.
    let tree = unsafe { GetDlgItem(Some(dialog), 14145) }.ok()?;
    let prompt = unsafe { GetDlgItem(Some(dialog), 14146) }.ok()?;
    let cancel = unsafe { GetDlgItem(Some(dialog), super::IDCANCEL) }.ok()?;
    (window_class(tree) == "SysTreeView32"
        && window_class(prompt) == "Static"
        && window_class(cancel) == "Button")
        .then_some(tree)
}

struct Apartment;
impl Apartment {
    fn enter() -> Option<Self> {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
            .ok()
            .ok()?;
        Some(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

// Use the shell's hierarchy (including localized Desktop, This PC, drive and
// known-folder names), never a search for a matching leaf anywhere in the tree.
fn shell_names(path: &Path) -> Option<Vec<String>> {
    if !path.is_absolute() || !path.is_dir() {
        return None;
    }
    let mut item: IShellItem =
        unsafe { SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()), None) }.ok()?;
    let mut names = Vec::new();
    // Bound the walk even for shell extensions with a malformed parent chain.
    for _ in 0..path.components().count() + 8 {
        let text = unsafe { item.GetDisplayName(SIGDN_NORMALDISPLAY) }.ok()?;
        let name = unsafe { text.to_string() };
        unsafe { CoTaskMemFree(Some(text.as_ptr().cast())) };
        names.push(name.ok().filter(|name| !name.is_empty())?);
        let Ok(parent) = (unsafe { item.GetParent() }) else {
            names.reverse();
            return Some(names);
        };
        item = parent;
    }
    None
}

fn find_child(
    ui: &IUIAutomation2,
    parent: &IUIAutomationElement,
    name: &str,
    deadline: Instant,
) -> Option<IUIAutomationElement> {
    let condition =
        unsafe { ui.CreatePropertyCondition(UIA_NamePropertyId, &VARIANT::from(name)) }.ok()?;
    let until = deadline.min(Instant::now() + Duration::from_millis(650));
    // Expansion can complete asynchronously even when the provider returns
    // an error. Only the resulting set of direct children is authoritative.
    while Instant::now() < until {
        let children = unsafe { parent.FindAll(TreeScope_Children, &condition) }.ok()?;
        match unsafe { children.Length() }.ok()? {
            0 => thread::sleep(Duration::from_millis(30)),
            1 => {
                let child = unsafe { children.GetElement(0) }.ok()?;
                return (unsafe { child.CurrentControlType() }.ok()? == UIA_TreeItemControlTypeId)
                    .then_some(child);
            }
            _ => return None,
        }
    }
    None
}

fn select_tree(dialog: HWND, hwnd: HWND, path: &Path, submit: bool) -> Option<()> {
    let raw = dialog.0 as isize;
    let target = classify_dialog(raw)?;
    if target.kind != ExternalDialogKind::SelectFolder {
        return None;
    }
    let current = || {
        is_dialog_from_process(raw, target.pid)
            && tree(dialog) == Some(hwnd)
            && unsafe {
                IsWindowEnabled(dialog).as_bool()
                    && IsWindowVisible(hwnd).as_bool()
                    && IsWindowEnabled(hwnd).as_bool()
            }
    };
    if !current() {
        return None;
    }
    let _apartment = Apartment::enter()?;
    let names = shell_names(path)?;
    let ui: IUIAutomation2 =
        unsafe { CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER) }.ok()?;
    unsafe {
        ui.SetConnectionTimeout(800).ok()?;
        ui.SetTransactionTimeout(1000).ok()?;
    }
    let mut node = unsafe { ui.ElementFromHandle(hwnd) }.ok()?;
    let deadline = Instant::now() + Duration::from_secs(5);
    for (i, name) in names.iter().enumerate() {
        if !current() || Instant::now() >= deadline {
            return None;
        }
        if i != 0 {
            let expand: IUIAutomationExpandCollapsePattern =
                unsafe { node.GetCurrentPatternAs(UIA_ExpandCollapsePatternId) }.ok()?;
            let _ = unsafe { expand.Expand() };
        }
        node = find_child(&ui, &node, name, deadline)?;
    }
    let selection: IUIAutomationSelectionItemPattern =
        unsafe { node.GetCurrentPatternAs(UIA_SelectionItemPatternId) }.ok()?;
    if !current() || unsafe { node.CurrentProcessId() }.ok()? as u32 != target.pid {
        return None;
    }
    unsafe { selection.Select() }.ok()?;
    // The owner can reject a folder, move selection or disable OK when it
    // receives BFFM_SELCHANGED. Leave that dialog open for native handling.
    thread::sleep(Duration::from_millis(120));
    if !current()
        || !path.is_dir()
        || !unsafe { selection.CurrentIsSelected() }.ok()?.as_bool()
        || unsafe { node.CurrentName() }.ok()?.to_string() != *names.last()?
    {
        return None;
    }
    if submit {
        let ok = unsafe { GetDlgItem(Some(dialog), IDOK) }.ok()?;
        if window_class(ok) != "Button"
            || !unsafe { IsWindowVisible(ok).as_bool() && IsWindowEnabled(ok).as_bool() }
            || !current()
        {
            return None;
        }
        trigger_dialog_ok(dialog).ok()?;
    }
    Some(())
}

pub(super) fn select(dialog: HWND, hwnd: HWND, path: &Path, submit: bool) -> Result<(), String> {
    select_tree(dialog, hwnd, path, submit).ok_or_else(|| "无法选择此文件夹".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_hierarchy_preserves_the_branch_and_unicode_leaf() {
        let _apartment = Apartment::enter().unwrap();
        let base = std::env::temp_dir().join(format!("fm-browse-{}", std::process::id()));
        let leaf = base.join("示例 目录").join("ゲーム 素材");
        std::fs::create_dir(&base).unwrap();
        std::fs::create_dir_all(&leaf).unwrap();
        let names = shell_names(&leaf);
        std::fs::remove_dir(&leaf).unwrap();
        std::fs::remove_dir(leaf.parent().unwrap()).unwrap();
        std::fs::remove_dir(&base).unwrap();
        let names = names.unwrap();
        assert!(names.len() >= 5);
        assert_eq!(&names[names.len() - 2..], &["示例 目录", "ゲーム 素材"]);
        assert!(shell_names(&leaf).is_none());
        assert!(shell_names(&std::env::current_exe().unwrap()).is_none());
        assert!(shell_names(Path::new(".")).is_none());
    }
}

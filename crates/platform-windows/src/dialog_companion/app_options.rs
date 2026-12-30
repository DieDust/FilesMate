//! Only mirror native choices and a verified custom single-line text field.
//! Opaque widgets and commands stay in the original dialog. No code enters
//! the client process and no arbitrary button, path, or dialog ID is invoked.
use super::*;
mod text;
pub use text::{TextField, set_text};
use windows::Win32::UI::{
    Input::KeyboardAndMouse::IsWindowEnabled,
    WindowsAndMessaging::{BM_CLICK, BM_GETCHECK, GWL_STYLE},
};

const MAX_CHOICES: usize = 24;
const MAX_CHILDREN: usize = 600;
const DISCOVERY_BUDGET: Duration = Duration::from_millis(100);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    control: isize,
    parent: isize,
    radio_list: bool,
    style: u32,
    pub label: String,
    pub radio: bool,
    pub checked: bool,
    pub mixed: bool,
    pub enabled: bool,
}

impl Choice {
    /// This only packs adjacent controls for display. Legacy Win32 radio
    /// buttons can share space without assuming that they are exclusive.
    pub fn shares_row_with(&self, other: &Self) -> bool {
        (!self.radio && !other.radio)
            || (self.radio && other.radio && self.radio_list == other.radio_list
                && self.parent == other.parent)
    }
}

#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub struct Options {
    pub choices: Vec<Choice>,
    pub field: Option<TextField>,
    pub more: bool,
}

impl Options {
    /// Only collapse one verified Windows RadioButtonList. Adjacency, labels
    /// and the checked state alone cannot prove that two choices are exclusive.
    pub fn single_radio_list(&self) -> bool {
        let mut radios = self.choices.iter().filter(|c| c.radio);
        let Some(first) = radios.next() else { return false };
        first.radio_list && radios.clone().next().is_some()
            && radios.all(|c| c.radio_list && c.parent == first.parent)
            && self.choices.iter().filter(|c| c.radio && c.checked).count() <= 1
    }
}

struct Scan {
    owner: HWND,
    pid: u32,
    filename: HWND,
    fields: text::Candidates,
    below: i32,
    deadline: Instant,
    seen: usize,
    options: Options,
}

fn button_kind(style: u32) -> Option<bool> {
    // BS_CHECKBOX, BS_AUTOCHECKBOX, BS_3STATE, BS_AUTO3STATE,
    // BS_RADIOBUTTON, BS_AUTORADIOBUTTON. Never invoke push buttons.
    match style & 0xf {
        2 | 3 | 5 | 6 => Some(false),
        4 | 9 => Some(true),
        _ => None,
    }
}

fn label(input: &str) -> Option<String> {
    let mut name = String::new();
    let mut chars = input.trim().chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '&' {
            if chars.peek() != Some(&'&') {
                continue;
            }
            chars.next();
        }
        name.push(if ch.is_control() { ' ' } else { ch });
    }
    (!name.trim().is_empty() && name.chars().count() <= 160).then_some(name)
}

fn send(hwnd: HWND, message: u32, timeout: u32) -> Option<usize> {
    let mut value = 0;
    let ok = unsafe {
        SendMessageTimeoutW(
            hwnd,
            message,
            WPARAM(0),
            LPARAM(0),
            SMTO_BLOCK | SMTO_ABORTIFHUNG,
            timeout,
            Some(&mut value),
        )
    };
    (ok.0 != 0).then_some(value)
}

fn same_process(hwnd: HWND, pid: u32) -> bool {
    let mut actual = 0;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut actual)) };
    pid != 0 && pid == actual
}

fn enabled_up_to(mut hwnd: HWND, dialog: HWND) -> bool {
    for _ in 0..12 {
        if !unsafe { IsWindowEnabled(hwnd) }.as_bool() {
            return false;
        }
        if hwnd == dialog {
            return true;
        }
        let Ok(parent) = (unsafe { GetParent(hwnd) }) else {
            return false;
        };
        hwnd = parent;
    }
    false
}

fn inspect(hwnd: HWND, scan: &mut Scan) {
    if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
        return;
    }
    let class = window_class(hwnd);
    if !matches!(
        class.as_str(),
        "Button" | "Edit" | "ComboBox" | "ComboBoxEx32" | "SysLink" | "DirectUIHWND"
    ) {
        return;
    }
    let mut rect = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err()
        || rect.bottom <= rect.top
        || rect.right <= rect.left
        || !same_process(hwnd, scan.pid)
    {
        return;
    }
    let Ok(parent) = (unsafe { GetParent(hwnd) }) else {
        return;
    };
    let parent_name = window_class(parent);
    let radio_host = parent_name == "RadioButtonList"
        && unsafe { GetParent(parent) }.is_ok_and(|p| window_class(p) == "FloatNotifySink");
    let hosted = radio_host || parent_name == "FloatNotifySink";
    let direct = parent == scan.owner;
    if !hosted && !direct {
        return;
    }
    if rect.top < scan.below || (hosted && class == "Edit") {
        // IFileOpenDialog places its customization strip BETWEEN the shell
        // view and the filename, unlike Save As. Require the dialog's own
        // DirectUI > FloatNotifySink host here, never the shell item view,
        // search box, navigation controls or a third-party preview pane.
        if !hosted {
            return;
        }
        let sink = if radio_host {
            unsafe { GetParent(parent) }.ok()
        } else {
            Some(parent)
        };
        let Some(ui) = sink.and_then(|s| unsafe { GetParent(s) }.ok()) else {
            return;
        };
        if window_class(ui) != "DirectUIHWND"
            || !unsafe { GetParent(ui) }.is_ok_and(|p| window_class(p) == "DUIViewWndClassName")
        {
            return;
        }
    }
    if class == "Edit" {
        if hwnd != scan.filename && !radio_host {
            scan.fields.add(hwnd, parent, hosted, rect);
        }
        return;
    }
    if class != "Button" {
        // The ordinary filename and type selectors are handled by the picker.
        if !matches!(class.as_str(), "ComboBox" | "ComboBoxEx32")
            || !matches!(unsafe { GetDlgCtrlID(hwnd) }, 0 | 0x470 | 0x47c)
        {
            scan.options.more = true;
        }
        return;
    }
    let id = unsafe { GetDlgCtrlID(hwnd) };
    if matches!(id, 1 | 2 | 8 | 9 | 0x40e) {
        return;
    }
    let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32 & 0xf;
    let Some(radio) = button_kind(style) else {
        if style != 7 {
            scan.options.more = true;
        } // ignore group box frames
        return;
    };
    if scan.options.choices.len() >= MAX_CHOICES || (radio_host && !radio) {
        scan.options.more = true;
        return;
    }
    let Some(text) = control_text_timeout(hwnd).and_then(|s| label(&s)) else {
        scan.options.more = true;
        return;
    };
    let Some(state @ 0..=2) = send(hwnd, BM_GETCHECK, 40) else {
        scan.options.more = true;
        return;
    };
    scan.options.choices.push(Choice {
        control: hwnd.0 as isize,
        parent: parent.0 as isize,
        radio_list: radio_host,
        style,
        label: text,
        radio,
        checked: state == 1,
        mixed: state == 2,
        enabled: enabled_up_to(hwnd, scan.owner),
    });
}

unsafe extern "system" fn inspect_child(hwnd: HWND, data: LPARAM) -> BOOL {
    let scan = unsafe { &mut *(data.0 as *mut Scan) };
    scan.seen += 1;
    if scan.seen > MAX_CHILDREN || Instant::now() >= scan.deadline {
        scan.fields.reject();
        scan.options.more = true;
        return BOOL(0);
    }
    inspect(hwnd, scan);
    BOOL(1)
}

fn owns_dialog(raw: isize, pid: u32) -> bool {
    is_dialog_from_process(raw, pid)
        && !is_system_mode(raw)
        && window_class(HWND(raw as *mut _)) == "#32770"
        && dialog_access(pid).is_some()
        && cloaked_map().lock().is_ok_and(|map| map.contains_key(&raw))
}

/// Called on the background executor, never from a WinEvent callback or render.
pub fn read(raw: isize, pid: u32) -> Option<Options> {
    if !owns_dialog(raw, pid) {
        return None;
    }
    let owner = HWND(raw as *mut _);
    let Some(edit) = find_filename_edit(owner) else {
        return Some(Options::default());
    };
    let mut bounds = RECT::default();
    if unsafe { GetWindowRect(edit, &mut bounds) }.is_err() || bounds.bottom <= bounds.top {
        return Some(Options::default());
    }
    let mut scan = Scan {
        owner,
        pid,
        filename: edit,
        fields: text::Candidates::default(),
        below: bounds.bottom,
        deadline: Instant::now() + DISCOVERY_BUDGET,
        seen: 0,
        options: Options::default(),
    };
    unsafe {
        let _ = EnumChildWindows(
            Some(owner),
            Some(inspect_child),
            LPARAM((&mut scan as *mut Scan) as isize),
        );
    }
    scan.fields.finish(&mut scan.options, pid, owner);
    Some(scan.options)
}

fn confirmed(before: &Choice, after: &Choice) -> bool {
    before.control == after.control
        && before.parent == after.parent
        && before.style == after.style
        && before.label == after.label
        && if before.radio {
            after.checked
        } else {
            (before.checked, before.mixed) != (after.checked, after.mixed)
        }
}

/// Re-discover immediately before activation so a stale row cannot issue a
/// command to a recycled child HWND. Let the host execute all change handlers.
/// On a timeout or unexpected result never replay the click.
pub fn activate(raw: isize, pid: u32, expected: &Choice) -> Option<Options> {
    if !expected.enabled || (expected.radio && expected.checked) {
        return None;
    }
    // The shell may pause its UI thread while enumerating the first folder.
    // An incomplete scan can then omit the button the user just saw. Retry
    // observation only while the handle is missing. A changed button (even a
    // different check state on the same handle) invalidates the request.
    let mut retry = [35, 80].into_iter();
    loop {
        let current = read(raw, pid)?;
        match current
            .choices
            .iter()
            .find(|c| c.control == expected.control)
        {
            Some(button) if button == expected => break,
            Some(_) => return None,
            None => thread::sleep(Duration::from_millis(retry.next()?)),
        }
    }
    let child = HWND(expected.control as *mut _);
    if !same_process(child, pid)
        || root_hwnd(child).0 as isize != raw
        || !owns_dialog(raw, pid)
        || window_class(child) != "Button"
        || unsafe { GetWindowLongPtrW(child, GWL_STYLE) } as u32 & 0xf != expected.style
    {
        return None;
    }
    // Some hosts apply the choice on their next message-loop turn, including
    // when SendMessageTimeout returned before a slow handler finished. Poll
    // the state only. Sending the click twice would undo a checkbox selection.
    let _ = send(child, BM_CLICK, 350);
    let deadline = Instant::now() + Duration::from_millis(320);
    for delay in [0, 15, 35, 75, 125] {
        if Instant::now() >= deadline {
            break;
        }
        if delay != 0 {
            thread::sleep(Duration::from_millis(delay));
        }
        let after = read(raw, pid)?;
        if after
            .choices
            .iter()
            .any(|choice| confirmed(expected, choice))
        {
            return Some(after);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exclude_actions_and_owner_drawn_buttons() {
        for n in 0..=15 {
            assert_eq!(
                button_kind(0x50030000 | n).is_some(),
                matches!(n, 2 | 3 | 4 | 5 | 6 | 9)
            );
        }
    }
    #[test]
    fn normalize_mnemonics_without_translating_custom_labels() {
        assert_eq!(label(" &Save && keep  ").as_deref(), Some("Save & keep"));
        assert_eq!(label("参考の部品").as_deref(), Some("参考の部品"));
        assert!(label("&").is_none() && label(&"x".repeat(161)).is_none());
    }
    #[test]
    fn picker_groups_only_one_confirmed_native_radio_list() {
        let radio = |parent, checked| Choice {
            control: 41, parent, radio_list: true, style: 9, label: "Mode".into(),
            radio: true, checked, mixed: false, enabled: true,
        };
        let mut data = Options { choices: vec![radio(12, true), radio(12, false)], ..Options::default() };
        let check = Choice { radio: false, radio_list: false, ..radio(12, false) };
        assert!(check.shares_row_with(&check));
        assert!(!check.shares_row_with(&data.choices[0]));
        assert!(data.choices[0].shares_row_with(&data.choices[1]));
        assert!(data.single_radio_list());
        data.choices[1].checked = true;
        assert!(!data.single_radio_list());
        data.choices[1] = radio(13, false);
        assert!(!data.choices[0].shares_row_with(&data.choices[1]));
        assert!(!data.single_radio_list());
        data.choices[1] = radio(12, false);
        data.choices[0].radio_list = false;
        assert!(!data.choices[0].shares_row_with(&data.choices[1]));
        assert!(!data.single_radio_list());
        data.choices.pop();
        assert!(!data.single_radio_list());
    }

    #[test]
    fn legacy_save_options_pack_without_changing_radio_semantics() {
        let radio = Choice {
            control: 1, parent: 10, radio_list: false, style: 9, label: "Save".into(),
            radio: true, checked: false, mixed: false, enabled: true,
        };
        let mut options = Options { choices: vec![radio.clone(), radio.clone()], ..Options::default() };
        assert!(!options.single_radio_list());
        options.choices.extend([
            radio.clone(),
            Choice { radio: false, ..radio.clone() },
            Choice { enabled: false, ..radio.clone() },
            Choice { enabled: false, ..radio.clone() },
            Choice { parent: 11, ..radio },
        ]);
        let rows: Vec<_> = options.choices.chunk_by(Choice::shares_row_with).map(|r| r.len()).collect();
        assert_eq!(rows, [3, 1, 2, 1]);
        assert!(!options.single_radio_list());
    }

    #[test]
    fn a_click_needs_confirmation_from_the_same_control() {
        let a = Choice {
            control: 45,
            parent: 11,
            radio_list: false,
            style: 3,
            label: "Include".into(),
            radio: false,
            checked: false,
            mixed: false,
            enabled: true,
        };
        let mut b = a.clone();
        assert!(!confirmed(&a, &b));
        b.checked = true;
        assert!(confirmed(&a, &b));
        b.parent += 1;
        assert!(!confirmed(&a, &b));
        b.parent = a.parent;
        b.label = "Other".into();
        assert!(!confirmed(&a, &b));
        assert!(read(0, 0).is_none());
        assert!(activate(0, 0, &a).is_none());
    }
}

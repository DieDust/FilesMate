//! A single custom edit belongs to the host. Never derive a filename from it.
use super::*;
use windows::Win32::UI::{
    Controls::{EM_GETLIMITTEXT, EM_GETPASSWORDCHAR},
    WindowsAndMessaging::{
        ES_LOWERCASE, ES_MULTILINE, ES_NUMBER, ES_PASSWORD, ES_READONLY, ES_UPPERCASE,
    },
};

#[derive(Clone, PartialEq, Eq)]
pub struct TextField {
    control: isize,
    parent: isize,
    id: i32,
    style: u32,
    pub enabled: bool,
    pub limit: usize,
    pub value: String,
    /// Layout hint only. Buttons still have their own native identities.
    pub after_choice: Option<usize>,
}

impl std::fmt::Debug for TextField {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextField")
            .field("id", &self.id)
            .field("enabled", &self.enabled)
            .finish_non_exhaustive()
    }
}

impl TextField {
    pub fn same_control(&self, other: &Self) -> bool {
        self.control == other.control
            && self.parent == other.parent
            && self.id == other.id
            && self.style == other.style
    }
}

fn plain_edit(style: u32) -> bool {
    style
        & (ES_MULTILINE | ES_PASSWORD | ES_READONLY | ES_NUMBER | ES_UPPERCASE | ES_LOWERCASE)
            as u32
        == 0
}

fn valid_text(s: &str, limit: usize) -> bool {
    !s.contains(['\0', '\r', '\n']) && s.encode_utf16().count() <= limit
}

#[derive(Default)]
pub(super) enum Candidates {
    #[default]
    None,
    One {
        hwnd: HWND,
        parent: HWND,
        hosted: bool,
        rect: RECT,
    },
    Ambiguous,
}

impl Candidates {
    pub(super) fn reject(&mut self) {
        *self = Self::Ambiguous;
    }

    pub(super) fn add(&mut self, hwnd: HWND, parent: HWND, hosted: bool, rect: RECT) {
        if matches!(self, Self::None) {
            *self = Self::One {
                hwnd,
                parent,
                hosted,
                rect,
            };
        } else {
            self.reject();
        }
    }

    pub(super) fn finish(self, options: &mut Options, pid: u32, owner: HWND) {
        if matches!(self, Self::None) {
            return;
        }
        options.field = self.inspect(&options.choices, pid, owner);
        options.more |= options.field.is_none();
    }

    fn inspect(self, choices: &[Choice], pid: u32, owner: HWND) -> Option<TextField> {
        let Self::One {
            hwnd,
            parent,
            hosted,
            rect,
        } = self
        else {
            return None;
        };
        let id = unsafe { GetDlgCtrlID(hwnd) };
        let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32 & 0xffff;
        if !plain_edit(style)
            || !same_process(parent, pid)
            || !same_process(hwnd, pid)
            || root_hwnd(hwnd) != owner
            || window_class(hwnd) != "Edit"
            || unsafe { GetParent(hwnd) }.ok()? != parent
        {
            return None;
        }
        let after_choice = adjacent_pair(choices, rect, parent, hosted);
        // IFileDialogCustomize::AddEditBox lives directly inside a FloatNotifySink.
        // A legacy direct child needs both a custom ID and an adjacent pair.
        if hosted {
            if id != 0 {
                return None;
            }
        } else if id <= 0 || matches!(id, 1 | 2 | 1001 | 0x400..=0x4ff) || after_choice.is_none() {
            return None;
        }
        if send(hwnd, EM_GETPASSWORDCHAR, 40)? != 0 {
            return None;
        }
        let limit = send(hwnd, EM_GETLIMITTEXT, 40)?.min(4096);
        if limit == 0 {
            return None;
        }
        let value = control_text_timeout(hwnd)?;
        if !valid_text(&value, limit) {
            return None;
        }
        Some(TextField {
            control: hwnd.0 as isize,
            parent: parent.0 as isize,
            id,
            style,
            enabled: enabled_up_to(hwnd, owner),
            limit,
            value,
            after_choice,
        })
    }
}

fn adjacent_pair(choices: &[Choice], field: RECT, parent: HWND, hosted: bool) -> Option<usize> {
    let mut offset = 0;
    let mut result = None;
    for group in choices.chunk_by(Choice::shares_row_with) {
        offset += group.len();
        let [a, b] = group else { continue };
        if !a.radio || a.radio_list != hosted || (!hosted && a.parent != parent.0 as isize) {
            continue;
        }
        let mut first = RECT::default();
        let mut last = RECT::default();
        unsafe {
            GetWindowRect(HWND(a.control as *mut _), &mut first).ok()?;
            GetWindowRect(HWND(b.control as *mut _), &mut last).ok()?;
        }
        let aligned = field.top < last.bottom.max(first.bottom)
            && field.bottom > first.top.min(last.top)
            && (field.left >= first.right.max(last.right)
                || field.right <= first.left.min(last.left));
        if aligned {
            if result.is_some() {
                return None;
            }
            result = Some(offset - 1);
        }
    }
    result
}

// During the shell's first enumeration the UI thread may not answer every
// probe in a scan. Retry only a missing observation, never a different field,
// value, or a sent message.
fn observe(raw: isize, pid: u32, expected: &TextField) -> Option<Options> {
    for delay in [0, 35, 85] {
        if delay != 0 {
            thread::sleep(Duration::from_millis(delay));
        }
        let data = read(raw, pid)?;
        if let Some(field) = data.field.as_ref() {
            return expected.same_control(field).then_some(data);
        }
    }
    None
}

/// Compare the original snapshot immediately before writing. A stale value,
/// a reused handle or a timed out change must not be replayed into a new field.
pub fn set_text(raw: isize, pid: u32, expected: &TextField, value: &str) -> Option<Options> {
    if !expected.enabled || !valid_text(value, expected.limit) {
        return None;
    }
    let before = observe(raw, pid, expected)?;
    let current = before.field.as_ref()?;
    if !current.enabled || current.limit != expected.limit || current.value != expected.value {
        return None;
    }
    if value == expected.value {
        return Some(before);
    }
    let child = HWND(expected.control as *mut _);
    let wide: Vec<u16> = value.encode_utf16().chain(Some(0)).collect();
    if !owns_dialog(raw, pid)
        || !same_process(child, pid)
        || root_hwnd(child).0 as isize != raw
        || window_class(child) != "Edit"
        || !enabled_up_to(child, HWND(raw as *mut _))
        || unsafe { GetParent(child) }.ok()?.0 as isize != expected.parent
        || unsafe { GetDlgCtrlID(child) } != expected.id
        || unsafe { GetWindowLongPtrW(child, GWL_STYLE) } as u32 & 0xffff != expected.style
        || send(child, EM_GETPASSWORDCHAR, 120)? != 0
    {
        return None;
    }
    let mut result = 0;
    let sent = unsafe {
        SendMessageTimeoutW(
            child,
            WM_SETTEXT,
            WPARAM(0),
            LPARAM(wide.as_ptr() as isize),
            SMTO_BLOCK | SMTO_ABORTIFHUNG,
            350,
            Some(&mut result),
        )
    };
    if sent.0 != 0 && result == 0 {
        return None;
    }
    let after = observe(raw, pid, expected)?;
    let actual = after.field.as_ref()?;
    (actual.value == value).then_some(after)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_sensitive_or_transformed_edits() {
        for style in [
            ES_MULTILINE,
            ES_PASSWORD,
            ES_NUMBER,
            ES_READONLY,
            ES_LOWERCASE,
            ES_UPPERCASE,
        ] {
            assert!(!plain_edit(0x50030080 | style as u32));
        }
        assert!(plain_edit(0x50030080));
        assert!(valid_text("", 1));
        assert!(valid_text("版本🟦", 4));
        assert!(!valid_text("版本🟦", 3));
        for s in ["x\0secret", "a\nb", "a\rb"] {
            assert!(!valid_text(s, 10));
        }
    }
}

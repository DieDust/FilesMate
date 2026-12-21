//! Resolve Explorer's registered system locations before interpreting filesystem paths.
use crate::shell_commands::features;
use std::{mem::size_of, path::PathBuf};
use windows::{
    Win32::{
        Foundation::{ERROR_NO_MORE_ITEMS, ERROR_SUCCESS},
        System::Registry::{
            HKEY, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY, RRF_RT_REG_DWORD,
            RRF_RT_REG_SZ, RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW,
        },
    },
    core::{GUID, PCWSTR, PWSTR, w},
};

const COMPUTER: &str = "::{20D04FE0-3AEA-1069-A2D8-08002B30309D}";
const NETWORK: &str = "::{F02C1A0D-BE21-4350-88B0-7367FC96EF3C}";
const CONTROL_PANEL: &str = "::{26EE0668-A00A-44D7-9371-BEB064C98683}";
const CONTROL_PANEL_ROOT: &str = r"::{26EE0668-A00A-44D7-9371-BEB064C98683}\0";
const SYSTEM: &str = "::{BB06C0E4-D293-4F75-8A90-CB05B6477EEE}";
const SYSTEM_CATEGORY: &str = r"::{26EE0668-A00A-44D7-9371-BEB064C98683}\5";

#[derive(Debug, PartialEq, Eq)]
pub enum Target {
    Home,
    SystemAbout,
    Directory(PathBuf),
    Explorer(ExplorerLocation),
}

pub fn open_system_about() -> Result<(), isize> {
    // Launch the fixed Settings page directly. Opening the folder verb again
    // would dispatch back to the registered default file manager.
    super::native::open_settings_page("ms-settings:about")
}

#[derive(Debug, PartialEq, Eq)]
pub struct ExplorerLocation(String);
impl ExplorerLocation {
    pub fn open(self) -> Result<(), String> {
        features::launch::open_registered_namespace(&self.0)
    }
}

pub fn input_name(input: &str) -> Option<&str> {
    if input.starts_with("::") {
        return Some(input);
    }
    let (prefix, name) = input.split_once(':')?;
    prefix.eq_ignore_ascii_case("shell").then_some(name)
}

pub fn resolve(name: &str) -> Result<Target, String> {
    if let Some(target) = standard_alias(name) {
        return Ok(target);
    }
    let parsing_name = name.starts_with("::");
    if parsing_name && !safe_parsing_name(name) {
        return Err("Windows 系统位置格式无效。".into());
    }
    if name.is_empty() || name.len() > 512 || name.chars().any(char::is_control) {
        return Err("Windows 系统位置格式无效。".into());
    }
    registered_location(name, parsing_name)
        .unwrap_or_else(|| Err("Windows 未登记该系统位置。".into()))
}

fn standard_alias(name: &str) -> Option<Target> {
    if name.eq_ignore_ascii_case(COMPUTER) {
        return Some(Target::Home);
    }
    // This PC > Properties uses Microsoft.System under category 5 (or 0 in
    // All Control Panel Items). No other child of that category is admitted.
    if name.eq_ignore_ascii_case(SYSTEM) || name.rsplit_once('\\').is_some_and(|(parent, child)| {
        (parent.eq_ignore_ascii_case(SYSTEM_CATEGORY) || parent.eq_ignore_ascii_case(CONTROL_PANEL_ROOT))
            && child.eq_ignore_ascii_case(SYSTEM)
    }) {
        return Some(Target::SystemAbout);
    }
    let normalized = name.to_ascii_lowercase();
    let location = match normalized.as_str() {
        "mycomputerfolder" | "homefolder" | "quickaccessfolder"
        | "::{f874310e-b6b7-47dc-bc84-b9e6b38f5903}"
        | "::{679f85cb-0220-4080-b29b-5540cc05aab6}" => return Some(Target::Home),
        "networkplacesfolder" | "::{208d2c60-3aea-1069-a2d7-08002b30309d}"
        | "::{f02c1a0d-be21-4350-88b0-7367fc96ef3c}" => NETWORK,
        "controlpanelfolder" | "::{26ee0668-a00a-44d7-9371-beb064c98683}"
        | r"::{26ee0668-a00a-44d7-9371-beb064c98683}\0"
        | "::{5399e694-6ce5-4d6c-8fce-1d8870fdcba0}" => CONTROL_PANEL_ROOT,
        "::{21ec2020-3aea-1069-a2dd-08002b30309d}" => "::{21EC2020-3AEA-1069-A2DD-08002B30309D}",
        _ => return None,
    };
    Some(Target::Explorer(ExplorerLocation(location.into())))
}

fn braced_id(name: &str) -> Option<GUID> {
    let guid = name.strip_prefix('{')?.strip_suffix('}')?;
    GUID::try_from(guid).ok()
}

fn safe_parsing_name(name: &str) -> bool {
    if name.len() > 512 {
        return false;
    }
    let mut parts = name.split('\\');
    let Some(root) = parts.next() else { return false; };
    if root.strip_prefix("::").and_then(braced_id).is_none() {
        return false;
    }
    parts.enumerate().all(|(i, part)| {
        (i == 0 && part == "0" && root.eq_ignore_ascii_case(CONTROL_PANEL))
            || braced_id(part.strip_prefix("::").unwrap_or(part)).is_some()
    })
}

struct RegistryKey(HKEY);
impl Drop for RegistryKey {
    fn drop(&mut self) {
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

fn registered_location(name: &str, parsing_name: bool) -> Option<Result<Target, String>> {
    let mut key = HKEY::default();
    let result = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            w!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\FolderDescriptions"),
            None, KEY_READ | KEY_WOW64_64KEY, &mut key,
        )
    };
    if result != ERROR_SUCCESS {
        return None;
    }
    let key = RegistryKey(key);
    for index in 0..1024 {
        let mut child = [0u16; 64];
        let mut len = child.len() as u32;
        let result = unsafe {
            RegEnumKeyExW(key.0, index, Some(PWSTR(child.as_mut_ptr())), &mut len, None, None, None, None)
        };
        if result == ERROR_NO_MORE_ITEMS { break; }
        if result != ERROR_SUCCESS { continue; }
        let child_name = PCWSTR(child.as_ptr());
        let field = if parsing_name { w!("ParsingName") } else { w!("Name") };
        let Some(registered) = read_text(&key, child_name, field) else { continue; };
        if !registered.eq_ignore_ascii_case(name) { continue; }

        let mut category = 0u32;
        let mut bytes = size_of::<u32>() as u32;
        let read = unsafe {
            RegGetValueW(key.0, child_name, w!("Category"), RRF_RT_REG_DWORD, None,
                Some((&mut category as *mut u32).cast()), Some(&mut bytes))
        };
        if read != ERROR_SUCCESS { continue; }
        match category {
            1 => {
                let location = if parsing_name { Some(registered) } else { read_text(&key, child_name, w!("ParsingName")) };
                let Some(location) = location.filter(|location| safe_parsing_name(location)) else { continue; };
                return Some(Ok(Target::Explorer(ExplorerLocation(location))));
            }
            2..=4 => {
                let id = String::from_utf16(&child[..len as usize]).ok().as_deref().and_then(braced_id);
                if let Some(id) = id {
                    return Some(features::known_folder(&id).map(Target::Directory));
                }
            }
            _ => (),
        }
    }
    None
}

fn read_text(key: &RegistryKey, child: PCWSTR, field: PCWSTR) -> Option<String> {
    let mut value = [0u16; 512];
    let mut bytes = size_of::<[u16; 512]>() as u32;
    let result = unsafe {
        RegGetValueW(key.0, child, field, RRF_RT_REG_SZ, None,
            Some(value.as_mut_ptr().cast()), Some(&mut bytes))
    };
    if result != ERROR_SUCCESS || bytes % 2 != 0 { return None; }
    let text = value.get(..bytes as usize / 2)?.strip_suffix(&[0])?;
    String::from_utf16(text).ok().filter(|text| !text.contains('\0'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_modern_and_legacy_shell_roots() {
        assert_eq!(resolve(input_name(&format!("Shell:{COMPUTER}")).unwrap()), Ok(Target::Home));
        assert_eq!(resolve("::{208D2C60-3AEA-1069-A2D7-08002B30309D}"),
            Ok(Target::Explorer(ExplorerLocation(NETWORK.into()))));
        assert_eq!(resolve(CONTROL_PANEL_ROOT),
            Ok(Target::Explorer(ExplorerLocation(CONTROL_PANEL_ROOT.into()))));
        assert_eq!(input_name(r"\\server\share"), None);
        assert_eq!(input_name(r"C:\Documents"), None);
    }

    #[test]
    fn this_pc_properties_routes_only_the_system_applet_to_about() {
        for name in [SYSTEM.to_owned(), format!(r"{SYSTEM_CATEGORY}\{SYSTEM}"), format!(r"{CONTROL_PANEL_ROOT}\{SYSTEM}")] {
            for arg in [name.clone(), format!("ShElL:{}", name.to_ascii_lowercase())] {
                assert_eq!(resolve(input_name(&arg).unwrap()), Ok(Target::SystemAbout));
            }
        }
        for name in [
            SYSTEM_CATEGORY.to_owned(), format!(r"{SYSTEM_CATEGORY}\{COMPUTER}"),
            format!(r"{CONTROL_PANEL}\6\{SYSTEM}"), format!(r"{COMPUTER}\5\{SYSTEM}"),
            format!(r"{SYSTEM_CATEGORY}\{SYSTEM}\child"), format!(r"{SYSTEM_CATEGORY}\{SYSTEM},extra"),
            format!("{SYSTEM}\r\n"), format!(r#"{SYSTEM}" /select,C:\"#),
        ] {
            assert!(resolve(&name).is_err(), "{name}");
        }
        assert_eq!(input_name("ms-settings:about"), None);
    }

    #[test]
    fn any_forwarded_namespace_has_a_bounded_explorer_argument() {
        assert!(safe_parsing_name(CONTROL_PANEL_ROOT));
        assert!(safe_parsing_name(&format!(r"{CONTROL_PANEL_ROOT}\{COMPUTER}")));
        for suffix in [r"\0", r"\child", r"\*", r#"" /select,C:\"#, ",other", "\r\n"] {
            assert!(!safe_parsing_name(&format!("{COMPUTER}{suffix}")));
        }
        assert!(resolve("::{63360000-0000-0000-0000-000000000000}").is_err());
    }
}

//! Only KEY_QUERY_VALUE / KEY_ENUMERATE_SUB_KEYS; no COM or registry write imports.
use super::{Children, MAX_CHILDREN, Registry, Value};
use std::ffi::c_void;
type HKey = *mut c_void;
const HKCR: HKey = -2147483648isize as HKey;
const ERROR_FILE_NOT_FOUND: i32 = 2;
const ERROR_PATH_NOT_FOUND: i32 = 3;
const ERROR_MORE_DATA: i32 = 234;
const ERROR_NO_MORE_ITEMS: i32 = 259;
const READ_ACCESS: u32 = 0x0001 | 0x0008;
const MAX_VALUE_BYTES: usize = 8192;
#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegOpenKeyExW(
        key: HKey,
        subkey: *const u16,
        options: u32,
        access: u32,
        out: *mut HKey,
    ) -> i32;
    fn RegCloseKey(key: HKey) -> i32;
    fn RegEnumKeyExW(
        key: HKey,
        index: u32,
        name: *mut u16,
        name_len: *mut u32,
        reserved: *mut u32,
        class: *mut u16,
        class_len: *mut u32,
        last_write: *mut c_void,
    ) -> i32;
    fn RegQueryValueExW(
        key: HKey,
        name: *const u16,
        reserved: *mut u32,
        kind: *mut u32,
        data: *mut u8,
        bytes: *mut u32,
    ) -> i32;
}
struct Key(HKey);
impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            RegCloseKey(self.0);
        }
    }
}
fn wide(value: &str) -> Result<Vec<u16>, String> {
    if value.contains('\0') || value.len() > 2048 {
        return Err("Invalid registry key/value name".into());
    }
    Ok(value.encode_utf16().chain(Some(0)).collect())
}
fn open(path: &str) -> Result<Option<Key>, String> {
    let path = wide(path)?;
    let mut out = std::ptr::null_mut();
    let status = unsafe { RegOpenKeyExW(HKCR, path.as_ptr(), 0, READ_ACCESS, &mut out) };
    match status {
        0 => Ok(Some(Key(out))),
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(None),
        other => Err(format!("Registry open failed ({other})")),
    }
}
pub(super) struct Native;
impl Registry for Native {
    fn children(&self, path: &str) -> Result<Children, String> {
        let Some(key) = open(path)? else {
            return Ok(Children::default());
        };
        let mut out = Children::default();
        // One extra probe distinguishes exact-limit completion from truncation.
        for index in 0..=MAX_CHILDREN {
            let mut name = [0u16; 256];
            let mut count = name.len() as u32;
            let status = unsafe {
                RegEnumKeyExW(
                    key.0,
                    index as u32,
                    name.as_mut_ptr(),
                    &mut count,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            if status == ERROR_NO_MORE_ITEMS {
                return Ok(out);
            }
            if index == MAX_CHILDREN || status == ERROR_MORE_DATA {
                out.truncated = true;
                return Ok(out);
            }
            if status != 0 {
                return Err(format!("Registry enumeration failed ({status})"));
            }
            if count as usize > name.len() {
                return Err("Registry name length exceeded buffer".into());
            }
            out.names.push(
                String::from_utf16(&name[..count as usize])
                    .map_err(|_| "Registry name is not valid Unicode")?,
            );
        }
        Ok(out)
    }
    fn value(&self, path: &str, name: &str) -> Result<Option<Value>, String> {
        let Some(key) = open(path)? else {
            return Ok(None);
        };
        let name = wide(name)?;
        let mut kind = 0;
        let mut bytes = 0;
        let status = unsafe {
            RegQueryValueExW(
                key.0,
                name.as_ptr(),
                std::ptr::null_mut(),
                &mut kind,
                std::ptr::null_mut(),
                &mut bytes,
            )
        };
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if status != 0 && status != ERROR_MORE_DATA {
            return Err(format!("Registry value query failed ({status})"));
        }
        // Presence of flags never requires reading arbitrary binary data.
        if kind != 1 && kind != 2 {
            return Ok(Some(Value::Other));
        }
        if bytes as usize > MAX_VALUE_BYTES || bytes % 2 != 0 {
            return Err("Registry string exceeds budget or is malformed".into());
        }
        let mut data = vec![0u16; bytes as usize / 2 + 1];
        let capacity = data.len() * 2;
        bytes = capacity as u32;
        let status = unsafe {
            RegQueryValueExW(
                key.0,
                name.as_ptr(),
                std::ptr::null_mut(),
                &mut kind,
                data.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        if status != 0 {
            return Err(format!("Registry value changed or read failed ({status})"));
        }
        if !matches!(kind, 1 | 2)
            || bytes as usize > capacity
            || bytes as usize > MAX_VALUE_BYTES
            || bytes % 2 != 0
        {
            return Err("Registry value changed type or length".into());
        }
        let data = &data[..bytes as usize / 2];
        let end = data.iter().position(|c| *c == 0).unwrap_or(data.len());
        // REG_EXPAND_SZ and indirect MUI strings are retained literally, never expanded/loaded.
        Ok(Some(Value::Text(
            String::from_utf16(&data[..end]).map_err(|_| "Registry string is not valid Unicode")?,
        )))
    }
}

//! Versioned native evidence carried by the existing opaque failure-string field.
//! The cache/wire container stays backward compatible; classification uses values
//! captured from io::Error, never a localized message or a truncated path prefix.
use std::{io, path::{Path, PathBuf}};
use serde_json::{Value, json};

const SCHEMA: &str = "filesmate.native-read-failure.v1";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeReadFailure {
    pub phase: String,
    pub path: PathBuf,
    pub io_kind: String,
    pub raw_os_error: Option<i32>,
    pub message: String,
    pub source: Option<String>,
}
impl NativeReadFailure {
    pub fn from_io(phase: &str, path: &Path, error: &io::Error) -> Self {
        Self { phase: phase.into(), path: path.into(), io_kind: format!("{:?}", error.kind()),
            raw_os_error: error.raw_os_error(), message: error.to_string(),
            source: error.get_ref().map(ToString::to_string) }
    }
    pub fn encode(&self) -> String {
        #[cfg(windows)]
        let units = { use std::os::windows::ffi::OsStrExt;
            self.path.as_os_str().encode_wide().collect::<Vec<_>>() };
        #[cfg(not(windows))]
        let units = self.path.to_string_lossy().encode_utf16().collect::<Vec<_>>();
        json!({"schema":SCHEMA,"origin":"io","phase":self.phase,
            "path":{"display":self.path.to_string_lossy(),"utf16":units},
            "io_kind":self.io_kind,"raw_os_error":self.raw_os_error,
            "message":self.message,"source":self.source}).to_string()
    }
    pub fn decode(record: &str) -> Option<Self> {
        let value: Value = serde_json::from_str(record).ok()?;
        if value.get("schema")?.as_str()? != SCHEMA || value.get("origin")?.as_str()? != "io" { return None; }
        let units: Vec<u16> = value.get("path")?.get("utf16")?.as_array()?.iter()
            .map(|x| u16::try_from(x.as_u64()?).ok()).collect::<Option<_>>()?;
        #[cfg(windows)]
        let path = { use std::os::windows::ffi::OsStringExt;
            PathBuf::from(std::ffi::OsString::from_wide(&units)) };
        #[cfg(not(windows))]
        let path = PathBuf::from(String::from_utf16(&units).ok()?);
        let raw_os_error = match value.get("raw_os_error")? {
            Value::Null => None,
            number => Some(i32::try_from(number.as_i64()?).ok()?),
        };
        let source = match value.get("source")? { Value::Null => None, text => Some(text.as_str()?.to_owned()) };
        Some(Self { phase: value.get("phase")?.as_str()?.to_owned(), path,
            io_kind: value.get("io_kind")?.as_str()?.to_owned(), raw_os_error,
            message: value.get("message")?.as_str()?.to_owned(), source })
    }
    /// Human readable copy; the original record and exact path are never modified.
    pub fn full_text(&self) -> String {
        let mut text = format!("{} [io_kind={}; raw_os_error={:?}]\n{}\n{}",
            self.phase, self.io_kind, self.raw_os_error, self.path.display(), self.message);
        if let Some(source) = &self.source { if source != &self.message { text.push_str(&format!("\nsource: {source}")); } }
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn native_fields_and_full_path_survive_json_without_message_inference() {
        for code in [5, 32, 3, 12345] {
            for path in [PathBuf::from("E:/owned/item"), PathBuf::from(format!("E:/owned/{}", "long-中文/".repeat(80)))] {
                let failure = NativeReadFailure::from_io("metadata.resolve", &path, &io::Error::from_raw_os_error(code));
                let restored = NativeReadFailure::decode(&failure.encode()).unwrap();
                assert_eq!(failure, restored); assert_eq!(restored.path, path);
                assert_eq!(restored.raw_os_error, Some(code));
            }
        }
        let error = io::Error::new(io::ErrorKind::PermissionDenied, "access denied (os error 5) model");
        let failure = NativeReadFailure::from_io("metadata.resolve", Path::new("E:/owned/item"), &error);
        assert_eq!(NativeReadFailure::decode(&failure.encode()).unwrap().raw_os_error, None);
    }
    #[test] fn truncated_or_unversioned_text_is_not_structured_evidence() {
        let f = NativeReadFailure::from_io("metadata.resolve", Path::new(&format!("E:/{}", "long/".repeat(100))), &io::Error::from_raw_os_error(5));
        let stored = f.encode(); assert!(stored.len() > 240);
        assert!(NativeReadFailure::decode(&stored.chars().take(240).collect::<String>()).is_none());
        assert!(NativeReadFailure::decode("access denied (os error 5)").is_none());
        assert!(NativeReadFailure::decode("{\"raw_os_error\":5}").is_none());
    }
    #[cfg(windows)]
    #[test] fn exact_utf16_identity_is_independent_of_lossy_display() {
        use std::os::windows::ffi::OsStringExt;
        let path = PathBuf::from(std::ffi::OsString::from_wide(&[69,58,92,0xd800,46,116,120,116]));
        let f = NativeReadFailure::from_io("metadata.resolve", &path, &io::Error::from_raw_os_error(5));
        assert_eq!(NativeReadFailure::decode(&f.encode()).unwrap().path, path);
    }
}

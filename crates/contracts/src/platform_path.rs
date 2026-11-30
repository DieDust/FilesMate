//! Preserve non-Unicode Windows paths in contracts; ordinary paths keep the existing string shape.
use serde::{Deserialize, Deserializer, Serializer, ser::SerializeMap};
use std::path::PathBuf;
#[derive(Deserialize)]
#[serde(untagged)]
enum Value {
    Text(String),
    Wide { utf16: Vec<u16> },
}
pub fn serialize<S: Serializer>(path: &PathBuf, s: S) -> Result<S::Ok, S::Error> {
    if let Some(text) = path.to_str() {
        return s.serialize_str(text);
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let units = path.as_os_str().encode_wide().collect::<Vec<_>>();
        let mut map = s.serialize_map(Some(1))?;
        map.serialize_entry("utf16", &units)?;
        map.end()
    }
    #[cfg(not(windows))]
    {
        Err(serde::ser::Error::custom(
            "non-Unicode path unsupported by this platform",
        ))
    }
}
pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<PathBuf, D::Error> {
    match Value::deserialize(d)? {
        Value::Text(text) => Ok(text.into()),
        Value::Wide { utf16 } => {
            if utf16.len() > 32768 {
                return Err(serde::de::Error::custom("path length limit"));
            }
            #[cfg(windows)]
            {
                use std::{ffi::OsString, os::windows::ffi::OsStringExt};
                Ok(OsString::from_wide(&utf16).into())
            }
            #[cfg(not(windows))]
            {
                let _ = utf16;
                Err(serde::de::Error::custom("UTF16 path requires Windows"))
            }
        }
    }
}
pub mod optional {
    use super::*;
    pub fn serialize<S: Serializer>(path: &Option<PathBuf>, s: S) -> Result<S::Ok, S::Error> {
        match path {
            None => s.serialize_none(),
            Some(p) => super::serialize(p, s),
        }
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<PathBuf>, D::Error> {
        let value = Option::<serde_json::Value>::deserialize(d)?;
        value
            .map(|v| super::deserialize(v).map_err(serde::de::Error::custom))
            .transpose()
    }
}

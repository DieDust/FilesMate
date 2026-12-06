//! Quick Preview dimensions shared by format in the existing settings store.
use super::size_memory::{Record, Size};
use fm_contracts::LocatedFile;
use fm_settings::Preferences;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

const FORMATS: &str = "preview_window_sizes_by_format_v1";
const FILES: &str = "preview_window_sizes_v2";

fn file_key(file: &LocatedFile) -> String {
    let mut hash = Sha256::new();
    hash.update(file.id.volume.to_le_bytes());
    hash.update(file.id.object.to_le_bytes());
    hash.update(fm_contracts::path_key(&file.path));
    format!("{:x}", hash.finalize())
}

fn storage_key(file: &LocatedFile, directory: bool) -> (&'static str, String) {
    let extension = (!directory).then(|| file.path.extension()).flatten()
        .and_then(|extension| extension.to_str())
        .filter(|extension| !extension.is_empty() && extension.len() <= 63
            && extension.bytes().all(|byte| byte.is_ascii_alphanumeric()))
        .map(str::to_ascii_lowercase);
    match extension {
        Some(extension) if matches!(extension.as_str(), "md" | "mdown") => (FORMATS, "markdown".into()),
        Some(extension) => (FORMATS, extension),
        None => (FILES, file_key(file)),
    }
}

fn read_record(preferences: &Preferences, group: &str, key: &str) -> Option<Record> {
    let value = preferences.extensions.get(group)?.get(key)?;
    let schema = u32::try_from(value.get("schema")?.as_u64()?).ok()?;
    let record = Record {
        schema,
        size: Size {
            width: value.get("width_dip")?.as_f64()? as f32,
            height: value.get("height_dip")?.as_f64()? as f32,
        },
    };
    record.valid().then_some(record)
}

pub(crate) fn read(preferences: &Preferences, file: &LocatedFile, directory: bool) -> Option<Record> {
    let (group, key) = storage_key(file, directory);
    read_record(preferences, group, &key)
}

/// A valid old file size can seed the format on its first successful lookup.
pub(crate) fn resolve(
    preferences: &Preferences, file: &LocatedFile, directory: bool,
) -> Option<(Record, bool)> {
    let (group, key) = storage_key(file, directory);
    read_record(preferences, group, &key).map(|record| (record, false)).or_else(|| {
        (group == FORMATS).then(|| read_record(preferences, FILES, &file_key(file))).flatten()
            .map(|record| (record, true))
    })
}

pub(crate) fn put(
    preferences: &mut Preferences, file: &LocatedFile, directory: bool, record: Record,
) -> Result<(), String> {
    if !record.valid() {
        return Err("Invalid preview window dimensions".into());
    }
    let (group, key) = storage_key(file, directory);
    let records = preferences.extensions.entry(group.into()).or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut().ok_or("Invalid stored preview dimensions")?;
    records.insert(key, serde_json::json!({
        "schema": record.schema, "width_dip": record.size.width, "height_dip": record.size.height,
    }));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use fm_contracts::FileId;

    fn file(object: u64, path: &str) -> LocatedFile {
        LocatedFile { id: FileId { volume: 1, object }, path: path.into() }
    }

    #[test]
    fn legacy_global_size_is_unattributed() {
        let mut preferences = Preferences::default();
        preferences.extensions.insert("preview_window_size_v1".into(),
            serde_json::json!({"schema": 1, "width_dip": 1100, "height_dip": 780}));
        assert_eq!(resolve(&preferences, &file(1, "clip.wav"), false), None);
    }

    #[test]
    fn each_format_restores_its_own_valid_size_after_serialization() {
        let mut preferences = Preferences::default();
        let originals = [
            (file(1, "a/notes.pdf"), Record { schema: 1, size: Size { width: 1100., height: 780. } }),
            (file(2, "b/notes.md"), Record { schema: 1, size: Size { width: 760., height: 570. } }),
        ];
        preferences.extensions.insert("other_future_key".into(), serde_json::json!({"keep": true}));
        for (file, record) in &originals {
            put(&mut preferences, file, false, *record).unwrap();
        }
        let decoded = serde_json::from_slice::<Preferences>(&serde_json::to_vec(&preferences).unwrap()).unwrap();
        decoded.validate().unwrap();
        assert_eq!(resolve(&decoded, &file(3, "c/other.PDF"), false), Some((originals[0].1, false)));
        assert_eq!(resolve(&decoded, &file(4, "d/other.Markdown"), false), Some((originals[1].1, false)));
        assert!(resolve(&decoded, &file(5, "clip.wav"), false).is_none());
        assert!(resolve(&decoded, &file(6, "folder.pdf"), true).is_none());
        assert_eq!(decoded.extensions["other_future_key"], preferences.extensions["other_future_key"]);
    }

    #[test]
    fn first_valid_legacy_file_record_seeds_the_format_without_erasing_other_records() {
        let first = file(1, "a.pdf");
        let second = file(2, "b.PDF");
        let legacy = serde_json::json!({
            (file_key(&first)): {"schema": 1, "width_dip": 1100, "height_dip": 780},
            (file_key(&second)): {"schema": 1, "width_dip": 760, "height_dip": 570},
        });
        let mut preferences = Preferences::default();
        preferences.extensions.insert(FILES.into(), legacy.clone());
        assert!(resolve(&preferences, &file(3, "unvisited.pdf"), false).is_none());
        let (record, adopt) = resolve(&preferences, &first, false).unwrap();
        assert!(adopt);
        assert_eq!(record.size, Size { width: 1100., height: 780. });
        put(&mut preferences, &first, false, record).unwrap();
        assert_eq!(resolve(&preferences, &second, false), Some((record, false)));
        assert_eq!(resolve(&preferences, &file(3, "unvisited.pdf"), false), Some((record, false)));
        let resized = Record { schema: 1, size: Size { width: 1200., height: 900. } };
        put(&mut preferences, &second, false, resized).unwrap();
        assert_eq!(resolve(&preferences, &first, false), Some((resized, false)));
        assert_eq!(preferences.extensions[FILES], legacy);
    }
}

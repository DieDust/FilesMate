//! Per-file preview dimensions stored by the existing settings writer.
use super::size_memory::{Record, Size};
use fm_contracts::LocatedFile;
use fm_settings::Preferences;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

const KEY: &str = "preview_window_sizes_v2";

fn key(file: &LocatedFile) -> String {
    let mut hash = Sha256::new();
    hash.update(file.id.volume.to_le_bytes());
    hash.update(file.id.object.to_le_bytes());
    hash.update(fm_contracts::path_key(&file.path));
    format!("{:x}", hash.finalize())
}

pub(crate) fn read(preferences: &Preferences, file: &LocatedFile) -> Option<Record> {
    let value = preferences.extensions.get(KEY)?.get(key(file))?;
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

pub(crate) fn put(preferences: &mut Preferences, file: &LocatedFile, record: Record) -> Result<(), String> {
    if !record.valid() {
        return Err("Invalid preview window dimensions".into());
    }
    let records = preferences.extensions.entry(KEY.into()).or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut().ok_or("Invalid per-file preview dimensions")?;
    records.insert(key(file), serde_json::json!({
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
        assert_eq!(read(&preferences, &file(1, "clip.wav")), None);
    }

    #[test]
    fn each_file_restores_its_own_valid_size_after_serialization() {
        let mut preferences = Preferences::default();
        let originals = [
            (file(1, "a/notes.pdf"), Record { schema: 1, size: Size { width: 1100., height: 780. } }),
            (file(2, "b/notes.pdf"), Record { schema: 1, size: Size { width: 760., height: 570. } }),
        ];
        preferences.extensions.insert("other_future_key".into(), serde_json::json!({"keep": true}));
        for (file, record) in &originals {
            put(&mut preferences, file, *record).unwrap();
        }
        let decoded = serde_json::from_slice::<Preferences>(&serde_json::to_vec(&preferences).unwrap()).unwrap();
        decoded.validate().unwrap();
        for (file, record) in originals {
            assert_eq!(read(&decoded, &file), Some(record));
        }
        assert!(read(&decoded, &file(3, "a/notes.pdf")).is_none());
        assert!(read(&decoded, &file(4, "clip.wav")).is_none());
        assert_eq!(decoded.extensions["other_future_key"], preferences.extensions["other_future_key"]);
    }
}

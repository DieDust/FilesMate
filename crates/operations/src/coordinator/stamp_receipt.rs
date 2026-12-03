//! Durable receipts retain the whole tree, including exact identities and raw paths.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD_NO_PAD};
use bincode::Options;
use serde::{Deserializer, Serializer};
use std::cell::Cell;
use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::thread::LocalKey;

// Small receipts are already inexpensive to encode. Larger receipts need a
// bound on both the decompressed input and the number of manifest entries.
const MIN_PACKED_ENTRIES: usize = 1024;
const MAX_RAW_BYTES: usize = 64 * 1024 * 1024;
const MAX_PACKED_CHARS: usize = 8 * 1024 * 1024;

thread_local! {
    static LEGACY: Cell<bool> = const { Cell::new(false) };
    static LEGACY_RECOVERY: Cell<bool> = const { Cell::new(false) };
    static COMPACT_V1: Cell<bool> = const { Cell::new(false) };
}

struct SetFlag(&'static LocalKey<Cell<bool>>, bool);
impl SetFlag {
    fn new(flag: &'static LocalKey<Cell<bool>>) -> Self {
        Self(flag, flag.with(|value| value.replace(true)))
    }
}
impl Drop for SetFlag {
    fn drop(&mut self) {
        self.0.with(|value| value.set(self.1));
    }
}
// Intermediate releases compacted transaction stamps, but not recovery stamps.
// Retain their exact typed checksum representation as well as the older format.
pub(super) fn legacy_recovery_bytes<T: Serialize>(value: &T) -> serde_json::Result<Vec<u8>> {
    let _recovery = SetFlag::new(&LEGACY_RECOVERY);
    compact_v1_bytes(value)
}
pub(super) fn compact_v1_bytes<T: Serialize>(value: &T) -> serde_json::Result<Vec<u8>> {
    let _format = SetFlag::new(&COMPACT_V1);
    serde_json::to_vec(value)
}
pub(super) mod recovery {
    use super::*;
    pub fn serialize<S: Serializer>(tree: &[Stamp], serializer: S) -> Result<S::Ok,S::Error> {
        if LEGACY_RECOVERY.with(|v|v.get()) { tree.serialize(serializer) }
        else { super::serialize(tree,serializer) }
    }
    pub fn deserialize<'de,D: Deserializer<'de>>(deserializer:D)->Result<Vec<Stamp>,D::Error> {
        super::deserialize(deserializer)
    }
}
pub(super) fn legacy_bytes<T: Serialize>(value: &T) -> serde_json::Result<Vec<u8>> {
    let _format = SetFlag::new(&LEGACY);
    serde_json::to_vec(value)
}

#[derive(Serialize, Deserialize)]
struct Entry {
    relative: LocatedFile,
    file_id: FileId,
    directory: bool,
    size: u64,
    modified: u64,
    digest: [u8; 32],
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    streams: Vec<streams::StreamStamp>,
}
#[derive(Serialize, Deserialize)]
struct Compact {
    version: u8,
    root: LocatedFile,
    entries: Vec<Entry>,
}
#[derive(Serialize, Deserialize)]
struct Packed {
    version: u8,
    root: LocatedFile,
    count: usize,
    entries_zlib: String,
}

#[derive(Serialize, Deserialize)]
struct PackedEntry {
    path: Vec<u16>,
    id: FileId,
    directory: bool,
    size: u64,
    modified: u64,
    digest: [u8; 32],
    streams: Vec<streams::StreamStamp>,
}

fn binary_entries() -> impl Options {
    // Version 2 uses explicitly configured little-endian variable integers
    // and raw digest bytes. Keep this format stable for checkpoint checksums.
    bincode::DefaultOptions::new()
        .with_little_endian()
        .with_varint_encoding()
        .with_limit(MAX_RAW_BYTES as u64)
        .reject_trailing_bytes()
}
#[derive(Deserialize)]
#[serde(untagged)]
enum Encoding { Legacy(Vec<Stamp>), Compact(Compact), Packed(Packed) }
pub(super) struct Receipt<'a>(pub &'a [Stamp]);
impl Serialize for Receipt<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serialize(self.0, serializer)
    }
}
fn safe_relative(path: &Path) -> bool {
    path.components().all(|part| matches!(part, std::path::Component::Normal(_)))
}
pub(super) fn serialize<S: Serializer>(tree: &[Stamp], serializer: S) -> Result<S::Ok, S::Error> {
    if LEGACY.with(|v|v.get()) { return tree.serialize(serializer); }
    let root = tree.iter().find(|s| s.relative.path.as_os_str().is_empty());
    if let Some(root) = root.filter(|root| tree.iter().all(|s|
        safe_relative(&s.relative.path) && tree_path(&root.file.path, &s.relative.path) == s.file.path)) {
        if tree.len() >= MIN_PACKED_ENTRIES && !COMPACT_V1.with(Cell::get)
            && tree.iter().all(|s| s.file.id == s.relative.id) {
            let entries: Vec<_> = tree.iter().map(|s| PackedEntry {
                path: s.relative.path.as_os_str().encode_wide().collect(), id: s.file.id,
                directory: s.directory, size: s.size, modified: s.modified,
                digest: s.digest, streams: s.streams.clone(),
            }).collect();
            let raw = binary_entries().serialize(&entries).map_err(serde::ser::Error::custom)?;
            let compressed = miniz_oxide::deflate::compress_to_vec_zlib(&raw, 1);
            let entries_zlib = STANDARD_NO_PAD.encode(compressed);
            if entries_zlib.len() <= MAX_PACKED_CHARS {
                return Packed { version: 2, root: root.file.clone(), count: tree.len(), entries_zlib }
                    .serialize(serializer);
            }
        }
        Compact { version: 1, root: root.file.clone(), entries: tree.iter().map(|s| Entry {
            relative: s.relative.clone(), file_id: s.file.id, directory: s.directory,
            size: s.size, modified: s.modified, digest: s.digest, streams: s.streams.clone(),
        }).collect() }.serialize(serializer)
    } else { tree.serialize(serializer) }
}
pub(super) fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<Stamp>, D::Error> {
    let (root, entries) = match Encoding::deserialize(deserializer)? {
        Encoding::Legacy(tree) => return Ok(tree),
        Encoding::Compact(data) => {
            if data.version != 1 {
                return Err(serde::de::Error::custom("invalid compact tree receipt version"));
            }
            (data.root, data.entries)
        }
        Encoding::Packed(data) => {
            if data.version != 2 || data.count > ENTRY_LIMIT || data.entries_zlib.len() > MAX_PACKED_CHARS {
                return Err(serde::de::Error::custom("invalid packed tree receipt sizes or version"));
            }
            let compressed = STANDARD_NO_PAD.decode(data.entries_zlib).map_err(serde::de::Error::custom)?;
            let raw = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&compressed, MAX_RAW_BYTES)
                .map_err(|_| serde::de::Error::custom("invalid compressed tree receipt"))?;
            let entries: Vec<PackedEntry> = binary_entries().deserialize(&raw).map_err(serde::de::Error::custom)?;
            if entries.len() != data.count {
                return Err(serde::de::Error::custom("packed tree receipt count mismatch"));
            }
            let entries = entries.into_iter().map(|entry| Entry {
                relative: LocatedFile { path: PathBuf::from(OsString::from_wide(&entry.path)), id: entry.id },
                file_id: entry.id, directory: entry.directory, size: entry.size,
                modified: entry.modified, digest: entry.digest, streams: entry.streams,
            }).collect();
            (data.root, entries)
        }
    };
    if !root.path.is_absolute() || entries.len() > ENTRY_LIMIT
        || entries.iter().any(|e| !safe_relative(&e.relative.path))
    {
        return Err(serde::de::Error::custom("invalid compact tree receipt"));
    }
    Ok(entries.into_iter().map(|e| Stamp {
        file: LocatedFile { id: e.file_id, path: tree_path(&root.path, &e.relative.path) },
        relative: e.relative, directory: e.directory, size: e.size,
        modified: e.modified, digest: e.digest, streams: e.streams,
    }).collect())
}

#[cfg(test)] mod tests {
    use super::*;
    #[derive(Serialize, Deserialize)]
    struct Wrapped { #[serde(with="super")] stamp: Vec<Stamp> }
    fn tree() -> Vec<Stamp> {
        let root=PathBuf::from(r"C:\owned\long-parent-directory\fixture");
        [PathBuf::new(),PathBuf::from("中文/file.txt")].into_iter().enumerate().map(|(i,p)| {
            let id=FileId{volume:3,object:i as u64+10};
            Stamp{file:LocatedFile{id,path:tree_path(&root,&p)},relative:LocatedFile{id,path:p},
                directory:i==0,size:17,modified:29,digest:[42;32],streams:Vec::new()}
        }).collect()
    }
    #[test] fn recovery_compaction_preserves_intermediate_and_legacy_checksum_encodings() {
        #[derive(Serialize,Deserialize)]
        struct Mixed {
            #[serde(with="super")] transaction:Vec<Stamp>,
            #[serde(with="super::recovery")] expected:Vec<Stamp>,
        }
        let original=Mixed{transaction:tree(),expected:tree()};
        let current=serde_json::to_vec(&original).unwrap();
        let intermediate=legacy_recovery_bytes(&original).unwrap();
        let old=legacy_bytes(&original).unwrap();
        let value:serde_json::Value=serde_json::from_slice(&intermediate).unwrap();
        assert!(value["transaction"].is_object() && value["expected"].is_array());
        assert!(current.len()<intermediate.len() && intermediate.len()<old.len());
        for bytes in [current,intermediate,old] {
            let decoded:Mixed=serde_json::from_slice(&bytes).unwrap();
            assert!(decoded.transaction==original.transaction && decoded.expected==original.expected);
            let digest=Sha256::digest(&bytes);
            assert!([serde_json::to_vec(&decoded).unwrap(),legacy_recovery_bytes(&decoded).unwrap(),legacy_bytes(&decoded).unwrap()]
                .iter().any(|b|Sha256::digest(b)==digest));
            let mut tampered=decoded;tampered.expected[1].size+=1;
            assert!([serde_json::to_vec(&tampered).unwrap(),legacy_recovery_bytes(&tampered).unwrap(),legacy_bytes(&tampered).unwrap()]
                .iter().all(|b|Sha256::digest(b)!=digest));
        }
    }
    #[test] fn compact_and_legacy_receipts_preserve_every_field() {
        let original=tree();
        let encoded=serde_json::to_vec(&Wrapped{stamp:original.clone()}).unwrap();
        let decoded:Wrapped=serde_json::from_slice(&encoded).unwrap();assert!(decoded.stamp==original);
        let legacy=serde_json::json!({"stamp":original});
        let decoded:Wrapped=serde_json::from_value(legacy).unwrap();assert!(decoded.stamp==original);
        assert!(String::from_utf8(encoded).unwrap().contains("\"version\":1"));
    }
    #[test]
    fn packed_receipts_preserve_every_entry_and_reject_invalid_counts_and_payloads() {
        let mut original = tree();
        let root = original[0].file.path.clone();
        for i in original.len()..MIN_PACKED_ENTRIES {
            let id = FileId { volume: 3, object: 100 + i as u64 };
            let relative = PathBuf::from(format!("资料/item-{i}.txt"));
            original.push(Stamp {
                file: LocatedFile { id, path: tree_path(&root, &relative) },
                relative: LocatedFile { id, path: relative },
                directory: false, size: 17, modified: 29, digest: [42; 32],
                streams: vec![streams::StreamStamp {
                    name: ":notes:$DATA".encode_utf16().collect(), size: 5, digest: [3; 32],
                }],
            });
        }
        let wrapped = Wrapped { stamp: original.clone() };
        let encoded = serde_json::to_vec(&wrapped).unwrap();
        let legacy = compact_v1_bytes(&wrapped).unwrap();
        assert!(encoded.len() < legacy.len());
        assert!(serde_json::from_slice::<Wrapped>(&encoded).unwrap().stamp == original);
        assert!(serde_json::from_slice::<Wrapped>(&legacy).unwrap().stamp == original);
        let mut value = serde_json::from_slice::<serde_json::Value>(&encoded).unwrap();
        assert_eq!(value["stamp"]["version"], 2);
        value["stamp"]["count"] = 0.into();
        assert!(serde_json::from_value::<Wrapped>(value.clone()).is_err());
        value["stamp"]["count"] = MIN_PACKED_ENTRIES.into();
        value["stamp"]["entries_zlib"] = "A".into();
        assert!(serde_json::from_value::<Wrapped>(value).is_err());
    }
    #[test] fn compact_receipt_rejects_escape_and_unknown_version() {
        for relative in [r"..\escape",r"C:\elsewhere",r"\rooted"] {
            let mut entries=tree();entries[1].relative.path=PathBuf::from(relative);
            let bad=Compact{version:1,root:entries[0].file.clone(),entries:entries.into_iter().map(|s|Entry{
                relative:s.relative,file_id:s.file.id,directory:s.directory,size:s.size,modified:s.modified,digest:s.digest,streams:s.streams}).collect()};
            let value=serde_json::json!({"stamp":bad});assert!(serde_json::from_value::<Wrapped>(value).is_err());
        }
        let mut value=serde_json::to_value(Wrapped{stamp:tree()}).unwrap();value["stamp"]["version"]=2.into();
        assert!(serde_json::from_value::<Wrapped>(value).is_err());
    }
}

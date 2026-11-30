//! Store a tree's common root once, while retaining exact identities and raw paths.
//! Legacy array receipts remain readable. Mixed/non-tree vectors keep that encoding.
use super::*;
use serde::{Deserializer, Serializer};
thread_local! { static LEGACY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
thread_local! { static LEGACY_RECOVERY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
// Intermediate releases compacted transaction stamps, but not recovery stamps.
// Retain their exact typed checksum representation as well as the older format.
pub(super) fn legacy_recovery_bytes<T: Serialize>(value: &T) -> serde_json::Result<Vec<u8>> {
    struct Restore(bool);
    impl Drop for Restore { fn drop(&mut self) { LEGACY_RECOVERY.with(|v|v.set(self.0)); } }
    let _restore=Restore(LEGACY_RECOVERY.with(|v|v.replace(true)));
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
    struct Restore(bool);
    impl Drop for Restore { fn drop(&mut self) { LEGACY.with(|v|v.set(self.0)); } }
    let _restore=Restore(LEGACY.with(|v|v.replace(true)));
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
#[derive(Deserialize)]
#[serde(untagged)]
enum Encoding { Legacy(Vec<Stamp>), Compact(Compact) }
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
        Compact { version: 1, root: root.file.clone(), entries: tree.iter().map(|s| Entry {
            relative: s.relative.clone(), file_id: s.file.id, directory: s.directory,
            size: s.size, modified: s.modified, digest: s.digest, streams: s.streams.clone(),
        }).collect() }.serialize(serializer)
    } else { tree.serialize(serializer) }
}
pub(super) fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<Stamp>, D::Error> {
    match Encoding::deserialize(deserializer)? {
        Encoding::Legacy(tree) => Ok(tree),
        Encoding::Compact(data) => {
            if data.version != 1 || !data.root.path.is_absolute() || data.entries.len() > ENTRY_LIMIT
                || data.entries.iter().any(|e| !safe_relative(&e.relative.path)) {
                return Err(serde::de::Error::custom("invalid compact tree receipt"));
            }
            Ok(data.entries.into_iter().map(|e| Stamp {
                file: LocatedFile { id: e.file_id, path: tree_path(&data.root.path, &e.relative.path) },
                relative: e.relative, directory: e.directory, size: e.size,
                modified: e.modified, digest: e.digest, streams: e.streams,
            }).collect())
        }
    }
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

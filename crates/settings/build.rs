//! Keep the editable catalogs as JSON, but share one sorted key table in the binary.
//! Only the selected translation needs to be paged in during ordinary lookups.
use std::{collections::BTreeMap, env, fs, path::PathBuf};

#[path = "src/localization/slots.rs"]
mod slots;

fn main() {
    println!("cargo:rerun-if-changed=src/localization/slots.rs");
    let mut tables = String::new();
    let mut keys = Vec::new();
    for (index, locale) in ["zh-CN", "zh-TW", "ja-JP", "en-US"].iter().enumerate() {
        let path = format!("src/localization/{locale}.json");
        println!("cargo:rerun-if-changed={path}");
        let catalog: BTreeMap<String, String> =
            serde_json::from_slice(&fs::read(&path).expect("read UI catalog"))
                .unwrap_or_else(|e| panic!("{path}: {e}"));
        if index == 0 {
            keys.extend(catalog.keys().cloned());
            let mut index = vec![0u16; (keys.len().max(1) * 2).next_power_of_two()];
            for (i, key) in keys.iter().enumerate() {
                let mut at = slots::first(key, index.len());
                while index[at] != 0 { at = (at + 1) & (index.len() - 1); }
                index[at] = u16::try_from(i + 1).expect("UI catalog too large");
            }
            tables.push_str(&format!("static SLOTS: &[u16] = &{index:?};\n"));
            tables.push_str(&format!("static KEYS: &[&str] = &{keys:?};\n"));
            tables.push_str("static TRANSLATIONS: [&[&str]; 4] = [\n");
        } else {
            assert!(catalog.keys().eq(&keys), "Inconsistent translation keys in {path}");
        }
        let values = catalog.values().collect::<Vec<_>>();
        tables.push_str(&format!("&{values:?},\n"));
    }
    tables.push_str("];\n");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(out.join("catalogs.rs"), tables).expect("write UI catalogs");
}

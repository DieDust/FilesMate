//! Source-only contract for the flattened Preferences extension of Next12.
//! It plans a full atomic snapshot replacement; it does not open or save a
//! Store, publish an active preference, query an index, or touch live profiles.
use serde_json::{Map, Value};
use fm_contracts::{CustomFileExtension, SEARCH_EXTENSION_PRIORITY_LIMIT, SearchExtensionPriority};

pub const KEY: &str = "filesmate.search_type_priority";
pub const VERSION: u64 = 1;
const APP: &str = "registered_apps";
const RAW: [&str; 7] = ["application", "shortcut", "document", "folder",
    "image", "media", "other"];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Lane { Legacy, Canonical }

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Rank {
    pub lane: Lane,
    pub order: Vec<String>,
    pub observed_legacy: Vec<String>,
    pub saved_order: Vec<String>,
}
impl Rank {
    pub fn projected(&self) -> Vec<String> { project(&self.order) }
    pub fn projected_extensions(&self) -> Vec<SearchExtensionPriority> {
        split_extensions(&self.order, false).1
    }
    pub fn mirror_conflict(&self) -> bool {
        self.lane == Lane::Canonical && self.projected() != self.observed_legacy
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Error {
    Shape(&'static str),
    UnknownType(String),
    DuplicateType(String),
    UnsupportedVersion(u64),
    Stale,
    Overflow,
    LegacyMirrorConflict,
}

fn project(order: &[String]) -> Vec<String> {
    order.iter().filter(|kind| RAW.contains(&kind.as_str())).cloned().collect()
}

fn checked_order(value: &Value, allow_app: bool, allow_extensions: bool) -> Result<Vec<String>, Error> {
    let a = value.as_array().ok_or(Error::Shape("type order"))?;
    let extension_limit = if allow_extensions { SEARCH_EXTENSION_PRIORITY_LIMIT } else { 0 };
    if a.len() > RAW.len() + usize::from(allow_app) + extension_limit {
        return Err(Error::Shape("type count"));
    }
    let mut result = Vec::with_capacity(a.len());
    let mut extensions = 0;
    for v in a {
        let s = v.as_str().filter(|s| s.len() <= 33).ok_or(Error::Shape("type name"))?;
        let key = if RAW.contains(&s) || allow_app && s == APP {
            s.to_owned()
        } else if allow_extensions && s.starts_with('.') && s.len() <= 33
            && let Some(extension) = CustomFileExtension::parse(s)
        {
            extensions += 1;
            if extensions > extension_limit { return Err(Error::Shape("type count")); }
            format!(".{}", extension.as_str())
        } else {
            return Err(Error::UnknownType(s.to_owned()));
        };
        if result.contains(&key) { return Err(Error::DuplicateType(key)); }
        result.push(key);
    }
    Ok(result)
}

fn split_extensions(order: &[String], include_apps: bool) -> (Vec<String>, Vec<SearchExtensionPriority>) {
    let mut builtins = Vec::new();
    let mut extensions = Vec::new();
    for kind in order {
        if kind.starts_with('.') {
            let extension = CustomFileExtension::parse(kind).expect("validated extension order");
            extensions.push(SearchExtensionPriority { extension, before_type: builtins.len() });
        } else if include_apps || kind != APP {
            builtins.push(kind.clone());
        }
    }
    (builtins, extensions)
}

fn placed_extensions(value: Option<&Value>, builtin_count: usize) -> Result<Vec<SearchExtensionPriority>, Error> {
    let Some(value) = value else { return Ok(Vec::new()); };
    let rows = value.as_array().ok_or(Error::Shape("extension order"))?;
    if rows.len() > SEARCH_EXTENSION_PRIORITY_LIMIT
        || rows.iter().any(|row| row.get("extension").and_then(Value::as_str).is_none_or(|name| name.len() > 33))
    {
        return Err(Error::Shape("extension order"));
    }
    let extensions: Vec<SearchExtensionPriority> = serde::Deserialize::deserialize(value)
        .map_err(|_| Error::Shape("extension order"))?;
    let mut seen = std::collections::HashSet::new();
    if extensions.iter().any(|rule| rule.before_type > builtin_count || !seen.insert(&rule.extension))
        || extensions.windows(2).any(|pair| pair[0].before_type > pair[1].before_type)
    {
        return Err(Error::Shape("extension order"));
    }
    Ok(extensions)
}

fn join_extensions(builtins: Vec<String>, extensions: Vec<SearchExtensionPriority>) -> Vec<String> {
    let mut order = builtins;
    for (index, rule) in extensions.into_iter().enumerate() {
        order.insert(rule.before_type + index, format!(".{}", rule.extension.as_str()));
    }
    order
}

fn obj<'a>(v: &'a Value, step: &'static str) -> Result<&'a Map<String, Value>, Error> {
    v.as_object().ok_or(Error::Shape(step))
}
fn sub<'a>(m: Option<&'a Map<String, Value>>, key: &'static str)
    -> Result<Option<&'a Map<String, Value>>, Error>
{
    m.and_then(|m| m.get(key)).map(|v| obj(v, key)).transpose()
}

pub fn read(prefs: &Value) -> Result<Rank, Error> {
    let prefs = obj(prefs, "preferences")?;
    let search = sub(Some(prefs), "search")?;
    let ranking = sub(search, "ranking")?;
    let observed_legacy = ranking.and_then(|m| m.get("type_priority"))
        .map(|v| checked_order(v, false, false)).transpose()?.unwrap_or_default();
    read_envelope(prefs.get(KEY), observed_legacy)
}

pub fn read_envelope(ext: Option<&Value>, observed_legacy: Vec<String>) -> Result<Rank, Error> {
    let Some(ext) = ext else {
        return Ok(Rank { lane: Lane::Legacy, order: observed_legacy.clone(), observed_legacy, saved_order: Vec::new() });
    };
    let ext = obj(ext, "order extension")?;
    let version = ext.get("version").and_then(Value::as_u64).ok_or(Error::Shape("order version"))?;
    if version != VERSION { return Err(Error::UnsupportedVersion(version)); }
    let list = ext.get("order").ok_or(Error::Shape("canonical order missing"))?;
    let builtins = checked_order(list, true, false)?;
    let extensions = placed_extensions(ext.get("extensions"), builtins.len())?;
    let order = join_extensions(builtins, extensions);
    let saved_order = ext.get("saved_order").map(|value| checked_order(value, true, true))
        .transpose()?.unwrap_or_default();
    Ok(Rank { lane: Lane::Canonical, order, observed_legacy, saved_order })
}

fn slot<'a>(parent: &'a mut Map<String, Value>, key: &'static str)
    -> Result<&'a mut Map<String, Value>, Error>
{
    parent.entry(key.to_owned()).or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut().ok_or(Error::Shape(key))
}
fn array(a: &[String]) -> Value {
    Value::Array(a.iter().cloned().map(Value::String).collect())
}

pub struct EditPlan {
    pub base_revision: u64,
    pub snapshot: Value,
}

/// Called only by the user-authorized edit transaction, never on load or an
/// unrelated save. Conflict resolution is deliberately out of scope.
/// Consumers must compare the same prefs revision at actual enqueue, queue
/// this entire snapshot, and publish only via the existing accepted writer.
pub fn plan_edit(snapshot: &Value, expected_schema: u64, base_revision: u64,
    requested_order: &Value) -> Result<Option<EditPlan>, Error>
{
    let root = obj(snapshot, "snapshot")?;
    if root.get("schema").and_then(Value::as_u64) != Some(expected_schema) {
        return Err(Error::Shape("snapshot schema"));
    }
    let revision = root.get("revision").and_then(Value::as_u64).ok_or(Error::Shape("revision"))?;
    if revision != base_revision { return Err(Error::Stale); }
    let prefs = root.get("preferences").ok_or(Error::Shape("preferences"))?;
    let prior = read(prefs)?;
    if prior.mirror_conflict() { return Err(Error::LegacyMirrorConflict); }
    let order = checked_order(requested_order, true, true)?;
    if prior.order == order { return Ok(None); }
    let next_revision = revision.checked_add(1).ok_or(Error::Overflow)?;
    let (projection, ranking_rules) = split_extensions(&order, false);
    let (builtins, layout_rules) = split_extensions(&order, true);

    let mut complete = snapshot.clone();
    let root = complete.as_object_mut().ok_or(Error::Shape("snapshot"))?;
    let prefs = slot(root, "preferences")?;
    let ranking = slot(slot(prefs, "search")?, "ranking")?;
    ranking.insert("type_priority".into(), array(&projection));
    if ranking_rules.is_empty() {
        ranking.remove("extension_priority");
    } else {
        ranking.insert("extension_priority".into(), serde_json::json!(ranking_rules));
    }

    // Raw-only edits stay legacy. An explicit switch-off needs the v1 envelope
    // to remember the previous order without applying it to live searches.
    // Existing v1 extension fields are preserved, even fields this version
    // doesn't understand. Future versions never reach this branch.
    if order.is_empty() || prior.lane == Lane::Canonical || !layout_rules.is_empty() || order.iter().any(|s| s == APP) {
        let ext = slot(prefs, KEY)?;
        ext.insert("version".into(), Value::from(VERSION));
        // Preserve the built-in order for versions that only know v1 categories.
        ext.insert("order".into(), array(&builtins));
        if layout_rules.is_empty() {
            ext.remove("extensions");
        } else {
            ext.insert("extensions".into(), serde_json::json!(layout_rules));
        }
        if order.is_empty() {
            let mut saved = prior.order;
            // Legacy file-only lists have an implicit leading app section.
            if prior.lane == Lane::Legacy { saved.insert(0, APP.to_owned()); }
            ext.insert("saved_order".into(), array(&saved));
        } else {
            ext.remove("saved_order");
        }
    }
    root.insert("revision".into(), Value::from(next_revision));
    Ok(Some(EditPlan { base_revision, snapshot: complete }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn old() -> Value {
        json!({"schema":16,"revision":42,"preferences":{
            "font":"Fixture Sans","navigation":{"keep":true},"peer_extension":{"x":1},
            "search":{"ranking":{"type_priority":[],"smart_enabled":true},"usage_generation":9}
        }})
    }
    fn canonical(order: Value) -> Value {
        plan_edit(&old(),16,42,&order).unwrap().unwrap().snapshot
    }
    #[test]
    fn apps_only_does_not_change_the_legacy_file_order() {
        let x = canonical(json!([APP]));
        let prefs = &x["preferences"];
        assert_eq!(prefs[KEY]["order"], json!([APP]));
        assert_eq!(prefs["search"]["ranking"]["type_priority"], json!([]));
        assert_eq!(prefs["search"]["ranking"]["smart_enabled"], json!(true));
        assert_eq!(prefs["search"]["usage_generation"], 9);
        assert_eq!(read(prefs).unwrap().projected(), Vec::<String>::new());
    }
    #[test]
    fn old_full_snapshot_rewrite_preserves_the_canonical_value_and_peers() {
        let mut x = canonical(json!(["folder",APP,"document"]));
        let before = x["preferences"][KEY].clone();
        x["preferences"]["font"] = json!("Downgrade Font");
        x["revision"] = json!(44);
        let x: Value = serde_json::from_slice(&serde_json::to_vec_pretty(&x).unwrap()).unwrap();
        assert_eq!(x["preferences"][KEY], before);
        assert_eq!(x["preferences"]["peer_extension"], json!({"x":1}));
        assert!(!read(&x["preferences"]).unwrap().mirror_conflict());
    }
    #[test]
    fn old_raw_edit_is_reported_and_neither_order_is_replaced() {
        let mut x = canonical(json!(["folder",APP,"document"]));
        x["preferences"]["search"]["ranking"]["type_priority"] = json!(["document","folder"]);
        x["revision"] = json!(44);
        let r = read(&x["preferences"]).unwrap();
        assert!(r.mirror_conflict());
        assert_eq!(json!(r.order), json!(["folder",APP,"document"]));
        assert_eq!(json!(r.observed_legacy), json!(["document","folder"]));
        let before = x.clone();
        assert!(matches!(plan_edit(&x,16,44,&json!([APP])),Err(Error::LegacyMirrorConflict)));
        assert_eq!(x,before);
    }
    #[test]
    fn invalid_values_and_future_extensions_cannot_be_overwritten() {
        let mut x = canonical(json!([APP]));
        x["preferences"][KEY] = json!({"version":2,"order":[APP],"future":{"a":[1,2]}});
        let before = x.clone();
        assert!(matches!(plan_edit(&x,16,43,&json!([])),Err(Error::UnsupportedVersion(2))));
        assert_eq!(x,before);
        let x = old();
        for (v, err) in [(json!([APP,APP]), Error::DuplicateType(APP.into())),
            (json!(["package_unknown"]), Error::UnknownType("package_unknown".into())),
            (json!([4]), Error::Shape("type name"))] {
            assert_eq!(plan_edit(&x,16,42,&v).err(), Some(err));
        }
    }
    #[test]
    fn only_full_pair_is_staged_input_unchanged_and_stale_edit_refused() {
        let x = old();
        let before = x.clone();
        assert!(matches!(plan_edit(&x,16,41,&json!([APP])),Err(Error::Stale)));
        let proposal = plan_edit(&x,16,42,&json!([APP,"document"])).unwrap().unwrap();
        // Simulate rejected queue by not adopting the proposal.
        assert_eq!(x,before);
        assert_eq!(proposal.base_revision,42);
        assert_eq!(proposal.snapshot["revision"],43);
        assert_eq!(proposal.snapshot["preferences"][KEY]["order"],json!([APP,"document"]));
        assert_eq!(proposal.snapshot["preferences"]["search"]["ranking"]["type_priority"],json!(["document"]));
        assert!(matches!(plan_edit(&proposal.snapshot,16,42,&json!([APP])),Err(Error::Stale)));
    }
    #[test]
    fn existing_extension_peer_keys_survive_and_raw_only_legacy_does_not_auto_migrate() {
        let plan = plan_edit(&old(),16,42,&json!(["folder"])).unwrap().unwrap();
        assert!(plan.snapshot["preferences"].get(KEY).is_none());
        let mut x = canonical(json!([APP]));
        x["preferences"][KEY]["unknown_peer"] = json!({"keep":7});
        let next = plan_edit(&x,16,43,&json!([])).unwrap().unwrap().snapshot;
        assert_eq!(next["preferences"][KEY],json!({"version":1,"order":[],"saved_order":[APP],"unknown_peer":{"keep":7}}));
        assert_eq!(next["preferences"]["search"]["ranking"]["type_priority"],json!([]));
        assert!(plan_edit(&next,16,44,&json!([])).unwrap().is_none());
    }

    #[test]
    fn disabling_and_reenabling_restores_builtin_and_legacy_order() {
        for (order, expected) in [
            (json!(["shortcut", APP, "folder", "document"]), json!(["shortcut", APP, "folder", "document"])),
            (json!(["document", "folder"]), json!([APP, "document", "folder"])),
        ] {
            let active = canonical(order);
            let off = plan_edit(&active, 16, 43, &json!([])).unwrap().unwrap().snapshot;
            let reopened: Value = serde_json::from_slice(&serde_json::to_vec(&off).unwrap()).unwrap();
            let rank = read(&reopened["preferences"]).unwrap();
            assert!(rank.order.is_empty() && rank.observed_legacy.is_empty() && !rank.mirror_conflict());
            assert_eq!(json!(rank.saved_order), expected);
            let on = plan_edit(&reopened, 16, 44, &json!(rank.saved_order)).unwrap().unwrap().snapshot;
            let restored = read(&on["preferences"]).unwrap();
            assert_eq!(json!(restored.order), expected);
            assert!(restored.saved_order.is_empty() && !restored.mirror_conflict());
        }
    }

    #[test]
    fn custom_positions_round_trip_and_are_parked_while_the_order_is_disabled() {
        let active = canonical(json!([".YAML", APP, "document", ".pdf", "folder"]));
        let wanted = json!([".yaml", APP, "document", ".pdf", "folder"]);
        let prefs = &active["preferences"];
        assert_eq!(prefs[KEY]["order"], json!([APP, "document", "folder"]));
        assert_eq!(prefs[KEY]["extensions"][1]["before_type"], 2);
        assert_eq!(prefs["search"]["ranking"]["extension_priority"][1]["before_type"], 1);
        let parsed = read(prefs).unwrap();
        assert!(!parsed.mirror_conflict());
        assert_eq!(json!(parsed.order), wanted);
        assert!(matches!(
            plan_edit(&active, 16, 43, &json!([".YAML", ".yaml"])),
            Err(Error::DuplicateType(_))
        ));

        let off = plan_edit(&active, 16, 43, &json!([])).unwrap().unwrap().snapshot;
        let prefs = &off["preferences"];
        assert!(prefs["search"]["ranking"].get("extension_priority").is_none());
        let parsed = read(prefs).unwrap();
        assert!(parsed.order.is_empty());
        assert_eq!(json!(parsed.saved_order), wanted);
        let restored = plan_edit(&off, 16, 44, &json!(parsed.saved_order)).unwrap().unwrap().snapshot;
        assert_eq!(restored["preferences"], active["preferences"]);
    }
}

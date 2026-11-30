//! Settings default only. The wire DTO keeps its deterministic legacy default;
//! explicit persisted false is never changed by loading preferences.
use fm_contracts::SearchRanking;
use serde::{Deserialize,Deserializer};
pub(super) fn value() -> SearchRanking { SearchRanking {smart_enabled:true,..Default::default()} }
pub(super) fn deserialize<'de,D:Deserializer<'de>>(deserializer:D)->Result<SearchRanking,D::Error> {
    let raw=serde_json::Value::deserialize(deserializer)?;
    let missing=raw.get("smart_enabled").is_none();
    let mut ranking=SearchRanking::deserialize(raw).map_err(serde::de::Error::custom)?;
    if missing {ranking.smart_enabled=true;}
    Ok(ranking)
}
#[cfg(test)]
mod tests {
    use super::super::SearchPreferences;
    #[test]
    fn fresh_missing_and_partial_rankings_enable_smart_sort() {
        assert!(SearchPreferences::default().ranking.smart_enabled);
        for json in ["{}",r#"{"ranking":{}}"#,r#"{"ranking":{"secondary_sort":"modified"}}"#] {
            let prefs:SearchPreferences=serde_json::from_str(json).unwrap();
            assert!(prefs.ranking.smart_enabled);prefs.validate().unwrap();
        }
    }
    #[test]
    fn explicit_disabled_and_other_rank_fields_survive_load_and_roundtrip() {
        let prefs:SearchPreferences=serde_json::from_str(r#"{"ranking":{"smart_enabled":false,"secondary_sort":"modified","secondary_descending":true,"type_priority":["shortcut","application"]}}"#).unwrap();
        assert!(!prefs.ranking.smart_enabled);assert_eq!(prefs.ranking.secondary_sort.as_deref(),Some("modified"));
        assert!(prefs.ranking.secondary_descending);assert_eq!(prefs.ranking.type_priority.len(),2);
        let round:SearchPreferences=serde_json::from_slice(&serde_json::to_vec(&prefs).unwrap()).unwrap();
        assert_eq!(round.ranking,prefs.ranking);assert!(!round.ranking.smart_enabled);
    }
}

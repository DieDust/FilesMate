//! Profile extension, using the existing settings writer and schema.
use super::size_memory::{Record,Size};
const KEY:&str="preview_window_size_v1";
pub(crate) fn read(preferences:&fm_settings::Preferences)->Option<Record>{
 let value=preferences.extensions.get(KEY)?;
 let schema=u32::try_from(value.get("schema")?.as_u64()?).ok()?;
 let record=Record{schema,size:Size{width:value.get("width_dip")?.as_f64()? as f32,height:value.get("height_dip")?.as_f64()? as f32}};
 record.valid().then_some(record)
}
pub(crate) fn put(preferences:&mut fm_settings::Preferences,record:Record)->Result<(),String>{
 if !record.valid(){return Err("预览窗口尺寸无效".into());}
 preferences.extensions.insert(KEY.into(),serde_json::json!({"schema":1,"width_dip":record.size.width,"height_dip":record.size.height}));Ok(())
}
#[cfg(test)]mod tests{
 use super::*;
 #[test]fn old_profile_missing_field_preserves_automatic_initial_layout(){assert!(read(&fm_settings::Preferences::default()).is_none());}
 #[test]fn unknown_and_bad_extensions_do_not_restore_dimensions(){for value in[serde_json::json!({"schema":9,"width_dip":900,"height_dip":600}),serde_json::json!({"schema":1,"width_dip":0,"height_dip":600}),serde_json::json!("bad")]{let mut p=fm_settings::Preferences::default();p.extensions.insert(KEY.into(),value);assert!(read(&p).is_none());}}
 #[test]fn extension_roundtrip_keeps_other_preferences_and_unknown_fields(){let mut p=fm_settings::Preferences::default();p.extensions.insert("other_future_key".into(),serde_json::json!({"keep":true}));let old=p.clone();let record=Record{schema:1,size:Size{width:1100.,height:780.}};put(&mut p,record).unwrap();let encoded=serde_json::to_vec(&p).unwrap();let decoded:fm_settings::Preferences=serde_json::from_slice(&encoded).unwrap();assert_eq!(read(&decoded),Some(record));assert_eq!(decoded.extensions.get("other_future_key"),old.extensions.get("other_future_key"));assert_eq!(decoded.font,old.font);assert_eq!(decoded.navigation.active,old.navigation.active);decoded.validate().unwrap();}
}

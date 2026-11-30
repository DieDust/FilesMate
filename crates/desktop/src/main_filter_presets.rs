//! Filter presets shared by the live menu and the parser contract checks.
use fm_query::suggestions::SavedSearch;

pub(super) const SIZE: [(&str, &str); 5] = [("不限", ""), ("小于 1 MiB", "<1mb"),
    ("1–100 MiB", "1mb..100mb"), ("大于 100 MiB", ">100mb"), ("大于 1 GiB", ">1gb")];
pub(super) const DATE: [(&str, &str); 4] = [("不限", ""), ("今天", "today"), ("最近 7 天", "7days"), ("最近 30 天", "30days")];

pub(super) fn clear_visible_filters(saved:&mut SavedSearch) {
    saved.category_id="All".into();
    saved.query.conditions.extensions.clear();
    saved.query.conditions.size.clear();
    saved.query.conditions.modified.clear();
}
pub(super) fn preset_label(presets:&[(&str,&str)], value:&str)->String {
    presets.iter().find(|(_,v)|*v==value).map(|(label,_)|fm_settings::localization::lookup(fm_settings::localization::current(), label).unwrap_or(label).to_owned()).unwrap_or_else(||value.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reset_keeps_keyword_scope_folder_flags_and_sort() {
        let mut saved=SavedSearch::default(); saved.query.text="report".into();saved.scope_id="subtree".into();
        saved.directory=r"E:\fixture".into();saved.query.conditions.folder=r"E:\fixture\inside".into();
        saved.query.flags.match_case=true;saved.sort.descending=true;
        saved.category_id="Documents".into();saved.query.conditions.extensions="txt;pdf".into();
        saved.query.conditions.size=">1mb".into();saved.query.conditions.modified="7days".into();
        let original=saved.clone();clear_visible_filters(&mut saved);
        assert_eq!(saved.query.text,original.query.text);assert_eq!(saved.scope_id,original.scope_id);
        assert_eq!(saved.directory,original.directory);assert_eq!(saved.sort,original.sort);
        assert_eq!(saved.query.flags,original.query.flags);assert_eq!(saved.query.conditions.folder,original.query.conditions.folder);
        assert_eq!(saved.category_id,"All");assert!(saved.query.conditions.size.is_empty());
        assert!(saved.query.conditions.modified.is_empty() && saved.query.conditions.extensions.is_empty());
    }
    #[test]
    fn every_menu_preset_is_accepted_by_the_existing_query_parser() {
        for (_,value) in SIZE {if !value.is_empty(){fm_query::syntax::size_condition(value).unwrap();}}
        for (_,value) in DATE {if !value.is_empty(){fm_query::syntax::modified_condition(value).unwrap();}}
    }
}

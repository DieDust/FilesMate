//! Stable Browser command identities; the renderer and source-coverage regression share this registry.
pub fn node(id: &str) -> u64 {
    match id {
        "batch-rename" => 7000,
        "batch-apply" => 7001,
        "batch-reset" => 7002,
        "batch-close" => 7003,
        "batch-regex" => 7004,
        "batch-case" => 7005,
        "batch-extension" => 7006,
        "batch-letter" => 7007,
        "index-previous" => 1440,
        "index-next" => 1441,
        "index-register" => 1442,
        "index-refresh" => 1443,
        "index-rebuild" => 1444,
        "index-remove" => 1445,
        "index-cancel" => 1446,
        "index-reset" => 1447,
        "index-change" => (1u64<<44)+1448,
        "index-resume" => (1u64<<44)+1449,
        "index-disks" => (1u64<<44)+1450,
        "index-budget" => (1u64<<44)+1451,
        "index-diagnostics" => (1u64<<44)+1452,
        "index-quota-keep" => (1u64<<44)+1453,
        "settings-toolbar" => 504,
        "toolbar-reset" => 550,
        "toolbar-refresh-toggle" => 1100,
        "toolbar-refresh-up" => 1101,
        "toolbar-refresh-down" => 1102,
        "toolbar-up-toggle" => 1104,
        "toolbar-up-up" => 1105,
        "toolbar-up-down" => 1106,
        "toolbar-copy-toggle" => 1108,
        "toolbar-copy-up" => 1109,
        "toolbar-copy-down" => 1110,
        "toolbar-move-toggle" => 1112,
        "toolbar-move-up" => 1113,
        "toolbar-move-down" => 1114,
        "toolbar-search-toggle" => 1116,
        "toolbar-search-up" => 1117,
        "toolbar-search-down" => 1118,
        "toolbar-settings-toggle" => 1120,
        "toolbar-settings-up" => 1121,
        "toolbar-settings-down" => 1122,
        "toolbar-theme-toggle" => 1124,
        "toolbar-theme-up" => 1125,
        "toolbar-theme-down" => 1126,
        "overflow-refresh" => 1000,
        "overflow-up" => 1001,
        "overflow-copy" => 1002,
        "overflow-move" => 1003,
        "overflow-search" => 1004,
        "overflow-settings" => 1005,
        "overflow-theme" => 1006,
        "settings-find-theme" => 1200,
        "settings-find-font" => 1201,
        "settings-find-motion" => 1202,
        "settings-find-sort" => 1203,
        "settings-find-columns" => 1204,
        "settings-find-scope" => 1205,
        "settings-find-depth" => 1206,
        "settings-find-backup" => 1207,
        "settings-find-restore" => 1208,
        "settings-find-toolbar" => 1209,
        "settings-find-updates" => 1210,
        "settings-find-alphabet" => 1211,
        "settings-find-filter-sort" => (1u64<<44)+1454,
        "reopen-tab" => 930,
        "sleep-tab" => 931,
        "transfer-tab" => 932,
        "new-tab" => 900,
        "filter-menu" => 68714,
        "folder-size-menu" => 68711,
        "new-file-window" => 933,
        "split-workspace" => 934,
        "back" => 901,
        "forward" => 902,
        "tab-left" => 903,
        "tab-right" => 904,
        "pin-current" => 905,
        "pin-rename" => 906,
        "pin-remove" => 907,
        "pin-up" => 908,
        "pin-down" => 909,
        "pin-apply" => 910,
        "pin-cancel" => 911,
        "settings-restore" => 912,
        "settings" => 400,
        "close-tab" => 401,
        "settings-theme-light" => 510,
        "settings-theme-dark" => 511,
        "settings-theme-forest" => 512,
        "settings-text-save" => 513,
        "settings-motion" => 514,
        "settings-backup" => 515,
        "settings-appearance" => 500,
        "settings-view" => 501,
        "settings-search" => 502,
        "settings-storage" => 503,
        "settings-scope-dir" => 516,
        "settings-scope-tree" => 517,
        "settings-scope-global" => 518,
        "settings-sort-name" => 519,
        "settings-sort-size" => 520,
        "settings-sort-date" => 521,
        "settings-sort-type" => 522,
        "settings-desc" => 523,
        "settings-col-name" => 600,
        "settings-col-location" => 601,
        "settings-col-type" => 602,
        "settings-col-size" => 603,
        "settings-col-modified" => 604,
        "settings-col-created" => 605,
        "settings-col-extension" => 606,
        "settings-col-attributes" => 607,
        "settings-col-accessed" => 608,
        "settings-col-path" => 609,
        "settings-col-tags" => 610,
        "refresh" => 10,
        "up" => 11,
        "copy" => 12,
        "move" => 13,
        "search-window" => 14,
        "search-page-open" => 69600,
        "menu" => 15,
        "theme" => 16,
        "search" => 17,
        "page-clear-folder" => 54150,
        "clear-search" => 54151,
        "alphabet-locator" => crate::alphabet_rail::TOOLBAR_NODE,
        "scope-dir" => 60,
        "scope-tree" => 61,
        "scope-global" => 62,
        "preview" => 64,
        "system-open" => 90,
        "system-open-with" => 91,
        "system-reveal" => 92,
        "system-properties" => 93,
        "system-copy-path" => 94,
        "system-explorer" => 95,
        "system-terminal" => 96,
        "query-case" => 65,
        "query-path" => 66,
        "query-regex" => 67,
        "query-grammar" => 68,
        "menu-copy" => 18,
        "menu-move" => 19,
        "previous" => 20,
        "next" => 21,
        "cancel" => 22,
        "expand-all" => 23,
        "collapse-all" => 24,
        "depth" => 25,
        "filter" => 26,
        "sort-name" => 27,
        "sort-size" => 28,
        "sort-modified" => 29,
        "sort-type" => 30,
        "descending" => 31,
        "menu-expand" => 32,
        "menu-collapse" => 33,
        "menu-depth" => 34,
        "clipboard-copy" => 40,
        "clipboard-cut" => 41,
        "clipboard-paste" => 42,
        "rename" => 43,
        "new-folder" => 44,
        "new-file" => 45,
        "recycle" => 46,
        "undo" => 47,
        "toolbar-new-folder" => 1600,
        "toolbar-cut" => 1601,
        "toolbar-copy" => 1602,
        "toolbar-paste" => 1603,
        "toolbar-rename" => 1604,
        "toolbar-recycle" => 1605,
        "preview-pane" => 54014,
        "advanced-search" => 54000,
        "tree-tools" | "sort-menu" => 54012,
        "view-menu" => 52010,
        "show-hidden-files" => 52033,
        "operation-history" => 54010,
        "dismiss-delete-toast" => 897623,
        "name-ok" => 48,
        "name-cancel" => 49,
        "conflict-skip" => 50,
        "conflict-keep" => 51,
        "conflict-replace" => 52,
        "conflict-cancel" => 53,
        "collection" => 940,
        "collection-add" => 941,
        "collection-remove" => 942,
        "collection-copy" => 943,
        "collection-move" => 944,
        "collection-refresh" => 945,
        "collection-close" => 946,
        "collection-clear" => 947,
        "collection-select-all" => 948,
        "open-recycle-bin" => 935,
        "recycle-refresh" => 936,
        "recycle-restore" => 937,
        "recycle-cancel" => 938,
        "recycle-empty" => 56530,
        "workspace.home.show_quick_access" => (1u64<<43)+62720,
        "workspace.home.show_drives" => (1u64<<43)+62721,
        "workspace.home.show_recent_used" => (1u64<<43)+62722,
        "workspace.home.show_recent_closed" => (1u64<<43)+62723,
        "workspace.home.show_bookmarks" => (1u64<<43)+62724,
        "workspace.home.show_frequent_folders" => (1u64<<43)+62731,
        _ => unreachable!("button must have a stable semantic id: {id}"),
    }
}

#[cfg(test)]
#[path = "workspace_entry_audit.rs"]
mod workspace_entry_audit;

#[cfg(test)]
mod tests {
    use super::{node, workspace_entry_audit};
    use std::{collections::BTreeSet, path::Path};
    fn source_keys(source: &str) -> Vec<&str> {
        let mut keys = Vec::new();
        for method in [
            ".button",
            ".icon_button",
            ".command_button",
            ".search_page_action",
            ".sidebar_command",
            ".settings_search_command",
        ] {
            let mut rest = source;
            while let Some(at) = rest.find(method) {
                rest = &rest[at + method.len()..];
                let call = rest.trim_start();
                let Some(call) = call.strip_prefix('(') else {
                    continue;
                };
                let argument = call.trim_start();
                let Some(argument) = argument.strip_prefix('"') else {
                    continue;
                };
                if let Some(end) = argument.find('"') {
                    keys.push(&argument[..end]);
                }
            }
        }
        keys
    }
    fn check_sources(directory: &Path, keys: &mut BTreeSet<String>) {
        for entry in std::fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                check_sources(&path, keys);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                let source = std::fs::read_to_string(&path).unwrap();
                if source.lines().any(|line| {
                    matches!(line.trim(), "impl Browser {" | "impl Render for Browser {")
                }) {
                    for key in source_keys(&source) {
                        node(key);
                        keys.insert(key.to_owned());
                    }
                }
            }
        }
    }
    #[test]
    fn actual_browser_button_calls_all_have_registered_ids() {
        let mut keys = BTreeSet::new();
        check_sources(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut keys,
        );
        assert!(
            keys.len() >= 60,
            "Browser source scan did not cover the real host modules"
        );
        assert!(keys.contains("new-tab"));
        assert!(keys.contains("clear-search"));
        assert!(keys.contains("page-clear-folder"), "the scoped search action must be registered");
        let page = include_str!("host_search_page/mod.rs");
        assert!(page.contains("key: \"search-page-open\"") && page.contains("host.open_global_search_page(cx)"));
        assert_eq!(node("search-page-open"), 69600);
        let ids = keys.iter().map(|key| node(key)).collect::<BTreeSet<_>>();
        assert!(ids.contains(&node("new-tab")));
        // Legacy IDs remain stable; the current entry points are menu commands,
        // whose IDs are checked together with reachability and real callbacks.
        assert_eq!(node("new-file-window"), 933);
        assert_eq!(node("split-workspace"), 934);
        assert_eq!(node("menu"), 15);
        assert_eq!(node("view-menu"), 52010);
        workspace_entry_audit::validate(workspace_entry_audit::actual_sources())
            .expect("current workspace entries lost their ID, reachability or host execution path");
        println!("checked {} actual Browser button keys", keys.len());
    }
    #[test]
    fn first_directory_window_render_requires_workspace_entry_ids() {
        let main = include_str!("main.rs");
        let render = main.split("impl Render for Browser {").nth(1).unwrap();
        let keys = source_keys(render);
        assert!(keys.contains(&"new-tab"), "first directory render lost its tab entry");
        node("new-tab");
        // The first directory window is Browser; Host title controls only appear
        // after a workspace window opens. Check the first window's live menus.
        workspace_entry_audit::validate(workspace_entry_audit::actual_sources())
            .expect("first directory window cannot reach the workspace commands");
        assert!(
            main.contains("let node_id = button_ids::node(id);"),
            "real command_button_layout must use the tested registry"
        );
    }
    #[test]
    fn actual_dynamic_toolbar_and_settings_keys_are_registered() {
        for key in fm_settings::toolbar_layout::ITEM_KEYS { node(key); }
        for action in fm_settings::ToolbarAction::ALL {
            node(action.key(false));
            node(action.key(true));
            for kind in 0..3 {
                node(action.edit_key(kind));
            }
        }
        // Settings search moved to its own visual actions. Keep all legacy
        // command IDs stable for clients using the original toolbar registry.
        let mut rest = include_str!("button_ids.rs").split("#[cfg(test)]").next().unwrap();
        let mut legacy = BTreeSet::new();
        let mut count = 0;
        while let Some(at) = rest.find("\"settings-find-") {
            rest = &rest[at + 1..];
            let end = rest.find('"').unwrap();
            assert!(legacy.insert(node(&rest[..end])));
            count += 1;
            rest = &rest[end + 1..];
        }
        assert_eq!(count, 13);
    }
    #[test]
    #[should_panic(expected = "button must have a stable semantic id")]
    fn unregistered_buttons_still_fail_the_guard() {
        node("unregistered-regression-probe");
    }
}

#[cfg(test)]
#[test]
fn index_budget_has_unique_registered_semantic_identity() {
    let id=node("index-budget");assert_eq!(id,(1u64<<44)+1451);
    for line in include_str!("button_ids.rs").split("        _ =>").next().unwrap().lines() {
        if let Some((names,_))=line.split_once("=>") {
            for name in names.split('"').skip(1).step_by(2) {if name!="index-budget" {assert_ne!(node(name),id,"semantic ID collision with {name}");}}
        }
    }
}

#[cfg(test)]
#[test]
fn p53_index_page_literal_command_ids_registered_and_new_ids_unique(){
 for source in [include_str!("settings_tab/index_cards.rs"),include_str!("settings_tab/exclusions.rs")] {
  for marker in ["button_ids::node(","settings_search_command("] {
   let mut rest=source;
   while let Some(at)=rest.find(marker){rest=&rest[at+marker.len()..];let candidate=rest.trim_start();if let Some(candidate)=candidate.strip_prefix('"'){let end=candidate.find('"').unwrap();node(&candidate[..end]);}}
  }
 }
 for key in ["index-diagnostics","index-quota-keep","settings-find-filter-sort"] {
  let target=node(key);
  for line in include_str!("button_ids.rs").split("        _ =>").next().unwrap().lines(){
   if let Some((names,_))=line.split_once("=>") {for other in names.split('"').skip(1).step_by(2){if other!=key{assert_ne!(node(other),target,"collision {key}/{other}");}}}
  }
 }
 assert_eq!(node("index-diagnostics"),(1u64<<44)+1452);assert_eq!(node("index-quota-keep"),(1u64<<44)+1453);
}

use super::*;

#[test]
fn directory_sort_ids_cover_all_fields() {
    let ids: Vec<_> = SortKey::ALL.into_iter().map(SortKey::id).collect();
    assert_eq!(
        ids,
        [
            "name",
            "modified",
            "type",
            "size",
            "created",
            "tags",
            "extension",
            "attributes",
            "accessed",
            "location",
            "path",
            "name_length",
            "read_only",
            "compressed",
            "folder_name",
            "path_length",
            "hidden",
            "system",
            "archive_flag",
            "encrypted",
        ]
    );
    for key in SortKey::ALL {
        assert_eq!(SortKey::from_id(key.id()), Some(key));
    }
    assert_eq!(SortKey::from_id("priority"), None);
    for key in SortKey::ALL {
        let encoded = serde_json::to_string(&key).unwrap();
        assert_eq!(serde_json::from_str::<SortKey>(&encoded).unwrap(), key);
    }
    assert_eq!(
        serde_json::to_string(&SortKey::Modified).unwrap(),
        "\"Modified\""
    );
}

#[test]
fn directory_sort_grouping_and_unknown_direction_are_independent() {
    for key in SortKey::ALL {
        let ascending = order_clause(key, false, EntryGrouping::FoldersFirst);
        let descending = order_clause(key, true, EntryGrouping::FoldersFirst);
        assert!(ascending.contains("dir DESC,"));
        assert!(descending.contains("dir DESC,"));
        if key == SortKey::Name {
            assert_eq!(ascending, "dir DESC,key COLLATE FM_NATURAL ASC,id");
            assert_eq!(descending, "dir DESC,key COLLATE FM_NATURAL DESC,id");
        } else {
            assert!(ascending.ends_with("key COLLATE FM_NATURAL,id"));
            assert!(descending.ends_with("key COLLATE FM_NATURAL,id"));
        }
        if key.requires_exact_metadata() {
            assert!(ascending.starts_with("CASE WHEN"));
            assert!(descending.starts_with("CASE WHEN"));
        }
    }
}
#[test]
fn natural_order_compares_entire_numeric_runs_after_a_shared_prefix() {
    let mut names = ["图12a.jpg", "图0002.jpg", "图123.jpg", "图2.jpg", "图000.jpg", "图0.jpg",
        "图100000000000000000000000000000.jpg", "图99999999999999999999999999999.jpg"];
    names.sort_by(|a, b| crate::catalog::natural(a, b));
    assert_eq!(names, ["图0.jpg", "图000.jpg", "图2.jpg", "图0002.jpg", "图12a.jpg",
        "图123.jpg", "图99999999999999999999999999999.jpg",
        "图100000000000000000000000000000.jpg"]);
}

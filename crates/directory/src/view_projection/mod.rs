//! Complete directory ordering, evaluated before paging or tree expansion.
use fm_contracts::{EntryGrouping, SortKey};

pub fn order_clause(sort: SortKey, descending: bool, grouping: EntryGrouping) -> String {
    order_clause_inner(sort, descending, grouping, false)
}

/// Fixed local NTFS enumeration can supply display timestamps for this
/// one-level view. Match the native prefix's lossless filename tiebreaker.
pub(crate) fn native_date_order(sort: SortKey, descending: bool, grouping: EntryGrouping) -> String {
    order_clause_inner(sort, descending, grouping, true)
}

fn order_clause_inner(sort: SortKey, descending: bool, grouping: EntryGrouping, native_dates: bool) -> String {
    let group = match grouping {
        EntryGrouping::FoldersFirst => "dir DESC,",
        EntryGrouping::Mixed => "",
        EntryGrouping::FilesFirst => "dir ASC,",
    };
    let attribute;
    let column = match sort {
        SortKey::Name => "key COLLATE FM_NATURAL",
        SortKey::Size => "CASE WHEN size>=0 THEN size END",
        SortKey::Modified => "CASE WHEN modified>=0 THEN modified END",
        SortKey::Type | SortKey::Extension => "kind COLLATE FM_NATURAL",
        SortKey::Created => {
            "CASE WHEN json_type(details,'$.created_ms')='integer' AND json_extract(details,'$.created_ms')>=0 THEN json_extract(details,'$.created_ms') END"
        }
        SortKey::Accessed => {
            "CASE WHEN json_type(details,'$.accessed_ms')='integer' AND json_extract(details,'$.accessed_ms')>=0 THEN json_extract(details,'$.accessed_ms') END"
        }
        SortKey::Attributes => {
            "CASE WHEN json_type(details,'$.attributes')='integer' AND json_extract(details,'$.attributes') BETWEEN 0 AND 4294967295 THEN json_extract(details,'$.attributes') END"
        }
        SortKey::Location => "fm_sort_parent(path) COLLATE FM_NATURAL",
        SortKey::FullPath => "fm_sort_path(path) COLLATE FM_NATURAL",
        SortKey::NameLength => "length(name)",
        SortKey::FolderName => "fm_sort_folder_name(path) COLLATE FM_NATURAL",
        SortKey::PathLength => "fm_sort_path_length(path)",
        SortKey::ReadOnly | SortKey::Compressed | SortKey::Hidden | SortKey::System
        | SortKey::ArchiveFlag | SortKey::Encrypted => {
            let mask = sort.attribute_mask().unwrap_or_default();
            attribute = format!("CASE WHEN coalesce(json_extract(details,'$.verification'),'HandleVerified') IN ('HandleVerified','DirectorySnapshot') THEN (json_extract(details,'$.attributes') & {mask}) END");
            &attribute
        }
        // A successfully opened, empty catalog means known untagged, not unknown.
        SortKey::Tags => {
            "coalesce((SELECT sort_key FROM fm_tag_sort WHERE file_key=fm_tag_key(volume,object)),'') COLLATE FM_TAGS"
        }
    };
    // Cached fields can preserve the last observed display order while the
    // reopened directory refreshes. They never make EntryVerification verified
    // and are never used to authorize Capture/native operations.
    let display_basis = if native_dates {
        "(coalesce(json_extract(details,'$.verification'),'HandleVerified')='HandleVerified' OR (json_extract(details,'$.verification')='DirectorySnapshot' AND json_type(details,'$.attributes')='integer') OR EXISTS(SELECT 1 FROM navigation_cached_fields cache WHERE cache.node=id))"
    } else {
        "(coalesce(json_extract(details,'$.verification'),'HandleVerified')='HandleVerified' OR EXISTS(SELECT 1 FROM navigation_cached_fields cache WHERE cache.node=id))"
    };
    let unknown = if sort.requires_exact_metadata() {
        format!(
            "CASE WHEN NOT {display_basis} OR ({column}) IS NULL THEN 1 ELSE 0 END,"
        )
    } else if matches!(sort, SortKey::Location | SortKey::FullPath | SortKey::FolderName) || sort.attribute_mask().is_some() {
        format!("CASE WHEN ({column}) IS NULL THEN 1 ELSE 0 END,")
    } else {
        String::new()
    };
    // Do not let unknown retained values reorder the unresolved tail. Both directions
    // retain the same natural-name/RowId tie order. Grouping remains independent.
    let value = if sort.requires_exact_metadata() {
        format!(
            "CASE WHEN {display_basis} THEN {column} END"
        )
    } else {
        column.into()
    };
    let direction = if descending { "DESC" } else { "ASC" };
    let ties = if native_dates { "base,id" } else { "id" };
    if sort == SortKey::Name {
        return format!("{group}{column} {direction},{ties}");
    }
    format!("{unknown}{group}{value} {direction},key COLLATE FM_NATURAL,{ties}")
}

#[cfg(test)]
#[path = "sort_tests.rs"]
mod tests;

/// Recursive totals exist only in the ephemeral actor-owned evidence snapshot.
/// Legacy metadata comparators remain available to metadata-only callers/tests.
pub fn order_clause_with_folder_sizes(sort:SortKey,descending:bool,grouping:EntryGrouping)->String {
    let order=order_clause(sort,descending,grouping);
    if sort!=SortKey::Size{return order;}
    order.replace("CASE WHEN size>=0 THEN size END", "CASE WHEN dir=1 THEN (SELECT bytes FROM fm_folder_size_order fs WHERE fs.row_id=id) WHEN size>=0 THEN size END")
        .replace("(coalesce(json_extract(details,'$.verification'),'HandleVerified')='HandleVerified' OR EXISTS(SELECT 1 FROM navigation_cached_fields cache WHERE cache.node=id))", "(dir=1 OR coalesce(json_extract(details,'$.verification'),'HandleVerified')='HandleVerified' OR EXISTS(SELECT 1 FROM navigation_cached_fields cache WHERE cache.node=id))")
}

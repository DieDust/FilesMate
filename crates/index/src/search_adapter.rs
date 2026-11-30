use crate::{Scope, query_flags, query_projection::Projection, search_features::SearchFeatures};
use fm_contracts::*;
use fm_query::{
    categories::{Builtin, Category},
    conditions::{Conditions, SearchQuery},
    ordering::{SearchSort, SortColumn},
};
use std::path::Path;
pub(crate) fn compile(
    options: &ViewOptions,
    scope: Scope,
    path: &Path,
) -> Result<Projection, String> {
    let query = SearchQuery {
        text: options.query.clone().unwrap_or_default(),
        flags: query_flags(options),
        conditions: options
            .search
            .as_ref()
            .map(|s| Conditions {
                folder: s.conditions.folder.clone(),
                extensions: s.conditions.extensions.clone(),
                size: s.conditions.size.clone(),
                modified: s.conditions.modified.clone(),
            })
            .unwrap_or_default(),
    };
    let (category, sort, features) = if let Some(s) = &options.search {
        s.validate()?;
        let category = category_from_snapshot(s)?;
        (
            category,
            SearchSort {
                column: SortColumn::from_id(&s.sort).ok_or("Unknown sort column")?,
                descending: s.descending,
            },
            SearchFeatures {
                ranking: s.ranking.clone(),
                usage: s.usage.clone(),
                show_hidden: options.show_hidden,
                hidden: s.hidden.clone(),
                include_executables: s.include_executables,
                programs: scope == Scope::Global,
            },
        )
    } else {
        (
            Category::defaults()
                .into_iter()
                .find(|c| c.builtin == Some(Builtin::All))
                .unwrap(),
            SearchSort {
                column: SortColumn::from_id(options.sort.id()).ok_or("Unknown directory sort column")?,
                descending: options.descending,
            },
            SearchFeatures {show_hidden: options.show_hidden, programs: scope == Scope::Global, ..Default::default()},
        )
    };
    let group = match options.grouping {
        EntryGrouping::FoldersFirst => "dir DESC,",
        EntryGrouping::Mixed => "",
        EntryGrouping::FilesFirst => "dir ASC,",
    };
    Projection::compile(
        &query,
        &category,
        sort,
        group,
        scope,
        path,
        &options.filter,
        &features,
    )
}

fn category_from_snapshot(s: &SearchSnapshot) -> Result<Category, String> {
    let category = Category {
        id: s.category.id.clone(),
        name: s.category.name.clone(),
        builtin: s
            .category
            .builtin
            .as_deref()
            .map(|id| Builtin::from_id(id).ok_or("Unknown builtin category"))
            .transpose()?,
        extensions: s.category.extensions.clone(),
        visible: s.category.visible,
    };
    category.validate()?;
    if !category.visible {
        return Err("Hidden category cannot be submitted".into());
    }
    Ok(category)
}

/// Catalog entries retain their source path suffix (never the launch target's).
/// Only these four non-directory kinds can be emitted by program_catalog.
/// Keep this dependency independent of query text: aliases may match that text,
/// but Projection applies this same formal category guard to aliases too.
pub(crate) fn uses_program_catalog(options: &ViewOptions) -> bool {
    let Some(snapshot) = &options.search else { return true; };
    let Ok(category) = category_from_snapshot(snapshot) else { return true; };
    match category.builtin {
        Some(Builtin::All | Builtin::Applications | Builtin::Executables) => true,
        Some(Builtin::Documents | Builtin::Images | Builtin::Media | Builtin::Folders) => false,
        None => fm_query::syntax::parse_extensions(&category.extensions.join(","))
            .map(|extensions| extensions.iter().any(|ext|
                matches!(ext.as_str(), "exe" | "com" | "lnk" | "appref-ms")))
            .unwrap_or(true),
    }
}

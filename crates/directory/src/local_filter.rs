//! Folder and subtree searches use the same compiled predicate as index results.
//! The SQL source owns the root boundary. A condition can only narrow that source.
use crate::entry_predicate::EntryPredicate;
use fm_contracts::{FileId, SortKey, ViewOptions};
use fm_query::{
    categories::{Builtin, Category},
    conditions::{Conditions, SearchQuery},
    syntax::Flags,
};
use rusqlite::{Connection, functions::FunctionFlags};
use std::{collections::HashSet, path::Path};

pub fn validate(options: &ViewOptions) -> Result<(), String> {
    compile(options).map(drop)
}

fn compile(options: &ViewOptions) -> Result<EntryPredicate, String> {
    let detail = options
        .search
        .as_ref()
        .ok_or("Missing folder search conditions")?;
    detail.validate()?;
    if !options.filter.is_empty()
        || options.index_directory.is_some()
        || options.full_filename_results
    {
        return Err("Invalid folder search scope".into());
    }
    if SortKey::from_id(&detail.sort).is_none() {
        return Err("Invalid folder search order".into());
    }
    let c = &detail.category;
    let builtin = c
        .builtin
        .as_deref()
        .map(|id| Builtin::from_id(id).ok_or("Invalid search category"))
        .transpose()?;
    let category = Category {
        id: c.id.clone(),
        name: c.name.clone(),
        builtin,
        extensions: c.extensions.clone(),
        visible: c.visible,
    };
    let conditions = &detail.conditions;
    let text = options.query.as_ref().ok_or("Missing folder query")?;
    // Plain folder text is a literal substring, even when a name contains
    // spaces or query punctuation. SQLite already applies it before this call.
    let query = SearchQuery {
        text: if literal(options) {
            String::new()
        } else {
            text.clone()
        },
        flags: Flags {
            match_case: options.query_case,
            match_path: options.query_path,
            regex: options.query_regex,
            extended: options.query_extended,
        },
        conditions: Conditions {
            folder: conditions.folder.clone(),
            extensions: conditions.extensions.clone(),
            size: conditions.size.clone(),
            modified: conditions.modified.clone(),
        },
    };
    EntryPredicate::new(&query, &category)
}

pub(crate) fn literal(o: &ViewOptions) -> bool {
    !(o.query_case || o.query_path || o.query_regex || o.query_extended)
}

const FUNCTION: &str = "fm_folder_result";
const ARITY: i32 = 7;
pub(crate) struct Binding<'a>(&'a Connection);
impl Drop for Binding<'_> {
    fn drop(&mut self) {
        let _ = self.0.remove_function(FUNCTION, ARITY);
    }
}

pub(crate) fn bind<'a>(db: &'a Connection, o: &ViewOptions) -> Result<Option<Binding<'a>>, String> {
    let Some(detail) = &o.search else {
        return Ok(None);
    };
    let predicate = compile(o)?;
    let needs_path = predicate.needs_path();
    let hidden: HashSet<_> = detail.hidden.iter().copied().collect();
    let executables = detail.include_executables;
    db.create_scalar_function(
        FUNCTION,
        ARITY,
        FunctionFlags::SQLITE_UTF8
            | FunctionFlags::SQLITE_DETERMINISTIC
            | FunctionFlags::SQLITE_DIRECTONLY,
        move |ctx| {
            let dir = ctx.get::<bool>(1)?;
            if !hidden.is_empty()
                && hidden.contains(&FileId {
                    volume: ctx.get::<i64>(4)? as u64,
                    object: ctx.get::<i64>(5)? as u64,
                })
            {
                return Ok(false);
            }
            let name = ctx
                .get_raw(0)
                .as_str()
                .map_err(|e| rusqlite::Error::UserFunctionError(Box::new(e)))?;
            if !executables
                && !dir
                && Path::new(name)
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("exe") || e.eq_ignore_ascii_case("com"))
            {
                return Ok(false);
            }
            let path = if needs_path {
                Some(crate::catalog::path(ctx.get(6)?))
            } else {
                None
            };
            Ok(predicate.matches_metadata(
                name,
                path.as_deref(),
                Some(dir),
                Some(ctx.get::<i64>(2)? as u64),
                Some(ctx.get::<i64>(3)? as u64),
            ))
        },
    )
    .map_err(|error| error.to_string())?;
    Ok(Some(Binding(db)))
}

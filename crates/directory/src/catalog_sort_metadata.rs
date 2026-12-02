//! Pure cached-path SQL values; no filesystem metadata calls on sorting.
use super::*;
use rusqlite::functions::FunctionFlags;

pub(super) fn install(db: &Connection) -> Result<()> {
    let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC;
    for (name, parent) in [("fm_sort_path", false), ("fm_sort_parent", true)] {
        db.create_scalar_function(name, 1, flags, move |ctx| {
            let bytes: Vec<u8> = ctx.get(0)?;
            #[cfg(windows)]
            if bytes.len() % 2 != 0 {
                return Ok(None::<String>);
            }
            let native = path(bytes);
            let value = if parent {
                native.parent()
            } else {
                Some(native.as_path())
            };
            Ok(value
                .filter(|p| !p.as_os_str().is_empty())
                .map(|p| p.to_string_lossy().to_lowercase()))
        })
        .map_err(err)?;
    }
    db.create_scalar_function("fm_sort_folder_name", 1, flags, |ctx| {
        let native = path(ctx.get(0)?);
        Ok(native.parent().map(|parent|
            parent.file_name().unwrap_or(parent.as_os_str()).to_string_lossy().to_lowercase()))
    }).map_err(err)?;
    db.create_scalar_function("fm_sort_path_length", 1, flags, |ctx| {
        let native = path(ctx.get(0)?);
        Ok(native.to_string_lossy().chars().count() as i64)
    }).map_err(err)?;
    Ok(())
}
impl Catalog {
    /// Only active tag-sorted panels call this, at the reader's 250ms cadence.
    pub(crate) fn poll_tag_sort(&self) -> bool {
        self.tags.borrow_mut().poll(&self.db)
    }
}

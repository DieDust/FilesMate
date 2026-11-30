//! Read-only preferences consumed by the full-index projection.
use fm_contracts::FileId;
pub(crate) mod programs;
pub const HIDDEN_LIMIT: usize = 1024;
#[derive(Clone, Debug)]
pub struct SearchFeatures {
    pub ranking: fm_contracts::SearchRanking,
    pub usage: Vec<fm_contracts::SearchUsageScore>,
    /// System file attribute visibility, separate from the user-hidden identity set.
    pub show_hidden: bool,
    /// Stable identities, including all hard-link locations of a hidden file.
    pub hidden: Vec<FileId>,
    pub include_executables: bool,
    /// Internal capability; only the Global adapter enables the temporary catalog.
    pub programs: bool,
}
impl Default for SearchFeatures {
    fn default() -> Self {
        Self {
            ranking: Default::default(),
            usage: vec![],
            show_hidden: true,
            hidden: vec![],
            include_executables: true,
            programs: false,
        }
    }
}
impl SearchFeatures {
    pub fn validate(&self) -> Result<(), String> {
        self.ranking.validate()?;
        fm_contracts::validate_usage_scores(&self.usage)?;
        if self.hidden.len() > HIDDEN_LIMIT {
            return Err("隐藏搜索结果最多 1024 个稳定身份".into());
        }
        let unique: std::collections::HashSet<_> = self.hidden.iter().collect();
        if unique.len() != self.hidden.len() {
            return Err("隐藏搜索结果身份重复".into());
        }
        Ok(())
    }
}

/// Registered once by Store::open alongside its existing regex and natural collation functions.
pub fn register_functions(db: &crate::guarded_sql::Connection) -> Result<(), String> {
    crate::tag_projection::install(db)?;
    db.create_scalar_function("fm_program_alias",3,
        rusqlite::functions::FunctionFlags::SQLITE_UTF8 | rusqlite::functions::FunctionFlags::SQLITE_DETERMINISTIC,
        |ctx| {let aliases:String=ctx.get(0)?;let text:String=ctx.get(1)?;let case:i64=ctx.get(2)?;
            Ok(programs::alias_matches(&aliases,&text,case!=0))}).map_err(|e|e.to_string())?;
    db.create_scalar_function(
        "fm_wildcard",
        3,
        rusqlite::functions::FunctionFlags::SQLITE_UTF8
            | rusqlite::functions::FunctionFlags::SQLITE_DETERMINISTIC,
        |ctx| {
            let pattern: String = ctx.get(0)?;
            let case: i64 = ctx.get(1)?;
            let text: String = ctx.get(2)?;
            Ok(fm_query::wildcard::matches(&pattern, &text, case != 0))
        },
    )
    .map_err(|e| e.to_string())
}

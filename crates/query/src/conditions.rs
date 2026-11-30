//! Pure search inputs shared by every search surface.
use crate::syntax::{self, Expr, Flags, Term};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Conditions {
    /// Optional additional subtree constraint; the actor's explicit scope still applies.
    pub folder: String,
    pub extensions: String,
    pub size: String,
    /// Legacy local-calendar dm semantics, including today/yesterday/Ndays.
    pub modified: String,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchQuery {
    pub text: String,
    pub flags: Flags,
    pub conditions: Conditions,
}
pub fn and(a: Expr, b: Expr) -> Expr {
    match (a, b) {
        (Expr::All, b) => b,
        (a, Expr::All) => a,
        (a, b) => Expr::And(Box::new(a), Box::new(b)),
    }
}
impl SearchQuery {
    pub fn compile(&self) -> Result<Expr, String> {
        let c = &self.conditions;
        for (label, text, limit) in [
            ("目录", &c.folder, 4096),
            ("扩展名", &c.extensions, 1024),
            ("大小", &c.size, 100),
            ("修改日期", &c.modified, 100),
        ] {
            if text.encode_utf16().count() > limit || text.contains('\0') {
                return Err(format!("{label}条件无效或超过 {limit} UTF-16 单位"));
            }
        }
        if self.text.contains('\0') {
            return Err("查询不能包含 NUL".into());
        }
        let mut expr = syntax::parse_with(&self.text, self.flags)?;
        if !c.folder.trim().is_empty() {
            expr = and(
                expr,
                Expr::Term(Term::Scope {
                    value: syntax::normalize_scope(&c.folder)?,
                    recursive: true,
                }),
            );
        }
        for (text, compile) in [
            (
                &c.extensions,
                syntax::extension_condition as fn(&str) -> Result<Expr, String>,
            ),
            (&c.size, syntax::size_condition),
            (&c.modified, syntax::modified_condition),
        ] {
            if !text.trim().is_empty() {
                expr = and(expr, compile(text.trim())?);
            }
        }
        Ok(expr)
    }

    /// Storage validation does not execute or silently upgrade a newly unsupported saved regex.
    pub fn validate_stored(&self) -> Result<(), String> {
        match self.compile() {
            Ok(_) => Ok(()),
            Err(error)
                if self.flags.regex
                    && !self.flags.extended
                    && error.starts_with("旧正则不支持兼容转换") =>
            {
                let mut raw = self.clone();
                raw.flags.extended = true;
                raw.compile().map(|_| ())
            }
            Err(error) => Err(error),
        }
    }
    pub fn has_conditions(&self) -> bool {
        let c = &self.conditions;
        [&c.folder, &c.extensions, &c.size, &c.modified]
            .iter()
            .any(|s| !s.trim().is_empty())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn separate_constraints_apply_to_entire_or_and_regex_queries() {
        let mut q = SearchQuery {
            text: "one | two".into(),
            ..Default::default()
        };
        q.conditions.size = ">1kb".into();
        assert!(matches!(q.compile().unwrap(), Expr::And(a, _) if matches!(*a, Expr::Or(..))));
        q.text = "^report".into();
        q.flags.regex = true;
        assert!(
            matches!(q.compile().unwrap(), Expr::And(a, _) if matches!(*a, Expr::Term(Term::Regex{..})))
        );
        q.text.clear();
        q.flags.regex = false;
        assert!(q.has_conditions());
        assert!(q.compile().is_ok());
        q.conditions.extensions = "txt\" | folder:".into();
        assert!(q.compile().is_err());
    }
}

//! Shared UI filter edits. No settings writes, actor commands or query-text rewriting.
use crate::{
    categories::{Builtin, Category},
    suggestions::SavedSearch,
    syntax::{self, Expr, Field, Term},
};

pub const EXTENSION_INPUT_HINT: &str = "多个扩展名用空格或分号分隔";
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExtensionDomain {
    Any,
    Allowed(Vec<String>),
    Inapplicable,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditError {
    Invalid(String),
    MissingCategory(String),
    NotApplicable(String),
    Incompatible {
        category: String,
        extensions: Vec<String>,
    },
}
impl std::fmt::Display for EditError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(reason) => f.write_str(reason),
            Self::MissingCategory(id) => write!(f, "类别已删除，请重新选择：{id}"),
            Self::NotApplicable(id) => write!(f, "当前类别不适用文件扩展名：{id}"),
            Self::Incompatible {
                category,
                extensions,
            } => write!(
                f,
                "扩展名不属于当前类别 {category}：{}",
                extensions.join(";")
            ),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    pub changed: bool,
    pub extensions: String,
    /// Only category restriction cleanup, never a silent change or an ordinary uncheck.
    pub removed_extensions: Vec<String>,
}
pub fn normalize_extensions(value: &str) -> Result<Vec<String>, EditError> {
    if value.trim().is_empty() {
        return Ok(Vec::new());
    }
    syntax::parse_extensions(value).map_err(EditError::Invalid)
}
pub fn canonical_extensions(value: &str) -> Result<String, EditError> {
    normalize_extensions(value).map(|values| values.join(";"))
}
fn suffixes(expr: &Expr, out: &mut Vec<String>) -> Result<(), EditError> {
    match expr {
        Expr::And(a, b) | Expr::Or(a, b) => {
            suffixes(a, out)?;
            suffixes(b, out)?;
        }
        Expr::Term(Term::Text {
            field: Field::Extension,
            value,
            ..
        }) => {
            if !out.contains(value) {
                out.push(value.clone());
            }
        }
        Expr::Term(Term::Kind(false)) => {}
        _ => {
            return Err(EditError::Invalid(
                "类别没有可用于扩展名菜单的后缀表达式".into(),
            ));
        }
    }
    Ok(())
}
pub fn extension_domain(category: &Category) -> Result<ExtensionDomain, EditError> {
    category.validate().map_err(EditError::Invalid)?;
    match category.builtin {
        Some(Builtin::All) => Ok(ExtensionDomain::Any),
        Some(Builtin::Folders | Builtin::Applications) => Ok(ExtensionDomain::Inapplicable),
        _ => {
            let expression = category.indexed_expression().map_err(EditError::Invalid)?;
            let mut values = Vec::new();
            suffixes(&expression, &mut values)?;
            Ok(ExtensionDomain::Allowed(values))
        }
    }
}
fn current_category<'a>(
    saved: &SavedSearch,
    catalog: &'a [Category],
) -> Result<&'a Category, EditError> {
    catalog
        .iter()
        .find(|category| category.id == saved.category_id)
        .ok_or_else(|| EditError::MissingCategory(saved.category_id.clone()))
}
fn validate_values(category: &Category, values: &[String]) -> Result<(), EditError> {
    if values.is_empty() {
        return Ok(());
    }
    match extension_domain(category)? {
        ExtensionDomain::Any => Ok(()),
        ExtensionDomain::Inapplicable => Err(EditError::NotApplicable(category.id.clone())),
        ExtensionDomain::Allowed(allowed) => {
            let incompatible: Vec<_> = values
                .iter()
                .filter(|value| !allowed.contains(value))
                .cloned()
                .collect();
            if incompatible.is_empty() {
                Ok(())
            } else {
                Err(EditError::Incompatible {
                    category: category.id.clone(),
                    extensions: incompatible,
                })
            }
        }
    }
}
/// Applies only after all validation; errors leave the previous valid search unchanged.
pub fn edit_extensions(
    saved: &mut SavedSearch,
    value: &str,
    catalog: &[Category],
) -> Result<Edit, EditError> {
    let values = normalize_extensions(value)?;
    validate_values(current_category(saved, catalog)?, &values)?;
    let normalized = values.join(";");
    let changed = saved.query.conditions.extensions != normalized;
    saved.query.conditions.extensions = normalized.clone();
    Ok(Edit {
        changed,
        extensions: normalized,
        removed_extensions: Vec::new(),
    })
}
/// A checkbox row owns exactly one normalized suffix; it never broadens the category.
pub fn toggle_extension(
    saved: &mut SavedSearch,
    suffix: &str,
    catalog: &[Category],
) -> Result<Edit, EditError> {
    let chosen = normalize_extensions(suffix)?;
    if chosen.len() != 1 {
        return Err(EditError::Invalid("扩展名选项必须是单个后缀".into()));
    }
    toggle_extensions(saved, suffix, catalog)
}
/// Compatibility for existing named format cards. A partial set is not a checked group.
pub fn toggle_extensions(
    saved: &mut SavedSearch,
    input: &str,
    catalog: &[Category],
) -> Result<Edit, EditError> {
    let chosen = normalize_extensions(input)?;
    if chosen.is_empty() {
        return Err(EditError::Invalid("扩展名选项不能为空".into()));
    }
    let category = current_category(saved, catalog)?;
    validate_values(category, &chosen)?;
    let mut values = normalize_extensions(&saved.query.conditions.extensions)?;
    if chosen.iter().all(|key| values.contains(key)) {
        values.retain(|value| !chosen.contains(value));
    } else {
        for key in chosen {
            if !values.contains(&key) {
                values.push(key);
            }
        }
    }
    edit_extensions(saved, &values.join(";"), catalog)
}
/// Explicit category changes retain their compatible subset and return every removed suffix.
pub fn choose_category(saved: &mut SavedSearch, category: &Category) -> Result<Edit, EditError> {
    let before = normalize_extensions(&saved.query.conditions.extensions)?;
    let domain = extension_domain(category)?;
    let mut retained = Vec::new();
    let mut removed = Vec::new();
    for value in before {
        let keep = match &domain {
            ExtensionDomain::Any => true,
            ExtensionDomain::Allowed(allowed) => allowed.contains(&value),
            ExtensionDomain::Inapplicable => false,
        };
        if keep {
            retained.push(value)
        } else {
            removed.push(value)
        }
    }
    let normalized = retained.join(";");
    let changed =
        saved.category_id != category.id || saved.query.conditions.extensions != normalized;
    saved.category_id = category.id.clone();
    saved.query.conditions.extensions = normalized.clone();
    Ok(Edit {
        changed,
        extensions: normalized,
        removed_extensions: removed,
    })
}
pub fn validate_selection(saved: &SavedSearch, catalog: &[Category]) -> Result<(), EditError> {
    validate_values(
        current_category(saved, catalog)?,
        &normalize_extensions(&saved.query.conditions.extensions)?,
    )
}
/// Registry order is settings-owned; inputs are already filtered to visible entries.
pub fn extension_candidates(
    category: &Category,
    registered: &[String],
) -> Result<Vec<String>, EditError> {
    let domain = extension_domain(category)?;
    let mut out = Vec::new();
    for value in registered {
        let normalized = normalize_extensions(value)?;
        if normalized.len() != 1 {
            return Err(EditError::Invalid("扩展名显示项必须是单个后缀".into()));
        }
        let value = &normalized[0];
        let allowed = match &domain {
            ExtensionDomain::Any => true,
            ExtensionDomain::Allowed(values) => values.contains(value),
            ExtensionDomain::Inapplicable => false,
        };
        if allowed && !out.contains(value) {
            out.push(value.clone());
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn category(id: &str) -> Category {
        Category::defaults()
            .into_iter()
            .find(|category| category.id == id)
            .unwrap()
    }
    #[test]
    fn spaces_semicolons_dots_case_and_duplicates_share_query_normalization() {
        assert_eq!(
            canonical_extensions(" .JPG\u{3000}png；*.JpG; .WEBP ").unwrap(),
            "jpg;png;webp"
        );
        assert_eq!(canonical_extensions("　 ").unwrap(), "");
    }
    #[test]
    fn choosing_category_retains_subset_and_reports_every_removed_suffix() {
        let mut search = SavedSearch::default();
        search.query.text = "unchanged keyword".into();
        search.query.conditions.extensions = ".JPG;PDF;png".into();
        let edit = choose_category(&mut search, &category("Images")).unwrap();
        assert_eq!(search.category_id, "Images");
        assert_eq!(edit.extensions, "jpg;png");
        assert_eq!(edit.removed_extensions, vec!["pdf"]);
        assert_eq!(search.query.text, "unchanged keyword");
    }
    #[test]
    fn incompatible_extension_never_changes_category_or_partially_commits() {
        let mut search = SavedSearch::default();
        search.category_id = "Images".into();
        search.query.conditions.extensions = "jpg".into();
        let before = search.clone();
        assert!(matches!(
            edit_extensions(&mut search, "png;pdf", &Category::defaults()),
            Err(EditError::Incompatible { .. })
        ));
        assert_eq!(search, before);
    }
    #[test]
    fn folder_and_program_sources_have_no_file_extension_menu() {
        for id in ["Folders", "Apps"] {
            let mut search = SavedSearch::default();
            search.query.conditions.extensions = "jpg;png".into();
            let edit = choose_category(&mut search, &category(id)).unwrap();
            assert_eq!(edit.removed_extensions, vec!["jpg", "png"]);
            assert!(
                extension_candidates(&category(id), &["jpg".into()])
                    .unwrap()
                    .is_empty()
            );
            assert!(matches!(
                edit_extensions(&mut search, "jpg", &Category::defaults()),
                Err(EditError::NotApplicable(_))
            ));
        }
    }
    #[test]
    fn candidate_order_and_membership_come_from_registry_and_actual_category() {
        let registry = vec![
            ".PNG".into(),
            "pdf".into(),
            "JPG".into(),
            "svg".into(),
            "png".into(),
        ];
        assert_eq!(
            extension_candidates(&category("Images"), &registry).unwrap(),
            vec!["png", "jpg"]
        );
        assert_eq!(
            extension_candidates(&category("All"), &registry).unwrap(),
            vec!["png", "pdf", "jpg", "svg"]
        );
    }
    #[test]
    fn invalid_current_input_and_deleted_category_never_destroy_the_draft() {
        let mut search = SavedSearch::default();
        search.query.conditions.extensions = "bad/ext".into();
        let before = search.clone();
        assert!(choose_category(&mut search, &category("Images")).is_err());
        assert_eq!(search, before);
        search.query.conditions.extensions = "jpg".into();
        search.category_id = "removed".into();
        let before = search.clone();
        assert!(matches!(
            edit_extensions(&mut search, "png", &Category::defaults()),
            Err(EditError::MissingCategory(_))
        ));
        assert_eq!(search, before);
    }
    #[test]
    fn legacy_group_requires_all_members_and_never_broadens_category() {
        let mut search = SavedSearch::default();
        search.query.conditions.extensions = "doc".into();
        toggle_extensions(&mut search, "doc;docx;odt", &Category::defaults()).unwrap();
        assert_eq!(search.query.conditions.extensions, "doc;docx;odt");
        toggle_extensions(&mut search, "doc;docx;odt", &Category::defaults()).unwrap();
        assert!(search.query.conditions.extensions.is_empty());
        search.category_id = "Images".into();
        let before = search.clone();
        assert!(toggle_extensions(&mut search, "pdf", &Category::defaults()).is_err());
        assert_eq!(search, before);
    }
    #[test]
    fn suffix_rows_share_normalization_and_keep_or_matching_without_changing_category() {
        let mut search = SavedSearch::default();
        search.query.text = "original".into();
        search.query.conditions.extensions = ".JPG".into();
        toggle_extension(&mut search, ".PNG", &Category::defaults()).unwrap();
        assert_eq!(search.query.conditions.extensions, "jpg;png");
        toggle_extension(&mut search, "jpg", &Category::defaults()).unwrap();
        assert_eq!(search.query.conditions.extensions, "png");
        assert_eq!(search.category_id, "All");
        assert_eq!(search.query.text, "original");
    }
    #[test]
    fn incompatible_or_multi_suffix_row_is_rejected_atomically() {
        let mut search = SavedSearch::default();
        search.category_id = "Images".into();
        let before = search.clone();
        assert!(toggle_extension(&mut search, "pdf", &Category::defaults()).is_err());
        assert_eq!(search, before);
        assert!(toggle_extension(&mut search, "jpg;png", &Category::defaults()).is_err());
        assert_eq!(search, before);
    }
}

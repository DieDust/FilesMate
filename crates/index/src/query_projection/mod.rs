//! SQL projection only: no actor, IPC, database owner, file writer or session lifecycle.
use super::{Scope, predicate, scope_key};
use crate::search_features::SearchFeatures;
use fm_query::{
    categories::Category,
    conditions::{SearchQuery, and},
    ordering::{SearchSort, SortColumn},
};
use rusqlite::types::Value;
use std::path::Path;
mod ranking;

#[derive(Clone, Debug)]
pub struct Projection {
    pub predicate: String,
    pub values: Vec<Value>,
    pub order_values: Vec<Value>,
    pub order_by: String,
    programs: bool,
    tags:bool,
    representative: String,
    representative_values: Vec<Value>,
}
impl Projection {
    pub fn compile(
        query: &SearchQuery,
        category: &Category,
        sort: SearchSort,
        grouping_prefix: &str,
        scope: Scope,
        directory: &Path,
        filter: &str,
        features: &SearchFeatures,
    ) -> Result<Self, String> {
        features.validate()?;
        if filter.encode_utf16().count() > 2048 || filter.contains('\0') {
            return Err("名称筛选无效或过长".into());
        }
        if features.programs && scope != Scope::Global {return Err("Program catalog requires Global scope".into());}
        let expr = and(query.compile()?, category.search_expression(features.programs)?);
        let mut values = Vec::new();
        // Reuse the actor's existing predicate compiler and identity-safe path key.
        let mut sql = predicate(&expr, &mut values)?;
        if features.programs {
            if let Some(literal)=fm_query::ranking::literal_query(query).filter(|l| l.text.is_ascii()
                && (l.key.starts_with("fold:name:") || l.key.starts_with("case:name:"))) {
                let conditions=SearchQuery {text:String::new(),..query.clone()};
                let guards=and(conditions.compile()?,category.search_expression(true)?);
                // Fallback aliases cannot bypass a condition or manufacture a nonmatching row.
                let mut guard_values=Vec::new();
                let guard=predicate(&guards,&mut guard_values)?;
                sql=format!("({sql}) OR (launch_key IS NOT NULL AND fm_program_alias(aliases,?,?) AND ({guard}))");
                values.extend([Value::Text(literal.text),Value::Integer(i64::from(literal.case_sensitive))]);
                values.extend(guard_values);
            }
            if category.builtin==Some(fm_query::categories::Builtin::Applications) {sql=format!("({sql}) AND is_program=1");}
        }
        if !filter.is_empty() {
            sql = format!("({sql}) AND instr(namekey,?)>0");
            values.push(Value::Text(filter.to_lowercase()));
        }
        match scope {
            Scope::Directory => {
                if directory.as_os_str().is_empty() {
                    return Err("当前目录搜索需要明确目录".into());
                }
                sql = format!("({sql}) AND parent=?");
                values.push(Value::Blob(scope_key(directory)));
            }
            Scope::Subtree => {
                if directory.as_os_str().is_empty() {
                    return Err("子树搜索需要明确目录".into());
                }
                sql = format!("({sql}) AND (scopepath>=? AND scopepath<?)");
                let (low, high) = crate::path_storage::subtree(directory);
                values.extend([Value::Blob(low), Value::Blob(high)]);
            }
            Scope::Global => {}
        }
        if features.programs && !features.show_hidden {sql=format!("({sql}) AND program_hidden_parent=0");}
        if !features.show_hidden {
            // Unknown attributes remain visible; never infer hidden status from a name.
            sql = format!("({sql}) AND (coalesce(json_extract(e.json,'$.details.attributes'),0)&2)=0");
            if scope != Scope::Directory {
                // Indexed search observes the same hidden-folder boundary as a recursive view.
                // An explicitly opened subtree root (including a hidden root) is the boundary.
                let boundary = if scope == Scope::Subtree { scope_key(directory) } else { Vec::new() };
                sql = format!("({sql}) AND NOT EXISTS (WITH RECURSIVE ancestors(parent,attrs) AS (
                    SELECT a.parent,coalesce(json_extract(a.json,'$.details.attributes'),0) FROM entry a
                    WHERE a.scopepath=e.parent AND a.root=e.root AND a.epoch=e.epoch AND a.refresh>=0 AND a.scopepath<>?
                    UNION SELECT a.parent,coalesce(json_extract(a.json,'$.details.attributes'),0)
                    FROM entry a JOIN ancestors p ON a.scopepath=p.parent
                    WHERE a.root=e.root AND a.epoch=e.epoch AND a.refresh>=0 AND a.scopepath<>?)
                    SELECT 1 FROM ancestors WHERE (attrs&2)<>0)");
                values.push(Value::Blob(boundary.clone()));
                values.push(Value::Blob(boundary));
            }
        }
        if !features.include_executables {
            sql = format!("({sql}) AND (dir=1 OR ext NOT IN('exe','com'))");
        }
        if !features.hidden.is_empty() {
            let placeholders = vec!["?"; features.hidden.len()].join(",");
            sql = format!("({sql}) AND identity NOT IN({placeholders})");
            values.extend(
                features
                    .hidden
                    .iter()
                    .map(|id| Value::Text(format!("{}:{}", id.volume, id.object))),
            );
        }
        // Retain the actor's epoch/read-freshness gate. Paging occurs only after this set is sorted.
        sql = if features.programs {
            format!("({sql}) AND refresh>=0 AND (catalog_only=1 OR EXISTS(SELECT 1 FROM roots r WHERE r.path=e.root AND r.epoch=e.epoch))")
        } else {
            format!("({sql}) AND refresh>=0 AND EXISTS(SELECT 1 FROM roots r WHERE r.path=e.root AND r.epoch=e.epoch)")
        };
        let (order_by, order_values) = ranking::ranked_order(query, sort, grouping_prefix, features)?;
        let (representative,representative_values)=if features.programs {
            ranking::representative_order(query,features)
        } else {(String::new(),Vec::new())};
        Ok(Self {
            programs: features.programs,
            tags:sort.column==SortColumn::Tags||features.ranking.secondary_sort.as_deref()==Some("tags"),
            representative,
            representative_values,
            order_values,
            predicate: sql,
            values,
            order_by,
        })
    }
    /// The owner deletes/replaces only its own session results under its existing cancellation policy.
    pub fn insert_sql(&self) -> String {
        let join=if self.tags {" LEFT JOIN temp.fm_tag_sort ft ON ft.file_key=fm_tag_key(e.identity)"}else{""};
        if self.programs {
            return include_str!("../search_features/programs/project.sql")
                .replace("__REPRESENTATIVE__",&self.representative)
                .replace("__ORDER__",&self.order_by).replace("__PREDICATE__",&self.predicate)+join;
        }
        format!(
            "INSERT INTO results SELECT ?,row_number() OVER(ORDER BY {})-1,id FROM entry e{} WHERE {}",
            self.order_by, join, self.predicate
        )
    }
    pub fn bound_values(&self, session: u64) -> Result<Vec<Value>, String> {
        let mut values = vec![Value::Integer(
            i64::try_from(session).map_err(|_| "查询会话标识超出 SQLite 范围")?,
        )];
        values.extend(self.order_values.clone());
        values.extend(self.values.clone());
        values.extend(self.representative_values.clone());
        Ok(values)
    }
}
pub fn order_clause(sort: SearchSort, grouping_prefix: &str) -> Result<String, String> {
    // The shared View projection supplies this prefix; never accept arbitrary ORDER BY SQL.
    if !["dir DESC,", "", "dir ASC,"].contains(&grouping_prefix) {
        return Err("分组前缀须来自统一 EntryGrouping 投影".into());
    }
    Ok(format!("{grouping_prefix}{},namekey COLLATE FM_NATURAL ASC,pathkey ASC,id ASC", sort_term(sort)?))
}
fn sort_term(sort: SearchSort) -> Result<String, String> {
    let (column, nullable) = match sort.column {
        SortColumn::Name => ("namekey COLLATE FM_NATURAL", false),
        // Normalized path/name keys retain the existing case-insensitive natural ordering.
        SortColumn::Location => (
            "substr(pathkey,1,length(pathkey)-length(namekey)) COLLATE FM_NATURAL",
            false,
        ),
        SortColumn::Type | SortColumn::Extension => ("ext COLLATE FM_NATURAL", false),
        SortColumn::Size => ("size", false),
        SortColumn::Modified => ("modified", false),
        SortColumn::Created => ("json_extract(json,'$.details.created_ms')", true),
        SortColumn::Accessed => ("json_extract(json,'$.details.accessed_ms')", true),
        SortColumn::Attributes => ("json_extract(json,'$.details.attributes')", true),
        SortColumn::FullPath => ("pathkey COLLATE FM_NATURAL", false),
        SortColumn::Tags => ("coalesce(ft.sort_key,'') COLLATE FM_TAGS",false),
        SortColumn::Priority => return Err("优先级排序需要应用目录与排名投影".into()),
    };
    let nulls = if nullable {
        format!("{column} IS NULL ASC,")
    } else {
        String::new()
    };
    let direction = if sort.descending { "DESC" } else { "ASC" };
    Ok(format!(
        "{nulls}{column} {direction}"
    ))
}
#[cfg(test)]
#[path = "tests.rs"]
mod tests;

#[cfg(test)]
mod program_tests;

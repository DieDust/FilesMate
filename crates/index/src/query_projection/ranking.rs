use super::*;
use fm_contracts::{SearchRanking, SearchResultType};
use fm_query::ranking::literal_query;

pub(super) fn ranked_order(query: &SearchQuery, primary: SearchSort, grouping: &str,
    features: &SearchFeatures) -> Result<(String, Vec<Value>), String> {
    let base = order_clause(primary, grouping)?; // validates grouping, even with ranking enabled
    let ranking = &features.ranking;
    if ranking == &Default::default() { return Ok((base, vec![])); }
    let mut terms = Vec::new();
    let mut values = Vec::new();
    if let Some(term) = type_priority_term(ranking, &mut values) {
        terms.push(term);
    }
    // Usage is a tiebreaker within literal relevance.
    if ranking.smart_enabled {
        if let Some(literal) = literal_query(query) {
            let name = if literal.case_sensitive { "json_extract(e.json,'$.name')" } else { "namekey" };
            terms.push(format!("CASE WHEN {name}=? OR (dir=0 AND ext<>'' AND substr({name},1,length({name})-length(ext)-1)=?) THEN 0 WHEN instr({name},?)=1 THEN 1 WHEN instr({name},?)>0 THEN 2 ELSE 3 END ASC"));
            values.extend((0..4).map(|_| Value::Text(literal.text.clone())));
            if ranking.smart_enabled && !features.usage.is_empty() {
                // Query-scoped, bounded scores; unknown/nonmatching identities cannot create results.
                let mut frequency = String::from("CASE identity");
                for score in &features.usage {
                    frequency.push_str(" WHEN ? THEN ?");
                    values.push(Value::Text(format!("{}:{}", score.file.volume, score.file.object)));
                    values.push(Value::Integer(i64::from(score.opens)));
                }
                frequency.push_str(" ELSE 0 END DESC");
                terms.push(frequency);
            }
        }
    }
    if !grouping.is_empty() { terms.push(grouping.trim_end_matches(',').into()); }
    terms.push(sort_term(primary)?);
    if let Some(column) = ranking.secondary_sort.as_deref() {
        terms.push(sort_term(SearchSort {column: SortColumn::from_id(column).ok_or("Unknown secondary sort")?,
            descending: ranking.secondary_descending})?);
    }
    terms.push("namekey COLLATE FM_NATURAL ASC,pathkey ASC,identity ASC,id ASC".into());
    Ok((terms.join(","), values))
}

fn type_id(kind: SearchResultType) -> usize {
    SearchResultType::ALL.iter().position(|k| *k == kind).unwrap()
}
// Suffix classification describes indexed files; no registered-app claims or shortcut resolution.
fn type_expression() -> &'static str {
    "CASE WHEN dir=1 THEN 3 WHEN ext IN('exe','com') THEN 0 WHEN ext IN('lnk','url','appref-ms') THEN 1 WHEN ext IN('pdf','doc','docx','odt','rtf','xls','xlsx','ods','ppt','pptx','odp','txt','md','markdown','csv','tsv','log','epub','mobi','azw','azw3','pages','tex','nfo','readme') THEN 2 WHEN ext IN('png','jpg','jpeg','gif','bmp','webp','tif','tiff','ico','heic') THEN 4 WHEN ext IN('mp3','wav','flac','aac','m4a','wma','ogg','opus','aiff','mp4','mkv','avi','mov','wmv','webm','m4v','mpeg','mpg') THEN 5 ELSE 6 END"
}

fn type_priority_term(ranking: &SearchRanking, values: &mut Vec<Value>) -> Option<String> {
    if ranking.priority_count() == 0 { return None; }
    let fallback = ranking.priority_count();
    let mut builtin = if ranking.type_priority.is_empty() {
        fallback.to_string()
    } else {
        format!("CASE ({})", type_expression())
    };
    if !ranking.type_priority.is_empty() {
        for (index, kind) in ranking.type_priority.iter().enumerate() {
            builtin.push_str(&format!(" WHEN {} THEN {}", type_id(*kind), ranking.builtin_rank(index)));
        }
        builtin.push_str(&format!(" ELSE {fallback} END"));
    }
    if ranking.extension_priority.is_empty() {
        return Some(format!("{builtin} ASC"));
    }
    let mut extensions = String::from("CASE");
    // A matching explicit extension owns its rank regardless of its built-in category.
    for (index, rule) in ranking.extension_priority.iter().enumerate() {
        extensions.push_str(&format!(" WHEN dir=0 AND ext=? THEN {}", ranking.extension_rank(index)));
        values.push(Value::Text(rule.extension.as_str().to_owned()));
    }
    extensions.push_str(&format!(" ELSE {builtin} END ASC"));
    Some(extensions)
}

/// Choose among matching entries only. Literal relevance precedes optional usage;
/// a user shortcut is preferred to a raw executable only within that same tier.
pub(super) fn representative_order(query:&SearchQuery,features:&SearchFeatures)->(String,Vec<Value>) {
    let mut terms=Vec::new();let mut values=Vec::new();
    if let Some(literal)=literal_query(query) {
        let name=if literal.case_sensitive {"json_extract(e.json,'$.name')"}else{"namekey"};
        terms.push(format!("CASE WHEN {name}=? OR (dir=0 AND ext<>'' AND substr({name},1,length({name})-length(ext)-1)=?) THEN 0 WHEN instr({name},?)=1 THEN 1 WHEN instr({name},?)>0 THEN 2 ELSE 3 END ASC"));
        values.extend((0..4).map(|_|Value::Text(literal.text.clone())));
        if features.ranking.smart_enabled && !features.usage.is_empty() {
            let mut frequency=String::from("CASE identity");
            for score in &features.usage {
                frequency.push_str(" WHEN ? THEN ?");values.push(Value::Text(format!("{}:{}",score.file.volume,score.file.object)));
                values.push(Value::Integer(i64::from(score.opens)));
            }
            frequency.push_str(" ELSE 0 END DESC");terms.push(frequency);
        }
    }
    if let Some(term) = type_priority_term(&features.ranking, &mut values) {
        terms.push(term);
    }
    terms.push("source ASC,pathkey ASC,identity ASC,id ASC".into());
    (terms.join(","),values)
}

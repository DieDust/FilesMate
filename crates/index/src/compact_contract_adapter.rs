//! Experimental Dir/Subtree query adapter, used by the compact publisher.
//! Full-path predicates and sort semantics mirror the existing Projection.
//! Input rows must come from one authorized, immutable namespace snapshot.
use super::*;
use fm_query::{conditions::SearchQuery,ordering::{SearchSort,SortColumn}};
use std::collections::{BTreeMap, HashSet};
use crate::entry_predicate::{CapturedCalendar, PredicateFields, Prepared, inside, prepare};

#[derive(Clone,Debug)]
pub(super) struct CandidateRow {pub id:i64,pub entry:Entry,pub root:PathBuf,pub epoch:i64,pub refresh:i64}
#[derive(Clone,Debug)]
pub(super) struct QueryRequest {
    pub smart:Option<SmartRank>,pub query:SearchQuery,pub calendar:Option<CapturedCalendar>,pub scope:Scope,pub directory:PathBuf,pub filter:String,
    pub sort:SearchSort,pub grouping:EntryGrouping,pub show_hidden:bool,
    pub hidden:Vec<FileId>,pub include_executables:bool,pub offset:usize,pub limit:usize,
}

/// Type priority is evaluated before relevance. Usage only breaks ties within
/// the same relevance tier, and never changes membership.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct SmartRank {
    literal: Option<fm_query::ranking::LiteralQuery>,
    usage: Vec<fm_contracts::SearchUsageScore>,
    ranking: fm_contracts::SearchRanking,
}
impl SmartRank {
 pub(super) fn new(query: &SearchQuery, s: &fm_contracts::SearchSnapshot) -> Option<Self> {
    let literal = if s.ranking.smart_enabled { fm_query::ranking::literal_query(query) } else { None };
    if literal.is_none() && s.ranking.priority_count() == 0 {
        return None;
    }
    Some(Self { literal, usage: s.usage.clone(), ranking: s.ranking.clone() })
 }
 // In-memory sort and merge compare millions of keys. Only the storage
 // adapter needs an owned, variable-length byte vector.
 fn sort_key(&self, name: &str, is_dir: bool, id: FileId) -> [u8; 6] {
    let mut key = [0; 6];
    key[0] = crate::type_rank(name, is_dir, &self.ranking);
    if let Some(literal) = &self.literal {
        key[1..].copy_from_slice(&fm_query::ranking::literal_rank_key(literal, &self.usage, name, is_dir, id));
    }
    key
 }
 pub(super) fn key(&self, name: &str, is_dir: bool, id: FileId) -> Vec<u8> {
    let len = if self.literal.is_some() { 6 } else { 1 };
    self.sort_key(name, is_dir, id)[..len].to_vec()
 }
 pub(super) fn compare(&self, a: &Entry, b: &Entry) -> std::cmp::Ordering {
    let key = |e: &Entry| self.sort_key(&e.name, e.is_dir, e.file.id);
    key(a).cmp(&key(b))
 }
}

impl QueryRequest{
 pub(super) fn capture_calendar(&mut self)->Result<(),String>{
  let(y,m,d)=fm_platform_windows::local_today();
  self.calendar=Some(CapturedCalendar::capture(&self.query,&format!("{y:04}-{m:02}-{d:02}"))?);Ok(())
 }
 #[cfg(test)]
 pub(super) fn capture_calendar_at_for_test(&mut self,today:&str)->Result<(),String>{
  self.calendar=Some(CapturedCalendar::capture(&self.query,today)?);Ok(())
 }
 fn prepared(&self)->Result<Prepared,String>{
  if self.calendar.as_ref().is_some_and(|c|c.query!=self.query){return Err("Calendar binding differs from issued query".into())}
  prepare(self.query.compile()?,self.calendar.as_ref())
 }
}
#[derive(Debug,PartialEq)]
pub(super) struct CandidatePage {pub total:usize,pub ids:Vec<i64>,pub entries:Vec<Entry>}

fn extension(e:&Entry)->String{e.file.path.extension().unwrap_or_default().to_string_lossy().to_lowercase()}
fn numeric(e:&Entry,f:Numeric)->i64{match f{Numeric::Size=>e.size,Numeric::Modified=>e.modified_ms}.min(i64::MAX as u64) as i64}

/// The filename snapshot supplies candidates; evaluate full conditions once
/// compiled, with the same calendar and entry semantics as the compact index.
#[cfg(feature = "experimental-native-filename-index")]
pub fn native_entry_predicate(
    query: &SearchQuery,
    category: &fm_query::categories::Category,
) -> Result<(String, impl Fn(&Entry) -> bool), String> {
    let (needle, plan) = native_entry_plan(query, category)?;
    Ok((needle, move |entry: &Entry| plan.matches(entry)))
}

#[cfg(feature = "experimental-native-filename-index")]
pub struct NativeEntryPredicate(Prepared);

#[cfg(feature = "experimental-native-filename-index")]
impl NativeEntryPredicate {
    /// Return None when the resolved path or verified metadata is still needed.
    /// Candidate checks only prune membership. Query callers must still verify
    /// the path's identity, type, and permissions with a current handle.
    pub fn candidate(&self, name: &str, path: Option<&Path>, is_dir: bool) -> Option<bool> {
        self.0.evaluate(PredicateFields { name, path, directory: Some(is_dir), size: None, modified_ms: None })
    }

    pub fn matches(&self, entry: &Entry) -> bool {
        self.0.matches(entry)
    }
}

#[cfg(feature = "experimental-native-filename-index")]
pub fn native_entry_plan(
    query: &SearchQuery,
    category: &fm_query::categories::Category,
) -> Result<(String, NativeEntryPredicate), String> {
    let (terms, predicate) = native_entry_plan_terms(query, category)?;
    Ok((terms.into_iter().next().unwrap_or_default(), predicate))
}

/// Extract ALL required literal filename fragments from top-level `AND`
/// conjunctions (including wildcard literal spans and `ext:` suffixes) ordered
/// by selectivity (UTF-8 byte length descending, so CJK naturally outranks short
/// ASCII). Never extracts from `OR` or `NOT`, guaranteeing zero false negatives.
#[cfg(feature = "experimental-native-filename-index")]
pub fn native_entry_plan_terms(
    query: &SearchQuery,
    category: &fm_query::categories::Category,
) -> Result<(Vec<String>, NativeEntryPredicate), String> {
    let expression = fm_query::conditions::and(query.compile()?, category.indexed_expression()?);
    fn push_safe_spans(value: &str, split_wildcards: bool, out: &mut Vec<String>) {
        // Case conversion with contextual Unicode rules can differ from
        // scalar fold; ASCII and Han segments always agree identically.
        for part in value.split(|c: char| {
            (split_wildcards && matches!(c, '*' | '?'))
                || (!c.is_ascii() && !matches!(c, '\u{3400}'..='\u{9fff}'))
        }) {
            if !part.is_empty() {
                out.push(part.to_owned());
            }
        }
    }
    fn collect_required_fragments(expression: &Expr, out: &mut Vec<String>) {
        match expression {
            Expr::Term(Term::Text {
                field: Field::Name,
                value,
                wildcard,
                ..
            }) => {
                push_safe_spans(value, *wildcard, out);
            }
            Expr::Term(Term::Text {
                field: Field::Extension,
                value,
                wildcard: false,
                ..
            }) => {
                if !value.is_empty() && value.bytes().all(|b| b.is_ascii_alphanumeric()) {
                    out.push(format!(".{value}"));
                } else {
                    push_safe_spans(value, false, out);
                }
            }
            Expr::And(left, right) => {
                collect_required_fragments(left, out);
                collect_required_fragments(right, out);
            }
            _ => {}
        }
    }
    let mut terms = Vec::new();
    collect_required_fragments(&expression, &mut terms);
    if !query.flags.regex && !query.flags.match_case {
        // The query parser lowers ordinal-insensitive literals containing K/k
        // (e.g. DeepSeek, work, markdown) to a specialized regex. Always recover
        // those required literal spans from the case-exact syntax even when other
        // terms (such as ext:pdf) are present, retaining the real regex predicate
        // below, so multi-term block intersection gets all required terms.
        let mut literal_syntax = query.clone();
        literal_syntax.flags.match_case = true;
        if let Ok(parsed) = literal_syntax.compile() {
            collect_required_fragments(&parsed, &mut terms);
        }
    }
    for term in &mut terms {
        term.make_ascii_lowercase();
    }
    terms.sort_unstable_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    terms.dedup();
    // These are only candidate hints. The full expression still decides
    // matches when a long valid query exceeds the packed lookup budget.
    let mut remaining = 2048;
    terms.retain(|term| {
        if term.len() > 1024 || term.len() > remaining {
            return false;
        }
        remaining -= term.len();
        true
    });
    let (year, month, day) = fm_platform_windows::local_today();
    let calendar = CapturedCalendar::capture(query, &format!("{year:04}-{month:02}-{day:02}"))?;
    let predicate = prepare(expression, Some(&calendar))?;
    Ok((terms, NativeEntryPredicate(predicate)))
}

#[cfg(feature = "experimental-native-filename-index")]
pub struct NativeEntryOrder {
    // None is distinct from an attached catalog with no assignments.
    tags: Option<std::collections::HashMap<FileId, Vec<u16>>>,
    primary: SearchSort,
    secondary: Option<SearchSort>,
    rank: Option<SmartRank>,
    grouping: EntryGrouping,
}

/// Cached only for a bounded sort run or one head per merge stream.
/// The original entry remains authoritative for secondary columns and ties.
#[cfg(feature = "experimental-native-filename-index")]
pub struct NativeStorageKey {
    rank: [u8; 6],
    name: Option<String>,
}

#[cfg(feature = "experimental-native-filename-index")]
impl NativeEntryOrder {
    pub fn storage_key(&self, entry: &Entry) -> NativeStorageKey {
        NativeStorageKey {
            rank: self.rank.as_ref().map_or([0; 6], |rank|
                rank.sort_key(&entry.name, entry.is_dir, entry.file.id)),
            name: self.name_direction().map(|_| entry.name.to_lowercase()),
        }
    }

    pub fn compare_storage_keys(&self, a: &Entry, left: &NativeStorageKey,
        b: &Entry, right: &NativeStorageKey) -> std::cmp::Ordering {
        left.rank.cmp(&right.rank)
            .then_with(|| self.group_order(a, b))
            .then_with(|| match (&left.name, &right.name) {
                (Some(x), Some(y)) => fm_directory::catalog::natural(x, y),
                _ => self.column_order(a, b, self.primary),
            })
            .then_with(|| self.compare_ties(a, b))
    }

    pub fn name_direction(&self) -> Option<bool> {
        (self.primary.column == SortColumn::Name).then_some(self.primary.descending)
    }

    pub fn fixed_order(&self, a: &Entry, b: &Entry) -> std::cmp::Ordering {
        self.rank.as_ref().map_or(std::cmp::Ordering::Equal, |rank| rank.compare(a, b))
            .then_with(|| self.group_order(a, b))
    }

    fn group_order(&self, a: &Entry, b: &Entry) -> std::cmp::Ordering {
        use std::cmp::Ordering;
        match self.grouping {
            EntryGrouping::FoldersFirst => b.is_dir.cmp(&a.is_dir),
            EntryGrouping::FilesFirst => a.is_dir.cmp(&b.is_dir),
            EntryGrouping::Mixed => Ordering::Equal,
        }
    }

    /// Sort one bounded run, keeping exactly the merge comparator's order.
    /// Name results are stored ascending even for a descending display.
    pub fn sort_for_storage(&self, entries: &mut [Entry]) {
        if self.name_direction().is_none() || entries.len() < 32 {
            entries.sort_unstable_by(|a, b| self.compare_for_storage(a, b));
            return;
        }
        let mut keys: Vec<_> = entries.iter().enumerate()
            .map(|(i, entry)| (i, self.storage_key(entry))).collect();
        keys.sort_unstable_by(|(i, left), (j, right)|
            self.compare_storage_keys(&entries[*i], left, &entries[*j], right));
        // Follow earlier swaps to the current location of the original entry.
        for i in 0..keys.len() {
            let mut from = keys[i].0;
            while from < i { from = keys[from].0; }
            keys[i].0 = from;
            entries.swap(i, from);
        }
    }

    pub fn primary_order(&self, a: &Entry, b: &Entry) -> std::cmp::Ordering {
        self.column_order(a, b, self.primary)
    }

    fn column_order(&self, a: &Entry, b: &Entry, sort: SearchSort) -> std::cmp::Ordering {
        if sort.column != SortColumn::Tags { return compare_primary(a, b, sort); }
        let tags = self.tags.as_ref().expect("tag order validated at construction");
        let ordering = tags.get(&a.file.id).cmp(&tags.get(&b.file.id));
        if sort.descending { ordering.reverse() } else { ordering }
    }

    pub fn compare(&self, a: &Entry, b: &Entry) -> std::cmp::Ordering {
        self.compare_with_primary(a, b, self.primary)
    }

    pub fn compare_for_storage(&self, a: &Entry, b: &Entry) -> std::cmp::Ordering {
        let mut primary = self.primary;
        if primary.column == SortColumn::Name { primary.descending = false; }
        self.compare_with_primary(a, b, primary)
    }

    fn compare_with_primary(&self, a: &Entry, b: &Entry, primary: SearchSort) -> std::cmp::Ordering {
        self.fixed_order(a, b)
            .then_with(|| self.column_order(a, b, primary))
            .then_with(|| self.compare_ties(a, b))
    }

    fn compare_ties(&self, a: &Entry, b: &Entry) -> std::cmp::Ordering {
        self.secondary.map_or(std::cmp::Ordering::Equal, |sort| self.column_order(a, b, sort))
            .then_with(|| fm_directory::catalog::natural(&a.name.to_lowercase(), &b.name.to_lowercase()))
            .then_with(|| key(&a.file.path).cmp(&key(&b.file.path)))
            .then_with(|| a.file.id.volume.cmp(&b.file.id.volume))
            .then_with(|| a.file.id.object.cmp(&b.file.id.object))
    }
}

/// Use the same column, grouping and relevance rules for bounded and complete results.
#[cfg(feature = "experimental-native-filename-index")]
pub fn native_entry_order(options: &ViewOptions, query: &SearchQuery) -> Result<NativeEntryOrder, String> {
    native_entry_order_with_tags(options, query, None)
}

#[cfg(feature = "experimental-native-filename-index")]
pub fn native_entry_order_with_tags(
    options: &ViewOptions, query: &SearchQuery, tags: Option<std::collections::HashMap<FileId, Vec<u16>>>,
) -> Result<NativeEntryOrder, String> {
    let search = options.search.as_ref().ok_or("Native search options are absent")?;
    let parse = |name: &str, descending| -> Result<SearchSort, String> {
        let column = SortColumn::from_id(name).ok_or("Unknown search sort")?;
        if column == SortColumn::Priority || (column == SortColumn::Tags && tags.is_none()) {
            return Err("此排序需要当前索引未绑定的标签或应用投影".into());
        }
        Ok(SearchSort { column, descending })
    };
    Ok(NativeEntryOrder {
        primary: parse(&search.sort, search.descending)?,
        secondary: search.ranking.secondary_sort.as_deref()
            .map(|name| parse(name, search.ranking.secondary_descending)).transpose()?,
        rank: SmartRank::new(query, search),
        grouping: options.grouping,
        tags,
    })
}
#[cfg(test)]
#[test]
fn candidate_membership_is_conservative_until_path_and_metadata_arrive() {
    use fm_contracts::{EntryDetails, EntryVerification};

    let name = Box::new(Prepared::Text(Field::Name, "match".into(), false, false));
    let size = Box::new(Prepared::Number(Numeric::Size, Compare::Gt, 1024));
    let ambiguous = Prepared::Not(Box::new(Prepared::And(name, size)));
    let path = PathBuf::from(r"C:\owned\MATCH.txt");
    let mut entry = Entry {
        details: EntryDetails { verification: EntryVerification::HandleVerified, ..EntryDetails::default() },
        file: LocatedFile { id: FileId { volume: 1, object: 2 }, path: path.clone() },
        name: "MATCH.txt".into(),
        is_dir: false, is_link: false, size: 2048, modified_ms: 0,
    };
    let without = PredicateFields { name: "MATCH.txt", path: None, directory: Some(false), size: None, modified_ms: None };
    assert_eq!(ambiguous.evaluate(without), None);
    assert!(!ambiguous.matches(&entry));
    entry.size = 1000;
    assert!(ambiguous.matches(&entry));
    assert_eq!(ambiguous.evaluate(PredicateFields { name: "other.txt", ..without }), Some(true));
    assert_eq!(ambiguous.evaluate(PredicateFields { directory: Some(true), ..without }), Some(true));

    let scope = Prepared::Scope(PathBuf::from(r"C:\owned"), true);
    assert_eq!(scope.evaluate(without), None);
    assert_eq!(scope.evaluate(PredicateFields { path: Some(&path), ..without }), Some(true));
    assert_eq!(scope.evaluate(PredicateFields { path: Some(Path::new(r"C:\other\MATCH.txt")), ..without }), Some(false));
}
fn ancestor_hidden(row:&CandidateRow,rows:&BTreeMap<(Vec<u8>,i64,Vec<u8>),Vec<&CandidateRow>>,boundary:&[u8])->bool{
    let mut pending=vec![scope_key(row.entry.file.path.parent().unwrap_or(Path::new("")))];
    let mut seen=HashSet::new();let root=raw(&row.root);
    while let Some(parent)=pending.pop(){
        if parent==boundary||!seen.insert(parent.clone()){continue}
        if let Some(ancestors)=rows.get(&(root.clone(),row.epoch,parent)){
            for a in ancestors {
                if a.entry.details.attributes.unwrap_or(0)&2!=0{return true}
                pending.push(scope_key(a.entry.file.path.parent().unwrap_or(Path::new(""))));
            }
        }
    }false
}
fn validate_request(r:&QueryRequest)->Result<(),String>{
    if r.scope==Scope::Global{return Err("Unsupported: Global requires the production program catalog".into())}
    if r.directory.as_os_str().is_empty(){return Err("Explicit directory required".into())}
    if matches!(r.sort.column,SortColumn::Tags|SortColumn::Priority){return Err("Unsupported: sort column requires tag/program catalog projection".into())}
    if r.limit==0||r.limit>MAX_PAGE{return Err("Page limit exceeds production MAX_PAGE".into())}
    if r.filter.encode_utf16().count()>2048||r.filter.contains('\0'){return Err("Invalid name filter".into())}
    let features=search_features::SearchFeatures{hidden:r.hidden.clone(),..Default::default()};features.validate()?;
    Ok(())
}
pub(super) fn evaluate(rows:&[CandidateRow],published:&[(PathBuf,i64)],r:&QueryRequest)->Result<CandidatePage,String>{
    validate_request(r)?;
    let expression=r.prepared()?;
    let root_epochs:HashMap<_,_>=published.iter().map(|(p,e)|(raw(p),*e)).collect();
    let mut ancestry:BTreeMap<_,Vec<&CandidateRow>>=BTreeMap::new(); for x in rows.iter().filter(|x|x.refresh>=0){ancestry.entry((raw(&x.root),x.epoch,scope_key(&x.entry.file.path))).or_default().push(x);}
    let filter=r.filter.to_lowercase();let boundary=if r.scope==Scope::Subtree{scope_key(&r.directory)}else{Vec::new()};
    let mut selected:Vec<_>=rows.iter().filter(|row|{
        let e=&row.entry;
        row.refresh>=0&&root_epochs.get(&raw(&row.root))==Some(&row.epoch)
        &&inside(&e.file.path,&r.directory,r.scope==Scope::Subtree)
        &&expression.matches(e)&&(filter.is_empty() || e.name.to_lowercase().contains(&filter))
        &&!r.hidden.contains(&e.file.id)
        &&(r.include_executables||e.is_dir||!matches!(extension(e).as_str(),"exe"|"com"))
        &&(r.show_hidden||(e.details.attributes.unwrap_or(0)&2==0&&(r.scope==Scope::Directory||!ancestor_hidden(row,&ancestry,&boundary))))
    }).collect();
    selected.sort_by(|a,b|{
        let(ea,eb)=(&a.entry,&b.entry);
        let group=match r.grouping{EntryGrouping::FoldersFirst=>eb.is_dir.cmp(&ea.is_dir),EntryGrouping::FilesFirst=>ea.is_dir.cmp(&eb.is_dir),EntryGrouping::Mixed=>std::cmp::Ordering::Equal};
        r.smart.as_ref().map_or(std::cmp::Ordering::Equal,|rank|rank.compare(ea,eb))
            .then(group)
            .then_with(||compare_primary(ea,eb,r.sort))
            .then_with(||fm_directory::catalog::natural(&ea.name.to_lowercase(),&eb.name.to_lowercase()))
            .then_with(||key(&ea.file.path).cmp(&key(&eb.file.path))).then(a.id.cmp(&b.id))
    });
    let total=selected.len();let selected:Vec<_>=selected.into_iter().skip(r.offset).take(r.limit).collect();
    Ok(CandidatePage{total,ids:selected.iter().map(|x|x.id).collect(),entries:selected.into_iter().map(|x|x.entry.clone()).collect()})
}
// This is the existing wide Projection text-key contract, including Unicode
// scalar-count substr semantics for Location (not Path::parent normalization).
fn sort_text(path:&Path,name:&str,column:SortColumn)->String{
 match column{
  SortColumn::Type|SortColumn::Extension=>path.extension().unwrap_or_default().to_string_lossy().to_lowercase(),
  SortColumn::FullPath=>key(path),
  SortColumn::Location=>{let k=key(path);let n=k.chars().count().saturating_sub(name.to_lowercase().chars().count());k.chars().take(n).collect()},
  _=>unreachable!(),
 }
}
pub(super) fn compare_primary(a:&Entry,b:&Entry,sort:SearchSort)->std::cmp::Ordering{
 use std::cmp::Ordering;
 let optional=match sort.column{
  SortColumn::Created=>Some((a.details.created_ms,b.details.created_ms)),
  SortColumn::Accessed=>Some((a.details.accessed_ms,b.details.accessed_ms)),
  SortColumn::Attributes=>Some((a.details.attributes.map(u64::from),b.details.attributes.map(u64::from))),_=>None,
 };
 let primary=if let Some((a,b))=optional{match (a,b){
  (None,None)=>Ordering::Equal,(None,Some(_))=>return Ordering::Greater,(Some(_),None)=>return Ordering::Less,
  (Some(a),Some(b))=>if a>i64::MAX as u64&&b>i64::MAX as u64{(a as f64).total_cmp(&(b as f64))}else{a.cmp(&b)},
 }}else{match sort.column{
  SortColumn::Name=>fm_directory::catalog::natural(&a.name.to_lowercase(),&b.name.to_lowercase()),
  SortColumn::Size=>numeric(a,Numeric::Size).cmp(&numeric(b,Numeric::Size)),SortColumn::Modified=>numeric(a,Numeric::Modified).cmp(&numeric(b,Numeric::Modified)),
  SortColumn::Type|SortColumn::Extension|SortColumn::FullPath|SortColumn::Location=>fm_directory::catalog::natural(&sort_text(&a.file.path,&a.name,sort.column),&sort_text(&b.file.path,&b.name,sort.column)),_=>unreachable!(),
 }};
 if sort.descending{primary.reverse()}else{primary}
}
/// Capture bounded AST and local-calendar intervals before any store access.
/// Paths remain raw UTF-16 for scope; text matching keeps the wide lossy contract.
pub(super) fn pushed_plan(r:&QueryRequest,root:&Path,volume:u64)->Result<filesmate_compact_index_slice::sorted_query::Plan,String>{
 use filesmate_compact_index_slice::sorted_query::{Plan,Column,Grouping,HiddenPlan};
 use std::{ffi::OsString,os::windows::ffi::OsStringExt};
 validate_request(r)?;
 let expression=Arc::new(r.prepared()?);
 let needs_path=expression.needs_path();
 let root_key=scope_key(root);let directory_key=scope_key(&r.directory);
 let (lo,hi)=path_storage::subtree(root);
 if directory_key!=root_key&&!(directory_key>=lo&&directory_key<hi){return Err("Query directory outside captured namespace".into())}
 
 let filter=r.filter.to_lowercase();let hidden=r.hidden.clone();let include_executables=r.include_executables;let show_hidden=r.show_hidden;
 let early=expression.clone();
 let candidate=Arc::new(move|c:&filesmate_compact_index_slice::sorted_query::Candidate|{
  if c.file_id[8..].iter().any(|b|*b!=0){return Err("Unsupported: compact object identity exceeds production u64".into())}
  let e=Entry{file:LocatedFile{path:PathBuf::from(OsString::from_wide(&c.raw_name)),id:FileId{volume,object:u64::from_le_bytes(c.file_id[..8].try_into().unwrap())}},name:c.name.clone(),is_dir:c.is_dir,is_link:false,size:c.size,modified_ms:c.modified,
   details:EntryDetails{verification:EntryVerification::DirectorySnapshot,created_ms:None,accessed_ms:None,attributes:c.attributes}};
  Ok((needs_path||early.matches(&e))&&(filter.is_empty() || e.name.to_lowercase().contains(&filter))&&!hidden.contains(&e.file.id)
   &&(include_executables||e.is_dir||!matches!(extension(&e).as_str(),"exe"|"com"))
   &&(show_hidden||e.details.attributes.unwrap_or(0)&2==0))
 });
 let located_candidate=if needs_path{
  Some(Arc::new(move|c:&filesmate_compact_index_slice::sorted_query::Candidate,p:&[u16]|{
   if c.file_id[8..].iter().any(|b|*b!=0){return Err("Unsupported: compact object identity exceeds production u64".into())}
   let e=Entry{file:LocatedFile{path:PathBuf::from(OsString::from_wide(p)),id:FileId{volume,object:u64::from_le_bytes(c.file_id[..8].try_into().unwrap())}},name:c.name.clone(),is_dir:c.is_dir,is_link:false,size:c.size,modified_ms:c.modified,
    details:EntryDetails{verification:EntryVerification::DirectorySnapshot,created_ms:None,accessed_ms:None,attributes:c.attributes}};
   Ok(expression.matches(&e))
  }) as Arc<dyn Fn(&filesmate_compact_index_slice::sorted_query::Candidate,&[u16])->Result<bool,String>+Send+Sync>)
 }else{None};
 let directory=r.directory.clone();let recursive=r.scope==Scope::Subtree;
 let path=Arc::new(move|raw:&[u16],_depth:usize,_hidden:Option<usize>|{
  let p=PathBuf::from(OsString::from_wide(raw));
  inside(&p,&directory,recursive)
 });
 let boundary=r.directory.clone();
 let hidden_ancestor=if !r.show_hidden&&recursive {Some(HiddenPlan{range:Arc::new(move|h:&[u16]|{
  let h=PathBuf::from(OsString::from_wide(h));
  inside(&h,&boundary,true).then(||path_storage::subtree(&h))
 }),key:Arc::new(|p|scope_key(&PathBuf::from(OsString::from_wide(p))))})}else{None};
 Ok(Plan{cancellation:None,located_candidate,candidate,path,hidden_ancestor,path_key:Arc::new(|p|key(&PathBuf::from(OsString::from_wide(p))).into_bytes()),natural:Arc::new(fm_directory::catalog::natural),
  column:{let primary=match r.sort.column{SortColumn::Name=>Column::Name,SortColumn::Size=>Column::Size,SortColumn::Modified=>Column::Modified,
   SortColumn::Created=>Column::Created,SortColumn::Accessed=>Column::Accessed,SortColumn::Attributes=>Column::Attributes,
   c@(SortColumn::Type|SortColumn::Extension|SortColumn::Location|SortColumn::FullPath)=>Column::Text(Arc::new(move|p,name|sort_text(&PathBuf::from(OsString::from_wide(p)),name,c))),_=>unreachable!()};
   if let Some(rank)=r.smart.clone(){Column::Ranked{primary:Box::new(primary),key:Arc::new(move|name,is_dir,id|rank.key(name,is_dir,FileId{volume,object:u64::from_le_bytes(id[..8].try_into().unwrap())}))}}else{primary}},
  grouping:match r.grouping{EntryGrouping::Mixed=>Grouping::Mixed,EntryGrouping::FoldersFirst=>Grouping::FoldersFirst,EntryGrouping::FilesFirst=>Grouping::FilesFirst},descending:r.sort.descending,offset:r.offset,limit:r.limit})
}

impl QueryRequest {
 pub(super) fn same_total_request(&self,b:&Self)->bool{
  self.smart==b.smart && self.query==b.query && self.calendar==b.calendar && self.scope==b.scope && self.directory==b.directory
   && self.filter==b.filter && self.sort==b.sort && self.grouping==b.grouping && self.show_hidden==b.show_hidden
   && self.hidden==b.hidden && self.include_executables==b.include_executables && self.offset==b.offset && self.limit==b.limit
 }
}

// Validation-only seam: never grants Store/native read authority.
#[cfg(feature="experimental-compact-shadow")]
pub(super) fn validate_shadow_request(r:&QueryRequest)->Result<(),String>{
 validate_request(r)?;
 if r.smart.is_some(){return Err("Unsupported shadow smart ranking".into())}
 if !matches!(r.query.compile()?,Expr::All){return Err("Unsupported shadow AST".into())}
 let _=r.prepared()?;Ok(())
}

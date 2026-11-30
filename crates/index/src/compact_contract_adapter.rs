//! Experimental Dir/Subtree query adapter, used by the compact publisher.
//! Full-path predicates and sort semantics mirror the existing Projection.
//! Input rows must come from one authorized, immutable namespace snapshot.
use super::*;
use fm_query::{conditions::SearchQuery,ordering::{SearchSort,SortColumn}};
use std::{borrow::Cow, collections::{BTreeMap, HashSet}};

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
    priority: Vec<fm_contracts::SearchResultType>,
}
impl SmartRank {
 pub(super) fn new(query: &SearchQuery, s: &fm_contracts::SearchSnapshot) -> Option<Self> {
    let literal = if s.ranking.smart_enabled { fm_query::ranking::literal_query(query) } else { None };
    let priority = s.ranking.type_priority.clone();
    if literal.is_none() && priority.is_empty() {
        return None;
    }
    Some(Self { literal, usage: s.usage.clone(), priority })
 }
 pub(super) fn key(&self, name: &str, is_dir: bool, id: FileId) -> Vec<u8> {
    let mut key = vec![crate::type_rank(name, is_dir, &self.priority)];
    if let Some(literal) = &self.literal {
        key.extend(fm_query::ranking::literal_rank_key(literal, &self.usage, name, is_dir, id));
    }
    key
 }
 pub(super) fn compare(&self,a:&Entry,b:&Entry)->std::cmp::Ordering{self.key(&a.name,a.is_dir,a.file.id).cmp(&self.key(&b.name,b.is_dir,b.file.id))}
}

/// Query-local calendar decisions, not a clock read performed by each page.
/// Preserve the already converted UTC boundaries as well as the query input:
/// a timezone change cannot silently change membership under an issued token.
#[derive(Clone,Debug,PartialEq)]
pub(super) struct CapturedCalendar{query:SearchQuery,windows:BTreeMap<String,(i64,i64)>}
impl CapturedCalendar{
 fn capture(query:&SearchQuery,today:&str)->Result<Self,String>{
  fn collect(expr:&Expr,today:&str,out:&mut BTreeMap<String,(i64,i64)>)->Result<(),String>{
   match expr{
    Expr::And(a,b)|Expr::Or(a,b)=>{collect(a,today,out)?;collect(b,today,out)?;},Expr::Not(a)=>collect(a,today,out)?,
    Expr::Term(Term::LocalModified{value})=>{
     let(start,end)=fm_query::syntax::local_window(value,today)?;
     let midnight=|day|{let(y,m,d)=fm_query::syntax::civil_date(day);fm_platform_windows::local_midnight_utc(y,m,d).map_err(error)};
     out.insert(value.clone(),(midnight(start)?,midnight(end)?));
    },_=>{},
   }Ok(())
  }
  let mut windows=BTreeMap::new();collect(&query.compile()?,today,&mut windows)?;Ok(Self{query:query.clone(),windows})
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

enum Prepared {
    All,And(Box<Self>,Box<Self>),Or(Box<Self>,Box<Self>),Not(Box<Self>),
    Text(Field,String,bool,bool),Regex(Field,regex::Regex),Kind(bool),
    Number(Numeric,Compare,i64),Scope(PathBuf,bool),LocalWindow(i64,i64),
}
fn prepare(e:Expr,calendar:Option<&CapturedCalendar>)->Result<Prepared,String>{Ok(match e {
    Expr::All=>Prepared::All,
    Expr::And(a,b)=>Prepared::And(Box::new(prepare(*a,calendar)?),Box::new(prepare(*b,calendar)?)),
    Expr::Or(a,b)=>Prepared::Or(Box::new(prepare(*a,calendar)?),Box::new(prepare(*b,calendar)?)),
    Expr::Not(a)=>Prepared::Not(Box::new(prepare(*a,calendar)?)),
    Expr::Term(Term::Text{field,value,wildcard,case_sensitive,..})=>{
        Prepared::Text(field,value,wildcard,case_sensitive)
    },
    Expr::Term(Term::Regex{field,pattern,case_sensitive})=>{
        Prepared::Regex(field,regex::RegexBuilder::new(&pattern).case_insensitive(!case_sensitive).size_limit(2*1024*1024).dfa_size_limit(1024*1024).build().map_err(error)?)
    },
    Expr::Term(Term::Kind(dir))=>Prepared::Kind(dir),
    Expr::Term(Term::Number{field,op,value})=>Prepared::Number(field,op,value),
    Expr::Term(Term::Scope{value,recursive})=>Prepared::Scope(PathBuf::from(if value.len()==2{format!("{value}\\")}else{value}),recursive),
    Expr::Term(Term::LocalModified{value})=>{
        let &(min,max)=calendar.and_then(|c|c.windows.get(&value)).ok_or("Local calendar must be captured for the issued query")?;
        Prepared::LocalWindow(min,max)
    },
})}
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
        self.0.evaluate(PredicateFields { name, path, is_dir, live: None })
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
    let expression = fm_query::conditions::and(query.compile()?, category.indexed_expression()?);
    fn required_name_fragment(expression: &Expr) -> &str {
        match expression {
            Expr::Term(Term::Text { field: Field::Name | Field::Extension, value, wildcard: false, .. }) => {
                // Case conversion with contextual Unicode rules can differ from
                // the postings' scalar fold. ASCII and Han segments agree in both.
                value.split(|c: char| !c.is_ascii() && !matches!(c, '\u{3400}'..='\u{9fff}'))
                    .max_by_key(|part| part.chars().count()).unwrap_or("")
            }
            Expr::And(left, right) => {
                let a = required_name_fragment(left);
                let b = required_name_fragment(right);
                if a.chars().count() >= b.chars().count() { a } else { b }
            }
            _ => "",
        }
    }
    let mut needle = required_name_fragment(&expression).to_owned();
    if needle.is_empty() && !query.flags.regex && !query.flags.match_case {
        // The query parser lowers ordinal-insensitive literals containing K
        // to a specialized regex. Recover literal spans from the case-exact
        // syntax for candidate selection, retaining the real regex predicate
        // below, so names such as DeepSeek do not scan every indexed row.
        let mut literal_syntax = query.clone();
        literal_syntax.flags.match_case = true;
        if let Ok(parsed) = literal_syntax.compile() {
            needle = required_name_fragment(&parsed).to_owned();
        }
    }
    let (year, month, day) = fm_platform_windows::local_today();
    let calendar = CapturedCalendar::capture(query, &format!("{year:04}-{month:02}-{day:02}"))?;
    let predicate = prepare(expression, Some(&calendar))?;
    Ok((needle, NativeEntryPredicate(predicate)))
}

/// The native filename reader orders its bounded result window using the same
/// per-column and literal ranking rules as the rest of FilesMate's index.
#[cfg(feature = "experimental-native-filename-index")]
pub fn native_entry_order(
    options: &ViewOptions,
    query: &SearchQuery,
) -> Result<impl Fn(&Entry, &Entry) -> std::cmp::Ordering + use<>, String> {
    let search = options.search.as_ref().ok_or("Native search options are absent")?;
    let parse = |name: &str, descending| -> Result<SearchSort, String> {
        let column = SortColumn::from_id(name).ok_or("Unknown search sort")?;
        if matches!(column, SortColumn::Tags | SortColumn::Priority) {
            return Err("此排序需要当前索引未绑定的标签或应用投影".into());
        }
        Ok(SearchSort { column, descending })
    };
    let primary = parse(&search.sort, search.descending)?;
    let secondary = search.ranking.secondary_sort.as_deref()
        .map(|name| parse(name, search.ranking.secondary_descending)).transpose()?;
    let rank = SmartRank::new(query, search);
    let group = options.grouping;
    Ok(move |a: &Entry, b: &Entry| {
        use std::cmp::Ordering;
        let grouped = match group {
            EntryGrouping::FoldersFirst => b.is_dir.cmp(&a.is_dir),
            EntryGrouping::FilesFirst => a.is_dir.cmp(&b.is_dir),
            EntryGrouping::Mixed => Ordering::Equal,
        };
        rank.as_ref().map_or(Ordering::Equal, |rank| rank.compare(a, b))
            .then(grouped)
            .then_with(|| compare_primary(a, b, primary))
            .then_with(|| secondary.map_or(Ordering::Equal, |sort| compare_primary(a, b, sort)))
            .then_with(|| fm_directory::catalog::natural(&a.name.to_lowercase(), &b.name.to_lowercase()))
            .then_with(|| key(&a.file.path).cmp(&key(&b.file.path)))
            .then_with(|| a.file.id.volume.cmp(&b.file.id.volume))
            .then_with(|| a.file.id.object.cmp(&b.file.id.object))
    })
}
fn compare(a:i64,op:Compare,b:i64)->bool{match op{Compare::Eq=>a==b,Compare::Lt=>a<b,Compare::Le=>a<=b,Compare::Gt=>a>b,Compare::Ge=>a>=b}}
fn inside(path:&Path,root:&Path,recursive:bool)->bool{
    if recursive{let(lo,hi)=path_storage::subtree(root);let p=scope_key(path);p>=lo&&p<hi}
    else{scope_key(path.parent().unwrap_or(Path::new("")))==scope_key(root)}
}
#[derive(Clone, Copy)]
struct PredicateFields<'a> {
    name: &'a str,
    path: Option<&'a Path>,
    is_dir: bool,
    live: Option<&'a Entry>,
}

impl Prepared {
 fn needs_path(&self)->bool{match self{
  Self::Scope(..)|Self::Text(Field::Path,..)|Self::Regex(Field::Path,..)=>true,
  Self::And(a,b)|Self::Or(a,b)=>a.needs_path()||b.needs_path(),Self::Not(a)=>a.needs_path(),_=>false,
 }}
    fn matches(&self, entry: &Entry) -> bool {
        self.evaluate(PredicateFields {
            name: &entry.name,
            path: Some(&entry.file.path),
            is_dir: entry.is_dir,
            live: Some(entry),
        }).unwrap_or(false)
    }

    fn evaluate(&self, fields: PredicateFields<'_>) -> Option<bool> {
        Some(match self {
            Self::All => true,
            Self::And(left, right) => return match left.evaluate(fields) {
                Some(false) => Some(false),
                Some(true) => right.evaluate(fields),
                None => right.evaluate(fields).filter(|&matched| !matched),
            },
            Self::Or(left, right) => return match left.evaluate(fields) {
                Some(true) => Some(true),
                Some(false) => right.evaluate(fields),
                None => right.evaluate(fields).filter(|&matched| matched),
            },
            Self::Not(inner) => !inner.evaluate(fields)?,
            Self::Kind(directory) => fields.is_dir == *directory,
            Self::Scope(path, recursive) => inside(fields.path?, path, *recursive),
            Self::LocalWindow(min, max) => {
                let number = numeric(fields.live?, Numeric::Modified);
                number >= *min && number < *max
            }
            Self::Regex(field, regex) => {
                if *field == Field::Path {
                    regex.is_match(&fields.path?.to_string_lossy())
                } else {
                    regex.is_match(fields.name)
                }
            }
            Self::Text(field, value, wildcard, case) => {
                let text = match field {
                    Field::Extension => Cow::Owned(fields.path.unwrap_or_else(|| Path::new(fields.name))
                        .extension().unwrap_or_default().to_string_lossy().to_lowercase()),
                    Field::Path if *wildcard || *case => fields.path?.to_string_lossy(),
                    Field::Path => Cow::Owned(key(fields.path?)),
                    Field::Name if *wildcard || *case => Cow::Borrowed(fields.name),
                    Field::Name => Cow::Owned(fields.name.to_lowercase()),
                };
                if *wildcard {
                    fm_query::wildcard::matches(value, &text, *case)
                } else if *field == Field::Extension {
                    text == value.as_str()
                } else {
                    text.contains(value)
                }
            }
            Self::Number(field, op, value) => {
                if *field == Numeric::Size && fields.is_dir { return Some(false); }
                let number = numeric(fields.live?, *field);
                if *field == Numeric::Modified {
                    match op {
                        Compare::Eq => number >= *value && number < value.saturating_add(86_400_000),
                        Compare::Le => number < value.saturating_add(86_400_000),
                        Compare::Gt => number >= value.saturating_add(86_400_000),
                        _ => compare(number, *op, *value),
                    }
                } else {
                    compare(number, *op, *value)
                }
            }
        })
    }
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
    let without = PredicateFields { name: "MATCH.txt", path: None, is_dir: false, live: None };
    assert_eq!(ambiguous.evaluate(without), None);
    assert!(!ambiguous.matches(&entry));
    entry.size = 1000;
    assert!(ambiguous.matches(&entry));
    assert_eq!(ambiguous.evaluate(PredicateFields { name: "other.txt", ..without }), Some(true));
    assert_eq!(ambiguous.evaluate(PredicateFields { is_dir: true, ..without }), Some(true));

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
        &&expression.matches(e)&&e.name.to_lowercase().contains(&filter)
        &&!r.hidden.contains(&e.file.id)
        &&(r.include_executables||e.is_dir||!matches!(extension(e).as_str(),"exe"|"com"))
        &&(r.show_hidden||(e.details.attributes.unwrap_or(0)&2==0&&(r.scope==Scope::Directory||!ancestor_hidden(row,&ancestry,&boundary))))
    }).collect();
    selected.sort_by(|a,b|{
        let(ea,eb)=(&a.entry,&b.entry);
        let group=match r.grouping{EntryGrouping::FoldersFirst=>eb.is_dir.cmp(&ea.is_dir),EntryGrouping::FilesFirst=>ea.is_dir.cmp(&eb.is_dir),EntryGrouping::Mixed=>std::cmp::Ordering::Equal};
        let na=ea.name.to_lowercase();let nb=eb.name.to_lowercase();
        let primary=compare_primary(ea,eb,r.sort);
        r.smart.as_ref().map_or(std::cmp::Ordering::Equal,|rank|rank.compare(ea,eb)).then(group).then(primary).then_with(||fm_directory::catalog::natural(&na,&nb)).then_with(||key(&ea.file.path).cmp(&key(&eb.file.path))).then(a.id.cmp(&b.id))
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
  Ok((needs_path||early.matches(&e))&&e.name.to_lowercase().contains(&filter)&&!hidden.contains(&e.file.id)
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

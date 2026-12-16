//! One in-memory matcher for indexed candidates and hydrated listings.
use fm_contracts::{Entry, path_key};
use fm_query::syntax::{Compare, Expr, Field, Numeric, Term};
fn error(e: impl std::fmt::Display) -> String { e.to_string() }
pub fn key(path: &Path) -> String {
    path.to_string_lossy()
        .trim_start_matches(r"\\?\")
        .replace('/', "\\")
        .to_lowercase()
        .trim_end_matches('\\')
        .to_owned()
}
use fm_query::conditions::SearchQuery;
use std::{borrow::Cow, collections::BTreeMap, path::{Path, PathBuf}};

/// Matches a prepared query against metadata already held by a listing.
pub struct EntryPredicate(Prepared);

impl EntryPredicate {
    pub fn new(query: &SearchQuery, category: &fm_query::categories::Category) -> Result<Self, String> {
        let expression = fm_query::conditions::and(query.compile()?, category.indexed_expression()?);
        let (year, month, day) = fm_platform_windows::local_today();
        let calendar = CapturedCalendar::capture(query, &format!("{year:04}-{month:02}-{day:02}"))?;
        prepare(expression, Some(&calendar)).map(Self)
    }

    pub fn needs_path(&self) -> bool { self.0.needs_path() }

    pub fn matches_metadata(&self, name: &str, path: Option<&Path>, directory: Option<bool>,
        size: Option<u64>, modified_ms: Option<u64>) -> bool {
        self.0.evaluate(PredicateFields { name, path, directory, size, modified_ms }).unwrap_or(false)
    }
}

/// Query-local calendar decisions, not a clock read performed by each page.
/// Preserve the already converted UTC boundaries as well as the query input:
/// a timezone change cannot silently change membership under an issued token.
#[derive(Clone,Debug,PartialEq)]
pub struct CapturedCalendar{pub query:SearchQuery,windows:BTreeMap<String,(i64,i64)>}
impl CapturedCalendar{
 pub fn capture(query:&SearchQuery,today:&str)->Result<Self,String>{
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
pub enum Prepared {
    All,And(Box<Self>,Box<Self>),Or(Box<Self>,Box<Self>),Not(Box<Self>),
    Text(Field,String,bool,bool),Regex(Field,regex::Regex),Kind(bool),
    Number(Numeric,Compare,i64),Scope(PathBuf,bool),LocalWindow(i64,i64),
}
pub fn prepare(e:Expr,calendar:Option<&CapturedCalendar>)->Result<Prepared,String>{Ok(match e {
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
fn compare(a:i64,op:Compare,b:i64)->bool{match op{Compare::Eq=>a==b,Compare::Lt=>a<b,Compare::Le=>a<=b,Compare::Gt=>a>b,Compare::Ge=>a>=b}}
pub fn inside(path:&Path,root:&Path,recursive:bool)->bool{
    if recursive {
        // path_key encodes each UTF-16 unit as four digits. Require the whole separator.
        let mut prefix = path_key(root);
        prefix.push_str("005c");
        path_key(path).starts_with(&prefix)
    }
    else{path_key(path.parent().unwrap_or(Path::new("")))==path_key(root)}
}
#[derive(Clone, Copy)]
pub struct PredicateFields<'a> {
    pub name: &'a str,
    pub path: Option<&'a Path>,
    pub directory: Option<bool>,
    pub size: Option<u64>,
    pub modified_ms: Option<u64>,
}
impl PredicateFields<'_> {
    fn number(self, field: Numeric) -> Option<i64> {
        let value = match field {
            Numeric::Size => self.size?,
            Numeric::Modified => self.modified_ms?,
        };
        Some(value.min(i64::MAX as u64) as i64)
    }
}


impl Prepared {
 pub fn needs_path(&self)->bool{match self{
  Self::Scope(..)|Self::Text(Field::Path,..)|Self::Regex(Field::Path,..)=>true,
  Self::And(a,b)|Self::Or(a,b)=>a.needs_path()||b.needs_path(),Self::Not(a)=>a.needs_path(),_=>false,
 }}
    pub fn matches(&self, entry: &Entry) -> bool {
        self.evaluate(PredicateFields {
            name: &entry.name,
            path: Some(&entry.file.path),
            directory: Some(entry.is_dir),
            size: Some(entry.size),
            modified_ms: Some(entry.modified_ms),
        }).unwrap_or(false)
    }

    pub fn evaluate(&self, fields: PredicateFields<'_>) -> Option<bool> {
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
            Self::Kind(directory) => fields.directory? == *directory,
            Self::Scope(path, recursive) => inside(fields.path?, path, *recursive),
            Self::LocalWindow(min, max) => {
                let number = fields.number(Numeric::Modified)?;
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
                if *field == Numeric::Size && fields.directory == Some(true) { return Some(false); }
                let number = fields.number(*field)?;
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


//! Conservative relevance and query-scoped successful-open accounting.
use crate::{conditions::SearchQuery, syntax::{self, Expr, Field, Term}};
use fm_contracts::{FileId, SystemCommand, SystemOutcome, SystemReport};
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiteralQuery {
    pub text: String,
    pub case_sensitive: bool,
    pub key: String,
}
/// Do not infer relevance for boolean/regex/wildcard/filter-only searches.
pub fn literal_query(query: &SearchQuery) -> Option<LiteralQuery> {
    if query.flags.regex { return None; }
    let parsed = syntax::parse_with(&query.text, query.flags).ok()?;
    // OrdinalIgnoreCase lowers some ASCII literals containing K to an internal
    // regex. Recover their syntax with case-preserving parsing, then retain the
    // user's original matching mode for ranking. Explicit regex/wildcards and
    // compound queries stay ineligible; non-ASCII ordinal folding is not guessed.
    let parsed = match parsed {
        Expr::Term(Term::Regex { .. }) if query.text.is_ascii() =>
            syntax::parse_with(&query.text, syntax::Flags {match_case:true,..query.flags}).ok()?,
        parsed => parsed,
    };
    let Expr::Term(Term::Text { field, value, wildcard: false, .. }) = parsed else { return None; };
    let case_sensitive = query.flags.match_case;
    if !matches!(field, Field::Name | Field::Path) || value.is_empty()
        || value.chars().count() > 128 || value.chars().any(char::is_control) { return None; }
    let text = if case_sensitive { value } else { value.to_lowercase() };
    let key = format!("{}:{}:{}", if case_sensitive { "case" } else { "fold" },
        if field == Field::Name { "name" } else { "path" }, text);
    Some(LiteralQuery { text, case_sensitive, key })
}

#[derive(Clone, Debug)]
pub struct OpenContext {
    pub query_key: String,
    pub generation: u64,
}
#[derive(Clone, Debug)]
pub struct SuccessfulSearchOpen {
    pub query_key: String,
    pub generation: u64,
    pub file: FileId,
}
#[derive(Default)]
pub struct OpenTracker {
    pending: HashMap<u64, (u64, FileId, OpenContext)>,
}
impl OpenTracker {
    /// Capture only after the actor has resolved the selected identity and execution was queued.
    pub fn capture(&mut self, request: &fm_contracts::SystemRequest, context: OpenContext) {
        if request.command == SystemCommand::Open && request.files.len() == 1 && self.pending.len() < 64 {
            self.pending.entry(request.id).or_insert((request.session, request.files[0].id, context));
        }
    }
    /// Submitted for Open is the successful ShellExecuteExW receipt, not queue acceptance.
    /// No claim is made about a third-party application's readiness or document loading.
    pub fn finish(&mut self, report: &SystemReport) -> Option<SuccessfulSearchOpen> {
        let (session, file, context) = self.pending.remove(&report.request.id)?;
        if report.request.session != session || report.request.command != SystemCommand::Open
            || report.request.files.len() != 1 || report.request.files[0].id != file
            || !matches!(report.outcome, SystemOutcome::Submitted) { return None; }
        Some(SuccessfulSearchOpen { query_key: context.query_key, generation: context.generation, file })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fm_contracts::*;
    fn request() -> SystemRequest {
        SystemRequest { schema: SYSTEM_COMMAND_SCHEMA, id: 7, session: 9,
            origin: CommandOrigin::Search, command: SystemCommand::Open,
            files: vec![LocatedFile { id: FileId {volume: 1, object: 2}, path: "QQ.exe".into() }] }
    }
    #[test]
    fn typing_failure_cancel_navigation_and_replayed_receipts_never_increment() {
        let mut tracker = OpenTracker::default();
        let request = request();
        assert!(tracker.finish(&SystemReport { request: request.clone(), outcome: SystemOutcome::Submitted }).is_none());
        for outcome in [SystemOutcome::Failed("denied".into()), SystemOutcome::Cancelled,
            SystemOutcome::Navigate(request.files[0].clone()), SystemOutcome::Submitted] {
            tracker.capture(&request, OpenContext {query_key: "fold:name:qq".into(), generation: 1});
            let success = matches!(outcome, SystemOutcome::Submitted);
            let report = SystemReport {request: request.clone(), outcome};
            assert_eq!(tracker.finish(&report).is_some(), success);
            assert!(tracker.finish(&report).is_none());
        }
        tracker.capture(&request, OpenContext {query_key: "fold:name:qq".into(), generation: 1});
        let mut wrong = request.clone(); wrong.files[0].id.object = 3;
        assert!(tracker.finish(&SystemReport {request: wrong, outcome: SystemOutcome::Submitted}).is_none());
    }
    #[test]
    fn ordinal_ascii_literal_lowering_keeps_ranking_and_usage_context() {
        for text in ["k", "K", "rank-open-probe", "Work"] {
            let query=SearchQuery {text:text.into(),..Default::default()};
            let literal=literal_query(&query).expect("ordinary ASCII query must retain ranking");
            assert!(!literal.case_sensitive);
            assert_eq!(literal.text,text.to_lowercase());
            assert_eq!(literal.key,format!("fold:name:{}",text.to_lowercase()));
        }
        for text in ["k*", "k | mail", "!k", "K", "Σ"] {
            assert!(literal_query(&SearchQuery {text:text.into(),..Default::default()}).is_none());
        }
        let mut query=SearchQuery {text:"Work".into(),..Default::default()};
        query.flags.match_path=true;
        assert_eq!(literal_query(&query).unwrap().key,"fold:path:work");
        query.flags.match_case=true;
        assert_eq!(literal_query(&query).unwrap().key,"case:path:Work");
        query.flags.regex=true;
        assert!(literal_query(&query).is_none());
    }
    #[test]
    fn literal_keys_are_case_aware_and_complex_queries_are_not_guessed() {
        let mut q = SearchQuery {text: "QQ".into(), ..Default::default()};
        assert_eq!(literal_query(&q).unwrap().key, "fold:name:qq");
        q.flags.match_case = true;
        assert_eq!(literal_query(&q).unwrap().key, "case:name:QQ");
        q.flags.match_case = false;
        for text in ["", "qq*", "qq | mail", "ext:exe", "!qq"] {
            q.text = text.into(); assert!(literal_query(&q).is_none(), "{text}");
        }
        q.text = "qq".into(); q.flags.regex = true;
        assert!(literal_query(&q).is_none());
    }
}

/// Name relevance independent of usage and file type.
pub fn literal_name_tier(literal: &LiteralQuery, name: &str, is_dir: bool) -> u8 {
    let q = literal.text.as_str();
    // ASCII names can be compared in place. Preserve full Unicode lowercasing
    // for non-ASCII names (including expansions and context-sensitive sigma).
    let folded;
    let ascii = !literal.case_sensitive && name.is_ascii();
    let name = if literal.case_sensitive || ascii {
        name
    } else {
        folded = name.to_lowercase();
        &folded
    };
    let same = |s: &str| if ascii { s.eq_ignore_ascii_case(q) } else { s == q };
    if same(name) || (!is_dir && name.rsplit_once('.')
        .is_some_and(|(stem, ext)| !stem.is_empty() && !ext.is_empty() && same(stem))) {
        return 0;
    }
    if name.get(..q.len()).is_some_and(same) { return 1; }
    let contains = if ascii {
        name.as_bytes().windows(q.len()).any(|w| w.eq_ignore_ascii_case(q.as_bytes()))
    } else {
        name.contains(q)
    };
    if contains { 2 } else { 3 }
}

/// Type ordering is applied by the caller. Usage only breaks ties within a tier.
pub fn literal_rank_key(
    literal: &LiteralQuery, usage: &[fm_contracts::SearchUsageScore], name: &str, is_dir: bool, id: FileId,
) -> [u8; 5] {
    let opens = usage.iter().find(|s| s.file == id).map_or(0, |s| s.opens);
    let [a, b, c, d] = (u32::MAX - opens).to_be_bytes();
    [literal_name_tier(literal, name, is_dir), a, b, c, d]
}
#[cfg(test)]mod shared_literal_key_tests{use super::*;
 #[test]
 fn optimization_keeps_unicode_case_stems_and_usage_order() {
    let id = FileId { volume: 1, object: 2 };
    for case_sensitive in [true, false] {
        for term in ["a", "A", "12", "report", "财务", "i\u{307}", "ος", "k", ""] {
            let q = if case_sensitive { term.to_owned() } else { term.to_lowercase() };
            let literal = LiteralQuery { case_sensitive, text: q.clone(), key: String::new() };
            for original in ["", "A", "a.txt", ".a", "Report.", "Report.TXT", "xyz12.TXT",
                "A-财务", "İ", "ΟΣ", "K", "XREPORT", "Abc", "ABC.Report.TXT"] {
                let name = if case_sensitive { original.to_owned() } else { original.to_lowercase() };
                for folder in [true, false] {
                    let stem = name.rsplit_once('.').filter(|(a,b)| !folder && !a.is_empty() && !b.is_empty());
                    let expected = if name == q || stem.is_some_and(|(a,_)| a == q) { 0 }
                        else if name.starts_with(&q) { 1 } else if name.contains(&q) { 2 } else { 3 };
                    let usage = [fm_contracts::SearchUsageScore { file: id, opens: 256 }];
                    assert_eq!(literal_rank_key(&literal, &usage, original, folder, id), [expected, 255, 255, 254, 255]);
                }
            }
        }
    }
 }
 #[test]fn default_smart_is_not_equivalent_to_alphabetical_order(){let q=literal_query(&SearchQuery{text:"term".into(),..Default::default()}).unwrap();let id=FileId{volume:1,object:1};assert!(literal_rank_key(&q,&[],"term.txt",false,id)<literal_rank_key(&q,&[],"a-term.txt",false,id));assert!(literal_rank_key(&q,&[],"term-folder",true,id)<literal_rank_key(&q,&[],"a-term",true,id));}
 #[test]fn usage_cannot_cross_tier_and_directory_extension_not_a_stem(){let q=literal_query(&SearchQuery{text:"term".into(),..Default::default()}).unwrap();let a=FileId{volume:1,object:1};let b=FileId{volume:1,object:2};let usage=[fm_contracts::SearchUsageScore{file:b,opens:100}];assert!(literal_rank_key(&q,&usage,"term.txt",false,a)<literal_rank_key(&q,&usage,"xterm.txt",false,b));assert_eq!(literal_rank_key(&q,&[],"term.txt",true,a)[0],1);assert_eq!(literal_rank_key(&q,&[],"TERM.TXT",false,a)[0],0);}
}

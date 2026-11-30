//! Feature boundary for local QA launch modes; ordinary search switches stay unchanged.
const SNAPSHOT: &str = "--lertaro-snapshot-qa";
const SCOPE: &[&str] = &["--qa-scope-flow21", "--qa-visual37", "--qa-scope-flow-width"];

pub(crate) fn snapshot_selected(args: &[String]) -> bool {
    cfg!(feature = "lertaro-qa") && args.iter().any(|arg| arg == SNAPSHOT)
}

fn reject_for(args: &[String], snapshot: bool, scope: bool) -> Result<(), &'static str> {
    for arg in args {
        let flag = arg.split_once('=').map_or(arg.as_str(), |(flag, _)| flag);
        if (!snapshot && flag == SNAPSHOT) || (!scope && SCOPE.contains(&flag)) {
            return Err("This build does not enable the requested private QA mode");
        }
    }
    Ok(())
}

pub(crate) fn reject_unavailable(args: &[String]) -> Result<(), &'static str> {
    reject_for(
        args,
        cfg!(feature = "lertaro-qa"),
        cfg!(all(feature = "lertaro-qa", feature = "experimental-compact-test-hooks")),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn a(args: &[&str]) -> Vec<String> { args.iter().map(|s| s.to_string()).collect() }
    #[test]
    fn ordinary_paths_and_saved_source_not_changed() {
        for v in [a(&[]), a(&["--installed"]), a(&["--portable", "--open", r"C:\owned"]),
                  a(&["--search-source-record", r"C:\owned\current.source.json"])] {
            assert_eq!(reject_for(&v, false, false), Ok(()));
            assert!(!snapshot_selected(&v));
        }
    }
    #[test]
    fn exact_or_equal_qa_options_fail_closed_when_disabled() {
        for flag in [SNAPSHOT, SCOPE[0], SCOPE[1], SCOPE[2]] {
            assert!(reject_for(&a(&[flag]), false, false).is_err());
            assert!(reject_for(&[format!("{flag}=value")], false, false).is_err());
        }
    }
    #[test]
    fn smoke_flags_are_not_implied_by_runtime_or_single_qa_feature() {
        let snapshot=a(&[SNAPSHOT]); let smoke=a(&[SCOPE[0]]);
        assert_eq!(snapshot_selected(&snapshot), cfg!(feature="lertaro-qa"));
        assert_eq!(reject_unavailable(&snapshot).is_ok(), cfg!(feature="lertaro-qa"));
        assert_eq!(reject_unavailable(&smoke).is_ok(), cfg!(all(feature="lertaro-qa",feature="experimental-compact-test-hooks")));
        assert_eq!(reject_for(&snapshot,true,false),Ok(()));
        assert!(reject_for(&smoke,true,false).is_err());
        assert_eq!(reject_for(&smoke,true,true),Ok(()));
    }
}

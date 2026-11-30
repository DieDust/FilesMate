//! Concrete engine differences observed against the old .NET option set.
#[test]
fn regex_engine_differences_are_explicit_in_the_compatibility_table() {
    for (pattern, rust_accepts) in [
        (r"^report.*\.pdf$", true),
        ("(?<word>report)", true),
        ("(?'word'report)", false),
        ("(?U)report.*", true),
        (r"(a)\1", false),
        ("(?<=x)y", false),
        ("(?>x)", false),
        (r"\p{IsGreek}+", true),
        (r"\p{Script=Greek}+", true),
        ("(?im)^report$", true),
        ("^.$", true),
    ] {
        assert_eq!(
            super::validate_rust_regex(pattern, false).is_ok(),
            rust_accepts,
            "{pattern}"
        );
    }
    let greek = regex::Regex::new(r"\p{IsGreek}+").unwrap();
    assert!(!greek.is_match("\u{03e2}"));
    assert!(greek.is_match("\u{1f00}"));
    assert!(regex::Regex::new("^.$").unwrap().is_match("😀"));
}

#[test]
fn legacy_regex_safe_conversion_and_explicit_rust_opt_in() {
    use super::{Expr, Flags, Term, parse_with};
    let legacy = Flags {
        regex: true,
        ..Default::default()
    };
    for unsupported in [
        "(?U)x",
        "(?u)x",
        "(?R)x",
        "(?P<name>x)",
        r"\p{IsGreek}",
        r"\p{Script=Greek}",
        r"\w",
        r"\b",
        r"\d",
        "[a-z&&[^b]]",
        "[a-z-[aeiou]]",
        "[^x]",
        "^.$",
        r"\x{41}",
        r"\u{41}",
    ] {
        let error = parse_with(unsupported, legacy).unwrap_err();
        assert!(
            error.contains("旧正则不支持兼容转换"),
            "{unsupported}: {error}"
        );
    }
    for pattern in ["(?U)x", r"\p{Script=Greek}", "^.$"] {
        assert!(
            parse_with(
                pattern,
                Flags {
                    extended: true,
                    ..legacy
                }
            )
            .is_ok()
        );
    }
    let Expr::Term(Term::Regex { pattern, .. }) = parse_with("(?'word'report)", legacy).unwrap()
    else {
        panic!()
    };
    assert_eq!(pattern, "(?<word>report)");
    assert!(regex::Regex::new(&pattern).unwrap().is_match("report"));
    let Expr::Term(Term::Regex { pattern, .. }) = parse_with("^report$", legacy).unwrap() else {
        panic!()
    };
    assert!(regex::Regex::new(&pattern).unwrap().is_match("report\n"));
    // Escaped syntax and class punctuation are kept literal rather than dialect-detected.
    assert!(parse_with(r"\(\?U\)", legacy).is_ok());
    assert!(parse_with(r"[\&\&]", legacy).is_ok());
}

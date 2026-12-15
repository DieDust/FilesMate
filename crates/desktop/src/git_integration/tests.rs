use super::*;
#[test]
fn parses_status_with_renames_conflicts_spaces_and_utf8() {
    let text = "# branch.oid 109876543\0# branch.head demo\0# branch.upstream origin/demo\0# branch.ab +3 -2\0\
        2 R. N... 100644 100644 100644 a b R100 src/new name\0? old name\0\
        u UU N... 100644 100644 100644 100644 a b c src/冲突.rs\0? 新 文件.rs\0\
        1 .M N... 100644 100644 100644 a a -flag\0";
    let s = parse("dir".into(), text.as_bytes()).unwrap();
    assert_eq!((s.ahead, s.behind, s.changes.len()), (3, 2, 4));
    assert_eq!(s.changes[0].name, "src/new name");
    assert_eq!(s.changes[0].status, Status::Renamed);
    assert_eq!(s.changes[0].original.as_deref(), Some("? old name"));
    assert_eq!(s.changes[0].xy, *b"R.");
    assert_eq!(s.marks[Path::new("dir/src")], Status::Conflict);
    assert_eq!(s.changes[2].name, "新 文件.rs");
    assert!(s.changes[0].staged && !s.changes[0].unstaged);
    assert!(s.changes[3].unstaged);
    assert_eq!(s.staged, vec![0]);
    assert_eq!(s.unstaged, vec![1, 2, 3]);
    assert!(s.conflicts && s.can_stage);
}

#[test]
fn detects_clean_detached_and_unborn_worktrees() {
    let s = parse(
        "repo".into(),
        b"# branch.oid 123456789\0# branch.head (detached)\0",
    )
    .unwrap();
    assert!(s.detached());
    assert_eq!(s.branch_label(), "12345678");
    let initial = parse(
        "repo".into(),
        b"# branch.oid (initial)\0# branch.head main\0? a\0",
    )
    .unwrap();
    assert!(initial.changes[0].untracked);
    assert_eq!(initial.branch_label(), "main");
}

#[test]
fn rejects_malformed_paths_and_incomplete_renames() {
    for row in [
        "2 R. N... 100644 100644 100644 a b R100 name\0../outside",
        "? ../outside",
        "? /absolute",
        "2 R. N... 100644 100644 100644 a b R100 name",
        "1 M.",
    ] {
        assert!(
            parse(
                "repo".into(),
                format!("# branch.oid 1234\0# branch.head main\0{row}\0").as_bytes()
            )
            .is_err()
        );
    }
    assert!(
        parse(
            "repo".into(),
            b"# branch.oid 1234\0# branch.head main\0? \xff\0"
        )
        .is_err()
    );
}

#[test]
fn parses_commit_log_records_with_utf8_and_punctuation() {
    let raw = "0123456789abcdef0123456789abcdef01234567\x1f0123456\x1fAlice\x1f2 hours ago\x1ffeat(ui): 欢迎 \"Git\" 工作台\0\
               fedcba9876543210fedcba9876543210fedcba98\x1ffedcba9\x1fBob\x1f3 days ago\x1finitial commit\0";
    let commits = parse_commits(raw.as_bytes()).unwrap();
    assert_eq!(commits.len(), 2);
    assert_eq!(commits[0].short_oid, "0123456");
    assert_eq!(commits[0].author, "Alice");
    assert_eq!(commits[0].subject, "feat(ui): 欢迎 \"Git\" 工作台");
    assert_eq!(commits[1].when, "3 days ago");
    assert!(parse_commits(b"").unwrap().is_empty());
}

#[test]
fn rejects_invalid_commit_oid_inputs() {
    assert!(valid_oid("0123456"));
    assert!(valid_oid("0123456789abcdef0123456789abcdef01234567"));
    for bad in ["", "123456", "--stat", "HEAD~1", "012345g", "0123456 789"] {
        assert!(!valid_oid(bad), "expected reject for {bad}");
    }
}

#[test]
fn mixed_changes_stay_in_both_groups_and_conflicts_cannot_be_staged() {
    let base = "# branch.oid 0123456\0# branch.head main\0";
    let conflict = "u UU N... 100644 100644 100644 100644 a b c conflict\0";
    let s = parse("repo".into(), format!("{base}{conflict}").as_bytes()).unwrap();
    assert!(s.conflicts && !s.can_stage && s.staged.is_empty());
    let mixed = "1 MD N... 100644 100644 000000 a b mixed\0";
    let s = parse("repo".into(), format!("{base}{mixed}").as_bytes()).unwrap();
    assert_eq!(s.staged, s.unstaged);
    assert_eq!(s.changes[0].xy, *b"MD");
    assert!(s.can_stage && !s.conflicts);
}

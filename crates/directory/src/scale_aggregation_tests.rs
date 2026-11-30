use super::*;

#[test]
fn scale_directory_aggregates_match_full_scope_with_nested_failures() {
    let sample=tests::Sample::new();
    let root=sample.root();
    fs::create_dir_all(root.join("branch/deep")).unwrap();
    fs::create_dir_all(root.join("other")).unwrap();
    for i in 0..16 { fs::write(root.join(format!("file-{i}.txt")),b"fixture").unwrap(); }
    fs::write(root.join("branch/nested.txt"),b"nested").unwrap();
    let mut c=sample.catalog();
    let id=c.open_panel(415,&root).unwrap();
    c.scan(id,&Cancel::default()).unwrap();
    let branch=c.db.query_row("SELECT id FROM node WHERE parent=? AND name='branch'",[id.0],|r|r.get::<_,i64>(0)).unwrap();
    c.scan(RowId(branch),&Cancel::default()).unwrap();
    c.db.execute("INSERT INTO issue(parent,name,message) VALUES(?,NULL,'root read issue'),(?,'unreadable','nested issue')",params![id.0,branch]).unwrap();
    for state in [LoadState::Unknown,LoadState::Loading,LoadState::Complete,LoadState::Empty,LoadState::Cancelled,LoadState::Failed("denied".into()),LoadState::Partial("incomplete".into())] {
        c.set_state(RowId(branch),state).unwrap();
        let old_issues:usize=c.db.query_row("WITH RECURSIVE t(id) AS(VALUES(?1) UNION ALL SELECT n.id FROM node n JOIN t ON n.parent=t.id) SELECT (SELECT count(*) FROM issue WHERE parent IN(SELECT id FROM t))+(SELECT count(*) FROM node WHERE id IN(SELECT id FROM t) AND dir=1 AND state NOT IN(?2,?3,?4,?5))",params![id.0,state_text(&LoadState::Unknown),state_text(&LoadState::Loading),state_text(&LoadState::Complete),state_text(&LoadState::Empty)],|r|r.get(0)).unwrap();
        let old_unknown:usize=c.db.query_row("WITH RECURSIVE t(id) AS(VALUES(?1) UNION ALL SELECT n.id FROM node n JOIN t ON n.parent=t.id) SELECT count(*) FROM node WHERE id IN(SELECT id FROM t) AND dir=1 AND state=?2",params![id.0,state_text(&LoadState::Unknown)],|r|r.get(0)).unwrap();
        assert_eq!(c.issue_count(id).unwrap(),old_issues);
        assert_eq!(c.unknown_count(id).unwrap(),old_unknown);
    }
}

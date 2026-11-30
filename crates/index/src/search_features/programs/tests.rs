use super::*;
#[test]
fn alias_matching_is_bounded_to_literal_fallback() {
    assert!(alias_matches(r#"["QQ.exe"]"#,"qq",false));
    assert!(!alias_matches(r#"["QQ.exe"]"#,"qq",true));
    assert!(!alias_matches(r#"["Mail.exe"]"#,"qq",false));
    assert!(!alias_matches("invalid","qq",false));
}
#[test]
fn stale_selected_alias_rejects_the_whole_capture_instead_of_silently_changing_targets() {
    let db=Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TEMP TABLE selected(session INTEGER,id INTEGER);CREATE TEMP TABLE results(session INTEGER,id INTEGER);INSERT INTO selected VALUES(9,-1),(9,-2);INSERT INTO results VALUES(9,-2);").unwrap();
    assert!(validate_selection(&db,9).is_err());
    db.execute("INSERT INTO results VALUES(9,-1)",[]).unwrap();assert!(validate_selection(&db,9).is_ok());
}

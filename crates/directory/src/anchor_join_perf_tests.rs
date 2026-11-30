//! Product SQLite differential tests; no timing thresholds or filesystem fixtures.
use rusqlite::{Connection, OptionalExtension};
const OLD: &str = r#"WITH RECURSIVE ancestors(id,level) AS(VALUES(?,0) UNION ALL SELECT n.parent,a.level+1 FROM node n JOIN ancestors a ON n.id=a.id WHERE n.parent IS NOT NULL) SELECT v.seq FROM ancestors a JOIN visible v ON a.id=v.node WHERE v.panel=? ORDER BY a.level LIMIT 1"#;
fn new_sql() -> String { OLD.replace("ancestors a JOIN visible", "ancestors a CROSS JOIN visible") }
fn db() -> Connection {
 let c=Connection::open_in_memory().unwrap();
 c.execute_batch("CREATE TABLE node(id INTEGER PRIMARY KEY,parent INTEGER); CREATE TABLE visible(panel INTEGER,seq INTEGER,node INTEGER,depth INTEGER,PRIMARY KEY(panel,seq)); CREATE INDEX visible_node ON visible(panel,node); INSERT INTO node VALUES(1,NULL),(2,1),(3,2),(4,3),(5,1),(6,NULL),(7,6);").unwrap(); c
}
fn result(c:&Connection,sql:&str,anchor:i64,panel:i64)->Option<i64>{c.query_row(sql,[anchor,panel],|r|r.get(0)).optional().unwrap()}
#[test]
fn ancestor_join_equivalent_for_hidden_anchor_deep_ancestors_panels_and_order_changes(){
 let c=db();let new=new_sql();
 let cases=[
  "", // empty list
  "INSERT INTO visible VALUES(1,0,1,0)", // visible root
  "INSERT INTO visible VALUES(1,0,1,0),(1,1,2,1),(1,2,3,2),(1,3,4,3)",
  "INSERT INTO visible VALUES(1,10,2,1),(1,20,3,2)", // nearest visible ancestor of hidden/selected 4
  "INSERT INTO visible VALUES(1,20,2,1),(1,10,3,2)", // changed ordering
  "INSERT INTO visible VALUES(2,0,4,3),(1,17,2,1)", // other panel must not win
  "INSERT INTO visible VALUES(1,0,5,1),(2,0,7,1)", // no visible ancestor
 ];
 for (case,setup) in cases.iter().enumerate(){
  c.execute("DELETE FROM visible",[]).unwrap();c.execute_batch(setup).unwrap();
  for panel in [1,2,99]{for anchor in [1,2,3,4,5,6,7,999]{
   assert_eq!(result(&c,OLD,anchor,panel),result(&c,&new,anchor,panel),"case={case}, panel={panel}, anchor={anchor}");
  }}
 }
}
#[test]
fn ancestor_join_product_sqlite_plan_uses_panel_and_node_lookup(){
 let c=db();c.execute_batch("WITH RECURSIVE n(x) AS(VALUES(8) UNION ALL SELECT x+1 FROM n WHERE x<48057) INSERT INTO node SELECT x,1 FROM n; INSERT INTO visible SELECT 1,id-2,id,1 FROM node WHERE id>=2;").unwrap();
 let plan=|q:&str|{let mut st=c.prepare(&format!("EXPLAIN QUERY PLAN {q}")).unwrap();let rows=st.query_map([4,1],|r|r.get::<_,String>(3)).unwrap().map(Result::unwrap).collect::<Vec<_>>();rows};
 let old=plan(OLD);let new=plan(&new_sql());
 eprintln!("SQLite {} old={old:?} new={new:?}",rusqlite::version());
 assert!(new.iter().any(|s|s.contains("panel=? AND node=?")),"{new:?}");
 for anchor in [1,2,3,4,7,48057,999999]{assert_eq!(result(&c,OLD,anchor,1),result(&c,&new_sql(),anchor,1));}
}

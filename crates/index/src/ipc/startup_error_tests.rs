use super::*;
#[test]
fn startup_store_error_is_preserved_instead_of_a_version_or_channel_error() {
    let failure=Response::Failure{ticket:None,request:None,message:"database is locked".into()};
    let error=accept_hello(failure,71,801).unwrap_err();
    assert!(error.contains("database is locked"),"Startup Store error was replaced by a generic handshake failure");
}
#[test]
fn startup_error_is_never_a_positive_handshake() {
    assert!(accept_hello(Response::Failure{ticket:None,request:None,message:String::new()},71,801).is_err());
    assert!(accept_hello(Response::Failure{ticket:Some(Ticket{session:1,lane:fm_contracts::Lane::Query,generation:1}),request:None,message:"database is locked".into()},71,801).is_err());
}

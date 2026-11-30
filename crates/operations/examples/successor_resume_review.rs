//! Explicit fresh-process resume probe: opens the writer, performs no operation.
use fm_operations::coordinator::Coordinator;
fn main()->std::io::Result<()> {
    let args=std::env::args_os().skip(1).collect::<Vec<_>>();
    if args.len()!=2{return Err(std::io::Error::other("journal and explicit owned root required"));}
    let coordinator=Coordinator::resume(vec![std::path::PathBuf::from(&args[1])],std::path::Path::new(&args[0]))?;
    let snapshot=coordinator.history_snapshot();
    println!("{}",serde_json::json!({"resume":"accepted","counts":[snapshot.undo.len(),snapshot.redo.len(),snapshot.preserved.len()]}));
    Ok(())
}

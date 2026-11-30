//! Read-only backend probe. It cannot prepare, resume or execute an operation.
use fm_operations::coordinator::{Coordinator,history::RecoveryStatus};
fn main()->std::io::Result<()> {
    let args=std::env::args_os().skip(1).collect::<Vec<_>>();
    if args.len()!=1 {return Err(std::io::Error::other("one journal path required"));}
    let review=Coordinator::review_journal(std::path::Path::new(&args[0]))?;
    let counts=review.snapshot.as_ref().map(|s|(s.undo.len(),s.redo.len(),s.shell_recovery.len(),s.next_operation_id));
    println!("{}",serde_json::json!({"status":review.status,"counts":counts}));
    if review.status!=RecoveryStatus::Ready {return Err(std::io::Error::other("reader refused non-Ready history"));}
    Ok(())
}

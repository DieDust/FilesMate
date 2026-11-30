//! Read-only bounded journal inspection. Never performs recovery or replay.
use fm_operations::coordinator::Coordinator;
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args_os()
        .nth(1)
        .ok_or("expected an explicit private sample journal path")?;
    let review = Coordinator::review_journal(std::path::Path::new(&path))?;
    println!("{}", serde_json::to_string_pretty(&review)?);
    Ok(())
}

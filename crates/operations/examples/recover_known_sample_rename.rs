//! Test-only recovery of one explicitly completed same-volume sample relocation. Not shipped.
use fm_contracts::*;
use fm_operations::coordinator::Coordinator;
use std::{
    io::{Read, Write},
    path::PathBuf,
};
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = std::env::args_os()
        .skip(1)
        .map(PathBuf::from)
        .collect::<Vec<_>>();
    if args.len() != 3 {
        return Err("expected sample root, raw event log, new recovery journal".into());
    }
    let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()?;
    let sample = args[0].canonicalize()?;
    let samples = project.join("samples").canonicalize()?;
    if !sample.starts_with(&samples) || sample == samples {
        return Err("explicit private fixture required".into());
    }
    if !args[1]
        .canonicalize()?
        .starts_with(project.join("evidence").canonicalize()?)
        || !args[2]
            .parent()
            .ok_or("journal parent")?
            .canonicalize()?
            .starts_with(project.join("evidence").canonicalize()?)
    {
        return Err("evidence must stay in this project".into());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(&args[1])?
        .take(MAX_FRAME_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_FRAME_BYTES {
        return Err("receipt log exceeds bound".into());
    }
    let reports = std::str::from_utf8(&bytes)?
        .lines()
        .map(serde_json::from_str::<serde_json::Value>)
        .collect::<Result<Vec<_>, _>>()?;
    let event = reports
        .iter()
        .rev()
        .find(|v| v["event"] == "file_operation_terminal")
        .ok_or("no terminal receipt")?;
    let report: FileReport = serde_json::from_value(event["report"].clone())?;
    if !matches!(
        report.command,
        FileCommand::Rename { .. } | FileCommand::Transfer(OperationKind::Move)
    ) || report.items.len() != 1
    {
        return Err("only one completed same-volume relocation may be recovered".into());
    }
    let item = &report.items[0];
    if !matches!(item.state, ItemState::Complete) || !item.source_removed {
        return Err("uncertain or incomplete mutation cannot be retried".into());
    }
    let original = item.source.as_ref().ok_or("source missing")?;
    let current = item.destination.as_ref().ok_or("destination missing")?;
    if original.id != current.id {
        return Err("only same-identity same-volume relocation is recoverable".into());
    }
    fm_platform_windows::verify(current)?;
    if !current.path.canonicalize()?.starts_with(&sample) {
        return Err("source escaped approved fixture".into());
    }
    match std::fs::symlink_metadata(&original.path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        _ => return Err("original target exists or cannot be checked".into()),
    }
    let parent_path = original.path.parent().ok_or("parent")?;
    let parent = reports
        .iter()
        .filter_map(|v| v.get("report"))
        .filter_map(|v| serde_json::from_value::<FileReport>(v.clone()).ok())
        .flat_map(|r| r.changed)
        .find(|f| f.path == parent_path)
        .or_else(|| {
            reports
                .iter()
                .filter_map(|v| v.get("summary").and_then(|s| s.get("root_file")))
                .filter_map(|v| serde_json::from_value::<LocatedFile>(v.clone()).ok())
                .find(|f| f.path == parent_path)
        })
        .ok_or("original parent identity missing from known receipt/accepted view")?;
    if !parent.path.canonicalize()?.starts_with(&sample) {
        return Err("target parent escaped approved fixture".into());
    }
    fm_platform_windows::verify(&parent)?;
    let command = if original.path.parent() == current.path.parent() {
        FileCommand::Rename {
            name: original
                .path
                .file_name()
                .ok_or("original name")?
                .to_str()
                .ok_or("name UTF-8")?
                .into(),
        }
    } else {
        if original.path.file_name() != current.path.file_name() {
            return Err("cross-parent rename requires separate proof".into());
        }
        FileCommand::Transfer(OperationKind::Move)
    };
    let request = FileRequest {
        schema: OPERATION_SCHEMA,
        captured: OperationIntent {
            id: report.operation + 1,
            origin: CommandOrigin::Keyboard,
            kind: OperationKind::Move,
            sources: vec![current.clone()],
            target: parent,
        },
        command,
    };
    let mut coordinator = Coordinator::new(vec![sample], &args[2])?;
    let recovered = coordinator.run(
        &request,
        &Cancel::default(),
        |_| {},
        |_| ConflictChoice::Cancel,
    );
    println!(
        "{}",
        serde_json::to_string_pretty(
            &serde_json::json!({"kind":"explicit new same-volume relocation restoring a fixture; not application Undo","original_operation":report.operation,"recovery":recovered})
        )?
    );
    std::io::stdout().flush()?;
    if recovered.items.len() != 1 || !matches!(recovered.items[0].state, ItemState::Complete) {
        return Err("recovery not complete; do not blindly retry".into());
    }
    fm_platform_windows::verify(original)?;
    Ok(())
}

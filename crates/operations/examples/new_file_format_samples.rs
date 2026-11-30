//! Create only inside a fresh, exclusive temporary fixture and print its path.
use fm_contracts::*;
use fm_operations::coordinator::Coordinator;
use fm_platform_windows as platform;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::temp_dir().join(format!(
        "fm-new-file-samples-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    std::fs::create_dir(&root)?;
    let mut coordinator = Coordinator::new(vec![root.clone()], &root.join("journal.jsonl"))?;
    let target = platform::locate(&root)?;
    let mut reports = Vec::new();
    for (index, format) in NewFileFormat::ALL.into_iter().enumerate() {
        let name = format
            .extension()
            .map(|ext| format!("blank.{ext}"))
            .unwrap_or_else(|| "blank-folder".into());
        let request = FileRequest {
            schema: OPERATION_SCHEMA,
            command: FileCommand::CreateFromTemplate { name, format },
            captured: OperationIntent {
                id: index as u64 + 1,
                origin: CommandOrigin::Menu,
                kind: OperationKind::Copy,
                sources: vec![],
                target: target.clone(),
            },
        };
        let report = coordinator.run(
            &request,
            &Cancel::default(),
            |_| {},
            |_| ConflictChoice::Cancel,
        );
        assert!(
            report
                .items
                .iter()
                .all(|i| matches!(i.state, ItemState::Complete)),
            "{report:?}"
        );
        reports.push(report);
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({"root":root,"reports":reports}))?
    );
    Ok(())
}

use super::*;

struct Fixture {
    root: PathBuf,
    coordinator: Option<Coordinator>,
}
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "fm-new-formats-{}-{}",
            std::process::id(),
            IDS.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        fs::create_dir(root.join("files")).unwrap();
        let coordinator =
            Some(Coordinator::new(vec![root.clone()], &root.join("journal.jsonl")).unwrap());
        Self { root, coordinator }
    }
    fn files(&self) -> PathBuf {
        self.root.join("files")
    }
    fn request(&self, command: FileCommand) -> FileRequest {
        FileRequest {
            schema: OPERATION_SCHEMA,
            command,
            captured: OperationIntent {
                id: IDS.fetch_add(1, Ordering::Relaxed),
                origin: CommandOrigin::Menu,
                kind: OperationKind::Copy,
                sources: vec![],
                target: platform::locate(&self.files()).unwrap(),
            },
        }
    }
    fn run(&mut self, command: FileCommand, choice: ConflictChoice) -> FileReport {
        let request = self.request(command);
        self.coordinator
            .as_mut()
            .unwrap()
            .run(&request, &Cancel::default(), |_| {}, |_| choice)
    }
    fn create(&mut self, format: NewFileFormat, name: &str, choice: ConflictChoice) -> FileReport {
        self.run(
            FileCommand::CreateFromTemplate {
                name: name.into(),
                format,
            },
            choice,
        )
    }
    fn clean_stage(&self) {
        assert!(fs::read_dir(self.files()).unwrap().all(|e| {
            !e.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".filesmate-stage-")
        }));
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        // Restore only this fixture's verified receipts, never empty the recycle bin.
        if let Some(coordinator) = &self.coordinator {
            let mut ids = std::collections::HashSet::new();
            for tx in coordinator
                .undo
                .iter()
                .chain(&coordinator.redo)
                .chain(&coordinator.preserved)
            {
                for action in tx.inverse.iter().chain(&tx.completed) {
                    if let Inverse::Restore(saved) = action {
                        assert!(saved.parent.path.starts_with(&self.root));
                        if ids.insert(saved.shell.file.id)
                            && platform::verify(&saved.parent).is_ok()
                            && manifest(&saved.shell.file, &Cancel::default())
                                .is_ok_and(|s| same_tree(&s, &saved.stamp, true))
                        {
                            let destination = saved.parent.path.join(format!(
                                "restored-test-{}",
                                IDS.fetch_add(1, Ordering::Relaxed)
                            ));
                            mutations::restore_recycled(
                                &saved.shell,
                                &destination,
                                &Cancel::default(),
                            )
                            .unwrap();
                        }
                    }
                }
            }
        }
        self.coordinator = None;
        assert_eq!(self.root.parent(), Some(std::env::temp_dir().as_path()));
        fs::remove_dir_all(&self.root).unwrap();
    }
}
fn complete(report: &FileReport) {
    assert!(!report.items.is_empty());
    assert!(
        report
            .items
            .iter()
            .all(|i| matches!(i.state, ItemState::Complete)),
        "{report:?}"
    );
}

#[test]
fn clipboard_content_is_created_without_overwriting_and_uses_normal_history() {
    let mut fixture = Fixture::new();
    let existing = fixture.files().join("New Text.txt");
    fs::write(&existing, b"original").unwrap();
    let request = fixture.request(FileCommand::Create { name: "New Text.txt".into(), directory: false });
    let payload = b"clipboard test content\r\nsecond line";
    let report = fixture.coordinator.as_mut().unwrap().run_with_content(
        &request, Some(payload), &Cancel::default(), |_| {}, |_| panic!("paste must not request replacement"),
    );
    complete(&report);
    assert!(report.items[0].undoable);
    let created = fixture.files().join("New Text (1).txt");
    assert_eq!(report.items[0].destination.as_ref().unwrap().path, created);
    assert_eq!(fs::read(&existing).unwrap(), b"original");
    assert_eq!(fs::read(&created).unwrap(), payload);
    assert!(!fs::read_to_string(fixture.root.join("journal.jsonl")).unwrap().contains("clipboard test content"));
    complete(&fixture.run(FileCommand::Undo, ConflictChoice::Cancel));
    assert!(!created.exists());
    complete(&fixture.run(FileCommand::Redo, ConflictChoice::Cancel));
    assert_eq!(fs::read(&created).unwrap(), payload);
    assert_eq!(fs::read(&existing).unwrap(), b"original");
    fixture.clean_stage();
}

#[test]
fn all_ten_formats_create_undo_redo_and_invalidate() {
    let mut f = Fixture::new();
    for format in NewFileFormat::ALL {
        let name = format.default_name();
        let path = f.files().join(&name);
        let report = f.create(format.clone(), &name, ConflictChoice::Cancel);
        complete(&report);
        assert!(report.items[0].undoable);
        assert!(report.changed.iter().any(|p| p.path == f.files()));
        assert!(report.changed.iter().any(|p| p.path == path));
        if format == NewFileFormat::Folder {
            assert!(path.is_dir());
        } else {
            let bytes = fs::read(&path).unwrap();
            assert!(!bytes.is_empty());
            assert_eq!(bytes, crate::new_file_templates::content(&format));
        }
        complete(&f.run(FileCommand::Undo, ConflictChoice::Cancel));
        assert!(!path.exists());
        complete(&f.run(FileCommand::Redo, ConflictChoice::Cancel));
        if format != NewFileFormat::Folder {
            assert_eq!(
                fs::read(&path).unwrap(),
                crate::new_file_templates::content(&format)
            );
        }
        f.clean_stage();
    }
}

#[test]
fn custom_extension_creates_an_empty_file_and_round_trips_through_undo() {
    let mut f = Fixture::new();
    let format = NewFileFormat::Custom(CustomFileExtension::parse(".yaml").unwrap());
    let path = f.files().join("config.yaml");
    complete(&f.create(format, "config.yaml", ConflictChoice::Cancel));
    assert!(path.is_file());
    assert_eq!(fs::metadata(&path).unwrap().len(), 0);
    complete(&f.run(FileCommand::Undo, ConflictChoice::Cancel));
    assert!(!path.exists());
    complete(&f.run(FileCommand::Redo, ConflictChoice::Cancel));
    assert!(path.is_file());
    assert_eq!(fs::metadata(&path).unwrap().len(), 0);
    f.clean_stage();
}

#[test]
fn name_conflicts_skip_keep_both_cancel_and_replace_with_undo() {
    let mut f = Fixture::new();
    let path = f.files().join("data.json");
    fs::write(&path, b"{\"existing\":true}\n").unwrap();
    let skipped = f.create(NewFileFormat::Json, "data.json", ConflictChoice::Skip);
    assert!(matches!(skipped.items[0].state, ItemState::Skipped));
    assert!(skipped.changed.is_empty());
    assert_eq!(skipped.undo_depth, 0);
    let both = f.create(NewFileFormat::Json, "data.json", ConflictChoice::KeepBoth);
    complete(&both);
    assert_eq!(
        both.items[0].destination.as_ref().unwrap().path,
        f.files().join("data (1).json")
    );
    let cancelled = f.create(NewFileFormat::Json, "data.json", ConflictChoice::Cancel);
    assert!(matches!(cancelled.items[0].state, ItemState::Cancelled));
    complete(&f.create(NewFileFormat::Json, "data.json", ConflictChoice::Replace));
    assert_eq!(fs::read(&path).unwrap(), b"{}\n");
    complete(&f.run(FileCommand::Undo, ConflictChoice::Cancel));
    assert_eq!(fs::read(&path).unwrap(), b"{\"existing\":true}\n");
    f.clean_stage();
}

#[test]
fn folder_conflict_uses_shared_keep_both_and_undo() {
    let mut f = Fixture::new();
    fs::create_dir(f.files().join("Folder")).unwrap();
    complete(&f.create(NewFileFormat::Folder, "Folder", ConflictChoice::KeepBoth));
    assert!(f.files().join("Folder (1)").is_dir());
    complete(&f.run(FileCommand::Undo, ConflictChoice::Cancel));
    assert!(f.files().join("Folder").is_dir());
    assert!(!f.files().join("Folder (1)").exists());
    f.clean_stage();
}

#[test]
fn invalid_names_and_disguised_extensions_do_not_create_anything() {
    let mut f = Fixture::new();
    for name in [
        "",
        "../bad.docx",
        "NUL.docx",
        "bad.doc",
        "bad.txt",
        "bad.docx.",
        "a:bad.docx",
    ] {
        let report = f.create(NewFileFormat::Word, name, ConflictChoice::Replace);
        assert!(
            matches!(report.items[0].state, ItemState::Failed(_)),
            "{name}"
        );
        assert!(report.changed.is_empty());
    }
    assert_eq!(fs::read_dir(f.files()).unwrap().count(), 0);
    complete(&f.create(NewFileFormat::Word, "Upper.DOCX", ConflictChoice::Cancel));
}

#[test]
fn cancellation_after_writing_cleans_stage_and_has_no_undo() {
    let mut f = Fixture::new();
    let request = f.request(FileCommand::CreateFromTemplate {
        name: "data.xlsx".into(),
        format: NewFileFormat::Excel,
    });
    let cancel = Cancel::default();
    let report = f.coordinator.as_mut().unwrap().run(
        &request,
        &cancel,
        |p| {
            if p.phase == "template staged" {
                cancel.cancel();
            }
        },
        |_| panic!("no conflict expected"),
    );
    assert!(matches!(report.items[0].state, ItemState::Cancelled));
    assert_eq!(report.undo_depth, 0);
    assert!(report.changed.is_empty());
    assert_eq!(fs::read_dir(f.files()).unwrap().count(), 0);
}

#[test]
fn publication_race_preserves_competing_file_and_cleans_stage() {
    let mut f = Fixture::new();
    let path = f.files().join("data.json");
    let request = f.request(FileCommand::CreateFromTemplate {
        name: "data.json".into(),
        format: NewFileFormat::Json,
    });
    let report = f.coordinator.as_mut().unwrap().run(
        &request,
        &Cancel::default(),
        |p| {
            if p.phase == "template ready" {
                fs::write(&path, b"competitor").unwrap();
            }
        },
        |_| panic!("race occurs after destination resolution"),
    );
    assert!(
        matches!(report.items[0].state, ItemState::Failed(_)),
        "{report:?}"
    );
    assert_eq!(fs::read(path).unwrap(), b"competitor");
    assert_eq!(report.undo_depth, 0);
    f.clean_stage();
}

#[test]
fn replacement_publication_failure_retains_original_undo_and_refresh() {
    let mut f = Fixture::new();
    let path = f.files().join("data.json");
    fs::write(&path, b"original").unwrap();
    let request = f.request(FileCommand::CreateFromTemplate {
        name: "data.json".into(),
        format: NewFileFormat::Json,
    });
    let report = f.coordinator.as_mut().unwrap().run(
        &request,
        &Cancel::default(),
        |p| {
            if p.phase == "template ready" {
                fs::write(&path, b"competitor").unwrap();
            }
        },
        |_| ConflictChoice::Replace,
    );
    assert!(matches!(report.items[0].state, ItemState::Failed(_)));
    assert!(report.items[0].undoable);
    assert!(report.changed.iter().any(|p| p.path == f.files()));
    assert_eq!(fs::read(&path).unwrap(), b"competitor");
    fs::remove_file(&path).unwrap(); // This test created the competing file above.
    complete(&f.run(FileCommand::Undo, ConflictChoice::Cancel));
    assert_eq!(fs::read(path).unwrap(), b"original");
    f.clean_stage();
}

#[test]
fn durable_office_history_resumes_and_rejects_replay_or_modified_undo() {
    let mut f = Fixture::new();
    let request = f.request(FileCommand::CreateFromTemplate {
        name: "slides.pptx".into(),
        format: NewFileFormat::PowerPoint,
    });
    complete(&f.coordinator.as_mut().unwrap().run(
        &request,
        &Cancel::default(),
        |_| {},
        |_| ConflictChoice::Cancel,
    ));
    f.coordinator = None;
    f.coordinator =
        Some(Coordinator::resume(vec![f.root.clone()], &f.root.join("journal.jsonl")).unwrap());
    let replay = f.coordinator.as_mut().unwrap().run(
        &request,
        &Cancel::default(),
        |_| {},
        |_| ConflictChoice::Replace,
    );
    assert!(matches!(replay.items[0].state, ItemState::Failed(_)));
    complete(&f.run(FileCommand::Undo, ConflictChoice::Cancel));
    complete(&f.run(FileCommand::Redo, ConflictChoice::Cancel));
    let path = f.files().join("slides.pptx");
    assert_eq!(
        fs::read(&path).unwrap(),
        crate::new_file_templates::content(&NewFileFormat::PowerPoint)
    );
    fs::write(&path, b"user edit").unwrap();
    assert!(matches!(
        f.run(FileCommand::Undo, ConflictChoice::Cancel).items[0].state,
        ItemState::Failed(_)
    ));
    assert_eq!(fs::read(path).unwrap(), b"user edit");
}

//! Group rename owns every source handle before moving any object.
use super::*;
struct Move {
    source: LocatedFile,
    parent: LocatedFile,
    target: PathBuf,
    stamp: Vec<Stamp>,
}
struct GroupFailure {
    error: io::Error,
    locations: Vec<LocatedFile>,
    restored: bool,
}
impl Coordinator {
    fn failed_batch(&self, request: &FileRequest, failure: io::Error) -> FileReport {
        FileReport {
            operation: request.captured.id,
            command: request.command.clone(),
            items: (0..request.captured.sources.len().max(1))
                .map(|item| ItemReceipt {
                    item,
                    source: request.captured.sources.get(item).cloned(),
                    destination: None,
                    state: if failure.kind() == io::ErrorKind::Interrupted {
                        ItemState::Cancelled
                    } else {
                        ItemState::Failed(failure.to_string())
                    },
                    source_removed: false,
                    undoable: false,
                })
                .collect(),
            undo_depth: self.undo.len(),
            changed: Vec::new(),
        }
    }
    pub(super) fn batch_rename(
        &mut self,
        request: &FileRequest,
        cancel: &Cancel,
        progress: &mut impl FnMut(OperationProgress),
    ) -> FileReport {
        let FileCommand::BatchRename { rule: _, targets } = &request.command else {
            unreachable!()
        };
        let prepared = (|| -> io::Result<Vec<Move>> {
            check(cancel)?;
            if self
                .undo
                .iter()
                .chain(&self.redo)
                .any(|tx| !tx.completed.is_empty())
            {
                return Err(error(
                    "finish the interrupted history action before a new mutation",
                ));
            }
            if self.uncertain
                || request.schema != OPERATION_SCHEMA
                || targets.len() != request.captured.sources.len()
                || targets.is_empty()
                || targets.len() > DIRECTORY_OPERATION_LIMIT
            {
                return Err(error("invalid batch capture or coordinator paused"));
            }
            if serde_json::to_vec(request).map_err(io::Error::other)?.len() > MAX_FRAME_BYTES {
                return Err(error("batch command exceeds 1MiB; no truncation"));
            }
            Ok(Vec::<Move>::new())
        })();
        // All rules, metadata and namespace checks happen inside the operation gate.
        let prepared = match prepared {
            Ok(_) => self.prepare_batch(request, cancel),
            Err(e) => Err(e),
        };
        let moves = match prepared {
            Ok(m) => m,
            Err(e) => return self.failed_batch(request, e),
        };
        if moves.is_empty() {
            return FileReport {
                operation: request.captured.id,
                command: request.command.clone(),
                items: targets
                    .iter()
                    .enumerate()
                    .map(|(item, t)| ItemReceipt {
                        item,
                        source: Some(t.source.clone()),
                        destination: Some(t.source.clone()),
                        state: ItemState::Skipped,
                        source_removed: false,
                        undoable: false,
                    })
                    .collect(),
                undo_depth: self.undo.len(),
                changed: Vec::new(),
            };
        }
        let total = moves.iter().map(|m| tree_bytes(&m.stamp)).sum::<u64>();
        let result = self.move_group(&moves, request.captured.id, cancel, progress);
        let mut report = FileReport {
            operation: request.captured.id,
            command: request.command.clone(),
            items: Vec::with_capacity(targets.len()),
            undo_depth: self.undo.len(),
            changed: Vec::new(),
        };
        match result {
            Ok(locations) => {
                let mut transaction = Transaction {
                    cross_moves: Vec::new(), authority: self.captured_authority(),
                    relocations: Vec::new(),
                    batch: true,
                    command: request.command.clone(),
                    completed: Vec::new(),
                    id: request.captured.id,
                    inverse: Vec::with_capacity(moves.len()),
                    retained: total,
                    blocked: false,
                };
                for (m, file) in moves.iter().zip(&locations) {
                    transaction.relocations.push(history::HistoryRelocation {
                        source: m.source.clone(),
                        destination: file.clone(),
                    });
                    transaction.inverse.push(Inverse::MoveBack {
                        file: file.clone(),
                        stamp: relocate_manifest(&m.stamp, file),
                        original: m.source.path.clone(),
                        parent: m.parent.clone(),
                    });
                }
                self.preserved.append(&mut self.redo);
                self.retained += total;
                self.undo.push(transaction);
                for (item, t) in targets.iter().enumerate() {
                    let moved = moves.iter().position(|m| m.source == t.source);
                    let file = moved
                        .map(|i| locations[i].clone())
                        .unwrap_or_else(|| t.source.clone());
                    if moved.is_some() {
                        report.changed.extend([t.source.clone(), file.clone()]);
                    }
                    report.items.push(ItemReceipt {
                        item,
                        source: Some(t.source.clone()),
                        destination: Some(file),
                        state: if moved.is_some() {
                            ItemState::Complete
                        } else {
                            ItemState::Skipped
                        },
                        source_removed: moved.is_some(),
                        undoable: moved.is_some(),
                    });
                }
            }
            Err(failure) => {
                for (item, t) in targets.iter().enumerate() {
                    let file = moves
                        .iter()
                        .position(|m| m.source == t.source)
                        .map(|i| failure.locations[i].clone());
                    if !failure.restored {
                        report.changed.push(t.source.clone());
                        if let Some(file) = &file {
                            report.changed.push(file.clone())
                        }
                    }
                    let state = if !failure.restored {
                        ItemState::OutcomeUnknown(failure.error.to_string())
                    } else if failure.error.kind() == io::ErrorKind::Interrupted {
                        ItemState::Cancelled
                    } else {
                        ItemState::Failed(failure.error.to_string())
                    };
                    report.items.push(ItemReceipt {
                        item,
                        source: Some(t.source.clone()),
                        destination: file,
                        state,
                        // An unknown outcome never asserts that the original was removed.
                        source_removed: false,
                        undoable: false,
                    });
                }
            }
        }
        report.undo_depth = self.undo.len();
        if self
            .log(serde_json::json!({"event":"batch_terminal","report":report}))
            .is_err()
        {
            self.uncertain = true;
            for item in &mut report.items {
                item.state =
                    ItemState::OutcomeUnknown("batch outcome log unavailable; no retry".into())
            }
        }
        report
    }
    fn prepare_batch(&mut self, request: &FileRequest, cancel: &Cancel) -> io::Result<Vec<Move>> {
        let FileCommand::BatchRename { rule, targets } = &request.command else {
            unreachable!()
        };
        let mut files = Vec::with_capacity(targets.len());
        for (source, t) in request.captured.sources.iter().zip(targets) {
            if *source != t.source || t.error.is_some() {
                return Err(error("preview source/target is invalid or altered"));
            }
            self.sample(source)?;
            let parent = source
                .path
                .parent()
                .ok_or_else(|| error("source parent missing"))?;
            if path_key(parent) != path_key(&t.parent.path) {
                return Err(error("batch captured parent location changed"));
            }
            let _parent = self.target(&t.parent)?;
            let e = platform::inspect(&source.path)?;
            files.push((source.clone(), e.is_dir));
        }
        let names = crate::batch::names(&files, rule).map_err(error)?;
        let mut destinations = std::collections::HashSet::new();
        let source_locations = request
            .captured
            .sources
            .iter()
            .map(|f| path_key(&f.path))
            .collect::<std::collections::HashSet<_>>();
        let mut moves = Vec::new();
        for (i, (t, name)) in targets.iter().zip(names).enumerate() {
            if t.name != name {
                return Err(error("preview rule no longer matches captured targets"));
            }
            validate_name(&name)?;
            check(cancel)?;
            for other in &targets[i + 1..] {
                if t.source.id == other.source.id
                    || t.source.path.starts_with(&other.source.path)
                    || other.source.path.starts_with(&t.source.path)
                {
                    return Err(error("batch duplicate/ancestor source rejected"));
                }
            }
            let target = t.parent.path.join(&name);
            if !destinations.insert(path_key(&target)) {
                return Err(error("multiple batch sources have the same target"));
            }
            if fs::symlink_metadata(&target).is_ok()
                && !source_locations.contains(&path_key(&target))
            {
                return Err(error(
                    "batch destination occupied outside captured sources; no overwrite",
                ));
            }
            if t.source.path.file_name() != Some(std::ffi::OsStr::new(&name)) {
                let stamp = manifest(&t.source, cancel)?;
                moves.push(Move {
                    source: t.source.clone(),
                    parent: t.parent.clone(),
                    target,
                    stamp,
                });
            }
        }
        let bytes = moves.iter().try_fold(0u64, |n, m| {
            n.checked_add(tree_bytes(&m.stamp))
                .ok_or_else(|| error("batch size overflow"))
        })?;
        self.budget(bytes)?;
        let transaction = Transaction {
            cross_moves: Vec::new(), authority: self.captured_authority(),
            relocations: Vec::new(),
            batch: true,
            command: request.command.clone(),
            completed: Vec::new(),
            id: request.captured.id,
            inverse: Vec::new(),
            retained: 0,
            blocked: false,
        };
        let metadata = moves.iter().try_fold(0usize, |n, m| {
            Ok::<_, io::Error>(n.saturating_add(metadata_bytes(&m.stamp)?.saturating_mul(3)))
        })?;
        self.metadata_budget(&transaction, metadata)?;
        let reserve = serde_json::to_vec(request)
            .map_err(io::Error::other)?
            .len()
            .saturating_mul(6)
            .saturating_add(metadata)
            .saturating_add(4096);
        if self
            .journal
            .metadata()?
            .len()
            .saturating_add(reserve as u64)
            > 16 * 1024 * 1024
        {
            return Err(error(
                "batch journal reservation exceeds 16MiB; no mutation",
            ));
        }
        self.log(serde_json::json!({"event":"batch_accepted","request":request}))?;
        Ok(moves)
    }
    fn group_step(
        &mut self,
        lease: &File,
        current: &mut LocatedFile,
        target: &Path,
        operation: u64,
    ) -> io::Result<()> {
        if platform::identity(lease)? != current.id {
            return Err(error("owned batch handle identity changed"));
        }
        self.log(serde_json::json!({"event":"before_batch_rename","operation":operation,"source":current,"destination":target}))?;
        let after = LocatedFile {
            id: current.id,
            path: target.to_path_buf(),
        };
        match mutations::rename_leased(lease, target) {
            Ok(()) => {
                *current = after;
                platform::verify(current)?;
                Ok(())
            }
            Err(e) => {
                if let Ok(actual) = platform::path_of_handle(lease) {
                    let same_parent = |a: &Path, b: &Path| {
                        a.parent()
                            .zip(b.parent())
                            .is_some_and(|(a, b)| path_key(a) == path_key(b))
                    };
                    if same_parent(&actual, &after.path)
                        && actual.file_name() == after.path.file_name()
                    {
                        *current = after;
                        return Err(e);
                    }
                    if same_parent(&actual, &current.path)
                        && actual.file_name() == current.path.file_name()
                    {
                        return Err(e);
                    }
                    current.path = actual;
                }
                self.uncertain = true;
                Err(error(format!(
                    "batch rename result unknown: {e}; candidate locations journaled; no retry"
                )))
            }
        }
    }
    fn move_group(
        &mut self,
        moves: &[Move],
        operation: u64,
        cancel: &Cancel,
        progress: &mut impl FnMut(OperationProgress),
    ) -> Result<Vec<LocatedFile>, GroupFailure> {
        let mut locations = moves.iter().map(|m| m.source.clone()).collect::<Vec<_>>();
        let mut handles = Vec::with_capacity(moves.len());
        let mut parents = Vec::with_capacity(moves.len());
        let prepared = (|| -> io::Result<()> {
            for m in moves {
                check(cancel)?;
                self.sample(&m.source)?;
                parents.push(self.target(&m.parent)?);
                let h = mutations::batch_lease(&m.source.path)?;
                if platform::identity(&h)? != m.source.id {
                    return Err(error("batch source replaced before mutation"));
                }
                handles.push(h);
            }
            for (m, handle) in moves.iter().zip(&handles) {
                if !same_tree(
                    &m.stamp,
                    &manifest_owned(&m.source, cancel, Some(handle))?,
                    true,
                ) {
                    return Err(error("batch source changed after preview; no mutation"));
                }
            }
            Ok(())
        })();
        if let Err(e) = prepared {
            return Err(GroupFailure {
                error: e,
                locations,
                restored: true,
            });
        }
        let result = (|| -> io::Result<()> {
            for (i, m) in moves.iter().enumerate() {
                progress(OperationProgress {
                    operation,
                    detail: Some(OperationProgressDetail::Steps { completed: i as u64, total: (moves.len() * 2) as u64, source: Some(m.source.clone()) }),
                    completed_bytes: i as u64,
                    total_bytes: (moves.len() * 2) as u64,
                    phase: "batch-stage".into(),
                });
                check(cancel)?;
                let temp = unique(&m.parent.path, "rename", operation);
                self.group_step(&handles[i], &mut locations[i], &temp, operation)?;
            }
            for (i, m) in moves.iter().enumerate() {
                progress(OperationProgress {
                    operation,
                    detail: Some(OperationProgressDetail::Steps { completed: (moves.len() + i) as u64, total: (moves.len() * 2) as u64, source: Some(m.source.clone()) }),
                    completed_bytes: (moves.len() + i) as u64,
                    total_bytes: (moves.len() * 2) as u64,
                    phase: "batch-commit".into(),
                });
                check(cancel)?;
                platform::verify(&m.parent)?;
                self.group_step(&handles[i], &mut locations[i], &m.target, operation)?;
            }
            for ((m, file), handle) in moves.iter().zip(&locations).zip(&handles) {
                if !same_tree(
                    &relocate_manifest(&m.stamp, file),
                    &manifest_owned(file, &Cancel::default(), Some(handle))?,
                    true,
                ) {
                    self.uncertain = true;
                    return Err(error(
                        "batch content changed during rename; inspect journal",
                    ));
                }
            }
            Ok(())
        })();
        match result {
            Ok(()) => Ok(locations),
            Err(e) => {
                if self.uncertain {
                    return Err(GroupFailure {
                        error: e,
                        locations,
                        restored: false,
                    });
                }
                // Finite recovery uses only confirmed own handles; never overwrites.
                let recovery = (|| -> io::Result<()> {
                    for (i, m) in moves.iter().enumerate() {
                        if locations[i].path != m.source.path {
                            let temp = unique(&m.parent.path, "rename-recovery", operation);
                            self.group_step(&handles[i], &mut locations[i], &temp, operation)?;
                        }
                    }
                    for (i, m) in moves.iter().enumerate() {
                        if locations[i].path != m.source.path {
                            self.group_step(
                                &handles[i],
                                &mut locations[i],
                                &m.source.path,
                                operation,
                            )?;
                        }
                    }
                    Ok(())
                })();
                if let Err(recovery) = recovery {
                    self.uncertain = true;
                    return Err(GroupFailure {
                        error: error(format!("{e}; recovery incomplete: {recovery}; no retry")),
                        locations,
                        restored: false,
                    });
                }
                Err(GroupFailure {
                    error: e,
                    locations,
                    restored: true,
                })
            }
        }
    }
    pub(super) fn history_batch(
        &mut self,
        direction: history::HistoryDirection,
        request: &FileRequest,
        mut transaction: Transaction,
        cancel: &Cancel,
        progress: &mut impl FnMut(OperationProgress),
    ) -> FileReport {
        let mut report = FileReport {
            operation: request.captured.id,
            command: request.command.clone(),
            items: Vec::new(),
            undo_depth: self.undo.len(),
            changed: Vec::new(),
        };
        let moves = transaction
            .inverse
            .iter()
            .map(|inverse| match inverse {
                Inverse::MoveBack {
                    file,
                    stamp,
                    original,
                    parent,
                } => Ok(Move {
                    source: file.clone(),
                    parent: parent.clone(),
                    target: original.clone(),
                    stamp: stamp.clone(),
                }),
                _ => Err(error("invalid batch inverse")),
            })
            .collect::<io::Result<Vec<_>>>();
        let result = moves.and_then(|moves| {
            if self.uncertain || transaction.blocked {
                return Err(error("batch undo blocked after unknown outcome"));
            }
            let sources = moves
                .iter()
                .map(|m| path_key(&m.source.path))
                .collect::<std::collections::HashSet<_>>();
            for m in &moves {
                if fs::symlink_metadata(&m.target).is_ok()
                    && !sources.contains(&path_key(&m.target))
                {
                    return Err(error("batch undo target occupied; no mutation"));
                }
            }
            self.log(serde_json::json!({"event":"before_batch_undo","operation":transaction.id}))?;
            match self.move_group(&moves, request.captured.id, cancel, progress) {
                Ok(locations) => {
                    for (item, (m, file)) in moves.iter().zip(locations).enumerate() {
                        report.changed.extend([m.source.clone(), file.clone()]);
                        report.items.push(ItemReceipt {
                            item,
                            source: Some(m.source.clone()),
                            destination: Some(file),
                            state: ItemState::Complete,
                            source_removed: true,
                            undoable: direction == history::HistoryDirection::Redo,
                        });
                    }
                    Ok(())
                }
                Err(failure) => {
                    if !failure.restored {
                        for file in failure.locations {
                            report.changed.push(file)
                        }
                    }
                    Err(failure.error)
                }
            }
        });
        if let Err(e) = result {
            transaction.blocked |= self.uncertain;
            report.items.push(ItemReceipt {
                item: 0,
                source: None,
                destination: None,
                state: if self.uncertain {
                    ItemState::OutcomeUnknown(e.to_string())
                } else if e.kind() == io::ErrorKind::Interrupted {
                    ItemState::Cancelled
                } else {
                    ItemState::Failed(e.to_string())
                },
                source_removed: false,
                undoable: false,
            });
            self.history_stack(direction).push(transaction)
        } else {
            self.history_relocations = transaction
                .relocations
                .iter()
                .map(|r| match direction {
                    history::HistoryDirection::Undo => history::HistoryRelocation {
                        source: r.destination.clone(),
                        destination: r.source.clone(),
                    },
                    history::HistoryDirection::Redo => r.clone(),
                })
                .collect();
            let reciprocal = transaction
                .inverse
                .iter()
                .zip(&report.items)
                .map(|(inverse, item)| {
                    let Inverse::MoveBack {
                        file,
                        stamp,
                        parent,
                        ..
                    } = inverse
                    else {
                        unreachable!()
                    };
                    let restored = item.destination.as_ref().unwrap();
                    Inverse::MoveBack {
                        file: restored.clone(),
                        stamp: relocate_manifest(stamp, restored),
                        original: file.path.clone(),
                        parent: parent.clone(),
                    }
                })
                .collect();
            transaction.inverse = reciprocal;
            self.history_stack(direction.opposite()).push(transaction)
        }
        report.undo_depth = self.undo.len();
        if self
            .log(serde_json::json!({"event":"batch_undo_terminal","report":report}))
            .is_err()
        {
            self.uncertain = true;
            for item in &mut report.items {
                item.state =
                    ItemState::OutcomeUnknown("batch undo journal unavailable; no retry".into())
            }
        }
        report
    }
}

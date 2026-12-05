//! Full membership transaction with explicitly unverified directory metadata.
use super::*;
#[cfg(windows)]
use super::snapshot_stage_row::{StageWriter, sort_key};
use crate::read_failure;
use std::time::Instant;

pub(crate) enum Progress<'a> {
    None,
    Names(&'a mut dyn FnMut(&Entry)),
    Dates {
        window: crate::date_first_page::Window,
        publish: &'a mut dyn FnMut(Vec<Entry>),
    },
}

impl Progress<'_> {
    fn name(&mut self, entry: &Entry) {
        if let Self::Names(publish) = self {
            publish(entry);
        }
    }

    #[cfg(windows)]
    fn native_entry(&mut self, entry: &Entry, key: Option<&str>) {
        if let Self::Dates { window, .. } = self {
            if let Some(key) = key {
                window.observe(entry, key);
            } else {
                window.observe(entry, &sort_key(&entry.name));
            }
        } else {
            self.name(entry);
        }
    }

    #[cfg(windows)]
    fn is_date_page(&self) -> bool {
        matches!(self, Self::Dates { .. })
    }

    #[cfg(windows)]
    fn native_complete(&mut self, cancel: &Cancel) {
        if !cancel.is_cancelled()
            && let Self::Dates { window, publish } = self
        {
            publish(window.take_rows());
        }
    }
}

pub(super) fn prepare(
    entry: Entry,
    file: PathBuf,
    cancel: &Cancel,
    allow_snapshot: bool,
) -> Result<ScanStage> {
    prepare_pooled(entry,file,cancel,allow_snapshot,None)
}
pub(crate) fn prepare_pooled(entry:Entry,file:PathBuf,cancel:&Cancel,allow_snapshot:bool,loan:Option<crate::stage_pool::Loan>)->Result<ScanStage> {
    prepare_pooled_with_progress(entry,file,cancel,allow_snapshot,loan,Progress::None)
}
pub(crate) fn prepare_pooled_with_progress(entry:Entry,file:PathBuf,cancel:&Cancel,allow_snapshot:bool,mut loan:Option<crate::stage_pool::Loan>,mut progress:Progress<'_>)->Result<ScanStage> {
    let diagnostic = fm_contracts::directory_timing::enabled();
    let prepare_started = diagnostic.then(Instant::now);
    let entry = fm_platform_windows::resolve(&entry.file, cancel)
        .map_err(|e|read_failure::native("snapshot.resolve_root",&entry.file.path,e))?;
    let root_verify_ms = prepare_started.map_or(0., |start| start.elapsed().as_secs_f64() * 1000.);
    if entry.is_link {
        let mut observed=||{};
        return prepare_scan_with_workers_progress(entry,file,cancel,1,&mut observed,&mut |entry| progress.name(entry));
    }
    #[cfg(windows)]
    {
        use fm_platform_windows::directory_snapshot::Reader;
        let enumeration_started = diagnostic.then(Instant::now);
        let fallback = |e: &std::io::Error| {
            e.kind() == std::io::ErrorKind::Unsupported
                || matches!(e.raw_os_error(), Some(1 | 50 | 87 | 120))
        };
        let mut reader = match Reader::open(&entry, cancel) {
            Ok(reader) => reader,
            Err(e) if fallback(&e) => {
                let _=read_failure::native("snapshot.open_fallback",&entry.file.path,e);
                let mut observed=||{};
                return prepare_scan_with_workers_progress(entry,file,cancel,1,&mut observed,&mut |entry| progress.name(entry));
            }
            Err(e) => return Err(read_failure::native("snapshot.open",&entry.file.path,e)),
        };
        let mut first = match reader.next() {
            Ok(row) => row,
            Err(e) if fallback(&e) => {
                let _=read_failure::native("snapshot.first_fallback",&entry.file.path,e);
                let mut observed=||{};
                return prepare_scan_with_workers_progress(entry,file,cancel,1,&mut observed,&mut |entry| progress.name(entry));
            }
            Err(e) => return Err(read_failure::native("snapshot.first",&entry.file.path,e)),
        };
        let mut enumerating_ms = enumeration_started.map_or(0., |start| start.elapsed().as_secs_f64() * 1000.);
        let _timing = fm_contracts::directory_timing::Span::new("scan", &entry.file.path);
        if diagnostic {
            fm_contracts::directory_timing::emit(
                "scan_started",
                &entry.file.path,
                serde_json::json!({"workers":1,"backend":"native_directory_records","allow_snapshot":allow_snapshot}),
            );
        }
        let lease = fm_platform_windows::directory_lease(&entry.file.path)
            .map_err(|e|read_failure::native("snapshot.directory_lease",&entry.file.path,e))?;
        if fm_platform_windows::identity(&lease)
            .map_err(|e|read_failure::native("snapshot.lease_identity",&entry.file.path,e))? != entry.file.id {
            return Err(read_failure::product("snapshot.lease_identity",&entry.file.path,"directory identity changed before stage"));
        }
        let mut stage = ScanStage {
            entry,
            file: loan.as_ref().map_or(file,|l|l.path().to_path_buf()),
            terminal: None,
            unknown: vec![],
            unknown_count: 0,
            _lease: Some(lease),
            _keep_file: loan.is_some(), _pool: None, inline:None,
            packed: None,
        };
        let mut buffered=Vec::<Entry>::new().into_iter();
        let mut prefetched_inline = false;
        // Observing a scan must not select a different storage algorithm. In
        // particular, diagnostic runs must retain the normal bounded carrier.
        if allow_snapshot&&inline_scan231::enabled(){
            if let Some(extra)=loan.as_ref().and_then(|l|l.inline_proof_bytes()){
                prefetched_inline = true;
                let collected=inline_scan231::collect(||{
                    let tick=diagnostic.then(Instant::now);
                    let result=match first.take(){Some(row)=>Ok(Some(row)),None=>reader.next().map_err(|e|read_failure::native("snapshot.next",&stage.entry.file.path,e))};
                    enumerating_ms+=tick.map_or(0.,|s|s.elapsed().as_secs_f64()*1000.);
                    result.map(|row|row.map(|r|r.into_entry())).map(|row|{
                        if let Some(entry) = row.as_ref() {
                            read_failure::scan_progress();
                            progress.native_entry(entry, None);
                        }
                        row
                    })
                },cancel,extra).map_err(|e|if cancel.is_cancelled(){read_failure::cancelled("snapshot.before_inline_ready",&stage.entry.file.path,&e)}else{e})?;
                match collected{
                    inline_scan231::Collected::Complete(rows)=>{
                        let tick=diagnostic.then(Instant::now);reader.verify_root().map_err(|e|read_failure::native("snapshot.verify_root",&stage.entry.file.path,e))?;
                        enumerating_ms+=tick.map_or(0.,|s|s.elapsed().as_secs_f64()*1000.);
                        progress.native_complete(cancel);
                        #[cfg(test)]crate::commit_test_gate::hit(&stage.entry.file.path,&stage.file,crate::commit_test_gate::Point::ProducerBeforeCommit,false);
                        if cancel.is_cancelled(){return Err(read_failure::cancelled("snapshot.before_inline_ready",&stage.entry.file.path,"directory snapshot cancelled before Ready"));}
                        let count=rows.len();let(bound,proof)=loan.take().unwrap().publish_inline(&stage.entry)?;
                        stage.inline=Some(inline_scan231::Payload::new(rows,proof)?);stage._pool=Some(bound);
                        if diagnostic {
                            fm_contracts::directory_timing::emit("scan_inline_ready", &stage.entry.file.path,
                                serde_json::json!({"entries":count,"workers":1,
                                    "backend":"native_directory_records","carrier":"bounded_memory",
                                    "root_verify_ms":root_verify_ms,"enumerating_ms":enumerating_ms,
                                    "prepare_total_ms":prepare_started.map_or(0.,|s|s.elapsed().as_secs_f64()*1000.)}));
                        }
                        return Ok(stage);
                    },
                    inline_scan231::Collected::Spill(rows)=>buffered=rows.into_iter(),
                }
            }
        }
        // Foreground opens already own a bounded stage loan and a verified
        // native root. Stream larger snapshots without building a second B-tree.
        if prefetched_inline && buffered.len() != 0 && !matches!(&progress, Progress::None)
            && let Ok(file) = loan.as_ref().unwrap().open_native_stream()
        {
            let pack_started = diagnostic.then(Instant::now);
            let mut writer = super::packed_native_scan::Writer::new(file);
            let first_page_ready = matches!(&progress, Progress::Names(_))
                && buffered.len() >= crate::date_first_page::ROWS;
            for row in buffered {
                writer.push(&row)?;
            }
            let read_error = |e| read_failure::native("snapshot.next", &stage.entry.file.path, e);
            if first_page_ready {
                while let Some((name, row)) = reader.next_fields().map_err(read_error)? {
                    read_failure::scan_progress();
                    writer.push_fields(name, row)?;
                }
            } else {
                while let Some(row) = reader.next().map_err(read_error)? {
                    let entry = row.into_entry();
                    read_failure::scan_progress();
                    progress.native_entry(&entry, None);
                    writer.push(&entry)?;
                }
            }
            reader.verify_root().map_err(|e| read_failure::native("snapshot.verify_root", &stage.entry.file.path, e))?;
            progress.native_complete(cancel);
            let rows = writer.finish()?;
            #[cfg(test)]
            crate::commit_test_gate::hit(&stage.entry.file.path, &stage.file,
                crate::commit_test_gate::Point::ProducerBeforeCommit, false);
            if cancel.is_cancelled() {
                return Err(read_failure::cancelled("snapshot.before_stream_ready", &stage.entry.file.path,
                    "directory snapshot cancelled before Ready"));
            }
            let (bound, proof) = loan.take().unwrap().publish_inline(&stage.entry)?;
            if let Some(start) = pack_started {
                fm_contracts::directory_timing::emit("scan_native_stream_ready", &stage.entry.file.path,
                    serde_json::json!({"entries": rows.count, "duration_ms": start.elapsed().as_secs_f64() * 1000.}));
            }
            stage.packed = Some(super::packed_native_scan::Stage { rows, proof });
            stage._pool = Some(bound);
            return Ok(stage);
        }
        // Let an ordinary medium-sized directory present its final first page
        // before the SQLite stage is written. The same observed rows flow into
        // the stage below. Larger directories spill into the original stream.
        let mut native_exhausted = false;
        if progress.is_date_page() && !prefetched_inline {
            const MAX_ENTRIES: usize = 4096;
            const MAX_BYTES: usize = 2 * 1024 * 1024;
            let mut prefetched = Vec::with_capacity(MAX_ENTRIES);
            prefetched.extend(buffered);
            let mut held = MAX_ENTRIES * std::mem::size_of::<Entry>()
                + prefetched.iter().map(prefetch_bytes).sum::<usize>();
            while prefetched.len() < MAX_ENTRIES && held < MAX_BYTES {
                let began = diagnostic.then(Instant::now);
                let row = match first.take() {
                    Some(row) => Some(row),
                    None => reader.next().map_err(|e| read_failure::native("snapshot.next", &stage.entry.file.path, e))?,
                };
                enumerating_ms += began.map_or(0., |start| start.elapsed().as_secs_f64() * 1000.);
                let Some(row) = row else {
                    reader.verify_root().map_err(|e| read_failure::native("snapshot.verify_root", &stage.entry.file.path, e))?;
                    progress.native_complete(cancel);
                    native_exhausted = true;
                    break;
                };
                let entry = row.into_entry();
                read_failure::scan_progress();
                progress.native_entry(&entry, None);
                held += prefetch_bytes(&entry);
                prefetched.push(entry);
            }
            buffered = prefetched.into_iter();
        }
        let setup_started = diagnostic.then(Instant::now);
        let mut writer=crate::stage_pool::Writer::open(stage.file.clone(),loan.take())?;
        let tx=writer.begin()?;
        let setup_ms = setup_started.map_or(0., |start| start.elapsed().as_secs_f64() * 1000.);
        let mut inserting_ms = 0.;
        let mut exact_metadata_ms = 0.;
        let mut count = 0usize;
        let mut inspected = 0usize;
        // Reuse bytecode across a large directory; the same private transaction
        // and cancellation boundary still cover the complete membership.
        let mut insert = StageWriter::new(&tx)?;
        loop {
            if cancel.is_cancelled() {
                return Err(read_failure::cancelled("snapshot.before_next",&stage.entry.file.path,"directory snapshot cancelled"));
            }
            let enumeration_started = diagnostic.then(Instant::now);
            let buffered_entry = buffered.next();
            let already_observed = buffered_entry.is_some();
            let entry=if let Some(entry)=buffered_entry{Some(entry)}else{match first.take(){Some(row)=>Some(row.into_entry()),None=>reader.next().map_err(|e|read_failure::native("snapshot.next",&stage.entry.file.path,e))?.map(|r|r.into_entry())}};
            enumerating_ms += enumeration_started.map_or(0., |start| start.elapsed().as_secs_f64() * 1000.);
            let Some(mut e)=entry else{break};
            if !allow_snapshot {
                let exact_started = diagnostic.then(Instant::now);
                inspected += 1;
                match fm_platform_windows::resolve(&e.file, cancel) {
                    Ok(exact) => e = exact,
                    Err(error) => {
                        e.details.verification = EntryVerification::Failed(
                            read_failure::metadata_native("snapshot.resolve_entry",&e.file.path,error))
                    }
                }
                exact_metadata_ms += exact_started.map_or(0., |start| start.elapsed().as_secs_f64() * 1000.);
            }
            if cancel.is_cancelled() {
                return Err(read_failure::cancelled("snapshot.after_resolve",&stage.entry.file.path,"directory snapshot cancelled during verification"));
            }
            read_failure::scan_progress();
            let key = sort_key(&e.name);
            if !already_observed {
                progress.native_entry(&e, Some(&key));
            }
            let insertion_started = diagnostic.then(Instant::now);
            insert.insert(&e, &key)?;
            inserting_ms += insertion_started.map_or(0., |start| start.elapsed().as_secs_f64() * 1000.);
            count += 1;
        }
        let finish_started = diagnostic.then(Instant::now);
        insert.finish()?;
        inserting_ms += finish_started.map_or(0., |start| start.elapsed().as_secs_f64() * 1000.);
        let enumeration_started = diagnostic.then(Instant::now);
        reader.verify_root().map_err(|e|read_failure::native("snapshot.verify_root",&stage.entry.file.path,e))?;
        if !native_exhausted {
            progress.native_complete(cancel);
        }
        enumerating_ms += enumeration_started.map_or(0., |start| start.elapsed().as_secs_f64() * 1000.);
        #[cfg(test)] crate::commit_test_gate::hit(&stage.entry.file.path,&stage.file,crate::commit_test_gate::Point::ProducerBeforeCommit,!tx.is_autocommit());
        if cancel.is_cancelled() {
            return Err(read_failure::cancelled("snapshot.before_commit",&stage.entry.file.path,"directory snapshot cancelled before commit"));
        }
        let commit_started = diagnostic.then(Instant::now);
        tx.commit().map_err(|e|read_failure::product("snapshot.stage_commit",&stage.file,e))?;
        let stage_commit_ms = commit_started.map_or(0., |start| start.elapsed().as_secs_f64() * 1000.);
        if diagnostic {
            fm_contracts::directory_timing::emit("scan_loop_complete", &stage.entry.file.path,
                serde_json::json!({"entries":count,"workers":1,"backend":"native_directory_records","root_verify_ms":root_verify_ms,"enumerating_ms":enumerating_ms,"stage_setup_ms":setup_ms,"inserting_ms":inserting_ms,"exact_metadata_ms":exact_metadata_ms,"stage_commit_ms":stage_commit_ms,"prepare_total_ms":prepare_started.map_or(0.,|start|start.elapsed().as_secs_f64()*1000.)}));
            fm_contracts::directory_timing::emit(
                "scan_stage_committed",
                &stage.entry.file.path,
                serde_json::json!({"entries":count,"workers":1,"metadata_inspections":inspected,"directory_calls":reader.stats.calls,"allow_snapshot":allow_snapshot}),
            );
        }
        drop(reader);
        stage._pool=writer.publish()?;
        return Ok(stage);
    }
    #[cfg(not(windows))]
    {
        let mut observed=||{};
        prepare_scan_with_workers_progress(entry,file,cancel,1,&mut observed,&mut |entry| progress.name(entry))
    }
}

#[cfg(windows)]
fn prefetch_bytes(entry: &Entry) -> usize {
    entry.name.capacity() + entry.file.path.capacity() * 4
}

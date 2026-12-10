//! Use the kernel's names-only NTFS layout for a new whole-drive snapshot.
use super::*;
use fm_platform_windows::ntfs::{LayoutName, LayoutReader, Reader};
use std::{collections::HashMap, fs::OpenOptions, os::windows::fs::OpenOptionsExt, thread};

const DIRECTORY_BATCH: usize = 4096;
const DIRECTORY_WORKERS: usize = 8;
const DIRECTORY_PATH_BUDGET: usize = 16 * 1024 * 1024;
const DIRECTORY_LAYOUT_BUDGET: usize = 96 * 1024 * 1024;

pub(in crate::native_filename_index::live) struct Build {
    pub(in crate::native_filename_index::live) entries: i64,
    pub(in crate::native_filename_index::live) changed: bool,
    pub(in crate::native_filename_index::live) skipped: u64,
    pub(in crate::native_filename_index::live) cursor: Cursor,
    pub(in crate::native_filename_index::live) pending_rescan_dirs: Vec<PathBuf>,
}

pub(super) fn try_build(db: &Connection, scope: &Scope, root: FileId, shared: &Shared,
    start: Cursor, authorized: Option<&mut LayoutReader>, mut progress: Option<&mut ScanProgress<'_>>) -> Result<Option<Build>>
{
    // This only uses an already-authorized volume handle. The ordinary index
    // remains available for standard accounts and filesystems without layout.
    let mut local;
    let reader = match authorized {
        Some(reader) => reader,
        None => match LayoutReader::open(&scope.root.root, None, || cancel(shared)) {
            Ok(reader) => { local = reader; &mut local }
            Err(error) => {
                if error.kind() == io::ErrorKind::PermissionDenied && let Some(progress) = &progress {
                    progress.build_method(LiveBuildMethod::DirectoriesVolumeAccessDenied);
                }
                return Ok(None);
            }
        },
    };
    if reader.volume != start.volume || reader.volume.serial != root.volume { return Ok(None); }
    if let Some(progress) = &progress { progress.build_method(LiveBuildMethod::NtfsVolume); }
    db.execute_batch("SAVEPOINT volume_baseline")?;
    let build = (|| -> Result<Build> {
        let mut writer = Writer::new(db, true)?;
        let scanned = write_names(scope, root, shared, DIRECTORY_LAYOUT_BUDGET,
            |parent, name, attrs, _| writer.observe(parent, name, attrs, shared, None).map(|(id, _)| id),
            |skipped| { if let Some(progress) = &mut progress { progress.visit(skipped); } },
            |directories, visit| Ok(reader.scan(
                directories,
                || cancel(shared),
                |name| {
                    super::io_budget::read(96 + name.name.encode_wide().count() * 2);
                    visit(name).map_err(io::Error::other)
                },
            )?))?;
        if let Some(progress) = &progress { progress.publish(LivePhase::Finalizing, scanned); }
        let entries = writer.finish_fresh(shared)? as i64;
        drop(writer);
        prepare_reconciliation(db)?;
        let mut repair = Writer::new(db, false)?;
        let (cursor, repaired) = journal::replay_baseline(scope, shared, start, |changes| {
            let observed = repair.apply_parent_folders(scope, shared, changes, None, root.volume)?;
            if repair.incomplete { return Err("Could not completely reconcile the volume baseline".into()); }
            Ok(observed)
        })?;
        let entries = entries.checked_add(repair.node_delta).ok_or("Invalid volume baseline count")?;
        drop(repair);
        db.execute_batch("DROP TABLE IF EXISTS live_seen;")?;
        Ok(Build {
            entries,
            changed: true,
            skipped: scanned.saturating_add(repaired),
            cursor,
            pending_rescan_dirs: Vec::new(),
        })
    })();
    match build {
        Ok(build) => {
            db.execute_batch("RELEASE volume_baseline")?;
            Ok(Some(build))
        }
        Err(_) => {
            db.execute_batch("ROLLBACK TO volume_baseline; RELEASE volume_baseline")?;
            shared.checkpoint()?;
            if let Some(progress) = &mut progress {
                progress.visited = 0;
                progress.build_method(LiveBuildMethod::Directories);
                progress.publish(LivePhase::Enumerating, 0);
            }
            Ok(None)
        }
    }
}

pub(super) fn cancel(shared: &Shared) -> io::Result<()> {
    if shared.interrupted() { Err(io::Error::new(io::ErrorKind::Interrupted, "Native index stopped")) } else { Ok(()) }
}

pub(in crate::native_filename_index::live) fn capture(
    scope: &Scope, root: FileId, shared: &Shared, start: &Cursor, limit: usize,
    append: impl FnMut(u64, &OsStr, u32, usize) -> Result<u64>, report: impl FnMut(u64, u64),
) -> Result<Option<u64>> {
    let Ok(reader) = Reader::open(&scope.root.root) else { return Ok(None); };
    if reader.volume != start.volume || reader.volume.serial != root.volume { return Ok(None); }
    capture_names(scope, root, shared, limit, append, report, |directories, visit| {
        Ok(reader.file_layout(
            |attrs| physical_directory(attrs) == directories,
            || cancel(shared),
            |name| visit(name).map_err(io::Error::other),
        )?)
    }).map(Some)
}

fn capture_names(
    scope: &Scope, root: FileId, shared: &Shared, limit: usize,
    append: impl FnMut(u64, &OsStr, u32, usize) -> Result<u64>,
    mut report: impl FnMut(u64, u64),
    read_layout: impl FnMut(bool, Visit<'_>) -> Result<()>,
) -> Result<u64> {
    // Resolve listable directory IDs first. Stream file names directly into
    // the searchable snapshot on the second pass, as the disk writer does.
    // This keeps no second full-volume copy of file names or file rows.
    let mut read = 0u64;
    let mut last_report = Instant::now();
    let skipped = write_names(scope, root, shared, limit, append, |skipped| {
        read += 1;
        if read.is_multiple_of(8192) && last_report.elapsed() >= Duration::from_millis(125) {
            report(read, skipped);
            last_report = Instant::now();
        }
    }, read_layout)?;
    report(read, skipped);
    Ok(skipped)
}

struct Parent {
    node: u64,
    exclusions: Option<PathBuf>,
}

pub(super) type Visit<'a> = &'a mut dyn FnMut(LayoutName) -> Result<()>;
type DirectoryFamilies = HashMap<u64, Vec<LayoutName>>;

fn stage_directory(families: &mut DirectoryFamilies, bytes: &mut usize, entry: LayoutName, limit: usize) -> Result<()> {
    // Charge the family map, spare capacity in the children vectors and names.
    *bytes += entry.name.capacity() + 192;
    if *bytes > limit.min(DIRECTORY_LAYOUT_BUDGET) { return Err("NTFS directory topology exceeds the scan budget".into()); }
    families.entry(entry.parent).or_default().push(entry);
    Ok(())
}

pub(super) fn write_names(scope: &Scope, root: FileId, shared: &Shared, limit: usize,
    mut append: impl FnMut(u64, &OsStr, u32, usize) -> Result<u64>, mut visited: impl FnMut(u64),
    mut visit_layout: impl FnMut(bool, Visit<'_>) -> Result<()>) -> Result<u64>
{
    let mut families = DirectoryFamilies::new();
    let mut directory_bytes = 0usize;
    visit_layout(true, &mut |entry| {
        if !index_name(&entry, root) { return Ok(()); }
        stage_directory(&mut families, &mut directory_bytes, entry, limit)
    })?;

    let directory_room = limit.saturating_sub(directory_bytes.saturating_add(DIRECTORY_PATH_BUDGET));
    let (parents, skipped) = admit_directories(scope, root, shared, families,
        |parent, name, attrs| append(parent, name, attrs, directory_room),
        &mut visited)?;
    let parent_bytes = parents.capacity() * (size_of::<(u64, Parent)>() + 1)
        + parents.values().filter_map(|parent| parent.exclusions.as_ref()).map(PathBuf::capacity).sum::<usize>();
    let file_room = limit.saturating_sub(parent_bytes);

    visit_layout(false, &mut |entry| {
        let Some(parent) = parents.get(&entry.parent) else { return Ok(()); };
        if !index_name(&entry, root) || parent.exclusions.as_ref().is_some_and(|path| scope.excluded(&path.join(&entry.name))) {
            return Ok(());
        }
        visited(skipped);
        append(parent.node, &entry.name, entry.attributes, file_room)?;
        Ok(())
    })?;
    Ok(skipped)
}

struct Family {
    parent: u64,
    path: PathBuf,
    check_exclusions: bool,
    children: std::vec::IntoIter<LayoutName>,
}

struct DirectoryCheck {
    parent: u64,
    path: PathBuf,
    check_exclusions: bool,
    entry: LayoutName,
}

fn admit_directories(
    scope: &Scope, root: FileId, shared: &Shared, mut families: DirectoryFamilies,
    mut append: impl FnMut(u64, &OsStr, u32) -> Result<u64>, mut visited: impl FnMut(u64),
) -> Result<(HashMap<u64, Parent>, u64)> {
    // Admit children only after checking the exact parent with this account.
    ensure_listable(&scope.root.root, root)?;
    let root_path = &scope.root.root;
    let check_exclusions = scope.excludes_below(root_path);
    let mut parents = HashMap::from([(root.object, Parent {
        node: ROOT_ID,
        exclusions: check_exclusions.then(|| root_path.clone()),
    })]);
    let mut cursor = Vec::new();
    let mut paths_bytes = 0usize;
    if let Some(children) = families.remove(&root.object) {
        let path = root_path.clone();
        paths_bytes += path.capacity();
        cursor.push(Family { parent: ROOT_ID, path, check_exclusions, children: children.into_iter() });
    }
    let mut skipped = 0u64;
    let mut checks = Vec::with_capacity(DIRECTORY_BATCH);
    while !cursor.is_empty() {
        shared.checkpoint()?;
        while checks.len() < DIRECTORY_BATCH {
            let Some(family) = cursor.last_mut() else { break; };
            let Some(entry) = family.children.next() else {
                paths_bytes -= family.path.capacity();
                cursor.pop();
                continue;
            };
            let path = family.path.join(&entry.name);
            if family.check_exclusions && scope.excluded(&path) { continue; }
            paths_bytes += path.capacity();
            if paths_bytes > DIRECTORY_PATH_BUDGET { return Err("NTFS directory paths exceed the scan budget".into()); }
            checks.push(DirectoryCheck {
                parent: family.parent,
                check_exclusions: family.check_exclusions && scope.excludes_below(&path),
                path, entry,
            });
        }
        let checked = check_directories(&checks, root.volume, shared);
        for (job, found) in checks.drain(..).zip(checked) {
            visited(skipped);
            let DirectoryCheck { parent, path, check_exclusions, entry } = job;
            paths_bytes -= path.capacity();
            match found {
                Ok(()) => {
                    let node = append(parent, &entry.name, entry.attributes)?;
                    if parents.insert(entry.file, Parent {
                        node, exclusions: check_exclusions.then(|| path.clone()),
                    }).is_some() {
                        return Err("Duplicate physical directory in NTFS layout".into());
                    }
                    if let Some(children) = families.remove(&entry.file) {
                        paths_bytes += path.capacity();
                        cursor.push(Family { parent: node, path, check_exclusions, children: children.into_iter() });
                    }
                }
                Err(error) if unavailable_directory(&error) => {
                    skipped += 1;
                    if error.kind() == io::ErrorKind::PermissionDenied {
                        append(parent, &entry.name, entry.attributes)?;
                    }
                }
                Err(error) => return Err(error.into()),
            }
        }
    }
    Ok((parents, skipped))
}

fn check_directories(checks: &[DirectoryCheck], volume: u64, shared: &Shared) -> Vec<io::Result<()>> {
    let workers = thread::available_parallelism().map_or(1, |n| n.get().min(DIRECTORY_WORKERS));
    let check = |job: &DirectoryCheck| {
        cancel(shared)?;
        ensure_listable(&job.path, FileId { volume, object: job.entry.file })
    };
    if checks.len() < workers * 8 { return checks.iter().map(check).collect(); }
    thread::scope(|tasks| {
        let mut pending = Vec::new();
        for chunk in checks.chunks(checks.len().div_ceil(workers)) {
            let cancel = super::super::io_budget::volume_cancel();
            pending.push(tasks.spawn(move || {
                let _volume = super::super::io_budget::with_volume_cancel(cancel);
                super::super::pacing::enter_background();
                chunk.iter().map(check).collect::<Vec<_>>()
            }));
        }
        let mut found = Vec::with_capacity(checks.len());
        for task in pending {
            found.extend(task.join().expect("NTFS directory check worker"));
        }
        found
    })
}

fn index_name(entry: &LayoutName, root: FileId) -> bool {
    // The first 16 MFT record numbers belong to the filesystem itself.
    entry.file != root.object && entry.file & 0x0000_ffff_ffff_ffff >= 16 && validate_name(&entry.name).is_ok()
}

fn ensure_listable(path: &Path, identity: FileId) -> io::Result<()> {
    let file = OpenOptions::new().access_mode(0x81).share_mode(7)
        .custom_flags(0x0220_0000).open(path)?;
    let (current, attributes) = fm_platform_windows::identity_and_attributes(&file)?;
    if current != identity || !physical_directory(attributes) {
        return Err(io::Error::new(io::ErrorKind::NotFound, "NTFS layout directory identity changed"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::super::tests::{DeniedFixtureAccess, Fixture};
    use std::collections::HashSet;

    #[test]
    fn batched_names_enter_the_live_format_without_crossing_scope_or_losing_links() {
        let fixture = Fixture::new();
        let base = fixture.root("layout").root;
        let visible = base.join("visible");
        let ignored = base.join("excluded");
        let blocked = base.join("blocked");
        fs::create_dir(&visible).unwrap();
        fs::create_dir(&ignored).unwrap();
        fs::create_dir(&blocked).unwrap();
        let first = visible.join("report-first.txt");
        let alias = base.join("report-alias.txt");
        fs::write(&first, "").unwrap();
        fs::hard_link(&first, &alias).unwrap();
        let hidden = ignored.join("report-excluded.txt");
        fs::write(&hidden, "").unwrap();
        let private = blocked.join("report-private.txt");
        fs::write(&private, "").unwrap();
        let stale = base.join("replaced");
        fs::create_dir(&stale).unwrap();
        let old_child = stale.join("report-replaced.txt");
        fs::write(&old_child, "").unwrap();

        let scope = Scope::new(LiveRoot::local(base.clone(), base.join("index"),
            vec![ignored.clone()]), &HashSet::new()).unwrap();
        let root = scope.inspect_root().unwrap();
        let parent = |path: &Path| fm_platform_windows::locate(path).unwrap().id.object;
        let name = |path: &Path, parent_id: u64, attributes| LayoutName { file: parent(path),
            parent: parent_id, attributes, name: path.file_name().unwrap().to_owned() };
        let entries = [name(&visible, root.object, DIRECTORY), name(&ignored, root.object, DIRECTORY),
            name(&blocked, root.object, DIRECTORY), name(&first, parent(&visible), 0),
            name(&alias, root.object, 0), name(&hidden, parent(&ignored), 0), name(&private, parent(&blocked), 0),
            name(&stale, root.object, DIRECTORY), name(&old_child, parent(&stale), 0)];
        assert_eq!(entries[3].file, entries[4].file);
        fs::rename(&stale, base.join("relocated")).unwrap();
        fs::create_dir(&stale).unwrap();
        let _denied = DeniedFixtureAccess::add(&fixture, &blocked, "RD");
        let shared = Shared { stop: AtomicBool::new(false), state: Mutex::new(Vec::new()), wake: Condvar::new() };
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("schema_v7.sql")).unwrap();
        let mut writer = Writer::new(&db, true).unwrap();
        let skipped = write_names(&scope, root, &shared, DIRECTORY_LAYOUT_BUDGET,
            |parent, name, attrs, _| writer.observe(parent, name, attrs, &shared, None).map(|(id, _)| id),
            |_| {}, |dirs, visit| {
            for name in entries.iter().filter(|name| physical_directory(name.attributes) == dirs) {
                visit(name.clone())?;
            }
            Ok(())
        }).unwrap();
        let emitted = writer.finish_fresh(&shared).unwrap();
        assert_eq!(emitted, 4);
        assert_eq!(skipped, 2);
        drop(writer);
        let mut names = Vec::new();
        packed::for_each_live_node(&db, || Ok(()), |_id, parent, raw, _attrs| {
            names.push((parent, std::str::from_utf8(raw)?.to_owned()));
            Ok(())
        }).unwrap();
        // Directories are sorted by name under ROOT_ID: blocked (id=2), visible (id=3).
        let visible_dir_id = {
            let mut lookup = packed::PackedLookup::new(&db).unwrap();
            lookup.find_child(ROOT_ID, b"visible", &HashSet::new()).unwrap().unwrap().0
        };
        names.sort();
        let mut expected_db = vec![
            (ROOT_ID, "visible".into()),
            (ROOT_ID, "blocked".into()),
            (visible_dir_id, "report-first.txt".into()),
            (ROOT_ID, "report-alias.txt".into()),
        ];
        expected_db.sort();
        assert_eq!(names, expected_db);

        let mut streamed = Vec::new();
        let skipped = capture_names(&scope, root, &shared, 64 * 1024 * 1024,
            |parent, name, _, _| {
                streamed.push((parent, name.to_string_lossy().into_owned()));
                Ok(ROOT_ID + streamed.len() as u64)
            }, |_, _| {}, |directories, visit| {
                for entry in entries.iter().rev().filter(|entry| physical_directory(entry.attributes) == directories) {
                    visit(entry.clone())?;
                }
                Ok(())
            }).unwrap();
        assert_eq!(skipped, 2);
        let visible_id = ROOT_ID + streamed.iter().position(|(_, name)| name == "visible").unwrap() as u64 + 1;
        let mut expected = vec![(ROOT_ID, "visible".into()), (ROOT_ID, "blocked".into()),
            (visible_id, "report-first.txt".into()), (ROOT_ID, "report-alias.txt".into())];
        streamed.sort();
        expected.sort();
        assert_eq!(streamed, expected);
    }
}

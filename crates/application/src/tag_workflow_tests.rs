use super::*;
use fm_contracts::{Cancel, Lane, Ticket, context_menu::ThirdPartyMode};
use std::{fs, time::{Duration, Instant}};

fn fixture(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("fm-tag-workflow-{label}-{}-{}", std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    fs::create_dir_all(&root).unwrap(); root
}
fn context() -> Context {
    Context { command: commands::Context { owner: 7, ticket: Ticket { session: 11, lane: Lane::Directory, generation: 3 },
        view_revision: 4, selection_epoch: 5 }, query_generation: 6 }
}
fn menu_context(ctx: Context, count: usize) -> menu::Context {
    menu::Context { binding: menu::Binding { owner: ctx.command.owner, ticket: ctx.command.ticket,
        revision: ctx.command.view_revision, query_generation: ctx.query_generation,
        selection_epoch: ctx.command.selection_epoch, menu_generation: 8 }, selected: count,
        selected_directories: 0, selected_unavailable: false, selection_pending: false,
        destination_ready: true, clipboard_available: false, mutation_blocked: false }
}
fn model(c: menu::Context) -> menu::MenuModel {
    menu::MenuModel::new(c, ThirdPartyMode::MoreOptions, menu::ShellBridge::default(), menu::ShellShape::NotQueried).with_tag_editor()
}
fn settle(c: &mut Controller, ctx: Context) -> Result<(), String> {
    let until = Instant::now() + Duration::from_secs(8);
    while c.busy() {
        c.poll(Some(ctx))?;
        assert!(Instant::now() < until, "tag workflow timeout");
        std::thread::sleep(Duration::from_millis(2));
    }
    Ok(())
}
fn start(root: &std::path::Path) -> (Controller, Context) {
    let mut c = Controller::start(root.to_owned()).unwrap(); let ctx = context();
    c.bind(Some(ctx)).unwrap(); c.refresh().unwrap(); settle(&mut c, ctx).unwrap(); (c, ctx)
}
fn create(c: &mut Controller, ctx: Context, name: &str) -> i64 {
    c.edit_catalog(commands::Command::Create { name: name.into(), color: 0x1080a0 }).unwrap();
    settle(c, ctx).unwrap(); c.catalog().unwrap().tags.iter().find(|t| t.name == name).unwrap().id
}
fn file(root: &std::path::Path, name: &str) -> LocatedFile {
    let path = root.join(name); fs::write(&path, b"owned tag workflow fixture").unwrap();
    fm_platform_windows::inspect(&path).unwrap().file
}
fn capture(c: &mut Controller, ctx: Context, files: Vec<LocatedFile>) {
    let current = menu_context(ctx, files.len());
    c.capture_selection(&model(current), current, files).unwrap(); settle(c, ctx).unwrap();
}
fn search(c: &mut Controller, ctx: Context, tag: i64, text: &str, after: Option<tag_search::Cursor>, limit: usize) -> tag_search::Page {
    c.search(tag_search::Request { scope: metadata::Scope::Tag(tag), text: text.into(), after, limit }).unwrap();
    settle(c, ctx).unwrap(); c.results().unwrap().clone()
}

#[test]
fn tag_workflow_type_search_unions_files_by_color_and_binds_cursor_to_scope() {
    let root = fixture("groups");
    let profile = root.join("profile");
    let common = file(&root, "shared.txt");
    let blue_only = file(&root, "blue.txt");
    let uncategorized = file(&root, "other.txt");
    let (mut c, ctx) = start(&profile);
    let work = c.catalog().unwrap().types.iter().find(|item| item.name == "工作").unwrap().id;
    let mut ids = Vec::new();
    for (name, color, type_id) in [("review", 0xe95750, Some(work)), ("archive", 0x4b89d5, Some(work)), ("other", 0xe95750, None)] {
        c.edit_catalog(commands::Command::SaveDefinition { id: None, name: name.to_owned(), color, type_id }).unwrap();
        settle(&mut c, ctx).unwrap();
        ids.push(c.catalog().unwrap().tags.iter().find(|tag| tag.name == name).unwrap().id);
    }
    for (file, tags) in [(common.clone(), vec![ids[0], ids[1]]), (blue_only.clone(), vec![ids[1]]), (uncategorized.clone(), vec![ids[2]])] {
        capture(&mut c, ctx, vec![file]);
        c.assign(tags, metadata::Assignment::Add).unwrap();
        settle(&mut c, ctx).unwrap();
    }
    let all = metadata::Scope::Type { id: Some(work), color: None };
    let red = metadata::Scope::Type { id: Some(work), color: Some(0xe95750) };
    let first = |scope, after, limit| tag_search::Request { scope, text: String::new(), after, limit };
    c.search(first(all, None, 1)).unwrap();
    settle(&mut c, ctx).unwrap();
    let page = c.results().unwrap().clone();
    assert_eq!(page.entries.len(), 1);
    assert!(page.next.is_some());
    c.search(first(all, page.next.clone(), 1)).unwrap();
    settle(&mut c, ctx).unwrap();
    let last = c.results().unwrap();
    assert_eq!(last.entries.len(), 1);
    assert!(last.next.is_none());
    let actual = [page.entries[0].file.id, last.entries[0].file.id];
    assert!(actual.contains(&common.id) && actual.contains(&blue_only.id));

    c.search(first(red, None, 8)).unwrap();
    settle(&mut c, ctx).unwrap();
    let red_files = &c.results().unwrap().entries;
    assert_eq!(red_files.len(), 1);
    assert_eq!(red_files[0].file.id, common.id);
    c.search(first(red, page.next, 8)).unwrap();
    assert!(settle(&mut c, ctx).unwrap_err().contains("mismatched tag search cursor"));
}

#[test]
fn tag_workflow_user_assignment_preempts_only_readonly_revision_probe() {
    let root = fixture("probe-preemption"); let profile = root.join("profile");
    let f = file(&root, "click.txt"); let (mut c, ctx) = start(&profile);
    let tag = create(&mut c, ctx, "Click"); capture(&mut c, ctx, vec![f]);
    c.check_revision().unwrap(); assert!(c.busy()); assert!(!c.blocking());
    c.assign(vec![tag], metadata::Assignment::Add).unwrap(); assert!(c.blocking());
    assert!(c.assign(vec![tag], metadata::Assignment::Remove).is_err());
    settle(&mut c, ctx).unwrap(); assert_eq!(c.selection().unwrap().assigned_count(tag), 1);
    c.check_revision().unwrap();
    c.assign(vec![tag], metadata::Assignment::Remove).unwrap(); settle(&mut c, ctx).unwrap();
    assert_eq!(c.selection().unwrap().assigned_count(tag), 0);
}

#[test]
fn tag_workflow_revision_probe_synchronizes_windows_and_preserves_current_projection() {
    let root = fixture("revision-probe"); let profile = root.join("profile");
    let f = file(&root, "shared.txt");
    let (mut first, ctx) = start(&profile); let tag = create(&mut first, ctx, "Shared");
    let (mut second, other) = start(&profile);
    capture(&mut second, other, vec![f.clone()]);
    second.check_revision().unwrap(); settle(&mut second, other).unwrap();
    assert_eq!(second.selection().unwrap().assigned_count(tag), 0);
    capture(&mut first, ctx, vec![f]);
    first.assign(vec![tag], metadata::Assignment::Add).unwrap(); settle(&mut first, ctx).unwrap();
    second.check_revision().unwrap(); settle(&mut second, other).unwrap();
    assert_eq!(second.selection().unwrap().assigned_count(tag), 1);
    assert_eq!(second.catalog().unwrap().revision, first.catalog().unwrap().revision);
    let page = search(&mut second, other, tag, "", None, 8);
    second.check_revision().unwrap(); settle(&mut second, other).unwrap();
    assert_eq!(second.results().unwrap().entries, page.entries);
}

#[test]
fn tag_workflow_command_to_persistence_selection_search_and_reopen() {
    let root = fixture("roundtrip"); let profile = root.join("profile");
    let first = file(&root, "Report.TXT"); let second = file(&root, "notes.txt");
    let (mut c, ctx) = start(&profile); assert!(c.catalog().unwrap().tags.is_empty());
    let tag = create(&mut c, ctx, "Review"); let other = create(&mut c, ctx, "Later");
    capture(&mut c, ctx, vec![first.clone()]);
    c.assign(vec![tag], metadata::Assignment::Add).unwrap(); settle(&mut c, ctx).unwrap();
    capture(&mut c, ctx, vec![first.clone(), second.clone()]);
    assert_eq!(c.selection().unwrap().assigned_count(tag), 1);
    c.assign(vec![tag, other], metadata::Assignment::Add).unwrap(); settle(&mut c, ctx).unwrap();
    assert_eq!(c.selection().unwrap().assigned_count(tag), 2);
    let page = search(&mut c, ctx, tag, "REPORT", None, 8);
    assert_eq!(page.entries.len(), 1); assert_eq!(page.entries[0].file, first);
    assert!(page.entries[0].details.verification.verified()); assert!(page.unavailable.is_empty());
    c.assign(vec![other], metadata::Assignment::Remove).unwrap(); settle(&mut c, ctx).unwrap();
    assert_eq!(c.selection().unwrap().assigned_count(other), 0);
    assert_eq!(c.selection().unwrap().assigned_count(tag), 2);
    let revision = c.catalog().unwrap().revision; drop(c);
    let (mut reopened, ctx) = start(&profile); assert_eq!(reopened.catalog().unwrap().revision, revision);
    let page = search(&mut reopened, ctx, tag, "", None, 8); assert_eq!(page.entries.len(), 2);
    assert_eq!(fs::read(&first.path).unwrap(), b"owned tag workflow fixture");
    assert!(!profile.join("metadata.db").exists()); assert!(profile.join("metadata-v1/tags.sqlite3").exists());
}

#[test]
fn tag_workflow_menu_opt_in_and_stale_captured_selection_are_enforced() {
    let root = fixture("admission"); let f = file(&root, "file.txt"); let (mut c, ctx) = start(&root.join("profile"));
    let current = menu_context(ctx, 1);
    let disconnected = menu::MenuModel::new(current, ThirdPartyMode::MoreOptions, menu::ShellBridge::default(), menu::ShellShape::NotQueried);
    assert_eq!(disconnected.admit(MenuCommand::Tags, current, menu::ShellBridge::default(), true), Err(menu::Disabled::ModuleNotConnected));
    assert!(c.capture_selection(&disconnected, current, vec![f.clone()]).is_err());
    let connected = model(current);
    assert_eq!(connected.admit(MenuCommand::Tags, current, menu::ShellBridge::default(), false), Err(menu::Disabled::HostRejected));
    for field in 0..8 {
        let mut stale = current;
        match field { 0 => stale.binding.owner += 1, 1 => stale.binding.ticket.session += 1,
            2 => stale.binding.ticket.generation += 1, 3 => stale.binding.revision += 1,
            4 => stale.binding.selection_epoch += 1, 5 => stale.binding.menu_generation += 1,
            6 => stale.binding.query_generation += 1, _ => stale.binding.ticket.lane = Lane::Query }
        assert!(c.capture_selection(&connected, stale, vec![f.clone()]).is_err());
    }
    for state in 0..3 {
        let mut unavailable = current;
        match state { 0 => unavailable.selection_pending = true, 1 => unavailable.selected_unavailable = true, _ => unavailable.selected = 0 }
        assert!(c.capture_selection(&model(unavailable), unavailable, vec![f.clone()]).is_err());
    }
    let two = menu_context(ctx, 2);
    assert!(c.capture_selection(&model(two), two, vec![f.clone(), f.clone()]).is_err());
    assert!(!c.busy()); assert!(c.selection().is_none());
}

#[test]
fn tag_workflow_replaced_path_is_unavailable_and_never_retagged() {
    let root = fixture("replace"); let original = file(&root, "original.txt");
    let (mut c, ctx) = start(&root.join("profile")); let tag = create(&mut c, ctx, "Keep");
    capture(&mut c, ctx, vec![original.clone()]); c.assign(vec![tag], metadata::Assignment::Add).unwrap(); settle(&mut c, ctx).unwrap();
    let renamed_path = root.join("renamed.txt"); fs::rename(&original.path, &renamed_path).unwrap();
    let renamed = fm_platform_windows::inspect(&renamed_path).unwrap().file;
    let replacement = file(&root, "original.txt"); assert_ne!(replacement.id, original.id);
    let page = search(&mut c, ctx, tag, "", None, 8);
    assert!(page.entries.is_empty()); assert_eq!(page.unavailable.len(), 1); assert_eq!(page.unavailable[0].file.id, original.id);
    c.assign(vec![], metadata::Assignment::Replace).unwrap(); assert!(settle(&mut c, ctx).is_err());
    assert!(c.error().is_some()); assert!(c.selection().is_none()); assert!(c.catalog().is_none());
    c.refresh().unwrap(); settle(&mut c, ctx).unwrap();
    c.observe_locations(vec![renamed.clone()]).unwrap(); settle(&mut c, ctx).unwrap();
    let page = search(&mut c, ctx, tag, "renamed", None, 8); assert_eq!(page.entries[0].file, renamed);
    let store = metadata::Store::open(&root.join("profile")).unwrap();
    assert!(store.tags_for(replacement.id).unwrap().is_empty()); assert_eq!(store.tags_for(original.id).unwrap()[0].id, tag);
    assert_eq!(fs::read(&renamed_path).unwrap(), b"owned tag workflow fixture");
    assert_eq!(fs::read(&replacement.path).unwrap(), b"owned tag workflow fixture");
}

#[test]
fn tag_workflow_search_cursor_scans_empty_match_pages_and_rejects_changed_query() {
    let root = fixture("pages"); let files = (0..4).map(|i| file(&root, &format!("{i}.txt"))).collect::<Vec<_>>();
    let (mut c, ctx) = start(&root.join("profile")); let tag = create(&mut c, ctx, "Page");
    capture(&mut c, ctx, files); c.assign(vec![tag], metadata::Assignment::Add).unwrap(); settle(&mut c, ctx).unwrap();
    let first = search(&mut c, ctx, tag, "absent", None, 1); assert!(first.entries.is_empty()); assert!(first.next.is_some());
    let mut examined = first.examined; let mut after = first.next.clone();
    while after.is_some() { let page = search(&mut c, ctx, tag, "absent", after, 1); examined += page.examined; after = page.next; }
    assert_eq!(examined, 4);
    c.search(tag_search::Request { scope: metadata::Scope::Tag(tag), text: "other".into(), after: first.next.clone(), limit: 1 }).unwrap();
    assert!(settle(&mut c, ctx).unwrap_err().contains("cursor"));
    c.refresh().unwrap(); settle(&mut c, ctx).unwrap(); create(&mut c, ctx, "New revision");
    c.search(tag_search::Request { scope: metadata::Scope::Tag(tag), text: "absent".into(), after: first.next, limit: 1 }).unwrap();
    assert!(settle(&mut c, ctx).unwrap_err().contains("cursor"));
}

#[test]
fn tag_workflow_conflicting_window_requires_refresh_and_context_change_discards_projection() {
    let root = fixture("contexts"); let profile = root.join("profile"); let f = file(&root, "file.txt");
    let (mut a, ctx) = start(&profile); let (mut b, _) = start(&profile);
    let tag = create(&mut a, ctx, "First");
    b.edit_catalog(commands::Command::Create { name: "Stale write".into(), color: 0 }).unwrap();
    assert!(settle(&mut b, ctx).is_err()); assert!(b.error().is_some()); assert!(b.catalog().is_none());
    b.refresh().unwrap(); settle(&mut b, ctx).unwrap(); assert_eq!(b.catalog().unwrap().tags.len(), 1);
    capture(&mut b, ctx, vec![f]); b.assign(vec![tag], metadata::Assignment::Add).unwrap(); settle(&mut b, ctx).unwrap();
    b.refresh().unwrap(); let mut changed = ctx; changed.query_generation += 1;
    b.bind(Some(changed)).unwrap(); assert!(!b.busy()); assert!(b.selection().is_none()); assert!(b.catalog().is_none());
    assert!(b.assign(vec![tag], metadata::Assignment::Add).is_err());
    b.refresh().unwrap(); settle(&mut b, changed).unwrap(); assert!(b.selection().is_none());
}

#[test]
fn tag_workflow_query_limits_and_cancel_do_not_probe_or_reset_data() {
    let root = fixture("bounds"); let (mut c, ctx) = start(&root.join("profile")); let tag = create(&mut c, ctx, "Bounded");
    for request in [
        tag_search::Request { scope: metadata::Scope::Tag(tag), text: "".into(), after: None, limit: 0 },
        tag_search::Request { scope: metadata::Scope::Tag(tag), text: "".into(), after: None, limit: metadata::PAGE_LIMIT + 1 },
        tag_search::Request { scope: metadata::Scope::Tag(tag), text: "x".repeat(257), after: None, limit: 1 },
        tag_search::Request { scope: metadata::Scope::Tag(tag), text: "invalid\n".into(), after: None, limit: 1 },
    ] { assert!(c.search(request).is_err()); assert!(!c.busy()); }
    let store = metadata::Store::open(&root.join("profile")).unwrap(); let before = store.revision().unwrap();
    let cancel = Cancel::default(); cancel.cancel();
    assert!(tag_search::search(&store, tag_search::Request { scope: metadata::Scope::Tag(tag), text: "".into(), after: None, limit: 1 }, before, &cancel).is_err());
    assert_eq!(store.revision().unwrap(), before); assert_eq!(store.snapshot().unwrap().tags.len(), 1);
}


#[test]
fn tag_workflow_rows_roundtrip_definition_assignment_remove_and_reopen() {
    let root=fixture("row-labels"); let profile=root.join("profile");
    let a=file(&root,"a.txt"); let b=file(&root,"b.txt");
    let (mut c,ctx)=start(&profile); let tag=create(&mut c,ctx,"Review");
    capture(&mut c,ctx,vec![a.clone()]);
    c.assign(vec![tag],metadata::Assignment::Add).unwrap(); settle(&mut c,ctx).unwrap();
    c.project_rows(vec![a.id,b.id]).unwrap(); settle(&mut c,ctx).unwrap();
    let rows=c.rows().unwrap(); assert_eq!(rows.items[0].1[0].name,"Review");
    assert_eq!(rows.items[0].0,a.id); assert!(rows.items[1].1.is_empty());
    assert_eq!(c.selection().unwrap().files,vec![a.clone()]); // read is not capture authority
    c.edit_catalog(commands::Command::Update{id:tag,name:"Renamed".into(),color:9}).unwrap();
    settle(&mut c,ctx).unwrap(); assert!(c.rows().is_none());
    c.project_rows(vec![a.id]).unwrap(); settle(&mut c,ctx).unwrap();
    assert_eq!(c.rows().unwrap().items[0].1[0].name,"Renamed");
    let revision=c.catalog().unwrap().revision; drop(c);
    let (mut reopened,ctx)=start(&profile); assert_eq!(reopened.catalog().unwrap().revision,revision);
    reopened.project_rows(vec![a.id,b.id]).unwrap(); settle(&mut reopened,ctx).unwrap();
    assert_eq!(reopened.rows().unwrap().items[0].1[0].name,"Renamed");
    assert!(reopened.selection().is_none());
    assert!(reopened.assign(vec![tag],metadata::Assignment::Remove).is_err());
    capture(&mut reopened,ctx,vec![a.clone()]);
    reopened.assign(vec![tag],metadata::Assignment::Remove).unwrap(); settle(&mut reopened,ctx).unwrap();
    reopened.project_rows(vec![a.id]).unwrap(); settle(&mut reopened,ctx).unwrap();
    assert!(reopened.rows().unwrap().items[0].1.is_empty());
}

#[test]
fn tag_workflow_rows_external_revision_and_owner_change_drop_stale_values() {
    let root=fixture("row-window"); let profile=root.join("profile"); let f=file(&root,"same.txt");
    let (mut writer,ctx)=start(&profile); let tag=create(&mut writer,ctx,"External");
    let (mut reader,other)=start(&profile);
    reader.project_rows(vec![f.id]).unwrap(); settle(&mut reader,other).unwrap();
    assert!(reader.rows().unwrap().items[0].1.is_empty());
    capture(&mut writer,ctx,vec![f.clone()]);
    writer.assign(vec![tag],metadata::Assignment::Add).unwrap(); settle(&mut writer,ctx).unwrap();
    reader.check_revision().unwrap(); settle(&mut reader,other).unwrap(); assert!(reader.rows().is_none());
    reader.project_rows(vec![f.id]).unwrap(); settle(&mut reader,other).unwrap();
    assert_eq!(reader.rows().unwrap().items[0].1[0].id,tag);
    reader.project_rows(vec![f.id]).unwrap();
    let mut changed=other; changed.query_generation+=1; reader.bind(Some(changed)).unwrap();
    assert!(!reader.busy()); assert!(reader.rows().is_none()); assert!(reader.selection().is_none());
    assert!(!reader.poll(Some(changed)).unwrap());
}

#[test]
fn tag_workflow_rows_are_bounded_exact_and_do_not_inherit_replaced_path() {
    let root=fixture("row-admission"); let profile=root.join("profile"); let old=file(&root,"original.txt");
    let (mut c,ctx)=start(&profile); let tag=create(&mut c,ctx,"Old identity");
    capture(&mut c,ctx,vec![old.clone()]); c.assign(vec![tag],metadata::Assignment::Add).unwrap(); settle(&mut c,ctx).unwrap();
    fs::rename(&old.path,root.join("retained.txt")).unwrap(); let replacement=file(&root,"original.txt");
    assert_ne!(old.id,replacement.id);
    c.project_rows(vec![old.id,replacement.id]).unwrap(); settle(&mut c,ctx).unwrap();
    assert_eq!(c.rows().unwrap().items[0].1[0].id,tag); assert!(c.rows().unwrap().items[1].1.is_empty());
    for ids in [vec![],vec![old.id,old.id],(0..metadata::FILE_BATCH_LIMIT+1).map(|n|FileId{volume:7,object:n as u64}).collect()] {
        assert!(c.project_rows(ids).is_err()); assert!(!c.busy());
    }
    let revision=c.catalog().unwrap().revision;
    c.row_ids=vec![old.id];
    assert!(c.accept(Kind::Rows,commands::Reply::Tags{revision,items:vec![(replacement.id,vec![])]}).is_err());
    c.accept(Kind::Rows,commands::Reply::Tags{revision:revision+1,items:vec![(old.id,vec![])]}).unwrap();
    assert!(c.busy()); assert!(c.rows().is_none()); settle(&mut c,ctx).unwrap();
}

#[test]
fn tag_workflow_user_assignment_preempts_readonly_row_projection() {
    let root=fixture("row-preemption"); let f=file(&root,"file.txt"); let (mut c,ctx)=start(&root.join("profile"));
    let tag=create(&mut c,ctx,"Click"); capture(&mut c,ctx,vec![f.clone()]);
    c.project_rows(vec![f.id]).unwrap(); assert!(c.busy()); assert!(!c.blocking());
    c.assign(vec![tag],metadata::Assignment::Add).unwrap(); assert!(c.blocking());
    assert!(c.project_rows(vec![f.id]).is_err());
    settle(&mut c,ctx).unwrap(); assert_eq!(c.selection().unwrap().assigned_count(tag),1);
    assert!(c.rows().is_none());
    c.project_rows(vec![f.id]).unwrap(); settle(&mut c,ctx).unwrap();
    assert_eq!(c.rows().unwrap().items[0].1[0].id,tag);
}

#[test]
fn tag_workflow_rows_normal_cross_window_drift_refreshes_without_sticky_error() {
    let root=fixture("row-drift"); let profile=root.join("profile"); let f=file(&root,"file.txt");
    let (mut writer,ctx)=start(&profile); let tag=create(&mut writer,ctx,"Before");
    capture(&mut writer,ctx,vec![f.clone()]);
    writer.assign(vec![tag],metadata::Assignment::Add).unwrap(); settle(&mut writer,ctx).unwrap();
    let (mut reader,other)=start(&profile); let old=reader.catalog().unwrap().revision;
    writer.edit_catalog(commands::Command::Update{id:tag,name:"After".into(),color:4}).unwrap(); settle(&mut writer,ctx).unwrap();
    assert!(writer.catalog().unwrap().revision>old);
    // No revision probe first: real TagsFor returns the new version to old catalog.
    reader.project_rows(vec![f.id]).unwrap(); settle(&mut reader,other).unwrap();
    assert!(reader.error().is_none()); assert!(reader.rows().is_none());
    assert_eq!(reader.catalog().unwrap().revision,writer.catalog().unwrap().revision);
    reader.project_rows(vec![f.id]).unwrap(); settle(&mut reader,other).unwrap();
    assert_eq!(reader.rows().unwrap().items[0].1[0].name,"After");
    // Deterministic protocol seam for a revision change during the bounded read;
    // this is not an injected storage I/O error and must not relabel such errors.
    reader.accept(Kind::Rows,commands::Reply::TagsChanged{revision:reader.catalog().unwrap().revision}).unwrap();
    assert!(reader.rows().is_none()); settle(&mut reader,other).unwrap(); assert!(reader.error().is_none());
    reader.fail("real backend I/O".into()).unwrap_err();
    assert_eq!(reader.error(),Some("real backend I/O")); assert!(reader.catalog().is_none());
}

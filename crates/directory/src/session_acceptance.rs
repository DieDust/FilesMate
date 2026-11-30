use crate::service::{Client, Command};
use fm_contracts::*;
use std::{
    path::PathBuf,
    sync::mpsc,
    time::{Duration, Instant},
};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "fm-m11-directory-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(root.join("root/nested")).unwrap();
        std::fs::create_dir_all(root.join("warmup")).unwrap();
        std::fs::write(root.join("root/a.txt"), b"original a").unwrap();
        std::fs::write(root.join("root/nested/b.txt"), b"original b").unwrap();
        for i in 0..9 {
            std::fs::write(root.join(format!("warmup/warm-{i}")), b"warmup").unwrap();
        }
        Self(root)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let root = self.0.canonicalize().unwrap();
        let temp = std::env::temp_dir().canonicalize().unwrap();
        assert!(
            root.starts_with(temp)
                && root
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("fm-m11-directory-")
        );
        let _ = std::fs::remove_dir_all(root);
    }
}
fn wait(
    rx: &mpsc::Receiver<DirectoryUpdate>,
    test: impl Fn(&DirectoryUpdate) -> bool,
) -> DirectoryUpdate {
    let end = Instant::now() + Duration::from_secs(12);
    while Instant::now() < end {
        if let Ok(v) = rx.recv_timeout(Duration::from_millis(100)) {
            if test(&v) {
                return v;
            }
        }
    }
    panic!("persistent directory response deadline");
}
fn open(
    client: &Client,
    path: PathBuf,
    session: u64,
    reply: mpsc::SyncSender<DirectoryUpdate>,
    rx: &mpsc::Receiver<DirectoryUpdate>,
) -> ViewSummary {
    let ticket = Ticket {
        session,
        lane: Lane::Directory,
        generation: 1,
    };
    client
        .send(Command::Open {
            ticket,
            path,
            expected: None,
            cancel: Cancel::default(),
            reply,
        })
        .unwrap();
    let DirectoryUpdate::View(v) = wait(
        rx,
        |x| matches!(x,DirectoryUpdate::View(v)if v.ticket==ticket&&matches!(v.state,LoadState::Complete|LoadState::Empty)),
    ) else {
        panic!()
    };
    v
}
fn page(
    client: &Client,
    v: &ViewSummary,
    rx: &mpsc::Receiver<DirectoryUpdate>,
) -> Vec<DirectoryRow> {
    client
        .send(Command::Page {
            ticket: v.ticket,
            revision: v.revision,
            start: 0,
        })
        .unwrap();
    let DirectoryUpdate::Page { rows, .. } = wait(
        rx,
        |x| matches!(x,DirectoryUpdate::Page{ticket,..}if *ticket==v.ticket),
    ) else {
        panic!()
    };
    rows
}

#[test]
fn session_restart_maps_multi_selection_expansion_and_anchor_to_new_row_ids() {
    let f = Fixture::new();
    let (reply, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
    let first = Client::start(f.0.join("cache-a")).unwrap();
    let mut view = open(&first, f.0.join("root"), 11, reply.clone(), &rx);
    let nested = page(&first, &view, &rx)
        .into_iter()
        .find(|r| r.entry.name == "nested")
        .unwrap();
    first
        .send(Command::Expand {
            ticket: view.ticket,
            row: nested.id,
            how: Expansion::One,
            cancel: Cancel::default(),
        })
        .unwrap();
    let DirectoryUpdate::View(v) = wait(
        &rx,
        |x| matches!(x,DirectoryUpdate::View(v)if v.rows==3&&matches!(v.state,LoadState::Complete)),
    ) else {
        panic!()
    };
    view = v;
    let rows = page(&first, &view, &rx);
    let a = rows.iter().find(|r| r.entry.name == "a.txt").unwrap();
    let b = rows.iter().find(|r| r.entry.name == "b.txt").unwrap();
    let old_b = b.id;
    let b_file = b.entry.file.clone();
    let a_file = a.entry.file.clone();
    first
        .send(Command::Select {
            ticket: view.ticket,
            revision: view.revision,
            selection: SelectionCommand::One {
                row: a.id,
                toggle: false,
            },
            primary: Some(a.id),
        })
        .unwrap();
    let DirectoryUpdate::View(v) = wait(
        &rx,
        |x| matches!(x,DirectoryUpdate::View(v)if v.selected==1),
    ) else {
        panic!()
    };
    view = v;
    first
        .send(Command::Select {
            ticket: view.ticket,
            revision: view.revision,
            selection: SelectionCommand::One {
                row: b.id,
                toggle: true,
            },
            primary: Some(b.id),
        })
        .unwrap();
    let DirectoryUpdate::View(v) = wait(
        &rx,
        |x| matches!(x,DirectoryUpdate::View(v)if v.selected==2),
    ) else {
        panic!()
    };
    view = v;
    first
        .send(Command::Anchor {
            ticket: view.ticket,
            row: Some(b.id),
            index: 1,
        })
        .unwrap();
    first
        .send(Command::CaptureMemory {
            ticket: view.ticket,
            revision: Some(view.revision),
            request: 80,
            fractional_ratio: 0.25,
            reply: reply.clone(),
        })
        .unwrap();
    let DirectoryUpdate::MemoryCaptured {
        result: Ok(memory), ..
    } = wait(&rx, |x| {
        matches!(x, DirectoryUpdate::MemoryCaptured { request: 80, .. })
    })
    else {
        panic!()
    };
    assert_eq!(memory.selected.len(), 2);
    assert!(memory.selected.contains(&a_file) && memory.selected.contains(&b_file));
    first.send(Command::Close(11)).unwrap();
    drop(first);
    let second = Client::start(f.0.join("cache-b")).unwrap();
    let warm = open(&second, f.0.join("warmup"), 20, reply.clone(), &rx);
    assert_eq!(warm.rows, 9);
    second.send(Command::Close(20)).unwrap();
    let fresh = open(&second, f.0.join("root"), 21, reply.clone(), &rx);
    second
        .send(Command::RestoreMemory {
            ticket: fresh.ticket,
            request: 81,
            memory,
        })
        .unwrap();
    let DirectoryUpdate::MemoryRestored {
        result: Ok(summary),
        ..
    } = wait(&rx, |x| {
        matches!(x, DirectoryUpdate::MemoryRestored { request: 81, .. })
    })
    else {
        panic!()
    };
    assert_eq!((summary.selected, summary.wanted_selected), (2, 2));
    let DirectoryUpdate::View(restored) = wait(
        &rx,
        |x| matches!(x,DirectoryUpdate::View(v)if v.ticket==fresh.ticket&&v.selected==2&&v.rows==3),
    ) else {
        panic!()
    };
    assert_eq!(restored.primary.as_ref().unwrap().1.file, b_file);
    assert_ne!(restored.primary.as_ref().unwrap().0, old_b);
    let visible = page(&second, &restored, &rx);
    assert_eq!(visible[restored.anchor_index].entry.file, b_file);
    assert_eq!(
        std::fs::read(f.0.join("root/a.txt")).unwrap(),
        b"original a"
    );
    assert_eq!(
        std::fs::read(f.0.join("root/nested/b.txt")).unwrap(),
        b"original b"
    );
    second.send(Command::Close(21)).unwrap();
}

#[test]
fn session_known_root_replacement_is_rejected_before_enumeration() {
    let f = Fixture::new();
    let captured = fm_platform_windows::locate(&f.0.join("root")).unwrap();
    std::fs::rename(f.0.join("root"), f.0.join("retained-root")).unwrap();
    std::fs::create_dir(f.0.join("root")).unwrap();
    std::fs::write(f.0.join("root/foreign.txt"), b"foreign replacement").unwrap();
    let client = Client::start(f.0.join("cache")).unwrap();
    let (reply, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
    let ticket = Ticket {
        session: 31,
        lane: Lane::Directory,
        generation: 1,
    };
    client
        .send(Command::Open {
            ticket,
            path: f.0.join("root"),
            expected: Some(captured.id),
            cancel: Cancel::default(),
            reply,
        })
        .unwrap();
    let DirectoryUpdate::Error { message, .. } = wait(
        &rx,
        |x| matches!(x,DirectoryUpdate::Error{ticket:t,..}if *t==ticket),
    ) else {
        panic!()
    };
    assert!(message.contains("未枚举替换目录"));
    assert!(
        !rx.try_iter()
            .any(|e| matches!(e, DirectoryUpdate::View(_) | DirectoryUpdate::Page { .. }))
    );
    assert_eq!(
        std::fs::read(f.0.join("retained-root/a.txt")).unwrap(),
        b"original a"
    );
    client.send(Command::Close(31)).unwrap();
}

#[test]
fn session_child_replacement_restores_only_matching_objects_and_reports_missing_state() {
    let f = Fixture::new();
    let root = fm_platform_windows::locate(&f.0.join("root")).unwrap();
    let a = fm_platform_windows::locate(&f.0.join("root/a.txt")).unwrap();
    let b = fm_platform_windows::locate(&f.0.join("root/nested/b.txt")).unwrap();
    let nested = fm_platform_windows::locate(&f.0.join("root/nested")).unwrap();
    let memory = ViewMemory {
        schema: VIEW_MEMORY_SCHEMA,
        root: root.clone(),
        options: ViewOptions::default(),
        query_scope: None,
        selected: vec![a.clone(), b.clone()],
        expanded: vec![nested.clone()],
        parents: vec![root, nested],
        primary: Some(b.clone()),
        anchor: Some(b),
        anchor_index: 1,
        fractional_ratio: 0.25,
        state: LoadState::Complete,
    };
    std::fs::rename(f.0.join("root/nested"), f.0.join("retained-nested")).unwrap();
    std::fs::create_dir(f.0.join("root/nested")).unwrap();
    std::fs::write(f.0.join("root/nested/b.txt"), b"different native object").unwrap();
    let client = Client::start(f.0.join("cache")).unwrap();
    let (reply, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
    let fresh = open(&client, f.0.join("root"), 41, reply, &rx);
    client
        .send(Command::RestoreMemory {
            ticket: fresh.ticket,
            request: 91,
            memory,
        })
        .unwrap();
    let DirectoryUpdate::MemoryRestored {
        result: Ok(summary),
        ..
    } = wait(&rx, |v| {
        matches!(v, DirectoryUpdate::MemoryRestored { request: 91, .. })
    })
    else {
        panic!()
    };
    assert_eq!((summary.selected, summary.wanted_selected), (1, 2));
    assert_eq!((summary.expanded, summary.wanted_expanded), (0, 1));
    assert!(summary.notice.contains("身份变化") && summary.notice.contains("父目录未恢复"));
    let DirectoryUpdate::View(restored) = wait(
        &rx,
        |v| matches!(v,DirectoryUpdate::View(s) if s.ticket==fresh.ticket && s.selected==1),
    ) else {
        panic!()
    };
    assert!(restored.primary.is_none());
    let rows = page(&client, &restored, &rx);
    assert_eq!(
        rows.iter()
            .filter(|r| r.selected)
            .map(|r| r.entry.file.clone())
            .collect::<Vec<_>>(),
        vec![a]
    );
    assert_eq!(
        std::fs::read(f.0.join("retained-nested/b.txt")).unwrap(),
        b"original b"
    );
    assert_eq!(
        std::fs::read(f.0.join("root/nested/b.txt")).unwrap(),
        b"different native object"
    );
    client.send(Command::Close(41)).unwrap();
}

fn refresh_reuse_ready(client:&Client,f:&Fixture,reply:mpsc::SyncSender<DirectoryUpdate>,rx:&mpsc::Receiver<DirectoryUpdate>) -> ViewSummary {
    let first=open(client,f.0.join("root"),61,reply,rx);
    client.send(Command::Expand {ticket:first.ticket,row:first.root,how:Expansion::All,cancel:Cancel::default()}).unwrap();
    let DirectoryUpdate::View(mut view)=wait(rx,|e|matches!(e,DirectoryUpdate::View(v) if v.rows==3&&v.state==LoadState::Complete)) else {panic!()};
    let rows=page(client,&view,rx);let a=rows.iter().find(|r|r.entry.name=="a.txt").unwrap();
    client.send(Command::Select {ticket:view.ticket,revision:view.revision,selection:SelectionCommand::One {row:a.id,toggle:false},primary:Some(a.id)}).unwrap();
    let DirectoryUpdate::View(selected)=wait(rx,|e|matches!(e,DirectoryUpdate::View(v) if v.selected==1)) else {panic!()};view=selected;
    if view.metadata.pending!=0 {
        let _=wait(rx,|e|matches!(e,DirectoryUpdate::Metadata {status,..} if status.pending==0));
    }
    for event in rx.try_iter() {if let DirectoryUpdate::View(v)=event {view=v;}}
    view
}
fn refresh_reuse_rebind(client:&Client,before:&ViewSummary) -> Ticket {
    let mut ticket=before.ticket;ticket.generation+=1;let root=before.root_file.clone().unwrap();
    client.send(Command::Rebind {ticket,previous:root.clone(),bound:root,cancel:Cancel::default()}).unwrap();ticket
}
#[test]
fn refresh_reuse_unchanged_recursive_rebind_keeps_revision_and_bounds_publications() {
    let f=Fixture::new();let client=Client::start(f.0.join("cache-refresh")).unwrap();let(reply,rx)=mpsc::sync_channel(RESPONSE_QUEUE);
    let before=refresh_reuse_ready(&client,&f,reply,&rx);assert_ne!(before.cache_epoch,0);
    let ticket=refresh_reuse_rebind(&client,&before);let mut views=Vec::new();
    let end=Instant::now()+Duration::from_secs(12);
    while Instant::now()<end {
        if let Ok(DirectoryUpdate::View(v))=rx.recv_timeout(Duration::from_millis(100)) {
            if v.ticket!=ticket {continue;}let done=v.state==LoadState::Complete;views.push(v);if done {break;}
        }
    }
    assert_eq!(views.len(),2,"Only loading and complete need publishing for unchanged data");
    assert_eq!(views[0].state,LoadState::Loading);assert_eq!(views[1].state,LoadState::Complete);
    for v in &views {assert_eq!(v.revision,before.revision);assert_eq!(v.cache_epoch,before.cache_epoch);assert_eq!(v.rows,3);assert_eq!(v.primary.as_ref().map(|p|p.0),before.primary.as_ref().map(|p|p.0));}
}
#[test]
fn refresh_reuse_real_membership_change_still_invalidates_the_projection() {
    let f=Fixture::new();let client=Client::start(f.0.join("cache-changed")).unwrap();let(reply,rx)=mpsc::sync_channel(RESPONSE_QUEUE);
    let before=refresh_reuse_ready(&client,&f,reply,&rx);std::fs::write(f.0.join("root/new-owned.txt"),b"new fixture").unwrap();
    let ticket=refresh_reuse_rebind(&client,&before);
    let DirectoryUpdate::View(after)=wait(&rx,|e|matches!(e,DirectoryUpdate::View(v) if v.ticket==ticket&&v.rows==4&&v.state==LoadState::Complete)) else {panic!()};
    assert_eq!(after.cache_epoch,before.cache_epoch);assert!(after.revision>before.revision);assert_eq!(after.selected,1);
    assert!(page(&client,&after,&rx).iter().any(|r|r.entry.name=="new-owned.txt"));
}
#[test]
fn refresh_reuse_cached_expansion_still_changes_visible_membership() {
    let f=Fixture::new();let client=Client::start(f.0.join("cache-expanded")).unwrap();let(reply,rx)=mpsc::sync_channel(RESPONSE_QUEUE);
    let before=refresh_reuse_ready(&client,&f,reply,&rx);let nested=page(&client,&before,&rx).into_iter().find(|r|r.entry.name=="nested").unwrap();
    client.send(Command::Expand {ticket:before.ticket,row:nested.id,how:Expansion::Collapse,cancel:Cancel::default()}).unwrap();
    let _=wait(&rx,|e|matches!(e,DirectoryUpdate::View(v) if v.rows==2&&v.state==LoadState::Complete));
    client.send(Command::Expand {ticket:before.ticket,row:before.root,how:Expansion::All,cancel:Cancel::default()}).unwrap();
    let DirectoryUpdate::View(after)=wait(&rx,|e|matches!(e,DirectoryUpdate::View(v) if v.rows==3&&v.state==LoadState::Complete)) else {panic!()};
    assert_eq!(after.selected,1);assert_eq!(after.cache_epoch,before.cache_epoch);assert!(after.revision>before.revision);
}

use super::*;
use crate::{DirectoryCommand, SearchScope};
use fm_contracts::*;
use std::{
    path::PathBuf,
    sync::mpsc,
    time::{Duration, Instant},
};
fn rule(id: u64, pattern: &str) -> IndexExclusionRule {
    IndexExclusionRule {
        id,
        volume: None,
        kind: IndexExclusionKind::NameGlob {
            pattern: pattern.into(),
            target: IndexExclusionNameTarget::Files,
        },
    }
}
fn status(revision: u64, rules: Vec<IndexExclusionRule>) -> IndexStatus {
    IndexStatus {
        schema: 4,
        database_bytes: 0,
        budget_bytes: 1,
        automatic_capacity: false,
        configured_budget_bytes: None,
        startup_recovery: None,
        storage: None,
        roots: vec![],
        exclusions: IndexExclusionSnapshot {
            schema: 1,
            revision,
            rules,
        },
    }
}
fn reply(request: u64, revision: u64, rules: Vec<IndexExclusionRule>) -> IndexReply {
    IndexReply {
        request,
        result: Ok(status(revision, rules)),
    }
}
fn loaded() -> Editor {
    let mut editor = Editor::new();
    editor.begin_load(1).unwrap();
    assert_eq!(editor.receive(reply(1, 0, vec![])), ReplyOutcome::Loaded);
    editor
}
#[test]
fn review_unknown_save_revokes_both_picker_writes_until_explicit_read_and_fresh_confirmation() {
    use crate::index_management_flow::Controller;
    for replace in [false,true] {
        let mut flow=Controller::default();let mut editor=loaded();
        let picker=flow.begin_picker().unwrap();editor.set_draft(vec![rule(1,"*.tmp")]).unwrap();
        flow.begin_external(2,true).unwrap();assert!(matches!(editor.begin_save(2).unwrap(),IndexAction::ReplaceExclusions{..}));
        assert!(editor.expire(2));flow.finish(2,false);assert_eq!(editor.phase(),Phase::Unconfirmed);
        let old=LocatedFile{id:FileId{volume:1,object:7},path:r"C:\private\old".into()};
        let new=LocatedFile{id:FileId{volume:1,object:8},path:r"C:\private\new".into()};
        let action=if replace{IndexAction::Replace{old,new}}else{IndexAction::Register(new)};
        assert!(flow.finish_picker(picker,vec![action.clone()]).is_err());
        assert!(flow.send(3,action.clone(),false,|_,_|panic!("unconfirmed save must block metadata writes")).is_err());
        flow.begin_external(4,false).unwrap();editor.begin_load(4).unwrap();
        assert_eq!(editor.receive(reply(4,1,vec![rule(1,"*.tmp")])),ReplyOutcome::Loaded);flow.finish(4,true);
        assert_eq!(editor.phase(),Phase::Ready);assert!(!flow.drain(5,|_,_|panic!("late capture cannot auto-replay")).unwrap());
        let fresh=flow.begin_picker().unwrap();assert_eq!(flow.finish_picker(fresh,vec![action]).unwrap(),1);
        assert!(flow.drain(6,|_,_|Ok(())).unwrap());
    }
}

#[test]
fn initial_read_is_required_and_invalid_drafts_remain_local() {
    let mut e = Editor::new();
    assert_eq!(e.phase(), Phase::Unloaded);
    assert!(e.clear().is_err());
    assert!(e.begin_save(1).is_err());
    e.begin_load(1).unwrap();
    assert_eq!(e.phase(), Phase::Loading);
    assert_eq!(
        e.receive(reply(9, 8, vec![rule(1, "x")])),
        ReplyOutcome::Ignored
    );
    e.receive(reply(1, 0, vec![]));
    e.set_draft(vec![rule(1, "**")]).unwrap();
    assert!(e.validation().is_err());
    assert_eq!(e.begin_save(2).unwrap_err().kind, ErrorKind::Validation);
    assert_eq!(e.draft(), [rule(1, "**")]);
    assert_eq!(e.pending_request(), None);
    assert!(e.is_dirty());
    e.discard().unwrap();
    assert!(!e.is_dirty());
}
#[test]
fn ids_remain_stable_and_success_only_adopts_confirmed_save_reply() {
    let mut e = loaded();
    let id = e.add(None, rule(1, "*.tmp").kind).unwrap();
    assert_eq!(id, 1);
    e.remove(id).unwrap();
    assert_eq!(e.add(None, rule(2, "*.bak").kind).unwrap(), 2);
    e.update(2, Some(7), rule(2, "*.log").kind).unwrap();
    let draft = e.draft().to_vec();
    assert!(matches!(
        e.begin_save(2).unwrap(),
        IndexAction::ReplaceExclusions {
            expected_revision: 0,
            ..
        }
    ));
    assert_eq!(e.phase(), Phase::Saving);
    assert!(e.clear().is_err());
    assert_eq!(e.receive(reply(1, 9, vec![])), ReplyOutcome::Ignored);
    assert_eq!(e.receive(reply(2, 1, draft.clone())), ReplyOutcome::Saved);
    assert_eq!(e.phase(), Phase::Ready);
    assert!(!e.is_dirty());
    assert!(e.begin_load(2).is_err());
    assert_eq!(e.draft(), draft);
}
#[test]
fn stale_revision_preserves_draft_and_requires_explicit_conflict_resolution() {
    let mut e = loaded();
    e.set_draft(vec![rule(1, "*.tmp")]).unwrap();
    e.begin_save(2).unwrap();
    assert_eq!(
        e.receive(IndexReply {
            request: 2,
            result: Err("exclusions/stale-revision: inspect".into())
        }),
        ReplyOutcome::Conflict
    );
    assert_eq!(e.phase(), Phase::Conflict);
    assert!(e.begin_save(3).is_err());
    assert!(e.resolve(Resolution::KeepDraft).is_err());
    e.begin_load(3).unwrap();
    assert_eq!(
        e.receive(reply(3, 1, vec![rule(2, "*.bak")])),
        ReplyOutcome::Conflict
    );
    assert_eq!(e.draft(), [rule(1, "*.tmp")]);
    assert_eq!(e.remote().unwrap().revision, 1);
    e.resolve(Resolution::KeepDraft).unwrap();
    assert!(e.is_dirty());
    assert!(matches!(
        e.begin_save(4).unwrap(),
        IndexAction::ReplaceExclusions {
            expected_revision: 1,
            ..
        }
    ));
    e.receive(reply(4, 2, vec![rule(1, "*.tmp")]));
    assert!(!e.is_dirty());
    e.set_draft(vec![rule(1, "*.log")]).unwrap();
    e.begin_load(5).unwrap();
    e.receive(reply(5, 3, vec![rule(3, "*.obj")]));
    e.resolve(Resolution::UseRemote).unwrap();
    assert_eq!(e.draft(), [rule(3, "*.obj")]);
    assert!(!e.is_dirty());
}
#[test]
fn refresh_never_silently_discards_a_dirty_draft() {
    let mut e = loaded();
    e.set_draft(vec![rule(1, "*.tmp")]).unwrap();
    e.begin_load(2).unwrap();
    e.receive(reply(2, 0, vec![]));
    assert!(e.is_dirty());
    assert_eq!(e.phase(), Phase::Ready);
    e.begin_load(3).unwrap();
    e.receive(reply(3, 1, vec![rule(1, "*.tmp")]));
    assert!(!e.is_dirty());
    assert_eq!(e.base().unwrap().revision, 1);
}
#[test]
fn timeout_or_detached_save_requires_readback_and_ignores_late_replies() {
    let mut e = loaded();
    e.set_draft(vec![rule(1, "*.tmp")]).unwrap();
    e.begin_save(2).unwrap();
    assert!(!e.expire(1));
    assert!(e.expire(2));
    assert_eq!(e.phase(), Phase::Unconfirmed);
    assert!(e.clear().is_err());
    assert!(e.begin_save(3).is_err());
    e.begin_load(3).unwrap();
    assert_eq!(
        e.receive(reply(2, 1, vec![rule(1, "*.tmp")])),
        ReplyOutcome::Ignored
    );
    e.receive(reply(3, 1, vec![rule(1, "*.tmp")]));
    assert!(!e.is_dirty());
    assert_eq!(e.phase(), Phase::Ready);
    e.clear().unwrap();
    e.begin_save(4).unwrap();
    assert_eq!(e.cancel_pending(), CancelOutcome::SaveUnconfirmed);
    e.begin_load(5).unwrap();
    e.receive(reply(5, 1, vec![rule(1, "*.tmp")]));
    assert!(e.is_dirty());
    assert_eq!(e.phase(), Phase::Ready);
    e.begin_load(6).unwrap();
    assert_eq!(e.cancel_pending(), CancelOutcome::ReadDetached);
    assert_eq!(e.receive(reply(6, 9, vec![])), ReplyOutcome::Ignored);
}
#[test]
fn transport_backend_and_invalid_reply_failures_keep_recoverable_drafts() {
    let mut e = loaded();
    e.set_draft(vec![rule(1, "*.tmp")]).unwrap();
    e.begin_save(2).unwrap();
    e.enqueue_failed(2, "queue full".into());
    assert_eq!(e.phase(), Phase::Ready);
    assert!(e.is_dirty());
    e.begin_save(3).unwrap();
    e.receive(IndexReply {
        request: 3,
        result: Err("worker exited after request".into()),
    });
    assert_eq!(e.phase(), Phase::Unconfirmed);
    e.begin_load(4).unwrap();
    e.receive(reply(4, 0, vec![]));
    e.begin_save(5).unwrap();
    e.receive(reply(5, 1, vec![rule(2, "different")]));
    assert_eq!(e.phase(), Phase::Unconfirmed);
    assert_eq!(e.last_error().unwrap().kind, ErrorKind::InvalidReply);
    e.begin_load(6).unwrap();
    e.receive(reply(6, 1, vec![rule(1, "*.tmp")]));
    e.set_draft(vec![rule(1, "*.bak")]).unwrap();
    e.begin_load(7).unwrap();
    e.receive(reply(7, 0, vec![]));
    assert_eq!(e.last_error().unwrap().kind, ErrorKind::InvalidReply);
    assert_eq!(e.draft(), [rule(1, "*.bak")]);
}
#[test]
fn ipc_budget_validation_rejects_large_drafts_before_submission() {
    let path = format!(r"C:\{}", "a".repeat(12000));
    let rules = (1..=128)
        .map(|id| IndexExclusionRule {
            id,
            volume: None,
            kind: IndexExclusionKind::Directory {
                path: PathBuf::from(&path),
            },
        })
        .collect::<Vec<_>>();
    assert!(fm_index::exclusions::validate(&rules).is_ok());
    assert!(validate_rules(0, &rules).is_err());
}

#[cfg(windows)]
struct OwnedClient(DirectoryClient);
#[cfg(windows)]
impl Drop for OwnedClient {
    fn drop(&mut self) {
        let _ = self.0.reset_index_background();
        let deadline = Instant::now() + Duration::from_secs(5);
        while self.0.index_pid() != 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
#[cfg(windows)]
fn rows(
    client: &DirectoryClient,
    rx: &mpsc::Receiver<DirectoryUpdate>,
    ticket: Ticket,
    count: usize,
) -> Vec<DirectoryRow> {
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut revision = 0;
    while Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(DirectoryUpdate::View(v))
                if v.ticket == ticket
                    && v.total == count
                    && matches!(
                        v.state,
                        LoadState::Complete | LoadState::Empty | LoadState::Partial(_)
                    ) =>
            {
                revision = v.revision;
                client
                    .send(DirectoryCommand::Page {
                        ticket,
                        revision,
                        start: 0,
                    })
                    .unwrap();
            }
            Ok(DirectoryUpdate::Page {
                ticket: t,
                revision: r,
                rows,
                ..
            }) if t == ticket && revision != 0 && r == revision && rows.len() == count => {
                return rows;
            }
            Ok(DirectoryUpdate::Error { message, .. }) => panic!("{message}"),
            _ => {}
        }
    }
    panic!("application query did not settle at {count} rows")
}
#[cfg(windows)]
#[test]
#[ignore = "requires private FM_APPLICATION_INDEX_TEST_WORKER"]
fn application_editor_real_worker_conflict_cancel_readback_restart_and_search() {
    let worker = PathBuf::from(std::env::var_os("FM_APPLICATION_INDEX_TEST_WORKER").unwrap());
    assert!(worker.is_absolute() && worker.is_file());
    let root = std::env::temp_dir().join(format!(
        "fm-app-exclusions-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(root.join("fixture/cache")).unwrap();
    for name in [
        "needle-keep.txt",
        "needle-skip.tmp",
        "cache/needle-hidden.txt",
    ] {
        std::fs::write(
            root.join("fixture").join(name),
            b"owned app exclusion fixture",
        )
        .unwrap();
    }
    let owned = OwnedClient(
        DirectoryClient::start_with_index(
            root.join("directory-cache"),
            root.join("index-cache"),
            worker,
        )
        .unwrap(),
    );
    let client = &owned.0;
    let (tx, rx) = mpsc::sync_channel(8);
    let mut first = Editor::new();
    let mut second = Editor::new();
    client
        .load_exclusion_editor(&mut first, 1, tx.clone())
        .unwrap();
    assert_eq!(
        first.receive(rx.recv_timeout(Duration::from_secs(10)).unwrap()),
        ReplyOutcome::Loaded
    );
    client
        .load_exclusion_editor(&mut second, 2, tx.clone())
        .unwrap();
    second.receive(rx.recv_timeout(Duration::from_secs(10)).unwrap());
    let ticket = Ticket {
        session: 81001,
        lane: Lane::Directory,
        generation: 1,
    };
    let cancel = Cancel::default();
    let (stx, srx) = mpsc::sync_channel(RESPONSE_QUEUE);
    client
        .search(
            ticket,
            root.join("fixture"),
            SearchScope::Subtree,
            ViewOptions {
                query: Some("needle".into()),
                ..Default::default()
            },
            1,
            cancel.clone(),
            stx,
        )
        .unwrap();
    rows(client, &srx, ticket, 3);
    first
        .add(
            None,
            IndexExclusionKind::Directory {
                path: root.join("fixture/cache"),
            },
        )
        .unwrap();
    client
        .save_exclusion_editor(&mut first, 3, tx.clone())
        .unwrap();
    assert_eq!(
        first.receive(rx.recv_timeout(Duration::from_secs(10)).unwrap()),
        ReplyOutcome::Saved
    );
    assert_eq!(rows(client, &srx, ticket, 2).len(), 2);
    second.add(None, rule(1, "*.tmp").kind).unwrap();
    client
        .save_exclusion_editor(&mut second, 4, tx.clone())
        .unwrap();
    assert_eq!(
        second.receive(rx.recv_timeout(Duration::from_secs(10)).unwrap()),
        ReplyOutcome::Conflict
    );
    client
        .load_exclusion_editor(&mut second, 5, tx.clone())
        .unwrap();
    assert_eq!(
        second.receive(rx.recv_timeout(Duration::from_secs(10)).unwrap()),
        ReplyOutcome::Conflict
    );
    let mut merged = second.remote().unwrap().rules.clone();
    merged.push(rule(2, "*.tmp"));
    second.set_draft(merged).unwrap();
    second.resolve(Resolution::KeepDraft).unwrap();
    client
        .save_exclusion_editor(&mut second, 6, tx.clone())
        .unwrap();
    second.receive(rx.recv_timeout(Duration::from_secs(10)).unwrap());
    assert_eq!(
        rows(client, &srx, ticket, 1)[0].entry.name,
        "needle-keep.txt"
    );
    second.clear().unwrap();
    client
        .save_exclusion_editor(&mut second, 7, tx.clone())
        .unwrap();
    assert_eq!(second.cancel_pending(), CancelOutcome::SaveUnconfirmed);
    client
        .load_exclusion_editor(&mut second, 8, tx.clone())
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while second.pending_request().is_some() && Instant::now() < deadline {
        second.receive(rx.recv_timeout(Duration::from_secs(2)).unwrap());
    }
    assert_eq!(second.phase(), Phase::Ready);
    assert!(!second.is_dirty());
    assert!(second.draft().is_empty());
    rows(client, &srx, ticket, 3);
    // Invalid drafts never enter the management queue or modify the acknowledged revision.
    second.set_draft(vec![rule(1, "**")]).unwrap();
    let previous = second.base().unwrap().revision;
    assert!(
        client
            .save_exclusion_editor(&mut second, 9, tx.clone())
            .is_err()
    );
    assert_eq!(second.pending_request(), None);
    client.inspect_index_exclusions(10, tx.clone()).unwrap();
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(10))
            .unwrap()
            .result
            .unwrap()
            .exclusions
            .revision,
        previous
    );
    // Restore a rule then restart only this client's private worker; read back through application.
    second.set_draft(vec![rule(1, "*.tmp")]).unwrap();
    client
        .save_exclusion_editor(&mut second, 11, tx.clone())
        .unwrap();
    second.receive(rx.recv_timeout(Duration::from_secs(10)).unwrap());
    rows(client, &srx, ticket, 2);
    cancel.cancel();
    client
        .send(DirectoryCommand::Close(ticket.session))
        .unwrap();
    client.reset_index_background().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while client.index_pid() != 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(client.index_pid(), 0);
    let mut reopened = Editor::new();
    client.load_exclusion_editor(&mut reopened, 12, tx).unwrap();
    reopened.receive(rx.recv_timeout(Duration::from_secs(10)).unwrap());
    assert_eq!(reopened.draft(), [rule(1, "*.tmp")]);
    assert!(cancel.is_cancelled());
    assert_eq!(
        std::fs::read(root.join("fixture/needle-skip.tmp")).unwrap(),
        b"owned app exclusion fixture"
    );
    client.reset_index_background().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while client.index_pid() != 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(client.index_pid(), 0);
}

//! Opt-in Git integration. No filesystem work on the GPUI render thread.
mod repository;
mod ui;

use crate::{Browser, input::Input};
use fm_contracts::Ticket;
use fm_settings::localization::tr;
use gpui::{AppContext, Context, Entity, Timer, Window};
use repository::{CommitSummary, Git, Snapshot, Write};
use std::{path::PathBuf, sync::Arc, time::Duration};

pub(crate) const KEY: &str = "git_integration_enabled";
pub(crate) const SETTING: &str = "settings-git-enabled";
pub(crate) const TOGGLE: u64 = 897701;
const BASE: u64 = 1_780_400;
const HISTORY_LIMIT: usize = 30;

pub(crate) fn enabled(prefs: &fm_settings::Preferences) -> bool {
    prefs
        .extensions
        .get(KEY)
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Changes,
    History,
    Branches,
}

#[derive(Default)]
struct Panel {
    tab: Tab,
    changes_scroll: gpui::UniformListScrollHandle,
    selected: Option<(String, bool)>,
    diff_loading: bool,
    diff_text: Option<ui::ParsedDiff>,
    diff_error: Option<String>,
    message: Option<Entity<Input>>,
    commits: Option<Vec<CommitSummary>>,
    commits_loading: bool,
    selected_commit: Option<String>,
    commit_diff_loading: bool,
    commit_diff: Option<ui::ParsedDiff>,
    commit_diff_error: Option<String>,
    branches: Option<Vec<String>>,
    branches_loading: bool,
    new_branch: Option<Entity<Input>>,
    confirm: Option<Write>,
    notice: Option<&'static str>,
}

#[derive(Default)]
pub(crate) struct State {
    folder: PathBuf,
    ticket: Option<Ticket>,
    snapshot: Option<Arc<Snapshot>>,
    panel: Option<Panel>,
    pending: Option<Arc<()>>,
    aux_pending: Option<Arc<()>>,
    writing: bool,
    error: Option<String>,
    active: bool,
}

impl State {
    // One auxiliary request owns the preview at a time. Invalidate all its
    // loading indicators together when navigating or replacing a snapshot.
    fn cancel_preview(&mut self) {
        self.aux_pending = None;
        if let Some(p) = self.panel.as_mut() {
            p.diff_loading = false;
            p.commit_diff_loading = false;
            p.commits_loading = false;
            p.branches_loading = false;
            p.confirm = None;
        }
    }
}

enum GitAction {
    Detect,
    Refresh,
    Apply(Write),
}

enum AuxAction {
    FileDiff(String, bool),
    PrepareDiscard(String),
    History,
    CommitDiff(String),
    Branches,
}

enum Reply {
    Snapshot(Option<Arc<Snapshot>>),
    Written(Write, repository::Result<Snapshot>),
}

enum AuxReply {
    FileDiff(Option<ui::ParsedDiff>, Option<Write>),
    History(Vec<CommitSummary>),
    CommitDiff(ui::ParsedDiff),
    Branches(Vec<String>),
}

fn perform(
    folder: PathBuf,
    previous: Option<Arc<Snapshot>>,
    action: GitAction,
) -> repository::Result<Reply> {
    let Some(git) = Git::discover(&folder)? else {
        return Ok(Reply::Snapshot(None));
    };
    let current = || previous.as_deref().ok_or_else(|| "git.stale".to_owned());
    match action {
        GitAction::Detect | GitAction::Refresh => Ok(Reply::Snapshot(Some(Arc::new(
            git.status(matches!(action, GitAction::Refresh))?,
        )))),
        GitAction::Apply(write) => {
            git.apply(current()?, &write)?;
            let status = git.status(true);
            Ok(Reply::Written(write, status))
        }
    }
}

fn perform_aux(
    folder: PathBuf,
    previous: Option<Arc<Snapshot>>,
    action: AuxAction,
) -> repository::Result<AuxReply> {
    let Some(git) = Git::discover(&folder)? else {
        return Err("git.stale".into());
    };
    let snap = previous
        .as_deref()
        .filter(|snap| git.owns(snap))
        .ok_or("git.stale")?;
    let change = |name: &str| {
        snap.changes
            .iter()
            .find(|c| c.name == name)
            .ok_or("git.stale")
    };
    match action {
        AuxAction::FileDiff(name, staged) => {
            let diff = git.diff(change(&name)?, staged)?;
            Ok(AuxReply::FileDiff(Some(ui::parse_diff(&diff, false)), None))
        }
        AuxAction::PrepareDiscard(name) => {
            let item = change(&name)?;
            let op = git.prepare_discard(item)?;
            let diff = match git.diff(item, false) {
                Ok(diff) => Some(ui::parse_diff(&diff, false)),
                Err(error) if error == "git.diff_large" => None,
                Err(error) => return Err(error),
            };
            Ok(AuxReply::FileDiff(diff, Some(op)))
        }
        AuxAction::History if snap.unborn() => Ok(AuxReply::History(Vec::new())),
        AuxAction::History => Ok(AuxReply::History(git.recent_commits(HISTORY_LIMIT)?)),
        AuxAction::CommitDiff(oid) => {
            let diff = git.commit_diff(&oid)?;
            Ok(AuxReply::CommitDiff(ui::parse_diff(&diff, true)))
        }
        AuxAction::Branches => Ok(AuxReply::Branches(git.branches()?)),
    }
}

fn pick_selection(snap: &Snapshot, current: Option<&(String, bool)>) -> Option<(String, bool)> {
    if let Some((name, staged)) = current
        && let Some(c) = snap.changes.iter().find(|c| c.name == *name)
    {
        let next_staged = if *staged {
            c.staged || !c.unstaged
        } else {
            !c.unstaged && c.staged
        };
        return Some((c.name.clone(), next_staged));
    }
    let first = snap
        .changes
        .iter()
        .find(|c| c.unstaged)
        .or_else(|| snap.changes.first())?;
    Some((first.name.clone(), !first.unstaged && first.staged))
}

fn write_notice(write: &Write) -> &'static str {
    match write {
        Write::Stage(_) | Write::StageAll => "git.notice.staged",
        Write::Unstage(_) | Write::UnstageAll => "git.notice.unstaged",
        Write::Discard { .. } => "git.notice.discarded",
        Write::Commit(_) => "git.notice.committed",
        Write::Switch(_) => "git.notice.switched",
        Write::CreateBranch(_) => "git.notice.branch_created",
        Write::Pull => "git.notice.pulled",
        Write::Push => "git.notice.pushed",
    }
}

impl Browser {
    pub(crate) fn sync_git(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(self.active) else {
            self.git = None;
            return;
        };
        let Some(path) = tab
            .folder_view_path(self.is_primary && self.workspace.is_none())
            .filter(|_| enabled(&self.preferences.read(cx).prefs))
        else {
            self.git = None;
            return;
        };
        let active = window.is_window_active();
        if let Some(g) = self.git.as_mut().filter(|g| g.folder == path) {
            let changed = g.ticket != tab.directory_ticket || (!g.active && active);
            g.active = active;
            g.ticket = tab.directory_ticket;
            if !changed || g.panel.is_some() || g.writing {
                return;
            }
        } else {
            self.git = Some(Box::new(State {
                folder: path.to_owned(),
                ticket: tab.directory_ticket,
                active,
                ..Default::default()
            }));
        }
        self.git_job(GitAction::Detect, cx);
    }

    fn git_job(&mut self, action: GitAction, cx: &mut Context<Self>) {
        if !enabled(&self.preferences.read(cx).prefs) {
            return;
        }
        let Some(g) = self.git.as_mut() else {
            return;
        };
        if g.writing {
            return;
        }
        let automatic = matches!(action, GitAction::Detect);
        if (!automatic && g.panel.is_none())
            || (matches!(action, GitAction::Apply(_))
                && (g.pending.is_some() || g.snapshot.is_none()))
        {
            return;
        }
        let ticket = Arc::new(());
        g.cancel_preview();
        g.pending = Some(ticket.clone());
        g.writing = matches!(action, GitAction::Apply(_));
        g.error = None;
        if let Some(p) = g.panel.as_mut()
            && !automatic
        {
            p.notice = None;
        }
        let folder = g.folder.clone();
        let previous = if matches!(action, GitAction::Apply(_)) {
            g.snapshot.clone()
        } else {
            None
        };
        cx.spawn(async move |this, cx| {
            if automatic {
                Timer::after(Duration::from_millis(165)).await;
                if Arc::strong_count(&ticket) == 1 {
                    return;
                }
            }
            let result = cx
                .background_executor()
                .spawn(async move { perform(folder, previous, action) })
                .await;
            let _ = this.update(cx, |s, cx| {
                let Some(g) = s
                    .git
                    .as_mut()
                    .filter(|g| g.pending.as_ref().is_some_and(|k| Arc::ptr_eq(k, &ticket)))
                else {
                    return;
                };
                g.pending = None;
                g.writing = false;
                let mut reload = false;
                let mut reset_history = true;
                match result {
                    Ok(Reply::Snapshot(snap)) => {
                        g.snapshot = snap;
                        if g.snapshot.is_none() {
                            g.panel = None;
                        }
                    }
                    Ok(Reply::Written(write, status)) => {
                        reload = matches!(
                            write,
                            Write::Switch(_) | Write::Pull | Write::Discard { .. }
                        );
                        reset_history = matches!(
                            write,
                            Write::CreateBranch(_)
                                | Write::Switch(_)
                                | Write::Commit(_)
                                | Write::Pull
                        );
                        match status {
                            Ok(snapshot) => g.snapshot = Some(Arc::new(snapshot)),
                            Err(err) => {
                                g.snapshot = None;
                                g.error = Some(err);
                            }
                        }
                        if let Some(p) = g.panel.as_mut() {
                            p.notice = Some(write_notice(&write));
                            match write {
                                Write::Commit(_) => p.message = None,
                                Write::CreateBranch(_) => p.new_branch = None,
                                _ => {}
                            }
                        }
                    }
                    Err(msg) => {
                        g.error = Some(msg);
                        if automatic {
                            g.snapshot = None;
                        }
                        cx.notify();
                        return;
                    }
                }
                let mut refresh = None;
                if let (Some(snap), Some(p)) = (g.snapshot.as_ref(), g.panel.as_mut()) {
                    p.selected = pick_selection(snap, p.selected.as_ref());
                    p.diff_text = None;
                    p.diff_error = None;
                    if reset_history {
                        p.commits = None;
                        p.commit_diff = None;
                        p.commit_diff_error = None;
                        p.branches = None;
                    }
                    refresh = Some(p.tab);
                }
                if reload {
                    s.reload(s.active, cx);
                }
                if let Some(tab) = refresh {
                    s.git_set_tab(tab, cx);
                }
                cx.notify();
            });
        })
        .detach();
        if !automatic {
            cx.notify();
        }
    }

    fn git_aux_job(&mut self, action: AuxAction, cx: &mut Context<Self>) {
        if !enabled(&self.preferences.read(cx).prefs) {
            return;
        }
        let Some(g) = self.git.as_mut() else {
            return;
        };
        if g.pending.is_some() {
            return;
        }
        g.cancel_preview();
        let Some(p) = g.panel.as_mut() else {
            return;
        };
        let ticket = Arc::new(());
        g.aux_pending = Some(ticket.clone());
        match &action {
            AuxAction::FileDiff(..) | AuxAction::PrepareDiscard(..) => {
                p.diff_text = None;
                p.diff_loading = true;
                p.diff_error = None;
            }
            AuxAction::History => {
                p.commits_loading = true;
            }
            AuxAction::CommitDiff(..) => {
                p.commit_diff = None;
                p.commit_diff_loading = true;
                p.commit_diff_error = None;
            }
            AuxAction::Branches => {
                p.branches_loading = true;
            }
        }
        let folder = g.folder.clone();
        let previous = g.snapshot.clone();
        cx.spawn(async move |this, cx| {
            if Arc::strong_count(&ticket) == 1 {
                return;
            }
            let result = cx
                .background_executor()
                .spawn(async move { perform_aux(folder, previous, action) })
                .await;
            let _ = this.update(cx, |s, cx| {
                let Some(g) = s.git.as_mut().filter(|g| {
                    g.aux_pending
                        .as_ref()
                        .is_some_and(|k| Arc::ptr_eq(k, &ticket))
                }) else {
                    return;
                };
                g.aux_pending = None;
                let mut auto_commit_oid: Option<String> = None;
                if let Some(p) = g.panel.as_mut() {
                    match result {
                        Ok(AuxReply::FileDiff(diff, confirmation)) => {
                            p.diff_loading = false;
                            p.diff_error = diff.is_none().then(|| "git.diff_large".into());
                            p.diff_text = diff;
                            if p.confirm.is_none() && g.error.is_none() {
                                p.confirm = confirmation;
                            }
                        }
                        Ok(AuxReply::History(commits)) => {
                            p.commits_loading = false;
                            let first_oid = commits.first().map(|c| c.oid.clone());
                            let keep = p
                                .selected_commit
                                .as_ref()
                                .filter(|oid| commits.iter().any(|c| &c.oid == *oid))
                                .cloned();
                            p.commits = Some(commits);
                            let pick = keep.or(first_oid);
                            p.selected_commit = pick.clone();
                            if pick.is_none() {
                                p.commit_diff = None;
                                p.commit_diff_error = None;
                            } else {
                                auto_commit_oid = pick;
                            }
                        }
                        Ok(AuxReply::CommitDiff(diff)) => {
                            p.commit_diff_loading = false;
                            p.commit_diff = Some(diff);
                        }
                        Ok(AuxReply::Branches(branches)) => {
                            p.branches_loading = false;
                            p.branches = Some(branches);
                        }
                        Err(err) => {
                            if p.diff_loading {
                                p.diff_loading = false;
                                p.diff_text = None;
                                p.diff_error = Some(err);
                            } else if p.commit_diff_loading {
                                p.commit_diff_loading = false;
                                p.commit_diff = None;
                                p.commit_diff_error = Some(err);
                            } else {
                                p.commits_loading = false;
                                p.branches_loading = false;
                                g.error = Some(err);
                            }
                        }
                    }
                }
                if let Some(oid) = auto_commit_oid {
                    s.git_aux_job(AuxAction::CommitDiff(oid), cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn open_git(&mut self, cx: &mut Context<Self>) {
        if let Some(g) = self.git.as_mut() {
            if g.panel.is_some() {
                return;
            }
            g.panel = Some(Panel::default());
            self.git_job(GitAction::Refresh, cx);
        }
    }

    fn git_panel(&mut self) -> Option<&mut Panel> {
        self.git.as_mut()?.panel.as_mut()
    }

    pub(crate) fn git_open(&self) -> bool {
        self.git.as_ref().is_some_and(|g| g.panel.is_some())
    }

    pub(crate) fn dismiss_git(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.git_open() {
            return false;
        }
        if let Some(g) = self.git.as_mut() {
            g.panel = None;
            g.aux_pending = None;
            if !g.writing {
                g.pending = None;
            }
        }
        self.restore_list_focus = true;
        cx.notify();
        true
    }

    pub(crate) fn escape_git(&mut self, cx: &mut Context<Self>) -> bool {
        if self.git.as_ref().is_some_and(|g| g.writing) {
            return true;
        }
        if let Some(p) = self.git_panel()
            && p.confirm.is_some()
        {
            p.confirm = None;
            cx.notify();
            return true;
        }
        self.dismiss_git(cx)
    }

    fn git_set_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        let mut need_load: Option<AuxAction> = None;
        if let Some(g) = self.git.as_mut() {
            if g.panel.as_ref().is_some_and(|p| p.tab != tab) {
                g.cancel_preview();
                if let Some(p) = g.panel.as_mut() {
                    p.notice = None;
                }
            }
            let Some(p) = g.panel.as_mut() else { return };
            p.tab = tab;
            p.confirm = None;
            g.error = None;
            match tab {
                Tab::Changes => {
                    if p.diff_text.is_none()
                        && !p.diff_loading
                        && p.diff_error.is_none()
                        && let Some((name, staged)) = p.selected.clone()
                    {
                        need_load = Some(AuxAction::FileDiff(name, staged));
                    }
                }
                Tab::History => {
                    if p.commits.is_none() && !p.commits_loading {
                        need_load = Some(AuxAction::History);
                    } else if p.commit_diff.is_none()
                        && !p.commit_diff_loading
                        && !p.commits_loading
                        && let Some(oid) = p.selected_commit.clone()
                    {
                        need_load = Some(AuxAction::CommitDiff(oid));
                    }
                }
                Tab::Branches => {
                    if p.branches.is_none() && !p.branches_loading {
                        need_load = Some(AuxAction::Branches);
                    }
                }
            }
        }
        if let Some(action) = need_load {
            self.git_aux_job(action, cx);
        } else {
            cx.notify();
        }
    }

    fn git_select_file(&mut self, name: String, staged: bool, cx: &mut Context<Self>) {
        if let Some(p) = self.git_panel() {
            let same = p.selected.as_ref() == Some(&(name.clone(), staged));
            if same && (p.diff_text.is_some() || p.diff_loading) {
                return;
            }
            // Confirmation belongs to the previously selected change.
            p.confirm = None;
            p.selected = Some((name.clone(), staged));
            p.diff_text = None;
            p.diff_error = None;
        }
        self.git_aux_job(AuxAction::FileDiff(name, staged), cx);
    }

    fn git_select_commit(&mut self, oid: String, cx: &mut Context<Self>) {
        if let Some(p) = self.git_panel() {
            if p.selected_commit.as_deref() == Some(oid.as_str())
                && (p.commit_diff.is_some() || p.commit_diff_loading)
            {
                return;
            }
            p.selected_commit = Some(oid.clone());
            p.commit_diff = None;
            p.commit_diff_error = None;
        }
        self.git_aux_job(AuxAction::CommitDiff(oid), cx);
    }

    fn git_prepare_discard(&mut self, name: String, cx: &mut Context<Self>) {
        if let Some(p) = self.git_panel() {
            p.selected = Some((name.clone(), false));
            p.notice = None;
            if let Some(g) = self.git.as_mut() {
                g.error = None;
            }
        }
        self.git_aux_job(AuxAction::PrepareDiscard(name), cx);
    }

    fn git_apply_direct(&mut self, write: Write, cx: &mut Context<Self>) {
        let Some(p) = self.git_panel() else { return };
        if !matches!(
            &write,
            Write::Stage(_) | Write::Unstage(_) | Write::StageAll | Write::UnstageAll
        ) && p.confirm.as_ref() != Some(&write)
        {
            return;
        }
        let edited = match &write {
            Write::Commit(msg) => p
                .message
                .as_ref()
                .is_none_or(|input| &input.read(cx).buffer.text != msg),
            Write::CreateBranch(name) => p
                .new_branch
                .as_ref()
                .is_none_or(|input| input.read(cx).buffer.text.trim() != name.trim()),
            _ => false,
        };
        if edited {
            p.confirm = None;
            if let Some(g) = self.git.as_mut() {
                g.error = Some("git.stale".into());
            }
            cx.notify();
            return;
        }
        self.git_job(GitAction::Apply(write), cx);
    }

    fn git_request(&mut self, write: Write, cx: &mut Context<Self>) {
        if let Some(g) = self.git.as_mut().filter(|g| g.pending.is_none()) {
            let Some(p) = g.panel.as_mut() else { return };
            if matches!(&write, Write::Commit(s) if s.trim().is_empty()) {
                g.error = Some("git.no_staged".into());
                p.confirm = None;
            } else if matches!(&write, Write::CreateBranch(s) if s.trim().is_empty()) {
                g.error = Some("git.invalid_branch".into());
                p.confirm = None;
            } else {
                g.error = None;
                p.confirm = Some(write);
            }
            p.notice = None;
            cx.notify();
        }
    }

    fn prepare_git_editors(&mut self, cx: &mut Context<Self>) {
        let need_msg = self
            .git_panel()
            .is_some_and(|p| p.tab == Tab::Changes && p.message.is_none());
        let need_branch = self
            .git_panel()
            .is_some_and(|p| p.tab == Tab::Branches && p.new_branch.is_none());
        if need_msg {
            let theme = self.theme.clone();
            let field = cx.new(|cx| Input::new(tr("git.message"), theme, cx));
            if let Some(p) = self.git_panel() {
                p.message = Some(field);
            }
        }
        if need_branch {
            let theme = self.theme.clone();
            let field = cx.new(|cx| Input::new(tr("git.new_branch_placeholder"), theme, cx));
            if let Some(p) = self.git_panel() {
                p.new_branch = Some(field);
            }
        }
    }
}

fn error_text(err: &str) -> String {
    match err {
        "git.missing" | "git.failed" | "git.encoding" | "git.diff_large" | "git.too_many"
        | "git.stale" | "git.no_staged" | "git.no_upstream" | "git.invalid_branch"
        | "git.branch_exists" => fm_settings::localization::placeholder(err),
        other => format!("{}  {other}", tr("git.failed")),
    }
}

#[cfg(test)]
#[test]
fn opt_in_defaults_to_off() {
    let mut prefs = fm_settings::Preferences::default();
    assert!(!enabled(&prefs));
    prefs
        .extensions
        .insert(KEY.into(), serde_json::json!("true"));
    assert!(!enabled(&prefs));
    prefs.extensions.insert(KEY.into(), true.into());
    assert!(enabled(&prefs));
    prefs.extensions.remove(KEY);
    assert!(!enabled(&prefs));
}

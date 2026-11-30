use super::tab_panes::{embedded, layout};
use crate::*;
use fm_application::directory_comparison::{self as algorithm, Action, Differences, Mark, Member};
use fm_settings::localization::tr;
use std::{
    cell::RefCell,
    rc::Rc,
    sync::mpsc,
    time::{Duration, Instant},
};

type Reply = mpsc::Receiver<Result<Vec<Member>, String>>;
pub(super) type Shared = Rc<RefCell<State>>;

#[derive(Clone, Copy, Eq, PartialEq)]
struct Projection {
    ticket: Ticket,
    revision: u64,
    query_generation: u64,
}

impl Projection {
    fn current(browser: &Browser) -> Option<Self> {
        let tab = browser.tabs.get(browser.active)?;
        let view = tab.view.as_ref()?;
        (tab.kind == TabKind::Directory
            && tab.directory_projection_current()
            && tab.options.query.is_none()
            && tab.options.search.is_none()
            && matches!(view.state, LoadState::Complete))
        .then_some(Self {
            ticket: view.ticket,
            revision: view.revision,
            query_generation: view.query_generation,
        })
    }

    fn command(self, action: Action) -> DirectoryCommand {
        DirectoryCommand::Compare {
            ticket: self.ticket,
            revision: self.revision,
            query_generation: self.query_generation,
            action,
        }
    }
}

struct Job {
    projections: [Projection; 2],
    serial: u64,
    cancel: Cancel,
    result: Option<Result<[Differences; 2], ()>>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

#[derive(Default)]
pub(super) struct State {
    enabled: bool,
    serial: u64,
    job: Option<Job>,
}

fn shared(browser: &Browser) -> (usize, &Shared) {
    browser
        .workspace
        .as_ref()
        .and_then(|binding| binding.embedded.as_ref())
        .map_or_else(
            || (0, &browser.tabs[browser.active].panes.comparison),
            |peer| (peer.pane_index, &peer.comparison),
        )
}

pub(crate) fn enabled(browser: &Browser) -> bool {
    shared(browser).1.borrow().enabled
}

pub(crate) fn toggle(browser: &mut Browser, cx: &mut Context<Browser>) {
    if layout(browser, cx).count() != 2 {
        return;
    }
    let state = shared(browser).1.clone();
    {
        let mut state = state.borrow_mut();
        state.enabled = !state.enabled;
        state.job = None;
    }
    repaint(browser, cx);
}

fn repaint(browser: &Browser, cx: &mut Context<Browser>) {
    if let Some(peer) = embedded(browser) {
        let owner = peer.owner.borrow().as_ref().map(|(owner, _)| owner.clone());
        cx.defer(move |cx| {
            if let Some(owner) = owner {
                let _ = owner.update(cx, |_, cx| cx.notify());
            }
        });
    }
    cx.notify();
}

fn request(
    browser: &Browser,
    projection: Projection,
    cancel: &Cancel,
    cx: &mut App,
) -> Result<Reply, String> {
    let (reply, receiver) = mpsc::sync_channel(1);
    browser.send_directory_command(
        projection.command(Action::Read {
            cancel: cancel.clone(),
            reply,
        }),
        cx,
    )?;
    Ok(receiver)
}

/// Update the comparison only while its two complete directory projections are visible.
pub(super) fn refresh(browser: &Browser, cx: &mut Context<Browser>) {
    let pane = &browser.tabs[browser.active].panes;
    let state = pane.comparison.clone();
    if !state.borrow().enabled {
        return;
    }
    let peer = pane.model.visible().next().cloned();
    let other = peer
        .as_ref()
        .and_then(|peer| Projection::current(peer.read(cx)));
    let pair = Projection::current(browser).zip(other);
    let Some((primary, other)) = pair.filter(|_| pane.model.geometry.layout.count() == 2) else {
        state.borrow_mut().job = None;
        return;
    };
    let projections = [primary, other];
    let (serial, cancel) = {
        let mut state = state.borrow_mut();
        if state
            .job
            .as_ref()
            .is_some_and(|job| job.projections == projections)
        {
            return;
        }
        state.serial = state.serial.wrapping_add(1);
        let serial = state.serial;
        let cancel = Cancel::default();
        state.job = Some(Job {
            projections,
            serial,
            cancel: cancel.clone(),
            result: None,
        });
        (serial, cancel)
    };
    // Read the peer through its own mailbox; an embedded Browser owns a separate
    // session, even though both panels are rendered in the same window.
    let left = request(browser, projections[0], &cancel, cx);
    let right = peer
        .expect("comparison peer")
        .update(cx, |peer, cx| request(peer, projections[1], &cancel, cx));
    let (Ok(left), Ok(right)) = (left, right) else {
        finish(&state, serial, Err(()));
        cancel.cancel();
        return;
    };
    let worker = cx.background_executor().spawn(async move {
        let deadline = Instant::now() + Duration::from_secs(12);
        let get = |reply: Reply| {
            reply
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .map_err(|_| ())?
                .map_err(|_| ())
        };
        let left = get(left)?;
        let right = get(right)?;
        let compared = algorithm::compare(&left, &right, &cancel);
        if cancel.is_cancelled() {
            Err(())
        } else {
            Ok(compared)
        }
    });
    let weak = Rc::downgrade(&state);
    cx.spawn(async move |host, cx| {
        let result = worker.await;
        let _ = host.update(cx, |_, cx| {
            if let Some(state) = weak.upgrade() {
                finish(&state, serial, result);
                cx.notify();
            }
        });
    })
    .detach();
}

fn finish(state: &Shared, serial: u64, result: Result<[Differences; 2], ()>) {
    if let Some(job) = state
        .borrow_mut()
        .job
        .as_mut()
        .filter(|job| job.serial == serial)
    {
        job.result = Some(result);
    }
}

fn differences<T>(browser: &Browser, read: impl FnOnce(&Differences) -> T) -> Option<T> {
    let (side, state) = shared(browser);
    let state = state.borrow();
    let job = state.job.as_ref()?;
    if Projection::current(browser)? != *job.projections.get(side)? {
        return None;
    }
    job.result.as_ref()?.as_ref().ok()?.get(side).map(read)
}

pub(crate) fn row_mark(browser: &Browser, row: RowId, cx: &App) -> Option<Mark> {
    if layout(browser, cx).count() != 2 {
        return None;
    }
    differences(browser, |side| side.marks.get(&row).copied()).flatten()
}

pub(crate) fn mark_label(mark: Mark) -> &'static str {
    tr(match mark {
        Mark::OnlyHere => "pane.compare.only_here",
        Mark::Different => "pane.compare.different",
        Mark::Newer => "pane.compare.newer",
        Mark::Older => "pane.compare.older",
    })
}

fn select(browser: &mut Browser, cx: &mut Context<Browser>) {
    let Some(projection) = Projection::current(browser) else {
        return;
    };
    let Some(rows) = differences(browser, |side| side.rows.clone()).filter(|rows| !rows.is_empty())
    else {
        return;
    };
    let expected_selection_revision = browser.tabs[browser.active]
        .view
        .as_ref()
        .unwrap()
        .selection_revision;
    browser.cancel_inline_rename("pane-comparison", false, cx);
    browser.selection_intent_started();
    let request = projection.command(Action::Select {
        expected_selection_revision,
        rows,
    });
    if browser.send_directory_command(request, cx).is_err() {
        browser.operation_error(tr("pane.compare.retry").into(), cx);
        return;
    }
    let tab = &mut browser.tabs[browser.active];
    tab.note_memory_selection_queued();
    tab.selection_fresh.clear();
    cx.notify();
}

pub(super) fn control(browser: &Browser, cx: &mut Context<Browser>) -> Option<AnyElement> {
    if layout(browser, cx).count() != 2 || !enabled(browser) {
        return None;
    }
    let theme = browser.theme.read(cx).clone();
    let count = differences(browser, |side| side.rows.len());
    let (pending, failed) = shared(browser)
        .1
        .borrow()
        .job
        .as_ref()
        .map_or((false, false), |job| {
            (job.result.is_none(), matches!(job.result, Some(Err(()))))
        });
    let status = match count {
        Some(0) => tr("pane.compare.same").into(),
        Some(count) => tr("pane.compare.count").replace("{count}", &count.to_string()),
        None if failed => tr("pane.compare.retry").into(),
        None if pending => tr("pane.compare.waiting").into(),
        None => tr("pane.compare.open_folders").into(),
    };
    let clickable = failed || count.is_some_and(|count| count > 0);
    let label = if count.is_some_and(|count| count > 0) {
        format!("{status} · {}", tr("pane.compare.select"))
    } else {
        status
    };
    let hint = theme.clone();
    let face = div()
        .id("pane-compare-status")
        .flex_none()
        .px(px(6.))
        .h(px(22.))
        .flex()
        .items_center()
        .rounded(px(5.))
        .text_size(px(theme.font_size - 1.))
        .text_color(rgb(if clickable { theme.accent } else { theme.muted }))
        .child(label.clone())
        .tooltip(move |_, cx| {
            cx.new(|_| ui_style::Hint {
                text: tr("pane.compare.scope").into(),
                theme: hint.clone(),
            })
            .into()
        });
    if !clickable {
        return Some(face.into_any_element());
    }
    const NODE: u64 = 64146;
    let focus = browser.semantic_focus(NODE, cx).tab_stop(true);
    let run: semantic::Command = Rc::new(move |browser, cx| {
        if failed {
            shared(browser).1.borrow_mut().job = None;
            repaint(browser, cx);
        } else {
            select(browser, cx);
        }
    });
    let mouse = run.clone();
    let key = run.clone();
    let key_focus = focus.clone();
    let face = face
        .occlude()
        .track_focus(&focus)
        .tab_stop(true)
        .cursor_pointer()
        .hover(|d| d.bg(rgb(theme.selected)))
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .on_click(cx.listener(move |browser, event: &ClickEvent, _, cx| {
            if !event.is_keyboard() {
                mouse(browser, cx);
            }
            cx.stop_propagation();
        }))
        .on_key_down(
            cx.listener(move |browser, event: &KeyDownEvent, window, cx| {
                if key_focus.is_focused(window)
                    && matches!(event.keystroke.key.as_str(), "enter" | "space")
                {
                    if !event.is_held {
                        key(browser, cx);
                    }
                    cx.stop_propagation();
                }
            }),
        );
    Some(if let Some(frame) = &browser.accessibility_frame {
        semantic::element(
            face,
            NODE,
            1,
            fm_platform_windows::accessibility::Role::Button,
            label,
            Some(semantic::Route::Button {
                key: "pane-compare-select",
                run,
            }),
            Some(focus),
            frame,
        )
        .into_any_element()
    } else {
        face.into_any_element()
    })
}

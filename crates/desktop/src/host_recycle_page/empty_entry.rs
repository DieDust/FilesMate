//! Confirmation entry only. The safety owner installs the existing service route.
use super::*;
#[path="empty_policy.rs"] mod policy;
use fm_recycle_bin::{EmptyConfirmation, EmptyScope, RecycleTicket};

#[derive(Clone, Copy)]
pub(crate) struct Route {
    pub available: fn(&Browser, u64, &App) -> bool,
    pub execute: fn(&mut Browser, u64, RecycleTicket, EmptyConfirmation, &mut Context<Browser>),
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Pending {
    session: u64,
    ticket: RecycleTicket,
    revision: u64,
    window: Option<AnyWindowHandle>,
}

#[derive(Default)]
struct Registry { route: Option<Route>, revision: u64, pending: Option<Pending> }
impl Global for Registry {}

/// Install only after the shared service owns busy/cancel/terminal/refresh handling.
/// No default route calls the Windows provider or circumvents RecycleBinHost.
pub(crate) fn install(route: Route, cx: &mut App) {
    cx.set_global(Registry {route: Some(route), revision: next(), pending: None});
}
pub(super) fn available(host: &Browser, session: u64, ticket: Option<RecycleTicket>, cx: &App) -> bool {
    blocked_reason(host,session,ticket,cx).is_none()
}
fn blocked_reason(host:&Browser,session:u64,ticket:Option<RecycleTicket>,cx:&App)->Option<&'static str>{
    let route=cx.try_global::<Registry>().and_then(|r|r.route);
    let hub=host.operations.read(cx);let page=hub.recycle.page(session);
    policy::blocked(policy::Gate{
        active:host.tabs.get(host.active).is_some_and(|t|t.kind==TabKind::Recycle&&t.session.id==session),
        route:route.is_some(),current:ticket.is_some()&&page.is_some_and(|p|p.ticket==ticket),
        running:page.is_some_and(|p|p.running),empty:page.is_some_and(|p|p.entries.is_empty()&&!matches!(p.load,LoadState::Partial(_))),
        complete:page.is_some_and(|p|matches!(p.load,LoadState::Complete|LoadState::Partial(_))),dirty:hub.recycle.refresh_required(session),
        busy:hub.busy||hub.system_pending!=0||hub.recycle.is_busy(),dragging:fm_platform_windows::native_drag::is_active(),
        allowed:route.is_some_and(|r|(r.available)(host,session,cx)),
    })
}
fn explain_if_blocked(host:&Browser,session:u64,ticket:Option<RecycleTicket>,cx:&mut Context<Browser>)->bool{
    if let Some(reason)=blocked_reason(host,session,ticket,cx){host.operation_error(fm_settings::localization::tr(reason).into(),cx);cx.notify();true}else{false}
}
pub(super) fn request(host: &mut Browser, session: u64, ticket: Option<RecycleTicket>, cx: &mut Context<Browser>) {
    if explain_if_blocked(host, session, ticket, cx) {return;}
    let registry = cx.global_mut::<Registry>();
    registry.pending = ticket.map(|ticket| Pending {
        session, ticket, revision: registry.revision, window: host.session_window,
    });
    crate::workspace_host::route_outer_page(host, cx, |_, cx| cx.notify());
    cx.notify();
}

fn session_host<'a>(host: &'a Browser, session: u64, cx: &'a App) -> Option<&'a Browser> {
    let matches = |host: &Browser| host.tabs[host.active].kind == TabKind::Recycle
        && host.tabs[host.active].session.id == session;
    if matches(host) { return Some(host); }
    host.tabs[host.active].panes.model.visible().map(|peer| peer.read(cx)).find(|peer| matches(peer))
}

pub(crate) fn pending(host: &Browser, cx: &App) -> Option<Pending> {
    cx.try_global::<Registry>().and_then(|registry| registry.pending).filter(|pending| {
        pending.window == host.session_window
            && host.operations.read(cx).recycle.page(pending.session).is_some()
            && session_host(host, pending.session, cx).is_some()
    })
}

fn confirmation_blocked(host: &Browser, expected: Pending, cx: &App) -> Option<&'static str> {
    if pending(host, cx) != Some(expected) {
        return Some("清空确认已失效，请重新确认。");
    }
    let Some(origin) = session_host(host, expected.session, cx) else {
        return Some("回收站页面已变化，请重新打开后再试。");
    };
    blocked_reason(origin, expected.session, Some(expected.ticket), cx)
}

pub(crate) fn confirmation_available(host: &Browser, expected: Pending, cx: &App) -> bool {
    confirmation_blocked(host, expected, cx).is_none()
}

pub(crate) fn decide(host: &mut Browser, expected: Pending, confirm: bool, cx: &mut Context<Browser>) {
    use fm_settings::localization::tr;
    if pending(host, cx) != Some(expected) { return; }
    if confirm && let Some(reason) = confirmation_blocked(host, expected, cx) {
        host.operation_error(tr(reason).into(), cx);
        return;
    }
    let registry = cx.global_mut::<Registry>();
    registry.pending = None;
    let route = registry.route.filter(|_| registry.revision == expected.revision);
    if confirm {
        if let Some(route) = route
            && let Ok(token) = EmptyConfirmation::after_explicit_user_confirmation(EmptyScope::CurrentUserAllDrives, true)
        {
            (route.execute)(host, expected.session, expected.ticket, token, cx);
        }
    } else {
        host.operation_error(tr("已取消清空回收站，未执行删除。").into(), cx);
        host.operations.update(cx, |hub, cx| {
            hub.recycle.record_empty_cancel_confirmation(expected.session);
            cx.notify();
        });
    }
    host.restore_list_focus = true;
    cx.notify();
}

pub(crate) fn render(
    host: &Browser, expected: Pending, window: &Window, frame: &semantic::Frame, cx: &mut Context<Browser>,
) -> Option<AnyElement> {
    use crate::operation_dialog::{self as dialog, Tone};
    use fm_settings::localization::tr;
    let theme = host.theme.read(cx).clone();
    let hub = host.operations.read(cx);
    let page = hub.recycle.page(expected.session)?;
    let incomplete = matches!(page.load, LoadState::Partial(_));
    let warning = tr(if incomplete {
        "列表不完整，数量未知。仍将永久清空当前用户所有驱动器的回收站，包括未显示的项目，无法撤销。"
    } else {
        "永久清空当前用户所有驱动器的回收站，无法撤销。"
    });
    let blocked = confirmation_blocked(host, expected, cx);
    let body = div().flex().flex_col().gap(px(5.)).child(dialog::subtitle(warning, &theme))
        .when_some(blocked, |body, reason| body.child(dialog::subtitle(tr(reason), &theme)));
    let header = dialog::heading(tr("operation.empty_title"), ui_catalog::Glyph::Recycle, &theme);
    let cancel = dialog::button(host, dialog::CANCEL_EMPTY, tr("取消"), Tone::Quiet, true,
        move |host, cx| decide(host, expected, false, cx), frame, cx);
    let clear = dialog::button(host, dialog::EMPTY, tr("operation.empty_confirm"), Tone::Danger, blocked.is_none(),
        move |host, cx| decide(host, expected, true, cx), frame, cx);
    Some(dialog::panel("empty-recycle-confirmation", window, dialog::width(window, 490.),
        &theme, header, body, dialog::actions().child(cancel).child(clear)))
}

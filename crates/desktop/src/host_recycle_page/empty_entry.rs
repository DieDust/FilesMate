//! Confirmation entry only. The safety owner installs the existing service route.
use super::*;
#[path="empty_policy.rs"] mod policy;
use fm_recycle_bin::{EmptyConfirmation, EmptyScope, RecycleTicket};

#[derive(Clone, Copy)]
pub(crate) struct Route {
    pub available: fn(&Browser, u64, &App) -> bool,
    pub execute: fn(&mut Browser, u64, RecycleTicket, EmptyConfirmation, &mut Context<Browser>),
}
#[derive(Default)]
struct Registry { route: Option<Route>, revision: u64, pending: Option<(u64, RecycleTicket)> }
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
    cx.global_mut::<Registry>().pending = ticket.map(|ticket| (session, ticket));
    cx.notify();
}
pub(crate) fn consume(host: &mut Browser, window: &mut Window, cx: &mut Context<Browser>) {
    let Some((session, ticket)) = cx.try_global::<Registry>().and_then(|r| r.pending)
        .filter(|(session, _)| host.tabs[host.active].session.id == *session) else {return;};
    let registry = cx.global_mut::<Registry>(); registry.pending = None;
    let revision = registry.revision;
    if explain_if_blocked(host, session, Some(ticket), cx) {return;}
    use crate::chrome_ui::model::{Item, Model};
    use std::collections::BTreeMap;
    let mut commands = BTreeMap::<u64, semantic::Command>::new();
    // Cancel is the first focusable action. Enter never defaults to permanent deletion.
    commands.insert(56531, std::rc::Rc::new(|host, cx| {host.operation_error(fm_settings::localization::tr("已取消清空回收站，未执行删除。").into(),cx);}));
    commands.insert(56532, std::rc::Rc::new(move |host, cx| {
        if explain_if_blocked(host, session, Some(ticket), cx) {return;}
        let Some(route) = cx.try_global::<Registry>().filter(|r| r.revision == revision).and_then(|r| r.route) else {host.operation_error(fm_settings::localization::tr("清空确认已失效，请重新确认。").into(),cx);return;};
        let Ok(token) = EmptyConfirmation::after_explicit_user_confirmation(EmptyScope::CurrentUserAllDrives, true) else {return;};
        // The consumed token is created only by this current, explicit menu action.
        (route.execute)(host, session, ticket, token, cx);
    }));
    let incomplete=host.operations.read(cx).recycle.page(session).is_some_and(|p|matches!(p.load,LoadState::Partial(_)));
    let warning=if incomplete {"列表不完整，数量未知。仍将永久清空当前用户所有驱动器的回收站，包括未显示的项目，无法撤销。"} else {"永久清空当前用户所有驱动器的回收站，无法撤销。"};
    let confirm_label=if incomplete {"数量未知，仍确认永久清空所有驱动器"} else {"确认永久清空（所有驱动器）"};
    host.open_chrome_menu(Model::plain(vec![
        Item::heading(fm_settings::localization::tr(warning)),
        Item::command(56531, fm_settings::localization::tr("取消")),
        Item::command(56532, fm_settings::localization::tr(confirm_label)),
    ]), BTreeMap::new(), commands, point(window.viewport_size().width - px(320.), px(120.)), window, cx);
}

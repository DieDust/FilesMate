//! A tooltip can stay open across navigation, a query edit or a tab reorder.
//! Resolve the current title by session while the hint is visible.
use crate::{ui_style, workspace_host, Browser, Tab, TabKind};
use gpui::{prelude::*, *};

struct LiveHint<F> {
    owner: WeakEntity<Browser>,
    text: F,
    _observer: Option<Subscription>,
}

pub(super) fn live<F>(
    owner: WeakEntity<Browser>,
    text: F,
) -> impl Fn(&mut Window, &mut App) -> AnyView
where
    F: Fn(&Browser, &App) -> Option<String> + Clone + 'static,
{
    move |_, cx| {
        cx.new(|cx| {
            let observer = owner.upgrade().map(|browser| cx.observe(&browser, |_, _, cx| cx.notify()));
            LiveHint { owner: owner.clone(), text: text.clone(), _observer: observer }
        }).into()
    }
}

impl<F: Fn(&Browser, &App) -> Option<String> + 'static> Render for LiveHint<F> {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(owner) = self.owner.upgrade() else { return div() };
        let browser = owner.read(cx);
        let Some(text) = (self.text)(browser, cx) else { return div() };
        ui_style::hint_body(text, browser.theme.read(cx))
    }
}

impl Tab {
    pub(super) fn strip_label(&self, cx: &App) -> String {
        let mut label = self.page_label(cx);
        if self.pending_tab_admission.is_some() {
            label = format!("{} · {}", label, fm_settings::localization::tr("正在确认（可关闭取消）"));
        }
        if self.sleeping {
            label = fm_settings::localization::format("[休眠] {label}", &[("label", label)]);
        }
        label
    }

    pub(super) fn strip_hint(&self, cx: &App) -> String {
        let panes = workspace_host::group_labels(self, cx);
        let label = if panes.is_empty() {
            self.strip_label(cx)
        } else {
            panes.into_iter().map(|(label, _)| label).collect::<Vec<_>>().join(" · ")
        };
        if self.custom_title.is_none() {
            label
        } else if self.kind == TabKind::Directory && !self.session.directory.as_os_str().is_empty() {
            format!("{label}\n{}", self.session.directory.display())
        } else {
            format!("{label}\n{}", self.default_page_label(cx))
        }
    }
}

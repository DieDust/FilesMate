//! Type order for the global results. Reuse the category list's drag grip and settings writer.
use crate::{Browser, ui_catalog::Glyph, ui_style};
use crate::search_order_bridge::{self, Effective, REGISTERED_APPS};
use fm_settings::localization::tr;
use gpui::{prelude::*, *};

fn face(kind: &str) -> (&'static str, Glyph) {
    match kind {
        REGISTERED_APPS => (tr("已注册应用"), Glyph::View),
        "application" => (tr("应用文件（exe/com）"), Glyph::View),
        "shortcut" => (tr("快捷方式"), Glyph::Link),
        "document" => (tr("文档"), Glyph::Document),
        "folder" => (tr("文件夹"), Glyph::Folder),
        "image" => (tr("图片"), Glyph::Picture),
        "media" => (tr("音视频"), Glyph::Media),
        _ => (tr("其他"), Glyph::More),
    }
}
#[derive(Clone)]
struct RankDrag {
    source: EntityId,
    revision: u64,
    kind: &'static str,
}
struct RankPreview {
    label: &'static str,
    theme: fm_contracts::ThemeSnapshot,
    offset: Point<Pixels>,
}
impl Render for RankPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        crate::navigation::reference_drag_chip(self.label, &self.theme, Some(self.offset))
    }
}
impl Browser {
    pub(super) fn render_search_ranking(&self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let state = self.preferences.read(cx);
        let order = search_order_bridge::displayed_order(&state.prefs);
        let effective = search_order_bridge::read_effective(&state.prefs);
        let editable = state.sidebar_writable() && matches!(effective, Effective::Valid(ref rank) if !rank.mirror_conflict());
        let customized = matches!(effective, Effective::Valid(ref rank) if !rank.order.is_empty());
        let relevance = state.prefs.search.ranking.smart_enabled;
        let revision = state.revision;
        let source = cx.entity_id();
        let theme = self.theme.read(cx).clone();
        let design = self.settings_design(cx);
        let mode = self.settings_labeled_toggle(87628, tr("自定义类型优先级"), customized, editable,
            move |host, cx| {
                let order: &[&str] = if customized { &[] } else { &search_order_bridge::DEFAULT_CUSTOM_ORDER };
                host.save_search_rank(order, revision, cx);
            }, cx);
        let mut list = div().w_full().min_w_0().flex().flex_col();
        for (index, &kind) in order.iter().enumerate().filter(|_| customized) {
            let (label, icon) = face(kind);
            let theme_drag = theme.clone();
            let hover = theme.selected;
            let drag = RankDrag { source, revision, kind };
            let slot = 87630 + index as u64 * 2;
            let grip = div().id(("search-rank-grip", slot))
                .w(px(20.)).h_full().flex_none().flex().items_center().justify_center()
                .child(super::filter_sort_page::six_dots(if editable { theme.muted } else { theme.disabled }))
                .when(editable, |row| row.cursor_pointer().on_drag(drag, move |_: &RankDrag, offset, _, cx|
                    cx.new(|_| RankPreview { label, theme: theme_drag.clone(), offset })));
            let row = self.settings_management_row(false, cx)
                .id(("search-rank", slot)).h(px(design.control_height))
                .flex_none().flex().items_center().py(px(0.)).gap(px(design.card_gap / 2.))
                .child(grip).child(ui_style::glyph(icon, 15., theme.accent))
                .child(div().flex_1().min_w_0().truncate().child(label))
                .child(self.management_action(slot, tr("上移"), Glyph::Up, editable && index > 0, move |host, cx| {
                    host.move_search_rank(kind, index.saturating_sub(1), revision, cx);
                }, cx))
                .child(self.management_action(slot + 1, tr("下移"), Glyph::Down, editable && index + 1 < order.len(), move |host, cx| {
                    host.move_search_rank(kind, index + 1, revision, cx);
                }, cx))
                .when(editable, |row| row.drag_over::<RankDrag>(move |style, drag, _, _| {
                    if drag.source == source && drag.revision == revision && drag.kind != kind { style.bg(rgb(hover)) } else { style }
                }).on_drop(cx.listener(move |host, drag: &RankDrag, _, cx| {
                    if drag.source == source && drag.revision == revision {
                        host.move_search_rank(drag.kind, index, revision, cx);
                    }
                    cx.stop_propagation();
                })));
            list = list.when(index > 0, |list| list.child(self.settings_divider(cx))).child(row);
        }
        let note = if !editable { tr("当前排序设置暂不可编辑。") }
            else if customized { tr("全局搜索按这里的类型顺序排列。已注册应用用于启动器。") }
            else if relevance { tr("默认按名称相关性排序。启动器优先显示名称完全匹配的已注册应用。") }
            else { tr("全局搜索按当前排序列排列。") };
        div().w(px(width)).max_w_full().min_w_0().flex().flex_col().gap(px(design.card_gap * 0.5))
            .child(div().flex().items_start().child(mode))
            .child(self.settings_note(note, cx))
            .child(list).into_any_element()
    }

    fn move_search_rank(&mut self, kind: &'static str, to: usize, revision: u64, cx: &mut Context<Self>) {
        let mut order = search_order_bridge::displayed_order(&self.preferences.read(cx).prefs);
        let Some(from) = order.iter().position(|candidate| *candidate == kind) else { return; };
        if to == from || to >= order.len() { return; }
        order.remove(from);
        order.insert(to, kind);
        self.save_search_rank(&order, revision, cx);
    }

    fn save_search_rank(&mut self, order: &[&str], revision: u64, cx: &mut Context<Self>) {
        let request = serde_json::json!(order);
        let result = self.preferences.update(cx, |state, cx| state.queue_registered_app_order(revision, &request, cx));
        if let Err(error) = result { self.operation_error(error, cx); }
    }
}

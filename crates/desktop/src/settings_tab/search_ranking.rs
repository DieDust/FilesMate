//! Type order for the global results. Reuse the category list's drag grip and settings writer.
use super::appearance::SettingsUi;
use crate::{Browser, semantic, shared_preferences, ui_catalog::Glyph, ui_style};
use crate::search_order_bridge::{self, Effective, REGISTERED_APPS};
use fm_contracts::{CustomFileExtension, SEARCH_EXTENSION_PRIORITY_LIMIT, TextBuffer};
use fm_platform_windows::accessibility::Role;
use fm_settings::localization::{format as localize, tr};
use gpui::{prelude::*, *};

const EXTENSION_INPUT: u64 = 876_300;
const ADD_EXTENSION: u64 = 876_301;
const ROW_ACTIONS: u64 = 876_310;

fn face(kind: &str) -> (SharedString, Glyph) {
    let (label, glyph) = match kind {
        REGISTERED_APPS => (tr("已注册应用"), Glyph::Applications),
        "application" => (tr("应用文件（exe/com）"), Glyph::Application),
        "shortcut" => (tr("快捷方式"), Glyph::Shortcut),
        "document" => (tr("文档"), Glyph::Document),
        "folder" => (tr("文件夹"), Glyph::Folder),
        "image" => (tr("图片"), Glyph::Picture),
        "media" => (tr("音视频"), Glyph::Media),
        _ if kind.starts_with('.') => (kind, Glyph::Document),
        _ => (tr("其他"), Glyph::More),
    };
    (label.to_owned().into(), glyph)
}
#[derive(Clone)]
struct RankDrag {
    source: EntityId,
    revision: u64,
    kind: String,
}
struct RankPreview {
    label: SharedString,
    theme: fm_contracts::ThemeSnapshot,
    offset: Point<Pixels>,
}
impl Render for RankPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        crate::navigation::reference_drag_chip(&self.label, &self.theme, Some(self.offset))
    }
}

impl SettingsUi {
    pub(super) fn add_search_extension(
        &mut self,
        preferences: &Entity<shared_preferences::State>,
        cx: &mut Context<Self>,
    ) {
        let field = self.search_rank_extension.read(cx);
        if field.buffer.marked.is_some() || field.buffer.text.trim().is_empty() {
            return;
        }
        let value = field.buffer.text.clone();
        let result = preferences.update(cx, |state, cx| {
            let effective = search_order_bridge::read_effective(&state.prefs);
            if !matches!(effective, Effective::Valid(ref rank) if !rank.order.is_empty() && !rank.mirror_conflict()) {
                return Err(tr("暂时无法修改设置").into());
            }
            let extension = CustomFileExtension::parse(&value).ok_or_else(|| {
                tr("扩展名请使用 1–32 个英文字母、数字、短横线或下划线").to_owned()
            })?;
            let key = format!(".{}", extension.as_str());
            let mut order = search_order_bridge::displayed_order_for(&effective);
            if order.contains(&key) {
                return Err(tr("Extension already exists").into());
            }
            if order.iter().filter(|kind| kind.starts_with('.')).count() >= SEARCH_EXTENSION_PRIORITY_LIMIT {
                return Err(localize("最多可设置 {count} 个扩展名优先级", &[
                    ("count", SEARCH_EXTENSION_PRIORITY_LIMIT.to_string()),
                ]));
            }
            order.insert(0, key);
            state.queue_search_type_order(state.revision, &serde_json::json!(order), cx)
                .map_err(|_| tr("暂时无法修改设置").to_owned())
        });
        self.search_rank_error = result.err().map(|error| (value, error));
        if self.search_rank_error.is_none() {
            self.search_rank_extension.update(cx, |field, cx| {
                field.buffer = TextBuffer::default();
                cx.notify();
            });
        }
        cx.notify();
    }
}

impl Browser {
    pub(super) fn render_search_ranking(&self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let state = self.preferences.read(cx);
        let effective = search_order_bridge::read_effective(&state.prefs);
        let order = search_order_bridge::displayed_order_for(&effective);
        let editable = state.sidebar_writable() && matches!(effective, Effective::Valid(ref rank) if !rank.mirror_conflict());
        let customized = matches!(effective, Effective::Valid(ref rank) if !rank.order.is_empty());
        let relevance = state.prefs.search.ranking.smart_enabled;
        let revision = state.revision;
        let source = cx.entity_id();
        let theme = self.theme.read(cx).clone();
        let design = self.settings_design(cx);
        let enabled_order = order.clone();
        let mode = self.settings_labeled_toggle(87628, tr("自定义类型优先级"), customized, editable,
            move |host, cx| {
                let order = if customized { &[] } else { enabled_order.as_slice() };
                host.save_search_rank(order, revision, cx);
            }, cx);
        let mut list = div().w_full().min_w_0().flex().flex_col();
        for (index, kind) in order.iter().enumerate().filter(|_| customized) {
            let (label, icon) = face(kind);
            let theme_drag = theme.clone();
            let hover = theme.selected;
            let drag = RankDrag { source, revision, kind: kind.clone() };
            let slot = ROW_ACTIONS + index as u64 * 3;
            let preview_label = label.clone();
            let grip = div().id(("search-rank-grip", slot))
                .w(px(20.)).h_full().flex_none().flex().items_center().justify_center()
                .child(super::filter_sort_page::six_dots(if editable { theme.muted } else { theme.disabled }))
                .when(editable, |row| row.cursor_pointer().on_drag(drag, move |_: &RankDrag, offset, _, cx|
                    cx.new(|_| RankPreview { label: preview_label.clone(), theme: theme_drag.clone(), offset })));
            let up = kind.clone();
            let down = kind.clone();
            let drop_target = kind.clone();
            let row = self.settings_management_row(false, cx)
                .id(("search-rank", slot)).h(px(design.control_height))
                .flex_none().flex().items_center().py(px(0.)).gap(px(design.card_gap / 2.))
                .child(grip).child(ui_style::glyph(icon, 15., theme.accent))
                .child(div().flex_1().min_w_0().truncate().child(label))
                .when(kind.starts_with('.'), |row| {
                    let remove = kind.clone();
                    let label = localize("移除{type}", &[("type", remove.clone())]);
                    row.child(self.management_action(slot + 2, &label, Glyph::Close, editable, move |host, cx| {
                        let mut order = search_order_bridge::displayed_order(&host.preferences.read(cx).prefs);
                        order.retain(|key| key != &remove);
                        host.save_search_rank(&order, revision, cx);
                    }, cx))
                })
                .child(self.management_action(slot, tr("上移"), Glyph::Up, editable && index > 0, move |host, cx| {
                    host.move_search_rank(&up, index.saturating_sub(1), revision, cx);
                }, cx))
                .child(self.management_action(slot + 1, tr("下移"), Glyph::Down, editable && index + 1 < order.len(), move |host, cx| {
                    host.move_search_rank(&down, index + 1, revision, cx);
                }, cx))
                .when(editable, |row| row.drag_over::<RankDrag>(move |style, drag, _, _| {
                    if drag.source == source && drag.revision == revision && drag.kind != drop_target { style.bg(rgb(hover)) } else { style }
                }).on_drop(cx.listener(move |host, drag: &RankDrag, _, cx| {
                    if drag.source == source && drag.revision == revision {
                        host.move_search_rank(&drag.kind, index, revision, cx);
                    }
                    cx.stop_propagation();
                })));
            list = list.when(index > 0, |list| list.child(self.settings_divider(cx))).child(row);
        }
        let note = if !editable { tr("当前排序设置暂不可编辑。") }
            else if customized { tr("全局搜索和启动器按此顺序排列。匹配的扩展名优先于所属类型。") }
            else if relevance { tr("启动器优先显示匹配的应用。文件按名称相关性排序。") }
            else { tr("全局搜索按当前排序列排列。") };
        div().w(px(width)).max_w_full().min_w_0().flex().flex_col().gap(px(design.card_gap * 0.5))
            .child(div().flex().items_start().child(mode))
            .child(self.settings_note(note, cx))
            .when(customized && editable, |panel| panel.child(self.render_search_extension_input(width, cx)))
            .child(list).into_any_element()
    }

    fn render_search_extension_input(&self, width: f32, cx: &mut Context<Self>) -> Div {
        let Some(page) = self.active_settings_presentation() else { return div(); };
        let state = page.read(cx);
        let input = state.search_rank_extension.clone();
        let text = input.read(cx).buffer.text.clone();
        let error = state.search_rank_error.as_ref().filter(|(attempt, _)| attempt == &text)
            .map(|(_, error)| error.clone());
        let ready = !text.trim().is_empty() && input.read(cx).buffer.marked.is_none();
        input.update(cx, |field, _| field.set_placeholder(tr("扩展名，例如 .yaml")));
        let field = semantic::element(input.clone(), EXTENSION_INPUT, 1, Role::TextInput,
            tr("扩展名"), Some(semantic::Route::InputEntity(input.clone())),
            Some(input.read(cx).focus.clone()), self.accessibility_frame.as_ref().expect("settings frame"))
            .value(text);
        let preferences = self.preferences.clone();
        let add = self.settings_button(ADD_EXTENSION, tr("添加类型"), ready,
            move |_, cx| page.update(cx, |ui, cx| ui.add_search_extension(&preferences, cx)), cx);
        let gap = self.settings_design(cx).card_gap / 2.;
        let danger = self.theme.read(cx).danger;
        let base = width.min(348.);
        div().w_full().min_w_0().flex().flex_col().gap(px(gap))
            .child(div().w(px(base)).max_w_full().min_w_0().flex().gap(px(gap))
                .when(base >= 220., |row| row.items_center())
                .when(base < 220., |row| row.flex_col().items_start())
                .child(div().min_w_0().when(base >= 220., |input| input.flex_1())
                    .when(base < 220., |input| input.w_full()).child(field))
                .child(div().min_w_0().max_w_full().flex_none().child(add)))
            .when_some(error, |group, error| group.child(self.settings_note(&error, cx).text_color(rgb(danger))))
    }

    fn move_search_rank(&mut self, kind: &str, to: usize, revision: u64, cx: &mut Context<Self>) {
        let mut order = search_order_bridge::displayed_order(&self.preferences.read(cx).prefs);
        let Some(from) = order.iter().position(|candidate| candidate == kind) else { return; };
        if to == from || to >= order.len() { return; }
        let item = order.remove(from);
        order.insert(to, item);
        self.save_search_rank(&order, revision, cx);
    }

    fn save_search_rank(&mut self, order: &[String], revision: u64, cx: &mut Context<Self>) {
        let request = serde_json::json!(order);
        let result = self.preferences.update(cx, |state, cx| state.queue_search_type_order(revision, &request, cx));
        if result.is_err() { self.operation_error(tr("暂时无法修改设置").into(), cx); }
    }
}

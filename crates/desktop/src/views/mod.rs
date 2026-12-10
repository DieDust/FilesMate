//! Presentation over the existing directory actor, bounded page cache and identity routes.
mod zoom;
mod controls;
mod horizontal_scrollbar;
pub(crate) mod presentation;
pub mod geometry;
pub mod folder_cover;
pub mod thumbnail_crop;
pub mod thumbnail_model;
pub mod thumbnail_picture;
#[cfg(feature = "c-folder-cover-v4")]
mod c_folder_cover;
pub mod thumbnail_renderer;
pub mod thumbnail_visibility;
pub mod thumbnails;
mod icon_name;
mod hidden_presentation;
pub(crate) mod item_surface;
pub(crate) mod item_region;
mod control_policy;
pub mod name_layout;
pub mod tree_navigation;
pub mod header_columns;
pub mod menu;
pub mod menu_layout;
pub mod navigation;
mod body_results;
pub(crate) mod body_selection;
pub mod ui_layout;
use crate::{
    Browser, CommandOrigin, FileDrag, columns, semantic, ui_catalog::Glyph, ui_style,
};
use fm_contracts::*;
use fm_settings::view_preferences::{ViewMode, ViewPreferences};
pub use geometry::{Geometry, LayoutKind};
use gpui::{prelude::*, *};
pub fn geometry_for(p: &fm_settings::Preferences, t: &ThemeSnapshot, width: f32) -> Geometry {
    geometry_for_view(&p.view, t, width)
}
fn geometry_for_view(view: &ViewPreferences, t: &ThemeSnapshot, width: f32) -> Geometry {
    let kind = match view.mode {
        ViewMode::Details => LayoutKind::Details,
        ViewMode::List => LayoutKind::List,
        ViewMode::Icons => LayoutKind::Icons,
        ViewMode::TypeCards => LayoutKind::TypeCards,
    };
    Geometry::new(
        kind,
        width,
        t.row_height,
        t.font_size,
        t.gap,
        view.icon_size.pixels(),
        view.list_zoom,
    )
    .with_list_details_size(t.details_font_size, view.list_zoom)
}
pub(crate) type SearchHeaderAction =
    std::rc::Rc<dyn Fn(fm_settings::Column, &mut Browser, &mut Context<Browser>)>;
#[derive(Clone)]
pub(crate) struct SearchHeader {
    pub column: Option<fm_settings::Column>,
    pub descending: bool,
    pub run: SearchHeaderAction,
}
impl Browser {
    fn uses_main_details(&self, cx: &App) -> bool {
        self.is_primary && match self.tabs[self.active].kind {
            crate::TabKind::Recycle => true,
            crate::TabKind::Directory | crate::TabKind::Search => self.active_folder_view(cx).mode == ViewMode::Details,
            _ => false,
        }
    }
    pub(crate) fn view_presentation_theme(&self, cx: &App) -> ThemeSnapshot {
        let theme=self.theme.read(cx);
        if self.uses_main_details(cx) { return presentation::main_details_theme(theme); }
        let mut display=theme.clone();
        if self.is_primary && matches!(self.tabs[self.active].kind,crate::TabKind::Directory|crate::TabKind::Search)
            && self.active_folder_view(cx).mode==ViewMode::List {
            display.font_size=(display.font_size-1.).max(1.);
        }
        display
    }
    fn view_details_metrics(&self, t: &ThemeSnapshot, cx: &App) -> presentation::DetailsMetrics {
        if self.uses_main_details(cx) {presentation::DetailsMetrics::main(t)}
        else {presentation::DetailsMetrics::new(t)}
    }
    fn view_inline_rename(&self, parent: u64, frame: &semantic::Frame, cx: &App) -> AnyElement {
        self.render_inline_name_editor(parent,frame,cx)
    }
    /// The main list and focused row route here; modifiers keep the existing range/spatial path.
    pub(crate) fn view_tree_key(&mut self, key: &str, modifiers: Modifiers, cx: &mut Context<Self>) -> bool {
        if !self.directory_projection_current() || !self.is_primary || !self.recursive_view() || self.view_menu.open || modifiers.control || modifiers.shift || modifiers.alt
            || modifiers.platform || !matches!(self.tabs[self.active].geometry.kind,
                LayoutKind::Details | LayoutKind::TypeCards) { return false; }
        if self.defer_tree_left234(key,cx){return true;}
        let tab = &self.tabs[self.active];
        let Some(index) = tab.view.as_ref().and_then(|v| v.primary_index) else { return false; };
        let Some(row) = tab.cache.get(&index) else { return false; };
        let child = tab.cache.get(&(index+1)).filter(|r| r.depth == row.depth+1).map(|_|index+1);
        let parent = row.entry.file.path.parent().and_then(|path| tab.cache.iter()
            .find(|(i,r)| **i<index && r.entry.is_dir && r.entry.file.path==path).map(|(i,_)|*i));
        let id=row.id;
        let Some(intent) = tree_navigation::intent(key,
            row.available && row.entry.is_dir && !row.entry.is_link,row.expanded,row.depth,child,parent)
            else { return false; };
        match intent {
            tree_navigation::Intent::Expand => self.expand(Some(id),Expansion::Depth(1),cx),
            tree_navigation::Intent::Collapse => self.expand(Some(id),Expansion::Collapse,cx),
            tree_navigation::Intent::Move(index) => {
                self.select_model(index,Modifiers::default(),cx);
                self.reveal_view_source(index);
            }
            // Preserve the existing host navigation until an identity-bound actor
            // ancestor route is supplied; never guess a parent from a cache gap.
            tree_navigation::Intent::ParentNotCached => {
                crate::record(serde_json::json!({"event":"view_tree_parent_not_cached",
                    "session":tab.session.id,"row":id,"index":index}));
                return false;
            },
            tree_navigation::Intent::Stay => {}
        }
        true
    }
    pub(crate) fn reveal_view_source(&mut self, source: usize) {
        let draft=self.inline_create_visible();
        if self.tabs[self.active].navigation_frame.is_some() { return; }
        let tab = &mut self.tabs[self.active];
        tab.take_viewport_control("reveal-source");
        tab.scroll
            .scroll_to_item(tab.geometry.band(source), ScrollStrategy::Top);
        if tab.geometry.kind == LayoutKind::List {
            let rows = tab.view.as_ref().map_or(0, |v| v.rows)+usize::from(draft);
            let offset = tab.horizontal.offset();
            let x = tab
                .geometry
                .reveal_horizontal(-f32::from(offset.x), source, rows);
            tab.horizontal.set_offset(point(px(-x), offset.y));
        }
    }
    fn measure_restored_viewport(&mut self, bounds: Bounds<Pixels>, cx: &mut Context<Self>) {
        let tab=&mut self.tabs[self.active];
        tab.discard_stale_restored_viewport();
        if let Some(restore)=&mut tab.restored_viewport {
            if restore.measure(f32::from(bounds.size.width),f32::from(bounds.size.height)) {cx.notify();}
        }
    }
    fn confirm_restored_viewport(&mut self, bounds: Bounds<Pixels>, cx: &mut Context<Self>) {
        let tab=&mut self.tabs[self.active];
        tab.discard_stale_restored_viewport();
        let Some(restore)=&mut tab.restored_viewport else {return;};
        let base=tab.scroll.0.borrow().base_handle.clone();
        let x=f32::from(tab.horizontal.offset().x);let y=f32::from(base.offset().y);
        let max_x=f32::from(tab.horizontal.max_offset().width);let max_y=f32::from(base.max_offset().height);
        let width=f32::from(bounds.size.width);let height=f32::from(bounds.size.height);
        match restore.confirm(tab.geometry,width,height,x,y,max_x,max_y) {
          crate::session_memory::ViewportConfirmation::Confirmed => {
            let observed=tab.geometry.source_at_offsets(-x,-y,tab.view.as_ref().map_or(0,|v|v.rows));
            crate::record(serde_json::json!({"event":"session_memory_viewport_restored",
                "ticket":tab.directory_ticket,"revision":tab.view.as_ref().map(|v|v.revision),
                "target_index":restore.index,"observed_source":observed,"list_rows":tab.geometry.list_rows,
                "width":width,"height":height,"x":x,"y":y,"max_x":max_x,"max_y":max_y,
                "target_visible":true,"layout_confirmed":true}));
            cx.notify();
          }
          crate::session_memory::ViewportConfirmation::Repaint => cx.notify(),
          crate::session_memory::ViewportConfirmation::UserControl => tab.take_viewport_control("unobserved-position-change"),
          _=>{}
        }
    }
    pub(super) fn prepare_view_geometry(&mut self, width: f32, cx: &mut Context<Self>) {
        if self.tabs[self.active].navigation_frame.is_some() { return; }
        let view = self.active_folder_view(cx);
        let height = f32::from(
            self.tabs[self.active]
                .scroll
                .0
                .borrow()
                .base_handle
                .bounds()
                .size
                .height,
        );
        let tab=&self.tabs[self.active];
        let height=tab.restored_viewport.as_ref().filter(|restore|tab.directory_projection_current()
            && tab.view.as_ref().is_some_and(|v|restore.matches(v,tab.cache.get(&restore.index).map(|row|row.id))))
            .map_or(height,|restore|restore.height(height));
        let display = self.view_presentation_theme(cx);
        let mut geometry = geometry_for_view(&view, &display, width)
            .with_list_width(view.width(fm_settings::Column::Name), view.list_zoom);
        crate::workspace_host::fit_content_geometry(self,&mut geometry,width);
        if self.uses_main_details(cx) {
            geometry.icon_size=presentation::DetailsMetrics::main(&display).icon_size;
            geometry.band_height=geometry::physical_row_height(display.row_height,self.last_scale.unwrap_or(1.));
            geometry.highlight_height=geometry.band_height-2.;
        }
        let recursive = self.recursive_view();
        if recursive && geometry.kind != LayoutKind::Icons {
            geometry.band_height += 2.;
            geometry.highlight_height += 2.;
        }
        geometry = geometry.with_pixel_aligned_rows(self.last_scale.unwrap_or(1.))
            .with_list_height(height);
        let tab = &self.tabs[self.active];
        let scope = (tab.session.id, tab.view.as_ref().map_or(0, |v| v.ticket.generation),
            tab.query_generation);
        geometry = geometry.with_tree_presentation(scope,
            tab.cache.values().map(|r| r.depth).max().unwrap_or(0), tab.geometry, recursive);
        if view.auto_name_width && geometry.kind == LayoutKind::List {
            let depth = geometry.tree_depth;
            let scale = view.list_zoom as f32 / 100.;
            let readable = geometry::tree_indent(depth)
                + 12.
                + 16.
                + 3.
                + (geometry.icon_size + 4.).max(24.)
                + 4.
                + geometry.name_size * 8.;
            geometry = geometry.with_list_width(
                view.width(fm_settings::Column::Name).max(readable / scale),
                view.list_zoom,
            );
        }
        let tab = &mut self.tabs[self.active];
        tab.discard_stale_restored_viewport();
        let saved=tab.restored_viewport.as_ref().map(|restore|(restore.index,restore.ratio));
        let place=tab.restored_viewport.as_ref().is_some_and(|restore|restore.needs_apply(geometry));
        if tab.geometry != geometry || place {
            let old = tab.geometry;
            let mut scroll = tab.scroll.0.borrow_mut();
            let offset = scroll.base_handle.offset();
            let horizontal = tab.horizontal.offset();
            // Geometry may change during an input frame. The live handle owns
            // the viewport; tab.top is only the last anchor sent to the actor.
            let live_y = (-f32::from(offset.y)).max(0.);
            let (source,fraction)=saved.unwrap_or_else(||(
                old.source_at_offsets(-f32::from(horizontal.x),live_y,tab.view.as_ref().map_or(0,|view|view.rows)),
                live_y.rem_euclid(old.band_height)/old.band_height));
            let x = if geometry.kind == LayoutKind::List {
                px(-geometry.horizontal_offset_for(source))
            } else if old.kind == LayoutKind::List {
                px(0.)
            } else {
                horizontal.x
            };
            let restored_y = if saved.is_some() && geometry.kind==LayoutKind::List {0.} else {-geometry.offset_for(source, fraction)};
            crate::record(serde_json::json!({"event":"directory_geometry_restore",
                "session":tab.session.id,"ticket":tab.view.as_ref().map(|v|v.ticket),
                "revision":tab.view.as_ref().map(|v|v.revision),"top":source,
                "old_band_height":old.band_height,"new_band_height":geometry.band_height,
                "old_y":f32::from(offset.y),"new_y":restored_y,
                "old_x":f32::from(horizontal.x),"new_x":f32::from(x.min(px(0.)))}));
            scroll.base_handle.set_offset(point(offset.x, px(restored_y)));
            tab.horizontal
                .set_offset(point(x.min(px(0.)), horizontal.y));
            scroll.deferred_scroll_to_item = None;
            scroll.last_item_size = None;
            tab.fractional_offset = fraction * geometry.band_height;
            tab.geometry = geometry;
            if let Some(restore)=&mut tab.restored_viewport {restore.applied(geometry);}
        }
        self.reveal_focused_file();
    }
    pub(super) fn view_columns(&self, cx: &App) -> columns::Layout {
        let p = &self.preferences.read(cx).prefs;
        let view=crate::workspace_host::column_view(self,&self.active_folder_view(cx));
        let display = self.view_presentation_theme(cx);
        let t = &display;
        let tag_results = matches!(self.tags.mode, crate::host_tags::Mode::Results(_));
        let tab_search = tag_results || self.tabs[self.active].kind == crate::TabKind::Search;
        let geometry = self.tabs[self.active].geometry;
        let viewport = if tag_results { geometry.viewport_width } else { geometry.item_width };
        let mut layout = if tab_search {
            columns::Layout::for_search(p.directory_columns(false),&view,viewport,t.gap)
        } else {
            columns::Layout::new(p.directory_columns(self.recursive_view()),&view,viewport,t.gap)
        };
        if !tab_search && self.uses_main_details(cx) && !self.recursive_view() {
            layout.compact_directory_location(&view,viewport);
        }
        if view.auto_name_width {
            let m = ui_style::Metrics::new(t);
            let depth = self.tabs[self.active].geometry.tree_depth;
            let details = self.view_details_metrics(t,cx);
            let leading = if self.tabs[self.active].geometry.kind == LayoutKind::Details {
                presentation::name_leading_with(&layout, t, &details)
            } else { 3. + m.glyph_slot + m.name_cell_padding };
            let minimum = (leading + geometry::tree_indent(depth) + t.font_size * 8.)
                .clamp(96., 1200.);
            layout.fit_name_minimum(minimum, viewport, &view, t.gap);
            if !tab_search && self.uses_main_details(cx)
                && crate::workspace_host::pane_layout(self,cx)!=crate::workspace_host::pane_geometry::Layout::Single
                && !self.recursive_view() && self.tabs[self.active].options.query.is_none() {
                layout.fit_default_pane(&p.columns,&view,self.tabs[self.active].geometry.item_width,
                    minimum,t.details_font_size);
            }
        }
        layout
    }
    /// Static header for an empty global search, sharing the same column projection
    /// and metadata padding as populated Details without pretending to sort.
    pub(crate) fn render_search_empty_header(&self,cx:&App)->AnyElement {
        let layout = self.view_columns(cx);
        self.render_reference_table_header(&layout, cx)
    }

    pub(crate) fn render_reference_table_header(&self, layout: &columns::Layout, cx: &App) -> AnyElement {
        let t=self.view_presentation_theme(cx);
        let details=self.view_details_metrics(&t,cx);
        let name_leading=presentation::name_leading_with(&layout,&t,&details);
        presentation::header_frame(&layout, &t).w(px(layout.content_width)).min_w_full().flex_shrink_0()
            .children(layout.cells.iter().map(|&(column,width)|{
                let heading=if column==fm_settings::Column::Location {
                    fm_settings::localization::tr("search.column.folder_address")
                }else{presentation::column_heading(column)};
                let inset=if column==fm_settings::Column::Name{name_leading}else{details.cell_padding};
                div().w(px(width)).h_full().flex_none().min_w_0().overflow_hidden()
                    .flex().items_center().pl(px(inset)).pr(px(details.cell_padding+crate::workspace_host::COLUMN_RESIZE_HIT_WIDTH))
                    .when(column==fm_settings::Column::Size,|d|d.justify_end().text_right())
                    .text_color(rgb(t.muted)).child(div().min_w_0().truncate().child(heading))
            })).into_any_element()
    }
    pub(super) fn render_view_header(
        &self,
        frame: &semantic::Frame,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.render_view_header_with_search(None, frame, cx)
    }
    pub(crate) fn render_view_header_with_search(
        &self,
        search: Option<SearchHeader>,
        frame: &semantic::Frame,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.tabs[self.active].geometry.kind != LayoutKind::Details {
            return div().h(px(0.)).flex_shrink_0().into_any_element();
        }
        let active = &self.tabs[self.active];
        let body_projection = self.body_results(cx).is_some();
        let result_table = active.kind == crate::TabKind::Search || body_projection;
        self.render_details_header(&self.view_columns(cx),
            search.filter(|_| !body_projection && active.options.query.is_some()), result_table,
            !body_projection && active.options.query.is_none(), true, frame, cx)
    }

    pub(crate) fn render_tag_result_header(&self, layout: &columns::Layout,
        frame: &semantic::Frame, cx: &mut Context<Self>) -> AnyElement {
        self.render_details_header(layout, None, true, false, false, frame, cx)
    }
    pub(crate) fn render_recycle_details_header(&self, layout: &columns::Layout,
        frame: &semantic::Frame, cx: &mut Context<Self>) -> AnyElement {
        self.render_details_header(layout, None, false, true, false, frame, cx)
    }
    pub(crate) fn details_column_heading(&self, column: fm_settings::Column) -> &'static str {
        if self.tabs[self.active].kind == crate::TabKind::Recycle {
            match column {
                fm_settings::Column::Location => return fm_settings::localization::tr("原位置"),
                fm_settings::Column::Modified => return fm_settings::localization::tr("删除时间"),
                _ => {}
            }
        }
        presentation::column_heading(column)
    }

    fn render_details_header(&self, layout: &columns::Layout, search: Option<SearchHeader>,
        is_global: bool, directory_sort: bool, reorder: bool,
        frame: &semantic::Frame, cx: &mut Context<Self>) -> AnyElement {
        let t = self.view_presentation_theme(cx);
        let details = self.view_details_metrics(&t, cx);
        let name_leading = presentation::name_leading_with(layout, &t, &details);
        let heading=|column|if is_global&&column==fm_settings::Column::Location {fm_settings::localization::tr("search.column.folder_address")}else{self.details_column_heading(column)};
        let widths: std::rc::Rc<[(fm_settings::Column, f32)]> = layout.cells.as_slice().into();
        let body = presentation::header_frame(layout, &t)
            .children(layout.cells.iter().map(|&(column, width)| {
                let content_width = (width - crate::workspace_host::COLUMN_RESIZE_HIT_WIDTH).max(1.);
                let cell = div().relative().w(px(content_width)).max_w(px(content_width)).h_full().min_w_0().flex_shrink_0()
                    .overflow_hidden().flex().items_center();
                let sort = header_columns::id(column).and_then(SortKey::from_id).filter(|sort|crate::directory_sort::available(sort.id()));
                let header = if let Some(search) = search
                    .as_ref()
                    .filter(|_| fm_query::ordering::SortColumn::from_id(column.id()).is_some()
                        && crate::directory_sort::available(column.id()))
                {
                    let label = format!(
                        "{}{}",
                        heading(column),
                        if search.column == Some(column) {
                            if search.descending {
                                " \u{25be}"
                            } else {
                                " \u{25b4}"
                            }
                        } else {
                            ""
                        }
                    );
                    let run = search.run.clone();
                    cell.child(self.view_header_control(
                            52400 + column as u64,
                            &label,
                            column == fm_settings::Column::Size,
                            if column == fm_settings::Column::Name { name_leading } else { details.cell_padding },
                            move |s, cx| run(column, s, cx),
                            cx,
                        ))
                        .into_any_element()
                } else if let Some(sort) =
                    sort.filter(|_| directory_sort)
                {
                    let current = &self.tabs[self.active].options;
                    let descending = header_columns::descending_for_click(
                        header_columns::from_id(current.sort.id()), current.descending, column);
                    let label = format!(
                        "{}{}",
                        heading(column),
                        if current.sort == sort {
                            if current.descending { " ▾" } else { " ▴" }
                        } else {
                            ""
                        }
                    );
                    cell.child(self.view_header_control(
                            52400 + column as u64,
                            &label,
                            column == fm_settings::Column::Size,
                            if column == fm_settings::Column::Name { name_leading } else { details.cell_padding },
                            move |s, cx| s.set_directory_sort(sort, descending, cx),
                            cx,
                        ))
                        .into_any_element()
                } else {
                    semantic::element(
                        cell.pl(px(if column == fm_settings::Column::Name { name_leading } else { details.cell_padding })).truncate()
                            .text_size(px(t.details_font_size))
                            .text_color(rgb(t.muted))
                            .child(heading(column)),
                        620 + column as u64,
                        1,
                        fm_platform_windows::accessibility::Role::Label,
                        heading(column),
                        None,
                        None,
                        frame,
                    )
                    .into_any_element()
                };
                crate::workspace_host::column_header(self, (column, width), widths.clone(), header, reorder, frame, cx)
            }));
        if reorder {
            crate::workspace_host::reorder_header(self, body, layout, cx)
        } else {
            body.into_any_element()
        }
    }

    fn view_row_content(
        &self,
        index: usize,
        row: &DirectoryRow,
        g: Geometry,
        layout: &columns::Layout,
        frame: &semantic::Frame,
        node_id: u64,
        name_hit: crate::item_interaction::NameHit,
        item_hit: crate::item_interaction::NameHit,
        control_hit: crate::item_interaction::NameHit,
        read_only: bool,
        theme_override: Option<&fm_contracts::ThemeSnapshot>,
        body_term: Option<&str>,
        tag_result: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = theme_override.cloned().unwrap_or_else(|| self.view_presentation_theme(cx));
        let m = ui_style::Metrics::new(&t);
        let entry = &row.entry;
        let display_name = crate::known_folder_labels::entry_name(entry);
        let clipped_name_hint = (!self.preferences.read(cx).prefs.show_file_path_tooltip
            && self.file_context.menu.is_none() && !self.directory_marquee.active()
            && !self.operation_decision_open(cx)).then_some(&t);
        let tab=&self.tabs[self.active];
        let hits=if display_name != entry.name {
            Vec::new()
        } else if let Some(term) = body_term {
            crate::body_content::mark(&entry.name, term)
        } else if theme_override.is_none() && tab.directory_projection_current() {
            crate::ui_elided_label::spans::filename(&entry.name,&tab.options)
        }else{Vec::new()};
        let show_live_labels=!read_only || (theme_override.is_none() && self.tabs[self.active].retained_sort_frame());
        let emphasized = row.selected || (!read_only && (self.directory_marquee_selected(index, row.selected)
            || self.tabs[self.active].view.as_ref().and_then(|view| view.primary_index) == Some(index)));
        let hidden = hidden_presentation::for_attributes(entry.details.attributes, emphasized);
        let hidden_reveal_alpha = if !read_only && hidden.icon_opacity < 1. && !t.reduce_motion
            && t.animation_ms != 0 && !self.inline_rename_matches(entry) {
            let tab = &self.tabs[self.active];
            tab.view.as_ref().map(|view| tab.hidden_visibility.alpha(view.ticket, view.query_generation, std::time::Instant::now())).unwrap_or(1.)
        } else { 1. };
        let text_ink = |color| Hsla::from(rgb(color)).opacity(hidden.text_opacity * hidden_reveal_alpha);
        let name_ink = Hsla::from(rgb(t.text)).opacity(
            if !read_only && self.inline_rename_matches(entry) { 1. } else { hidden.text_opacity * hidden_reveal_alpha });
        let name_hover = !read_only && row.available && self.directory_projection_current()
            && self.preferences.read(cx).prefs.opening.mode(entry.is_dir)
                == fm_contracts::item_interaction::ItemOpeningMode::NameClick;
        let status = if !row.available {
            fm_settings::localization::tr("不可用").into()
        } else if entry.is_dir {
            match &row.state {
                LoadState::Loading => fm_settings::localization::tr("正在读取").into(),
                LoadState::Cancelled => fm_settings::localization::tr("已取消").into(),
                LoadState::Failed(reason) => fm_settings::localization::tr(crate::directory_read_status::directory_label(reason)).into(),
                LoadState::Partial(_) => fm_settings::localization::tr("部分可用").into(),
                _ => String::new(),
            }
        } else {
            String::new()
        };
        let status = if status.is_empty() {
            crate::directory_read_status::metadata_label(&entry.details.verification)
                .map(|label| fm_settings::localization::tr(label).to_owned()).unwrap_or_default()
        } else { status };
        let tab=&self.tabs[self.active];
        let disclosure_ticket=tab.view.as_ref().map(|view|view.ticket);
        let expanded=if read_only {row.expanded} else {disclosure_ticket.map_or(row.expanded,
            |ticket|tab.tree_disclosure.target(ticket,row.id,row.expanded))};
        let id = row.id;
        let is_dir = entry.is_dir;
        let recursive = if read_only { row.expanded || row.depth > 0 } else { self.recursive_view() };
        let can_expand = recursive && is_dir && !entry.is_link && row.available;
        let locate_key = (!read_only && tab.kind == crate::TabKind::Search && row.available
            && entry.file.path.parent().is_some() && !self.inline_rename_matches(entry))
            .then(|| self.interaction_key(index)).flatten();
        let locate_edge = m.control_height.min(g.highlight_height - 2.).max(16.);
        let locate = |cx: &mut Context<Self>| locate_key.map(|key| {
            let file = entry.file.clone();
            let node = (1u64 << 57) | (node_id - semantic::ROW_NODE_BASE);
            let label = fm_settings::localization::tr("在文件夹中定位");
            let focus = self.semantic_focus(node, cx).tab_stop(true);
            let key_focus = focus.clone();
            let run: semantic::Command = std::rc::Rc::new(move |host, cx| {
                if host.interaction_key(index) == Some(key) && host.row(index).is_some_and(|row| row.entry.file == file) {
                    host.locate_captured_file(file.clone(), cx);
                }
            });
            let mouse = run.clone();
            let keyboard = run.clone();
            let hint = t.clone();
            let button = div().id(("search-result-location", node)).relative().size(px(locate_edge)).flex_none()
                .flex().items_center().justify_center().cursor_pointer().track_focus(&focus)
                .child(ui_style::glyph(crate::ui_catalog::Glyph::Folder, m.command_icon_size, t.muted))
                .child(crate::drag_visuals::record_hit(control_hit.clone()))
                .tooltip(move |_, cx| cx.new(|_| ui_style::Hint {text: label.into(), theme: hint.clone()}).into())
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |host, event: &ClickEvent, _, cx| {
                    if !event.is_keyboard() { mouse(host, cx); }
                    cx.stop_propagation();
                }))
                .on_key_down(cx.listener(move |host, event: &KeyDownEvent, window, cx| {
                    if key_focus.is_focused(window) && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        cx.stop_propagation();
                        if !event.is_held { keyboard(host, cx); }
                    }
                }));
            semantic::element(crate::search_ui::row_action_feedback(button, &t), node, node_id,
                fm_platform_windows::accessibility::Role::Button, label,
                Some(semantic::Route::Button { key: "search-result-location", run }), Some(focus), frame)
                .into_any_element()
        });
        let indent = geometry::tree_indent(row.depth);
        let show_guides = recursive && self.preferences.read(cx).prefs.view.tree_guides;
        let file_icon = |edge: f32, cx: &Context<Self>| {
            let icon = if let Some(face) = thumbnail_renderer::folder_when_contents_hidden(
                &row.entry, row.available, self.preferences.read(cx).prefs.view.thumbnails.folders, edge,
            ) {
                face
            } else if read_only {
                crate::ui_icons::entry_icon(&row.entry,edge).into_any_element()
            } else {
                self.view_thumbnail_icon(index, row, edge, &t, cx).into_any_element()
            };
            // Fade the picture before composing the independent selection control.
            let icon = if hidden.icon_opacity < 1. {
                div().size_full().opacity(hidden.icon_opacity * hidden_reveal_alpha).child(icon).into_any_element()
            } else { icon };
            let expected=self.interaction_key(index);
            let enabled=!read_only&&row.available&&expected.is_some()&&!self.inline_rename_matches(entry);
            let mode=item_surface::SelectionIconMode::for_view(g.kind==LayoutKind::Icons,recursive);
            let icon = if g.kind == LayoutKind::Icons { icon } else {
                item_surface::selection_icon_with_mode(icon, edge, row.selected, enabled, mode, Some(control_hit.clone()), &t,
                    cx.listener(move |s, _, _, cx| { if let Some(key) = expected { s.toggle_item_selection(index, key, cx); } }))
            };
            div().relative().size(px(edge)).flex_none().child(icon)
                .child(crate::drag_visuals::record_hit(item_hit.clone())).into_any_element()
        };
        let expander = |width: f32, cx: &Context<Self>| {
            let hover = Hsla::from(rgb(t.accent)).opacity(0.14);
            div()
                .id(("expand", id.0 as u64))
                .relative()
                .w(px(width))
                .h(px(g.highlight_height.min(28.)))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .child(crate::drag_visuals::record_hit(control_hit.clone()))
                .when(!read_only && !expanded && g.tree_depth == 0 && g.kind == LayoutKind::Icons, |d| d.opacity(0.)
                    .group_hover("directory-row", |d| d.opacity(1.)))
                .when(can_expand, |d| {
                    let key:SharedString=format!("tree-chevron-{}-{}-{}",tab.session.id,
                        disclosure_ticket.map_or(0,|ticket|ticket.generation),id.0).into();
                    d.child(crate::tree_disclosure::chevron(key,expanded,row.expanded,
                        width.min(12.),if expanded {t.accent} else {t.muted},read_only||t.reduce_motion||t.animation_ms==0))
                    .when(!read_only, |d| d.cursor_pointer().rounded(px(m.control_radius.min(5.)))
                    .hover(|s|s.bg(hover))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, _, cx| cx.stop_propagation()),
                    )
                    .on_click(cx.listener(
                        move |s, event: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            if !event.is_keyboard() && event.click_count() != 1 { return; }
                            let tab = &s.tabs[s.active];
                            let Some(ticket) = disclosure_ticket.filter(|ticket| tab.directory_ticket == Some(*ticket)) else { return; };
                            let Some(current) = tab.cache.values().find(|row| row.id == id && row.available
                                && row.entry.is_dir && !row.entry.is_link) else { return; };
                            let how = if tab.tree_disclosure.target(ticket, id, current.expanded) {
                                Expansion::Collapse
                            } else {
                                let modifiers = event.modifiers();
                                match s.preferences.read(cx).prefs.recursive_click.depth_for(
                                    modifiers.control, modifiers.shift, modifiers.alt, modifiers.platform) {
                                    Some(0) => Expansion::All,
                                    Some(depth) => Expansion::Depth(depth),
                                    None => Expansion::Depth(tab.depth),
                                }
                            };
                            s.expand(Some(id), how, cx);
                        },
                    )))
                })
        };
        if g.kind == LayoutKind::Details {
            let details = if read_only {presentation::DetailsMetrics::new(&t)} else {self.view_details_metrics(&t,cx)};
            div()
                .w_full()
                .min_w_0()
                .h_full()
                .flex()
                .items_center()
                .gap(px(layout.gap))
                .pl(px(layout.left))
                .children(layout.cells.iter().copied().map(|(column, width)| {
                    let (value, tag_color) = if column == fm_settings::Column::Name {
                        let label = if status.is_empty() { display_name.to_owned() }
                            else { format!("{display_name} · {status}") };
                        (label, None)
                    } else if column == fm_settings::Column::Tags && tag_result {
                        self.tag_result_labels(entry)
                    } else if column == fm_settings::Column::Tags && show_live_labels {
                        self.tag_column_label(row)
                    } else if column == fm_settings::Column::Size && show_live_labels {
                        (self.folder_size_label(entry).unwrap_or_else(|| columns::text(entry, column)),None)
                    } else {
                        (columns::details_text(entry, column),None)
                    };
                    let cell = presentation::table_parts::cell(column, width, &t)
                        .text_color(if column == fm_settings::Column::Name { name_ink } else { text_ink(t.muted) });
                    let cell = if column == fm_settings::Column::Name {
                        let first = layout.cells.first().is_some_and(|(c, _)| *c == column);
                        let (arrow_slot, content_slot) = presentation::row_layout::name_slots(
                            first,layout.left,details.name_inset,m.command_icon_size,t.gap);
                        let disclosure = |depth: f32| presentation::row_layout::disclosure_span(
                            depth + arrow_slot, if first { -layout.left } else { 0. }, (depth + content_slot).min(width));
                        let arrow = disclosure(indent);
                        let arrow_visible = can_expand && indent + arrow_slot + m.command_icon_size <= width;
                        let locator = (width >= 2. * locate_edge + m.command_icon_size).then(|| locate(cx)).flatten();
                        let name_width = width - locator.as_ref().map_or(0., |_| locate_edge);
                        cell.relative()
                            .flex()
                            .when(recursive, |d| d.h_full())
                            .items_center()
                            .when(show_guides, |d| {
                                d.children(presentation::branch_guides(row, disclosure, (indent + content_slot).min(width),
                                    arrow_visible.then_some(expanded), &t))
                            })
                            .when(
                                arrow_visible,
                                |d| {
                                    d.child(div().absolute().left(px(arrow.0)).child(expander(arrow.1, cx)))
                                },
                            )
                            .child(
                                // Keep the first-column arrow in the outer gutter,
                                // but clip fixed-width name content before the next cell.
                                presentation::table_parts::name_content(name_width, indent + content_slot,
                                    file_icon(details.icon_size, cx),
                                    if !read_only && self.inline_rename_matches(entry) {
                                        self.view_inline_rename(node_id, frame, cx)
                                    } else {
                                        crate::ui_elided_label::label(value.clone(), t.font_size, crate::ui_elided_label::Elide::Middle)
                                            .with_search_matches(hits.clone(),text_ink(t.accent))
                                            .with_name_hit(name_hit.clone(), display_name.len()).with_name_hover(name_hover)
                                            .with_clipped_tooltip(clipped_name_hint).into_any_element()
                                    }, &details)
                            ).children(locator)
                    } else if column == fm_settings::Column::Type {
                        presentation::table_parts::type_cell(cell, width, &details).child(
                            presentation::table_parts::type_badge(columns::type_badge(entry), &entry.name, entry.is_dir,
                                row.selected, hidden.text_opacity * hidden_reveal_alpha, &t, &details)
                        )
                    } else if let Some(color) = tag_color {
                        cell.px(px(details.cell_padding)).flex().items_center().gap(px(5.))
                            .child(div().size(px(7.)).flex_none().rounded_full().bg(rgb(color)))
                            .child(div().flex_1().min_w_0().child(crate::ui_elided_label::label(
                                value.clone(),t.details_font_size,crate::ui_elided_label::Elide::Tail)))
                    } else {
                        presentation::table_parts::metadata_cell(cell, column, value.clone(), &t, &details)
                    };
                    let cell_node=(1u64 << 60) | ((node_id - semantic::ROW_NODE_BASE) << 4) | column as u64;
                    let size_binding=(!read_only && column==fm_settings::Column::Size && row.available
                        && entry.is_dir && !entry.is_link && !self.inline_rename_matches(entry))
                        .then(||self.size_binding(tab.session.id)).flatten();
                    let focus=size_binding.map(|_|self.semantic_focus(cell_node,cx).tab_stop(true));
                    let expected=entry.clone();
                    let run: Option<semantic::Command>=size_binding.map(|binding|std::rc::Rc::new(move|s:&mut Browser,cx:&mut Context<Browser>|{
                        s.measure_folder_size_cell(binding,id,&expected,cx);
                    }) as semantic::Command);
                    let hint = if column == fm_settings::Column::Tags && tag_color.is_some() {
                        Some(value.clone())
                    } else {
                        (column == fm_settings::Column::Size && row.available)
                            .then(|| self.folder_size_hint(entry)).flatten()
                    };
                    let (offset, lifted) = if tag_result || theme_override.is_some() || body_term.is_some() {
                        (0., false)
                    } else {
                        crate::workspace_host::column_pose(self, column, false)
                    };
                    let mut cell = cell.id(("folder-size-cell", cell_node))
                        .when(offset != 0., |cell| cell.relative().left(px(offset)))
                        .when(lifted, |cell| cell.opacity(0.));
                    if let Some(text)=hint.clone() {
                        let theme=t.clone();
                        cell=cell.tooltip(move|_,cx|cx.new(|_|ui_style::Hint{text:text.clone(),theme:theme.clone()}).into());
                    }
                    if let Some(run)=run.clone() {
                        let click=run.clone();let key=run.clone();
                        let click_focus=focus.clone().unwrap();let key_focus=click_focus.clone();
                        cell=cell.cursor_pointer()
                            .track_focus(&click_focus)
                            .child(crate::drag_visuals::record_hit(control_hit.clone()))
                            .on_mouse_down(MouseButton::Left,cx.listener(|_,_,_,cx|cx.stop_propagation()))
                            .on_click(cx.listener(move|s,e:&ClickEvent,w,cx|{
                                cx.stop_propagation();if !e.is_keyboard() && e.click_count()==1 {w.focus(&click_focus);click(s,cx);}
                            }))
                            .on_key_down(cx.listener(move|s,e:&KeyDownEvent,w,cx|{
                                if key_focus.is_focused(w) && matches!(e.keystroke.key.as_str(),"enter"|"space") {
                                    cx.stop_propagation();if !e.is_held {key(s,cx);}
                                }
                            }));
                    }
                    semantic::element(cell,cell_node,node_id,
                        if run.is_some(){fm_platform_windows::accessibility::Role::Button}else{fm_platform_windows::accessibility::Role::Label},
                    fm_settings::localization::tr(if run.is_some(){"统计此文件夹大小"}else{column.label()}),
                        run.map(|run|semantic::Route::Button{key:"folder-size-cell",run}),focus,frame)
                    .value(value).description(hint)
                }))
        } else if g.kind == LayoutKind::Icons {
            div()
                .relative()
                .w_full()
                .min_w_0()
                .h(px(g.highlight_height))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(4.))
                .py(px(2.))
                .px(px(4.))
                .when(can_expand, |d| {
                    d.child(div().absolute().top_0().left(px(if read_only { 4. } else { 26. })).child(expander(m.command_icon_size, cx)))
                })
                .child(file_icon(g.icon_size, cx))
                .when_some(locate(cx), |tile, button| tile.child(div().absolute().top(px(2.)).right(px(2.)).child(button)))
                .when(!read_only && row.available && !self.inline_rename_matches(entry), |tile| {
                    let expected = self.interaction_key(index);
                    tile.when_some(expected, |tile, key| tile.child(item_surface::tile_selection(
                        emphasized, control_hit.clone(), &t,
                        cx.listener(move |s, _, _, cx| s.toggle_item_selection(index, key, cx)))))
                })
                .child(
                    div()
                        .w_full()
                        .h(px(g.name_height))
                        .text_color(name_ink)
                        .flex_shrink_0()
                        .child(if !read_only && self.inline_rename_matches(entry) {
                            self.view_inline_rename(node_id, frame, cx)
                        } else {
                            icon_name::label(display_name.to_owned(), entry.is_dir,
                                g.name_size, g.name_height).with_search_matches(hits.clone(),text_ink(t.accent)).with_name_hit(name_hit.clone())
                                .with_name_hover(name_hover).with_clipped_tooltip(clipped_name_hint).into_any_element()
                        }),
                )
        } else {
            let card = g.kind == LayoutKind::TypeCards;
            let icon_left = presentation::list_icon_leading(g, &t);
            let disclosure = |depth: f32| presentation::row_layout::disclosure_span(depth, 0., depth + icon_left);
            let arrow = disclosure(indent);
            div()
                .relative()
                .w_full()
                .min_w_0()
                .h_full()
                .flex()
                .items_center()
                .gap(px(0.))
                .pr(px(t.gap * 2.))
                .pl(px(t.gap * 1.5 + 3. + indent))
                .when(show_guides, |d| {
                    d.children(presentation::branch_guides(row, disclosure, indent + icon_left,
                        can_expand.then_some(expanded), &t))
                })
                .when(can_expand, |d| {
                    d.child(
                        div()
                            .absolute()
                            .left(px(arrow.0))
                            .child(expander(arrow.1, cx)),
                    )
                })
                .child(
                    div()
                        .w(px(m.glyph_slot.max(g.icon_size + m.name_cell_padding)))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_end()
                        .child(file_icon(g.icon_size, cx)),
                )
                .child(div().w(px(m.name_cell_padding)).flex_shrink_0())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .text_color(name_ink)
                        .when(card, |d| d.gap(px(t.gap * 0.5)))
                        .child(if !read_only && self.inline_rename_matches(entry) {
                            self.view_inline_rename(node_id, frame, cx)
                        } else {
                            crate::ui_elided_label::label(
                                display_name.to_owned(), g.name_size, crate::ui_elided_label::Elide::Middle,
                            ).with_search_matches(hits.clone(),text_ink(t.accent)).with_name_hit(name_hit.clone(), display_name.len())
                            .with_name_hover(name_hover).with_clipped_tooltip(clipped_name_hint).into_any_element()
                        })
                        .when(card, |d| {
                            d.child(
                                div()
                                    .text_size(px(t.details_font_size))
                                    .line_height(px((t.details_font_size * 1.5).ceil()))
                                    .text_color(text_ink(t.muted))
                                    .truncate()
                                    .child(
                                        [
                                            columns::text(entry, fm_settings::Column::Type),
                                            if !show_live_labels { columns::text(entry, fm_settings::Column::Size) } else { self.folder_size_label(entry).unwrap_or_else(|| columns::text(entry, fm_settings::Column::Size)) },
                                            columns::text(entry, fm_settings::Column::Modified),
                                        ]
                                        .into_iter()
                                        .filter(|v| !v.is_empty())
                                        .collect::<Vec<_>>()
                                        .join(" · "),
                                    ),
                            )
                        }),
                )
                .children(locate(cx))
                .when(!status.is_empty(), |d| {
                    d.child(
                        div()
                            .max_w(px(120.))
                            .text_size(px(if g.kind == LayoutKind::List {
                                t.details_font_size
                                    * (self.preferences.read(cx).prefs.view.list_zoom as f32 / 100.)
                                        .clamp(0.8, 1.6)
                            } else {
                                t.details_font_size
                            }))
                            .text_color(text_ink(t.muted))
                            .truncate()
                            .child(status),
                    )
                })
        }
    }

    /// Same row content, synthetic data, and an unpublished semantic frame.
    /// No directory demand, thumbnail decode, selection route or file command is created.
    pub(crate) fn view_settings_demo_row(
        &self, index: usize, row: &DirectoryRow, g: Geometry, layout: &columns::Layout,
        theme: &fm_contracts::ThemeSnapshot, frame: &semantic::Frame, cx: &mut Context<Self>,
    ) -> Div {
        self.view_row_content(index, row, g, layout, frame,
            semantic::ROW_NODE_BASE + 9000 + index as u64,
            crate::item_interaction::NameHit::default(), crate::item_interaction::NameHit::default(),
            crate::item_interaction::NameHit::default(), true, Some(theme), None, false, cx)
    }

    pub(crate) fn reference_detail_row(&self, index: usize, node: u64, entry: Entry, g: Geometry,
        layout: &columns::Layout, frame: &semantic::Frame, cx: &mut Context<Self>) -> Div {
        let t = self.view_presentation_theme(cx);
        let row = DirectoryRow { tree_lines: None, id: RowId(index as i64 + 1), entry, depth: 0, expanded: false, selected: false,
            available: true, state: LoadState::Complete };
        let content = self.view_row_content(index, &row, g, layout, frame, node,
            Default::default(), Default::default(), Default::default(), true, Some(&t), None, true, cx);
        presentation::row_frame(g, layout)
            .child(presentation::row_highlight(index, false, self.preferences.read(cx).prefs.view.alternating_rows, g, layout, &t))
            .child(content)
    }

    fn render_view_row(
        &mut self,
        index: usize,
        row: DirectoryRow,
        g: Geometry,
        layout: &columns::Layout,
        frame: &semantic::Frame,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut t = self.view_presentation_theme(cx);
        if self.tabs[self.active].retained_sort_frame() {
            let node=self.semantic_row_id(self.tabs[self.active].session.id,row.id);
            let content=self.view_row_content(index,&row,g,layout,frame,node,
                crate::item_interaction::NameHit::default(),crate::item_interaction::NameHit::default(),
                crate::item_interaction::NameHit::default(),true,None,None,false,cx);
            return presentation::row_frame(g,layout).id(("stale-sort-row",row.id.0 as u64))
                .child(content).into_any_element();
        }
        let e = row.entry.clone();
        let drop_directory = self.directory_projection_current() && e.is_dir && !e.is_link && row.available;
        let selected = row.selected;
        let id = row.id;
        let Some(v) = self.tabs[self.active].view.as_ref() else {
            return div().into_any_element();
        };
        let drag_owner=cx.weak_entity();
        let drag = FileDrag {
            preview:Default::default(),native_press:Default::default(),
            destination: Default::default(),
            source:crate::FileDragSource::Directory {
                client:self.directory_capture_port(v.ticket,cx),ticket:v.ticket,revision:v.revision,selection_revision:v.selection_revision,
                one:if selected { None } else { Some(id) },
            },
            claim:self.directory_source_claim(),
            count: if selected { v.selected } else { 1 },
            icons:self.directory_drag_icons((!selected).then_some(&e)),
            theme: self.theme.clone(),
        };
        let session = self.tabs[self.active].session.id;
        let node_id = self.semantic_row_id(session, id);
        let focus = self.semantic_focus(node_id, cx);
        let click_focus = focus.clone();
        let keyboard_focus = focus.clone();
        let name_hit = crate::item_interaction::NameHit::default();
        let expected = self.interaction_key(index);
        let editing_name=self.inline_rename_matches(&e);
        let item_hit = crate::item_interaction::NameHit::default();
        let control_hit = crate::item_interaction::NameHit::default();
        let item_regions=presentation::item_regions(g,layout,&t,&self.view_details_metrics(&t,cx),row.depth);
        let press_name = name_hit.clone(); let press_item = item_hit.clone();
        let press_control = control_hit.clone();
        let middle_name = name_hit.clone();
        let middle_item = item_hit.clone();
        let middle_control = control_hit.clone();
        let context_name = name_hit.clone(); let context_item = item_hit.clone();
        let context_control = control_hit.clone();
        let context_file = e.file.clone();
        self.register_directory_item_hits(index,expected,name_hit.clone(),item_hit.clone());
        // The row ends at the last Details column. The viewport owns any space after it.
        let content = self.view_row_content(index, &row, g, layout, frame, node_id, name_hit.clone(), item_hit.clone(), control_hit, false, None, None, false, cx);
        let display_selected = self.directory_marquee_selected(index, selected);
        let icon_view = g.kind == LayoutKind::Icons;
        let inset_left = if icon_view { 2. } else { layout.left };
        let inset_right = if icon_view { 2. } else { layout.right };
        let inset_top = if icon_view { 0. } else { 1. };
        let theme = t.clone();
        let compare = crate::workspace_host::comparison::row_mark(self, id, cx);
        let compare_label = compare.map(crate::workspace_host::comparison::mark_label);
        let state = if !row.available {
            fm_settings::localization::tr(" · 不可用")
        } else {
            match row.state {
                LoadState::Loading => fm_settings::localization::tr(" · 正在读取"),
                LoadState::Cancelled => fm_settings::localization::tr(" · 已取消"),
                LoadState::Failed(_) => fm_settings::localization::tr(" · 读取失败"),
                LoadState::Partial(_) => fm_settings::localization::tr(" · 部分可用"),
                _ => "",
            }
        };
        let metadata=crate::directory_read_status::notice(&e.details.verification).map(|notice|format!(" · {notice}")).unwrap_or_default();
        let comparison_hint = compare_label.map_or_else(String::new, |label| format!(" · {label}"));
        let hint = self.preferences.read(cx).prefs.show_file_path_tooltip
            .then(|| format!("{}{state}{metadata}{comparison_hint}", e.file.path.display()));
        if display_selected && self.preferences.read(cx).uses_explorer_dark_colors(&t) {
            t.selected = 0x505050;
        }
        let drop_feedback = drop_directory.then(|| {
            self.folder_drop_regions(g, layout, &t, item_regions, e.file.clone(), id, cx)
        });
        semantic::element(
            presentation::row_frame(g, layout)
                .id(("row", id.0 as u64)).group("directory-row").track_focus(&focus)
                .child(presentation::row_highlight_with_region(index, display_selected, false, g, layout, &t,item_regions))
                .children(drop_feedback)
                .child(crate::drag_visuals::directory_item_hint(g,layout,&t,item_regions,hint,
                    !self.directory_marquee.active() && self.file_context.menu.is_none()
                        && !self.operation_decision_open(cx)))
                .child(crate::drag_visuals::record_directory_item_hit(item_hit, g, layout, &t,item_regions))
                .child(content)
                .when_some(expected.filter(|_| !editing_name && row.available && !e.is_link), |row, key| {
                    row.on_hover(cx.listener(move |host, hovered: &bool, window, cx| {
                        host.hover_file_context(index, key, *hovered && window.is_window_active(), cx);
                    }))
                })
                .when_some(compare, |d, mark| {
                    use fm_application::directory_comparison::Mark;
                    let symbol = match mark { Mark::OnlyHere => "+", Mark::Different => "≠", Mark::Newer => "↑", Mark::Older => "↓" };
                    d.child(div().absolute().left(px(2.)).top(px(3.)).text_size(px(10.))
                        .font_weight(FontWeight::SEMIBOLD).text_color(rgb(t.accent)).child(symbol))
                })
                // Capture blank presses before GPUI arms the row's click/drag recognizer.
                // NameClick still receives the filename-only NameHit on ordinary clicks.
                .capture_any_mouse_down(cx.listener(move |s,e:&MouseDownEvent,w,cx| {
                    if e.button!=MouseButton::Left {return;}
                    if editing_name {s.directory_pointer_item(expected);return;}
                    let name=crate::item_interaction::name_contains(&press_name,Some(e.position));
                    let item=crate::item_interaction::name_contains(&press_item,Some(e.position));
                    let control=crate::item_interaction::name_contains(&press_control,Some(e.position));
                    crate::record(serde_json::json!({"event":"directory_pointer_origin","row":id,"index":index,"session":session,
                        "mouse":[f32::from(e.position.x),f32::from(e.position.y)],"name":name,"item":item,"control":control,
                        "name_bounds":press_name.borrow().iter().map(|b|[f32::from(b.origin.x),f32::from(b.origin.y),f32::from(b.size.width),f32::from(b.size.height)]).collect::<Vec<_>>(),
                        "item_bounds":press_item.borrow().iter().map(|b|[f32::from(b.origin.x),f32::from(b.origin.y),f32::from(b.size.width),f32::from(b.size.height)]).collect::<Vec<_>>(),
                        "current":expected.is_some(),"projection_current":s.directory_projection_current(),
                        "query_generation":s.tabs[s.active].query_generation,"view_query_generation":s.tabs[s.active].view.as_ref().map(|v|v.query_generation)}));
                    match control_policy::press_target(name,item,control) {
                      control_policy::PressTarget::Control => return,
                      control_policy::PressTarget::Item => {
                        s.directory_pointer_item(expected);
                        if let Some(key) = expected && s.open_directory_on_double_press(index, key, e, w, cx) {
                            cx.stop_propagation();
                        }
                        return;
                      }
                      control_policy::PressTarget::Blank => {}
                    }
                    if s.directory_marquee_begin(e,w,cx) {cx.stop_propagation();}
                    else if s.directory_pointer_scoped() {
                        // Missing/clipped hit data is Unknown, not permission to
                        // arm GPUI's row drag from an outer gutter or gap.
                        crate::record(serde_json::json!({"event":"directory_pointer_unknown_rejected","row":id,"index":index,"session":session}));
                        cx.stop_propagation();
                    }
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |s, e: &MouseDownEvent, w, _| {
                        crate::record(serde_json::json!({"event":"view_row_press",
                            "row":id,"index":index,"session":session,"menu_open":s.view_menu.open,
                            "mouse":[f32::from(e.position.x),f32::from(e.position.y)],
                            "primary":s.tabs[s.active].primary.as_ref().map(|(id,_)|*id)}));
                        // Commit click selection on release. The drag payload already
                        // captures this row or the selected group; pressing it must not
                        // invalidate that capture before the drag starts.
                        w.focus(&click_focus);
                    }),
                )
                .on_mouse_down(MouseButton::Middle, cx.listener(move |host, event: &MouseDownEvent, _, cx| {
                    if editing_name { return; }
                    let position = Some(event.position);
                    let name = crate::item_interaction::name_contains(&middle_name, position);
                    let item = crate::item_interaction::name_contains(&middle_item, position);
                    let control = crate::item_interaction::name_contains(&middle_control, position);
                    if matches!(control_policy::press_target(name, item, control), control_policy::PressTarget::Item)
                        && let Some(key) = expected
                        && host.open_middle_clicked_folder(index, key, event, cx)
                    {
                        cx.stop_propagation();
                    }
                }))
                .on_mouse_down(MouseButton::Right,cx.listener(move |s,e:&MouseDownEvent,w,cx| {
                    // The painted row includes gutters; only actual item/control pixels
                    // own a file menu. Blank space bubbles to the directory menu.
                    let name=crate::item_interaction::name_contains(&context_name,Some(e.position));
                    let item=crate::item_interaction::name_contains(&context_item,Some(e.position));
                    let control=crate::item_interaction::name_contains(&context_control,Some(e.position));
                    if !control_policy::context_targets_item(name,item,control) {return;}
                    if let Some(key) = expected
                        && s.open_file_context(index, key, &context_file, e.position, w, cx)
                    {
                        cx.stop_propagation();
                    }
                }))
                .on_key_down(cx.listener(move |s,event:&KeyDownEvent,w,cx| {
                    if !keyboard_focus.is_focused(w) {return;}
                    let modifiers=event.keystroke.modifiers;
                    if event.keystroke.key=="enter"&&!modifiers.alt {
                        // Focused row is the captured Enter target. Consume the
                        // event here so the list ancestor cannot also open selection.
                        if !event.is_held&&expected.is_some_and(|key|s.interaction_key(index)==Some(key)) {
                            s.item_interaction.cancel_context();
                            s.system_command(SystemCommand::Open,CommandOrigin::Keyboard,Some(id),cx);
                        }
                        cx.stop_propagation();return;
                    }
                    if event.keystroke.key=="space"&&!modifiers.modified() {
                        if expected.is_some_and(|key|s.interaction_key(index)==Some(key)) {
                            s.route_preview_trigger(fm_contracts::item_interaction::PreviewTrigger::Space {
                                held:event.is_held,modified:false,text_input:false,
                            },cx);
                        }
                        cx.stop_propagation();
                    }
                }))
                .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
                    if e.is_keyboard() {cx.stop_propagation();return;}
                    if s.file_context.menu.is_some() {cx.stop_propagation();return;}
                    let mouse = e.mouse_position();
                    if e.click_count()==2 && fm_contracts::directory_timing::enabled() {
                        // Input dispatch, before native Open/identity validation.
                        // This is not a compositor presentation timestamp.
                        fm_contracts::directory_timing::emit("ui_row_double_click",
                            &s.tabs[s.active].session.directory,
                            serde_json::json!({"session":session,"row":id,"index":index}));
                    }
                    crate::record(serde_json::json!({"event":"view_row_click","row":id,
                        "index":index,"session":session,"keyboard":e.is_keyboard(),
                        "click_count":e.click_count(),"control":e.modifiers().control,"shift":e.modifiers().shift,
                        "menu_open":s.view_menu.open,
                        "mouse":mouse.map(|p|[f32::from(p.x),f32::from(p.y)]),
                        "primary_before":s.tabs[s.active].primary.as_ref().map(|(id,_)|*id)}));
                    if let Some(expected) = expected {
                        if !s.directory_pointer_click(expected) {
                            crate::record(serde_json::json!({"event":"directory_pointer_click_rejected","row":id,"index":index,"session":session}));
                            cx.stop_propagation();return;
                        }
                        s.route_item_click(index, expected,
                            crate::item_interaction::name_contains(&name_hit, mouse), e, w.scale_factor(), cx);
                    }
                }))
                .when(expected.is_some() && !editing_name && crate::directory_marquee::feedback::drag_ready(self.directory_selection_is_fresh(index),self.directory_marquee.selection_pending()), |element| element
                    .on_drag(drag, move |d: &FileDrag, offset, w, cx| {
                        if let Some(owner)=drag_owner.upgrade(){
                            owner.read(cx).bind_native_drag_press(d,owner.entity_id().as_u64());
                        }
                        let ghost = crate::drag_visuals::file_drag_view(d,offset,w,cx);
                        crate::external_drag::watch_drag_boundary(d.clone(), drag_owner.clone(), w, cx);
                        ghost
                    })),
            node_id,
            2,
            fm_platform_windows::accessibility::Role::ListBoxOption,
            crate::known_folder_labels::entry_name(&e).to_owned(),
            Some(semantic::Route::Row { session, file: id }),
            Some(focus),
            frame,
        )
        .selected(display_selected)
        .disabled(expected.is_none())
        .description(compare_label.map(str::to_owned))
        .into_any_element()
    }
    fn folder_drop_regions(
        &self, g: Geometry, layout: &columns::Layout, theme: &ThemeSnapshot,
        spec: item_region::Spec, folder: LocatedFile, row: RowId, cx: &Context<Self>,
    ) -> AnyElement {
        let owner = cx.weak_entity();
        let viewport = self.directory_marquee.viewport.clone();
        let accent = theme.accent;
        let radius = presentation::file_row_radius(theme, g.highlight_height);
        let highlight = move |style: StyleRefinement| {
            style.rounded(px(radius)).border_1().border_color(rgb(accent))
                .bg(rgba((accent << 8) | 0x24))
        };
        crate::drag_visuals::directory_item_regions(
            g, layout, theme, spec, "directory-drop-target", move |region| {
                let internal_hint = folder.clone();
                let internal_folder = folder.clone();
                let internal_viewport = viewport.clone();
                let remote_hint = folder.clone();
                let remote_folder = folder.clone();
                let remote_viewport = viewport.clone();
                let remote_move_owner = owner.clone();
                let remote_highlight_owner = owner.clone();

                let attach_owner = owner.clone();
                let attach_target = folder.clone();
                let remote_drop_owner = owner.clone();
                let remote_target = folder.clone();
                let internal_drop_owner = owner.clone();
                let internal_target = folder.clone();
                let external_owner = owner.clone();
                let external_target = folder.clone();

                region
                    .on_drag_move(move |event: &DragMoveEvent<FileDrag>, window, cx| {
                        if let Some(viewport) = internal_viewport.get() {
                            crate::drag_destination::offer(
                                event, window, cx, &internal_hint, 2, event.bounds.intersect(&viewport),
                            );
                        }
                    })
                    .drag_over::<FileDrag>(move |style, drag, window, _| {
                        if crate::drag_destination::folder_highlight_allowed(drag, &internal_folder, window.modifiers()) {
                            highlight(style)
                        } else {
                            style
                        }
                    })
                    .on_drag_move(move |event: &DragMoveEvent<crate::transfer_ui::RemoteFileDrag>, window, cx| {
                        let Some(viewport) = remote_viewport.get() else { return; };
                        if remote_move_owner.upgrade().is_some_and(|owner| {
                            owner.read(cx).can_hint_remote_drop(event.drag(cx), &remote_hint, cx)
                        }) {
                            crate::drag_destination::offer_remote(
                                event, window, cx, &remote_hint, 2, event.bounds.intersect(&viewport),
                            );
                        }
                    })
                    .drag_over::<crate::transfer_ui::RemoteFileDrag>(move |style, drag, _, cx| {
                        if remote_highlight_owner.upgrade().is_some_and(|owner| {
                            owner.read(cx).can_hint_remote_drop(drag, &remote_folder, cx)
                        }) {
                            highlight(style)
                        } else {
                            style
                        }
                    })
                    .drag_over::<ExternalPaths>(move |style, paths, _, _| {
                        if (1..=fm_contracts::DIRECTORY_OPERATION_LIMIT).contains(&paths.paths().len()) {
                            highlight(style)
                        } else {
                            style
                        }
                    })
                    .drag_over::<ExternalAttachments>(move |style, _, _, _| highlight(style))
                    .on_drop(move |files: &ExternalAttachments, _, cx| {
                        let _ = attach_owner.update(cx, |browser, cx| {
                            browser.drop_external_attachments(files, attach_target.clone(), cx);
                        });
                    })
                    .on_drop(move |files: &crate::transfer_ui::RemoteFileDrag, _, cx| {
                        let _ = remote_drop_owner.update(cx, |browser, cx| {
                            browser.remote_drop_into_local(files, remote_target.clone(), cx);
                        });
                    })
                    .on_drop(move |files: &FileDrag, window, cx| {
                        let modifiers = window.modifiers();
                        let _ = internal_drop_owner.update(cx, |browser, cx| {
                            browser.drop_directory_internal(
                                files, internal_target.path.clone(), Some(internal_target.id),
                                modifiers, CommandOrigin::List, Some(row), cx,
                            );
                        });
                    })
                    .on_drop(move |files: &ExternalPaths, _, cx| {
                        let _ = external_owner.update(cx, |browser, cx| {
                            browser.drop_directory_external(
                                files, external_target.path.clone(), Some(external_target.id),
                                CommandOrigin::List, Some(row), cx,
                            );
                        });
                    })
            },
        )
    }
    pub(crate) fn scrolled_marquee_hits(
        &self,
        geometry: Geometry,
        rows: usize,
        area: crate::directory_marquee::input::Rect,
        depths: &std::collections::BTreeMap<usize, u32>,
        cx: &App,
    ) -> Result<Vec<usize>, &'static str> {
        use crate::directory_marquee::input::Rect;
        let theme = self.view_presentation_theme(cx);
        let layout = self.view_columns(cx);
        let details = self.view_details_metrics(&theme, cx);
        let bands = geometry.bands(rows);
        let columns = geometry.column_count(rows);
        let stride = geometry.item_width + geometry.gap;
        let row_width = if geometry.kind == LayoutKind::Details {
            layout.column_end()
        } else {
            geometry.item_width
        };
        let clip = Rect { x: 0., y: 0., w: if geometry.kind == LayoutKind::Details { row_width }
            else { (columns as f32 * stride - geometry.gap).max(row_width) },
            h: bands as f32 * geometry.band_height };
        let first_band = (area.y / geometry.band_height).floor() as usize;
        let end_band = (((area.y + area.h) / geometry.band_height).ceil() as usize).min(bands);
        let column_range = if geometry.kind == LayoutKind::Details { 0..1 }
            else { (area.x / stride).floor() as usize
                ..(((area.x + area.w) / stride).ceil() as usize).min(columns) };
        let candidates = end_band.saturating_sub(first_band).saturating_mul(column_range.len());
        if candidates > fm_contracts::DIRECTORY_MARQUEE_LIMIT * 4 {
            return Err("可见项目超过框选上限，请放大视图后重试。");
        }
        let mut hits = Vec::new();
        let cache = &self.tabs[self.active].cache;
        for band in first_band..end_band {
            for column in column_range.clone() {
                let index = if geometry.kind == LayoutKind::List { column * geometry.list_rows + band }
                    else { band * geometry.columns + column };
                if index >= rows { continue; }
                let row = Rect { x: column as f32 * stride, y: band as f32 * geometry.band_height,
                    w: row_width, h: if geometry.kind == LayoutKind::Icons { geometry.highlight_height }
                        else { geometry.band_height } };
                if !row.intersects(area) { continue; }
                let depth = match cache.get(&index) {
                    Some(row) => row.available.then_some(row.depth),
                    None => depths.get(&index).copied(),
                }.ok_or("框选区域仍有未读取的项目，请等待后重新选择。")?;
                let spec = presentation::item_regions(geometry, &layout, &theme, &details, depth);
                if item_region::regions(geometry, row, clip, spec, layout.right, theme.gap * 0.75)
                    .iter().any(|region| region.intersects(area)) {
                    hits.push(index);
                }
            }
        }
        if hits.len() > fm_contracts::DIRECTORY_MARQUEE_LIMIT {
            return Err("可见项目超过框选上限，请放大视图后重试。");
        }
        hits.sort_unstable();
        Ok(hits)
    }

    pub(super) fn render_directory_view(
        &mut self,
        count: usize,
        frame: &semantic::Frame,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.clear_directory_painted_hits();
        if let Some(body) = self.body_results(cx) {
            return self.render_body_projection(body, frame, cx);
        }
        let tab = &self.tabs[self.active];
        if tab.view.is_none() {
            if let LoadState::Failed(reason) = &tab.session.state {
                let theme = self.view_presentation_theme(cx);
                let label = crate::directory_read_status::directory_label(reason);
                let detail = crate::directory_read_status::directory_message(reason);
                #[cfg(windows)]
                let can_elevate = !fm_platform_windows::elevation::is_elevated()
                    && (fm_platform_windows::elevation::is_access_denied_error(reason)
                        || fm_platform_windows::elevation::is_access_denied_error(label)
                        || fm_platform_windows::elevation::is_access_denied_error(&detail));
                #[cfg(not(windows))]
                let can_elevate = false;
                let body = div()
                    .id("directory-read-error")
                    .size_full()
                    .min_w_0()
                    .min_h_0()
                    .p(px(theme.gap * 2.))
                    .flex()
                    .flex_col()
                    .gap(px(theme.gap))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(fm_settings::localization::tr(label)))
                    .when(!detail.is_empty(), |d| {
                        d.child(
                            div()
                                .text_size(px(theme.details_font_size))
                                .text_color(rgb(theme.muted))
                                .child(detail.clone()),
                        )
                    })
                    .when(can_elevate, |d| {
                        d.child(
                            div()
                                .mt(px(4.))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .id("directory-error-elevate-btn")
                                        .px(px(12.))
                                        .py(px(6.))
                                        .rounded(px(6.))
                                        .bg(rgb(theme.accent))
                                        .text_color(rgb(theme.on_accent))
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .cursor_pointer()
                                        .hover(|s| s.opacity(0.92))
                                        .on_click(cx.listener(|s, _, _, cx| {
                                            s.relaunch_as_administrator(cx);
                                        }))
                                        .child("以管理员身份重启并打开此文件夹"),
                                ),
                        )
                    });
                return semantic::element(body, 69614, 1, fm_platform_windows::accessibility::Role::Group,
                    fm_settings::localization::tr(label), None, None, frame)
                    .description(Some(detail)).into_any_element();
            }
        }
        let g = self.tabs[self.active].geometry;
        let list = uniform_list(
            "directory-rows",
            g.bands(self.directory_display_count(count)),
            cx.processor(move |s, bands: std::ops::Range<usize>, _, cx| {
                let g = s.tabs[s.active].geometry;
                let horizontal = -f32::from(s.tabs[s.active].horizontal.offset().x);
                let visible_columns = g.visible_columns(
                    horizontal,
                    g.viewport_width,
                    s.directory_display_count(s.count()),
                    DIRECTORY_PAGE * DIRECTORY_UI_PAGES - DIRECTORY_PAGE,
                );
                // `bands` can be 0..1 solely for GPUI measurement. Fetch only
                // the actual viewport, never the row used to measure its height.
                let handle = s.tabs[s.active].scroll.0.borrow().base_handle.clone();
                let source = g.viewport_demand(horizontal, -f32::from(handle.offset().y),
                    f32::from(handle.bounds().size.height), s.count(),
                    DIRECTORY_PAGE, DIRECTORY_UI_PAGES);
                s.request_range(source, cx);
                let layout = s.view_columns(cx);
                let theme = s.view_presentation_theme(cx);
                let alternating = s.preferences.read(cx).prefs.view.alternating_rows;
                let frame = s
                    .accessibility_frame
                    .as_ref()
                    .expect("frame before view")
                    .clone();
                bands
                    .map(|band| {
                        let mut items = Vec::new();
                        if g.kind == LayoutKind::List && visible_columns.start > 0 {
                            items.push(
                                div()
                                    .w(px(visible_columns.start as f32 * (g.item_width + g.gap)
                                        - g.gap))
                                    .h(px(g.band_height))
                                    .flex_shrink_0()
                                    .into_any_element(),
                            );
                        }
                        for index in g.sources_in_band(band, s.directory_display_count(s.count()), visible_columns.clone()) {
                            if s.inline_create_visible() && index==s.count() {
                                items.push(s.render_inline_new_item(&frame,cx));
                            } else if let Some(row) = s.row(index).cloned() {
                                items.push(s.render_view_row(index, row, g, &layout, &frame, cx));
                            } else {
                                items.push(
                                    div()
                                        .id(("loading", index))
                                        .w(px(g.item_width))
                                        .h(px(g.band_height))
                                        .flex_shrink_0()
                                        .into_any_element(),
                                );
                            }
                        }
                        let row = div()
                            .id(("view-band", band))
                            .h(px(g.band_height))
                            .w_full()
                            .flex()
                            .gap(px(g.gap))
                            .children(items);
                        // The stripe fills the table viewport; the child row's
                        // hitbox still ends at its last column.
                        if g.kind == LayoutKind::Details {
                            presentation::details_band(row, band, alternating, &theme).into_any_element()
                        } else {
                            row.into_any_element()
                        }
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(self.tabs[self.active].scroll.clone())
        // Explicit horizontal scrolling must not also move the vertical rows.
        .when(g.kind == LayoutKind::Details, |mut list| {
            list.style().restrict_scroll_to_axis = Some(true);
            list
        })
        .on_key_down(cx.listener(|s,e:&KeyDownEvent,_,cx| {
            if matches!(e.keystroke.key.as_str(),"up"|"down"|"left"|"right"|"home"|"end"|"pageup"|"pagedown") {
                s.tabs[s.active].take_viewport_control("viewport-key");
            }
            if s.view_tree_key(&e.keystroke.key,e.keystroke.modifiers,cx) {
                cx.stop_propagation();
            }
        }))
        .flex_1()
        .min_h_0();
        // Demand starts at actual viewport prepaint, never the measurement row.
        let entity = cx.weak_entity();
        let paint_marker=self.directory_paint_timing.clone();
        let projection_marker=self.directory_projection_timing.clone();
        let t=&self.tabs[self.active];
        let hidden_motion_enabled = { let theme = self.theme.read(cx); !theme.reduce_motion && theme.animation_ms != 0 };
        let hidden_reveal_deadline = if hidden_motion_enabled {
            t.view.as_ref().and_then(|view| t.hidden_visibility.deadline(view.ticket, view.query_generation))
        } else { None };
        let current = t.navigation_frame.is_none();
        let progress_marker=self.directory_progress_paint.clone();
        let interaction=if current&&crate::interaction_timing::enabled(){t.view.as_ref().map(|v|(v.ticket,v.revision,t.cache.contains_key(&t.top),t.cache.get(&t.top).is_some_and(|r|r.available&&r.entry.details.verification.verified())))}else{None};
        let projection=if current && fm_contracts::directory_timing::enabled(){t.view.as_ref().map(|v|(v.ticket,v.revision,t.total,t.session.directory.clone(),matches!(t.session.state,LoadState::Complete|LoadState::Empty),t.cache.contains_key(&t.top),t.cache.get(&t.top).is_some_and(|r|r.available&&r.entry.details.verification.verified()),t.session.state.clone(),std::time::Instant::now()))}else{None};
        let progress=if current && fm_contracts::directory_timing::enabled(){t.directory_ticket.map(|ticket|(ticket,t.session.directory.clone(),t.cache.contains_key(&t.top),t.cache.get(&t.top).is_some_and(|r|r.entry.details.verification.verified()),t.session.state.clone()))}else{None};
        let timing=if current && fm_contracts::directory_timing::enabled() && matches!(t.session.state,LoadState::Complete|LoadState::Empty) && (t.total==0||t.cache.contains_key(&t.top)) {t.directory_ticket.map(|ticket|(ticket,t.session.directory.clone()))}else{None};
        let marquee=self.render_directory_marquee(cx);
        let pointer_owner=cx.weak_entity();
        let viewport = div().relative().flex().flex_col().flex_1().min_h_0()
            .id("directory-marquee-surface")
            // Repaint only within the accepted-query window; this canvas creates no hitbox.
            .child(canvas(|_, _, _| {}, move |_, _, window, _| {
                if hidden_reveal_deadline.is_some_and(|deadline| std::time::Instant::now() < deadline) {
                    window.request_animation_frame();
                }
            }).absolute().size_full())
            .capture_any_mouse_down(cx.listener(|s,e:&MouseDownEvent,_,cx|{if e.button==MouseButton::Left{s.tabs[s.active].take_viewport_control("viewport-pointer");s.directory_pointer_down(e,cx);}}))
            .on_mouse_down(MouseButton::Left,cx.listener(|s,e:&MouseDownEvent,w,cx|{if s.directory_marquee_begin(e,w,cx){cx.stop_propagation();}}))
            .capture_any_mouse_up(cx.listener(|s,e:&MouseUpEvent,w,cx|s.directory_pointer_up(e,w,cx)))
            .on_mouse_up_out(MouseButton::Left,cx.listener(|s,e:&MouseUpEvent,w,cx|{if s.directory_marquee_finish(e,w,cx){cx.stop_propagation();}}))
            .child(canvas(move |bounds, window, cx| {
                let clipped = bounds.intersect(&window.content_mask().bounds);
                let _ = entity.update(cx, |s, cx| {s.measure_restored_viewport(clipped,cx);s.directory_marquee.viewport.set(Some(clipped));s.submit_thumbnail_viewport(clipped, window, cx)});
            }, move |_, _, window, _| {
                let owner=pointer_owner.clone();
                window.on_mouse_event(move |e:&MouseMoveEvent,phase,w,cx|{
                    if phase==DispatchPhase::Capture&&owner.update(cx,|s,cx|s.directory_marquee_update(e,w,cx)).unwrap_or(false){cx.stop_propagation();}
                });
            }).absolute().size_full())
            .child(list)
            .child(canvas({let owner=cx.weak_entity();move|bounds,window,cx|{
                let clipped=bounds.intersect(&window.content_mask().bounds);
                let _=owner.update(cx,|s,cx|s.confirm_restored_viewport(clipped,cx));bounds
            }},{
                let owner=cx.weak_entity();move|_,bounds:Bounds<Pixels>,window,_|{
                    let owner=owner.clone();window.on_mouse_event(move|e:&ScrollWheelEvent,phase,_,cx|{
                        if !current && phase==DispatchPhase::Capture && bounds.contains(&e.position) {
                            cx.stop_propagation();return;
                        }
                        if phase == DispatchPhase::Capture && bounds.contains(&e.position) {
                            let zoomed = owner.update(cx, |host, cx| {
                                if e.modifiers.control && !host.directory_marquee.active() {
                                    return host.directory_zoom(e, cx);
                                }
                                host.tabs[host.active].take_viewport_control("viewport-wheel");
                                false
                            }).unwrap_or(false);
                            if zoomed { cx.stop_propagation(); }
                        }
                    });
                }
            }).absolute().size_full())
            .child(canvas(|_,_,_|{},move|_,_,_,_|{
                if let Some((ticket,revision,rows,verified))=interaction{crate::interaction_timing::paint(ticket,revision,rows,verified);}
                if let Some((ticket,revision,total,root,complete,rows,verified,state,began))=&projection {
                    let key=(*ticket,*revision,*complete,*rows,*verified);
                    if projection_marker.get()!=Some(key){projection_marker.set(Some(key));fm_contracts::directory_timing::emit("ui_projection_paint",root,serde_json::json!({"ticket":ticket,"revision":revision,"total":total,"state":state,"top_cached":rows,"top_verified":verified,"render_to_paint_ms":began.elapsed().as_secs_f64()*1000.,"marker_kind":"cpu_paint_marker","presentation_complete":false}));}
                }
                if let Some((ticket,root,rows,verified,state))=&progress {
                    let (last,mut flags)=progress_marker.get();if last!=Some(*ticket){flags=0;}
                    if flags&1==0 {flags|=1;fm_contracts::directory_timing::emit("ui_navigation_shell_paint",root,serde_json::json!({"ticket":ticket,"state":state}));}
                    if *rows&&flags&2==0 {flags|=2;fm_contracts::directory_timing::emit("ui_visible_rows_paint",root,serde_json::json!({"ticket":ticket,"state":state}));}
                    if *verified&&flags&4==0 {flags|=4;fm_contracts::directory_timing::emit("ui_verified_rows_paint",root,serde_json::json!({"ticket":ticket,"state":state}));}
                    progress_marker.set((Some(*ticket),flags));
                }
                if let Some((ticket,root))=&timing {if paint_marker.get()!=Some(*ticket){paint_marker.set(Some(*ticket));fm_contracts::directory_timing::emit("ui_first_paint",root,serde_json::json!({"ticket":ticket}));}}}).absolute().size_full()).child(marquee);
        semantic::element(
            viewport,
            2,
            1,
            fm_platform_windows::accessibility::Role::ListBox,
            fm_settings::localization::tr("目录条目"),
            Some(semantic::Route::List),
            Some(self.focus.clone()),
            frame,
        )
        .list()
        .disabled(!current)
        .into_any_element()
    }
}

//! Native cards over the existing asynchronous index controller. No sample data.
use super::*;

#[path = "index_status_presentation.rs"]
mod status_copy;
#[cfg(all(windows, feature = "native-search-default"))]
#[path = "native_index.rs"]
mod native;
fn index_state_reason(state: &LoadState) -> &str { match state { LoadState::Partial(reason) | LoadState::Failed(reason) => reason, _ => "" } }
fn index_status_copy(state: &LoadState, paused: bool, pending: bool, reason: &str) -> status_copy::Copy {
    let kind = match state { LoadState::Unknown=>status_copy::StateKind::Unknown, LoadState::Loading=>status_copy::StateKind::Loading, LoadState::Complete=>status_copy::StateKind::Complete, LoadState::Empty=>status_copy::StateKind::Empty, LoadState::Partial(_)=>status_copy::StateKind::Partial, LoadState::Failed(_)=>status_copy::StateKind::Failed, LoadState::Cancelled=>status_copy::StateKind::Cancelled };
    status_copy::present(kind, paused, pending, index_state_reason(state), reason)
}
fn settings_index_state(state: &LoadState, paused: bool, pending: bool, reason: &str) -> String { fm_settings::localization::tr(index_status_copy(state,paused,pending,reason).title).into() }

impl Browser {
    pub(crate) fn render_settings_index_locations(
        &mut self,
        width: f32,
        frame: &semantic::Frame,
        _window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        #[cfg(all(windows, feature = "native-search-default"))]
        if crate::native_search_runtime::enabled() {
            return self.render_native_index_locations(width, frame, _window, cx);
        }
        let t = self.theme.read(cx).clone();
        let d = self.settings_design(cx);
        let roots = self
            .index_management
            .status
            .as_ref()
            .map(|status| status.roots.clone())
            .unwrap_or_default();
        for root in &roots {
            self.index_management.root_nodes.entry(root.root.id).or_insert_with(||(1u64<<45)+next());
        }
        let selected = self.index_management.selected.as_ref().and_then(|file|self.index_management.root_nodes.get(&file.id)).copied();
        let group=ui_style::ChoiceGroup::new("settings-index-root",selected,&t);
        let ids=roots.iter().filter_map(|r|self.index_management.root_nodes.get(&r.root.id).copied()).collect();
        let mut list = div().id("settings-index-root-list").w(px(width)).max_w_full().min_w_0()
            .max_h(px(360.*d.text_scale)).overflow_y_scroll().track_scroll(&self.index_management.root_scroll)
            .flex_none().flex().flex_col().gap(px(d.card_gap / 2.));
        if roots.is_empty() {
            list = list.child(self.settings_note(
                if self.index_management.status.is_some() {
                    fm_settings::localization::tr("还没有索引位置。先勾选本地磁盘，再点击“添加所选磁盘”；也可添加自定义文件夹。")
                } else {
                    fm_settings::localization::tr(match self.index_management.read_phase {
                        ReadPhase::Failed => "无法读取已添加范围，请点击“读取状态 / 重试”。",
                        _ => "正在读取已添加范围…",
                    })
                },
                cx,
            ));
        }
        if self.index_management.read_phase == ReadPhase::Failed {
            let detail=fm_settings::localization::render(&self.index_management.notice);
            list=list.child(self.settings_note(&detail,cx));
        }
        for root in roots {
            let file = root.root;
            let path = file.path.display().to_string();
            let id = self.index_management.root_nodes[&file.id];
            let detail = fm_settings::localization::format("{} · 已发布 {} 条记录", &[("0", format!("{}", settings_index_state(&root.state, root.paused, root.work_pending, &root.reason))), ("1", format!("{}", root.entries))]);
            let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok().and_then(|d| u64::try_from(d.as_millis()).ok());
            let scan_detail = status_copy::scan_progress_copy(root.scan_progress.as_ref().map(|p| (p.accepted_entries, p.last_progress_unix_ms)), now_ms, fm_settings::localization::current());
            let preview = div()
                .w_full()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(d.card_gap))
                .child(ui_style::glyph(
                    crate::ui_catalog::Glyph::Folder,
                    ui_style::Typography::ICON,
                    t.muted,
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(self.settings_note(&detail, cx))
                        .child(self.settings_note(&scan_detail, cx))
                        .child(self.settings_note(fm_settings::localization::tr(index_status_copy(&root.state, root.paused, root.work_pending, &root.reason).next), cx))
                        .when_some(status_copy::phase(&root.reason).map(|(_,phase)|phase.to_owned()), |body,phase| body.child(self.settings_note(&phase,cx))),
                );
            list = list.child(group.item(
                id,
                self.settings_group_selection_tile(
                    id,
                    &path,
                    self.index_management.selected.as_ref() == Some(&file),
                    true,
                    width,
                    preview,
                    move |s, cx| {
                        if !s.index_management.status.as_ref().is_some_and(|status|status.roots.iter().any(|r|r.root==file)){return;}
                        s.index_management.flow.cancel_cold_reconciliation();
                        s.index_management.selected = Some(file.clone());
                        s.settings_search_index_update(|ui| { ui.maintenance_action = None; ui.diagnostics_open = false; }, cx);
                    },
                    cx,
                ),
            ));
        }
        let selected_roots = self.settings_keyboard_choices(ids, group.finish(list), cx);
        let mut disks=div().w_full().min_w_0().flex().flex_wrap().gap(px(d.card_gap / 2.));
        for (i,path) in self.index_management.drives.clone().into_iter().enumerate() {
            let label=path.display().to_string();
            let registered=self.index_management.status.as_ref().is_some_and(|s|s.roots.iter().any(|r|r.root.path==path));
            let checked=registered || self.index_management.drive_draft.contains(&path);
            disks=disks.child(self.settings_available_choice((1u64<<44)+53800+i as u64,&label,checked,!registered,
                move |s,cx| {if !s.index_management.drive_draft.remove(&path){s.index_management.drive_draft.insert(path.clone());}cx.notify();},cx));
        }
        if self.index_management.drives.is_empty(){disks=disks.child(self.settings_note(fm_settings::localization::tr("未发现可用的固定本地磁盘；可使用自定义文件夹。"),cx));}
        let actions=div().w_full().min_w_0().flex().flex_wrap().gap(px(d.card_gap/2.))
            .child(self.settings_button((1u64<<44)+53830,fm_settings::localization::tr("添加所选磁盘"),
                !self.index_management.drive_draft.is_empty()&&self.index_command_state("index-disks",cx).enabled,
                |s,cx|s.index_add_selected_disks(cx),cx))
            .child(self.settings_button(53775,fm_settings::localization::tr("自定义文件夹…"),self.index_command_state("index-pick",cx).enabled,|s,cx|s.index_pick_directory(cx),cx))
            .child(self.settings_search_command("index-refresh",fm_settings::localization::tr("刷新状态"),|s,cx|s.submit_index(IndexAction::Inspect,cx),cx));
        let picker_reason = self.index_command_state("index-pick", cx).disabled_reason;
        let exclusion_summary = self
            .index_management
            .status
            .as_ref()
            .map(|status| {
                fm_settings::localization::format("已保存 {} 条排除规则 · 修订 {}", &[("0", format!("{}", status.exclusions.rules.len())), ("1", format!("{}", status.exclusions.revision))])
            })
            .unwrap_or_else(|| fm_settings::localization::tr("读取状态后显示已保存的排除规则数量。").into());
        let exclusions = self.render_index_exclusions(width, frame, cx);
        let mut rows = vec![self.settings_subtitle(fm_settings::localization::tr("本地磁盘"),cx).into_any_element(),disks.into_any_element(),actions.into_any_element(),
            self.settings_subtitle(fm_settings::localization::tr("已添加范围"), cx).into_any_element(),
            selected_roots.into_any_element()];
        if let Some(reason) = picker_reason { rows.push(self.settings_note(&reason, cx).into_any_element()); }
        rows.extend([
            self.settings_note(fm_settings::localization::tr("全局搜索仅覆盖已添加范围；当前文件夹搜索由搜索栏范围决定。构建尚未完成时，搜索可能遗漏结果。"), cx).into_any_element(),
            self.settings_divider(cx).my(px(d.card_gap / 2.)).into_any_element(),
            self.settings_subtitle(fm_settings::localization::tr("排除位置与规则"), cx).into_any_element(),
            self.settings_note(&exclusion_summary, cx).into_any_element(), exclusions,
        ]);
        div().w(px(width)).max_w_full().min_w_0().flex_none().block()
            .when(crate::TRACE.get().is_some(), |body| body.on_children_prepainted(
                |bounds, _, _| crate::record(serde_json::json!({"event": "settings_view_layout", "target": "index-location-rows", "children": bounds.into_iter().map(|b| [f32::from(b.left()), f32::from(b.top()), f32::from(b.size.width), f32::from(b.size.height)]).collect::<Vec<_>>() }))))
            .children(rows.into_iter().enumerate().map(|(i, row)|
                div().w(px(width)).min_w_0().mt(px(if i == 0 { 0. } else { d.card_gap / 2. })).child(row)))
            .into_any_element()
    }

    pub(crate) fn render_settings_index_status(
        &mut self,
        width: f32,
        frame: &semantic::Frame,
        cx: &mut Context<Self>,
    ) -> AnyElement {

        let d = self.settings_design(cx);
        let inner = (width - d.card_padding * 2. - 2.).max(0.);
        let presentation = self.settings_search_index_state(cx);
        let status = self.index_management.status.as_ref();
        let (entries, size, state, snapshot_detail) = if let Some(status) = status {
            let entries = status.roots.iter().map(|root| root.entries as u64).sum::<u64>();
            let loading = status
                .roots
                .iter()
                .filter(|root| root.work_pending)
                .count();
            let attention = status
                .roots
                .iter()
                .filter(|root| {
                    matches!(
                        root.state,
                        LoadState::Unknown | LoadState::Partial(_) | LoadState::Failed(_) | LoadState::Cancelled
                    )
                })
                .count();
            let paused = status.roots.iter().filter(|root| root.paused).count();
            let state = if status.startup_recovery.is_some() {fm_settings::localization::tr("后台状态需核对").into()} else if status.roots.is_empty() {
                fm_settings::localization::tr("尚未登记").into()
            } else {
                fm_settings::localization::format("待处理 {loading} · 需检查 {attention} · 暂停或释放 {paused}", &[("loading", format!("{}", loading)), ("attention", format!("{}", attention)), ("paused", format!("{}", paused))])
            };
            (
                if status.startup_recovery.is_some(){"—".to_string()}else{entries.to_string()},
                format!("{:.2} MiB", status.database_bytes as f64 / 1048576.),
                state,
                fm_settings::localization::format("{count} 个登记位置 · {capacity} · 记录数按登记位置相加，重叠目录可能重复。", &[("count",status.roots.len().to_string()),("capacity",if status.automatic_capacity {fm_settings::localization::tr("自动按可用空间增长").into()} else {fm_settings::localization::tr("保留自定义容量限制，可在下方切换自动增长").into()})]),
            )
        } else {
            (
                "—".to_string(),
                "—".to_string(),
                fm_settings::localization::tr(self.index_management.read_phase.label()).into(),
                fm_settings::localization::tr("先选择磁盘或文件夹。构建时更新进度，空闲时保持页面稳定。").into(),
            )
        };
        let spoken = fm_settings::localization::format("已发布记录 {entries}；数据库大小 {size}；状态 {state}", &[("entries", format!("{}", entries)), ("size", format!("{}", size)), ("state", format!("{}", state))]);
        // The two numeric summaries share a row; long real status text owns
        // the next row. Narrow cards retain a single natural-height column.
        let stat_width = if inner >= 280. * d.text_scale {
            ((inner - d.card_gap) / 2.).floor()
        } else {
            inner
        };
        let theme = self.theme.read(cx).clone();
        let stat_border = rgb(ui_style::blend(theme.border, theme.panel, 0.56));
        let stat_bg = ui_style::surface(&theme, theme.canvas);
        let stat_radius = ui_style::CornerRadii::new(&theme).control;
        let stats = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_wrap()
            .gap(px(d.card_gap))
            .children(
                [(fm_settings::localization::tr("已发布记录"), entries), (fm_settings::localization::tr("数据库大小"), size), (fm_settings::localization::tr("构建状态"), state)]
                    .into_iter()
                    .enumerate().map(|(index, (label, value))| {
                        div()
                            .w(px(if index == 2 { inner } else { stat_width }))
                            .max_w_full()
                            .min_w_0()
                            .px(px(12.))
                            .py(px(10.))
                            .rounded(px(stat_radius))
                            .border_1()
                            .border_color(stat_border)
                            .bg(stat_bg)
                            .flex_none().flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(self.settings_note(label, cx))
                            .child(self.settings_subtitle(&value, cx).when(index < 2, |el| el.font_family("Consolas")))
                    }),
            );
        let stats = semantic::element(
            stats,
            1450,
            1,
            fm_platform_windows::accessibility::Role::Label,
            fm_settings::localization::tr("索引状态"),
            None,
            None,
            frame,
        )
        .value(spoken);
        let selected = status
            .and_then(|status| {
                self.index_management
                    .selected
                    .as_ref()
                    .and_then(|file| status.roots.iter().find(|root| root.root == *file))
            })
            .map(|root| {
                (
                    root.root.clone(),
                    settings_index_state(&root.state, root.paused, root.work_pending, &root.reason),
                    root.cursor_committed,
                )
            });
        let selected_phase = status.and_then(|status| self.index_management.selected.as_ref().and_then(|file| status.roots.iter().find(|root| root.root == *file))).and_then(|root| status_copy::phase(&root.reason).map(|(_,phase)|phase.to_owned()));
        let selected_diagnostic = status.and_then(|status| self.index_management.selected.as_ref().and_then(|file| status.roots.iter().find(|root| root.root == *file)))
            .map(|root| fm_settings::localization::format("位置：{}\n后台状态：{:?} · paused={} · work_pending={}\n{}", &[("0", (root.root.path.display()).to_string()), ("1:?", format!("{:?}", root.state)), ("2", (root.paused).to_string()), ("3", (root.work_pending).to_string()), ("4", (fm_settings::localization::format("{}\n\n扫描批次快照：{:?}", &[("0", status_copy::diagnostic(index_state_reason(&root.state), &root.reason)), ("1:?", format!("{:?}", root.scan_progress))])).to_string())]));
        let selected_detail = selected
            .as_ref()
            .map(|(file, state, _)| format!("{} · {state}", file.path.display()))
            .unwrap_or_else(|| fm_settings::localization::tr("在左侧选择一个索引位置以管理任务。").into());
        let storage_budget=status.and_then(|s|s.storage.clone().map(|disk|(s.budget_bytes,s.automatic_capacity,s.capacity_limit_bytes(),disk)));
        let incomplete = status.is_some_and(|status| status.roots.is_empty() || status.roots.iter().any(|root|
            policy::incomplete(matches!(root.state, LoadState::Complete), matches!(root.state, LoadState::Empty))));
        let notice = if self.index_management.read_phase == ReadPhase::Failed {
            fm_settings::localization::format("读取或请求失败；下方数据可能已过期。请读取状态 / 重试。{}", &[("0", (fm_settings::localization::render(&self.index_management.notice)).to_string())])
        } else { fm_settings::localization::render(&self.index_management.notice) };
        let notice = semantic::element(
            self.settings_note(&notice, cx),
            1451,
            1,
            fm_platform_windows::accessibility::Role::Label,
            fm_settings::localization::tr("索引管理结果"),
            None,
            None,
            frame,
        )
        .value(notice);
        let paused=selected.as_ref().is_some_and(|(file,_,_)|status.is_some_and(|s|s.roots.iter().any(|r|r.root==*file&&r.paused)));
        let actions=div().w_full().min_w_0().flex().flex_wrap().gap(px(d.card_gap/2.))
            .when(selected.is_some(),|body|body
                .child(self.settings_search_command("index-change",fm_settings::localization::tr("修改位置…"),|s,cx|s.index_change_selected(cx),cx))
                .child(if paused {
                    self.settings_search_command("index-resume",fm_settings::localization::tr("恢复构建"),|s,cx|s.index_target(3,cx),cx)
                } else {
                    self.settings_search_command("index-cancel",fm_settings::localization::tr("暂停构建"),|s,cx|s.index_target(2,cx),cx)
                }));
        let mut body = vec![stats.into_any_element(),
            self.settings_note(&snapshot_detail,cx).into_any_element(),
            self.settings_note(fm_settings::localization::tr("记录数为已发布记录，不是实时扫描进度；有待处理任务时，具体进度尚未知。"),cx).into_any_element(),
            self.settings_subtitle(fm_settings::localization::tr("当前构建目标"),cx).into_any_element(),
            self.settings_note(&selected_detail,cx).into_any_element(),actions.into_any_element()];

        if let Some(phase) = selected_phase { body.push(self.settings_note(&phase,cx).into_any_element()); }
        if let Some(mut detail) = selected_diagnostic {
            if let Some(raw) = status.and_then(|s| s.startup_recovery.as_ref()) { detail.push_str(fm_settings::localization::tr("\n\n后台补充诊断：\n")); detail.push_str(raw); }
            body.push(self.settings_button(crate::button_ids::node("index-diagnostics"),
                if presentation.diagnostics_open { fm_settings::localization::tr("收起诊断详情") } else { fm_settings::localization::tr("展开诊断详情") }, true,
                |s,cx| s.settings_search_index_update(|ui| ui.diagnostics_open = !ui.diagnostics_open, cx), cx));
            if presentation.diagnostics_open { body.push(self.settings_note(&detail, cx).into_any_element()); }
        }

        #[cfg(all(windows,feature="experimental-compact-index"))]
        if let Some(usage)=fm_application::compact_product_owner::storage_summary(){body.push(self.settings_note(&usage,cx).into_any_element());}
        if let Some(recovery)=status.filter(|s|s.startup_recovery.is_some()) {
            let expected=recovery.budget_bytes;
            if let Some(limit)=recovery.configured_budget_bytes {
                let detail=fm_settings::localization::format("原自定义上限 {limit} MiB · 主库已用 {used} MiB",&[("limit",format!("{:.2}",limit as f64/1048576.)),("used",format!("{:.2}",recovery.database_bytes as f64/1048576.))]);
                body.push(self.settings_note(&detail,cx).into_any_element());
            }
            body.push(self.settings_note(fm_settings::localization::tr("后台提供了恢复或存储诊断。请选中位置并展开诊断详情核对；不会因此推断为容量上限或实际正在扫描。"),cx).into_any_element());
            let label=if recovery.automatic_capacity {fm_settings::localization::tr("重试索引升级")} else {fm_settings::localization::tr("改为自动增长并继续升级")};
            body.push(self.settings_search_command("index-budget",fm_settings::localization::tr(label),move|s,cx|s.index_use_automatic_capacity(expected,cx),cx));
            if recovery.configured_budget_bytes.is_some() {
                body.push(self.settings_button(crate::button_ids::node("index-quota-keep"),fm_settings::localization::tr("保留自定义上限并尝试升级"),self.index_command_state("index-budget",cx).enabled,move|s,cx|s.index_keep_quota_and_retry(expected,cx),cx));
            }
        }
        if let Some((expected,automatic,limit,disk))=storage_budget.filter(|_|status.is_none_or(|s|s.startup_recovery.is_none())) {
            let total=disk.main_file_bytes.checked_add(disk.wal_bytes).and_then(|v|v.checked_add(disk.shm_bytes));
            let detail=fm_settings::localization::format("索引文件 {total} MiB（主库 / WAL / SHM）· 所在卷可用 {free} MiB",&[("total",total.map(|n|format!("{:.2}",n as f64/1048576.)).unwrap_or_else(||"—".into())),("free",format!("{:.0}",disk.available_bytes as f64/1048576.))]);
            body.push(self.settings_note(&detail,cx).into_any_element());
            if automatic {
                body.push(self.settings_note(fm_settings::localization::tr("自动按可用空间增长；空间不足时暂停写入，保留已提交记录。"),cx).into_any_element());
            } else {
                let label=fm_settings::localization::format("当前自定义上限 {limit} MiB，可能阻止继续构建。",&[("limit",limit.map(|n|format!("{:.0}",n as f64/1048576.)).unwrap_or_else(||"—".into()))]);
                body.push(self.settings_note(&label,cx).into_any_element());
                body.push(self.settings_search_command("index-budget",fm_settings::localization::tr("改为自动按可用空间增长"),move|s,cx|s.index_use_automatic_capacity(expected,cx),cx));
            }
            body.push(self.settings_note(fm_settings::localization::tr("临时文件另行检查空间；容量变更后可重试失败的索引任务。"),cx).into_any_element());
        }
        if incomplete { body.push(self.settings_note(fm_settings::localization::tr("索引尚不完整：搜索可能遗漏结果。等待构建完成，或选择失败 / 已取消的范围后重试。"), cx).into_any_element()); }
        body.extend([
            self.settings_note(fm_settings::localization::tr("暂停会停止扫描并保存停止状态；恢复会重新扫描，不承诺断点续扫。移除只清理私有索引，不删除磁盘文件。"),cx).into_any_element(),
            notice.into_any_element()]);
        if selected.is_some() {
            let maintenance_actions = div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_wrap()
                .gap(px(d.card_gap / 2.))
                .child(self.settings_search_command(
                    "index-rebuild",
                    fm_settings::localization::tr("重建选中索引"),
                    |s, cx| {
                        if let Some(file) = s.index_management.selected.clone() {
                            s.settings_search_index_update(
                                |ui| ui.maintenance_action = Some(IndexAction::Rebuild(file)),
                                cx,
                            );
                        }
                    },
                    cx,
                ))
                .child(self.settings_search_command(
                    "index-remove",
                    fm_settings::localization::tr("移除选中登记"),
                    |s, cx| {
                        if let Some(file) = s.index_management.selected.clone() {
                            s.settings_search_index_update(
                                |ui| ui.maintenance_action = Some(IndexAction::Remove(file)),
                                cx,
                            );
                        }
                    },
                    cx,
                ));
            body.push(maintenance_actions.into_any_element());
            body.push(self.settings_note(
                fm_settings::localization::tr("重建会重新生成选中位置的索引；移除会清除该位置的私有索引登记和记录。两项操作均先确认目标。"),
                cx,
            ).into_any_element());
            if let Some(action) = presentation.maintenance_action {
                let (file, key, label, detail) = match &action {
                    IndexAction::Rebuild(file) => (
                        file,
                        "index-rebuild",
                        fm_settings::localization::tr("确认重建"),
                        fm_settings::localization::tr("将重新生成此位置的索引并请求后台构建。"),
                    ),
                    IndexAction::Remove(file) => (
                        file,
                        "index-remove",
                        fm_settings::localization::tr("确认移除登记"),
                        fm_settings::localization::tr("将清除此位置的私有索引登记和记录；原文件保留。"),
                    ),
                    _ => unreachable!("only rebuild and remove are staged by this page"),
                };
                let target = file.clone();
                let target_current = self.index_management.selected.as_ref() == Some(file)
                    && self
                        .index_management
                        .status
                        .as_ref()
                        .is_some_and(|status| status.roots.iter().any(|root| root.root == *file));
                let command = self.index_command_state(key, cx);
                let enabled = target_current && command.enabled;
                let target_detail = fm_settings::localization::format("目标：{}。{detail}", &[("0", format!("{}", file.path.display())), ("detail", format!("{}", detail))]);
                let reason = if target_current {
                    command.disabled_reason
                } else {
                    Some(fm_settings::localization::tr("维护目标已改变，请取消后重新选择。").into())
                };
                let confirmation = div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(d.card_gap / 2.))
                    .child(self.settings_note(&target_detail, cx))
                    .when_some(reason, |body, reason| body.child(self.settings_note(&reason, cx)))
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .flex_wrap()
                            .gap(px(d.card_gap / 2.))
                            .child(self.settings_button(
                                53773,
                                label,
                                enabled,
                                move |s, cx| {
                                    // Recheck the captured identity and command at execution time.
                                    let valid = s.index_management.selected.as_ref() == Some(&target)
                                        && s.index_management
                                            .status
                                            .as_ref()
                                            .is_some_and(|status| status.roots.iter().any(|root| root.root == target))
                                        && s.index_command_state(key, cx).enabled;
                                    s.settings_search_index_update(|ui| ui.maintenance_action = None, cx);
                                    if valid {
                                        s.submit_index(action.clone(), cx);
                                    } else {
                                        s.index_management.notice =
                                            UiText::message("维护目标或状态已改变，未提交请求；请重新读取状态。");
                                        cx.notify();
                                    }
                                },
                                cx,
                            ))
                            .child(self.settings_button(
                                53774,
                                fm_settings::localization::tr("取消确认"),
                                true,
                                |s, cx| s.settings_search_index_update(|ui| ui.maintenance_action = None, cx),
                                cx,
                            )),
                    );
                body.push(confirmation.into_any_element());
            }
        }
        if self.index_management.read_phase == ReadPhase::Failed && self.directories.client.uses_product_index() {
            body.push(self.settings_note(policy::reset_unavailable(true,0).unwrap(),cx).into_any_element());
        }
        if self.index_management.read_phase == ReadPhase::Failed && !self.directories.client.uses_product_index() {
            let reset = self.settings_search_command(
                "index-reset",
                fm_settings::localization::tr("重启索引服务"),
                |s, cx| {
                    s.index_management.notice = match s.directories.client.reset_index_background() {
                        Ok(()) => UiText::message("已请求重启索引服务；请点击读取状态 / 重试。"),
                        Err(error) => error.into(),
                    };
                    cx.notify();
                },
                cx,
            );
            let reset_reason = self.index_command_state("index-reset", cx).disabled_reason;
            body.push(self.settings_inline_row(fm_settings::localization::tr("故障恢复"), fm_settings::localization::tr("读取状态持续失败时，可重启索引服务后重试。"), inner, reset, cx).into_any_element());
            if let Some(reason)=reset_reason {body.push(self.settings_note(&reason,cx).into_any_element());}

        }
        // Natural block flow keeps expanded maintenance rows inside the card and scroll extent.
        let body=div().w_full().min_w_0().children(body.into_iter().enumerate().map(|(i,child)|
            div().w_full().min_w_0().mt(px(if i==0 {0.} else {d.card_gap})).child(child)));
        self.settings_card("settings-index-status", fm_settings::localization::tr("构建状态与位置管理"), width, body, cx)
            .into_any_element()
    }
}

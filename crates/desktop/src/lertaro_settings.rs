//! Normal Search settings source chooser. Selection changes no running index.
use super::*;
use crate::search_process_index::{Control as IndexControl, Outcome};
use std::path::Path;
use fm_settings::localization::{format as localized, lookup, render as local_text, tr};
#[path="live_drive_batch_selection.rs"]mod drive_batch_selection;
#[path="live_index_presentation.rs"]mod index_presentation;
fn output_available(path: &std::path::Path, choices: &crate::lertaro_live_setup::drive_choices::Snapshot) -> bool {
    path.to_str().and_then(|s| s.get(..3)).is_some_and(|root| {
        choices.drives.iter().any(|drive| drive.supported && drive.root.to_string_lossy().eq_ignore_ascii_case(root))
    })
}

// Legacy index workers publish stable status strings. Project their known
// text at render time without translating paths or unfamiliar diagnostics.
fn display_index_detail(message: &str) -> String {
    let language = fm_settings::localization::current();
    if let Some(text) = lookup(language, message) {
        return text.to_owned();
    }
    if let Some((head, detail)) = message.split_once('；') {
        if let Some(text) = lookup(language, head) {
            return format!("{text} · {}", lookup(language, detail).unwrap_or(detail));
        }
    }
    message.to_owned()
}

impl Browser{
 pub(crate) fn send_index_control(&self, command: IndexControl, cx: &mut Context<Self>,
    apply: impl FnOnce(&mut Browser, Outcome, &mut Context<Self>) + 'static,
 ) -> bool {
    let Some(task) = crate::search_process::index_command(command, cx) else { return false; };
    cx.spawn(async move |owner, cx| {
        let result = task.await;
        let _ = owner.update(cx, |host, cx| {
            match result {
                Ok(outcome) => apply(host, outcome, cx),
                Err(error) => host.index_management.notice = UiText::from(error),
            }
            cx.notify();
        });
    }).detach();
    true
 }

 fn index_batch_feedback(&mut self, outcome: Outcome, cx: &mut Context<Self>) {
    self.settings_search_index_update(|ui| {
        ui.live_checked_drives.retain(|root| !outcome.batch.iter().any(|(other, result)| other == root && result.is_ok()));
        ui.live_batch_results = outcome.batch.into_iter()
            .map(|(root, result)| (root, result.err().unwrap_or_else(|| "已提交".into()))).collect();
    }, cx);
 }

 fn cancel_index_queue(&mut self, root: Option<PathBuf>, cx: &mut Context<Self>) {
    if self.send_index_control(IndexControl::CancelQueued(root.clone()), cx, |host, outcome, _| {
        let count = outcome.cancelled.unwrap_or_default().to_string();
        host.index_management.notice = UiText::format("已取消 {count} 个排队任务", &[("count", count)]);
    }) { return; }
    if let Some(root) = root {
        self.cancel_queued_lertaro_drive(root, cx);
    } else {
        let count = crate::lertaro_live_setup::cancel_queued_all().to_string();
        self.index_management.notice = UiText::format("已取消 {count} 个排队任务", &[("count", count)]);
        cx.notify();
    }
 }

 pub(crate) fn render_lertaro_source_settings(&mut self,cx:&mut Context<Self>)->AnyElement{
  crate::lertaro_retired_preview::retain_page(Some(self.tabs[self.active].session.id));
  let busy=self.index_management.picker.is_some();
  let valid=self.live_protection(cx).is_ok();
  let advanced=self.settings_search_index_state(cx).live_advanced_open;
  let page_state=self.settings_search_index_state(cx);
  let draft=page_state.live_selected_drive;
  let checked=page_state.live_checked_drives;
  let selected=draft.clone().or_else(crate::lertaro_startup::active_verified_v1_root);
  let root=selected.clone();
  let mut batch=Vec::new();
   let mut resumable=Vec::new();
    let mut all_ready=Vec::new();
    let mut expired=Vec::new();
  let choices=crate::lertaro_live_setup::drive_choices::snapshot();
  let output_parent=self.selected_lertaro_output_parent(cx);
  let output_ready = output_available(&output_parent, &choices);
  let destination_locked=crate::lertaro_live_setup::busy()||crate::lertaro_live_ui::installed();
  let queued_count=choices.drives.iter().filter(|d|crate::lertaro_live_setup::queued_for(&d.root)).count();let mut body=div().w_full().min_w_0().flex().flex_col().gap_2()
   .child(div().w_full().flex().items_center().gap_2()
    .child(div().flex_1().min_w_0().child(self.settings_note(&localized("索引位置：{path}", &[("path", output_parent.display().to_string())]),cx)))
    .child(self.settings_button(53694,tr("更改位置"),!busy&&!destination_locked,|s,cx|s.choose_lertaro_output_parent(cx),cx)))
   ;
  {
   use crate::lertaro_approved_launcher::index_access;
   let status = index_access::status();
   let (enabled, approval_busy, feedback) = if crate::search_process::manager() {
       crate::search_process_index::observe(|view| (view.approval_enabled, view.approval_busy, view.approval_feedback.clone()))
   } else {
       (status.enabled(), status.busy(), status.feedback().map(str::to_owned))
   };
   let label = tr("自动恢复索引");
   let toggle = self.settings_toggle_available(53701, label, enabled,
     !approval_busy && !busy && self.session_closing.is_none(),
     |host,cx| host.toggle_index_resume(cx), cx);
   body = body.child(div().w_full().min_w_0().flex().items_center().gap_2()
     .child(div().flex_1().min_w_0().flex().items_center().flex_wrap().gap_2()
       .child(self.settings_subtitle(label, cx))
       .when_some(feedback, |row, message| row.child(self.settings_note(&display_index_detail(&message), cx))))
     .child(toggle));
  }
  if !choices.loading&&!output_ready{body=body.child(self.settings_note(tr("保存位置不可用。请选择本地 NTFS 磁盘。"),cx));}
  for (i,drive) in choices.drives.iter().enumerate(){
   let path=drive.root.clone();let selected=drive_batch_selection::contains(&checked,&path);

   let prep_message=crate::lertaro_live_setup::message_for(&path);
   let drive_live=crate::lertaro_live_ui::snapshot_for(&drive.root);
   let drive_busy=crate::lertaro_live_setup::busy_for(&drive.root);
   let queued=crate::lertaro_live_setup::queued_for(&drive.root);
   let installed=crate::lertaro_live_ui::installed_for(&drive.root);
   let serving=crate::lertaro_startup::serving_static_for(&path);
   let known=crate::lertaro_startup::verified_summary_for(&path);let metadata=known.is_some();let saved=known.filter(|_|serving);let phase=index_presentation::phase(queued,drive_busy,installed,&drive_live.label,&prep_message,serving,drive.supported);
    let can_resume = drive_live.can_start || (phase != "日志已过期" && serving && crate::lertaro_live_ui::retry_closed_for(&path));
   let intent=index_presentation::eligible(drive.supported,queued||drive_busy,installed,metadata,serving,drive_live.can_build,can_resume);
   let start_ready=match intent {
     Some(index_presentation::Start::Resume) if installed && !crate::lertaro_live_ui::retry_closed_for(&path) =>
       crate::lertaro_live_setup::output_path_for(&path).is_some(),
     Some(index_presentation::Start::Resume) => output_ready
         || crate::lertaro_startup::resume_output_volume(&path).is_some_and(|p| output_available(&p, &choices)),
     Some(index_presentation::Start::Build) => output_ready,
     None => false,
   };
   let selected=selected&&start_ready;let enabled=!busy&&start_ready;
   if intent==Some(index_presentation::Start::Resume)&&start_ready {
     resumable.push((path.clone(), index_presentation::Start::Resume));
   }
    if let Some(want) = intent.filter(|_| start_ready) {
           if want == index_presentation::Start::Build { all_ready.push((path.clone(), want)); }
     if selected { batch.push((path.clone(),want)); }
    }
   let theme=self.theme.read(cx).clone();
   let report=index_presentation::scan_report(phase,drive_live.telemetry.stale,drive_live.telemetry.scan_heartbeat_age_ms,drive_live.telemetry.scanned_files.is_some()||drive_live.telemetry.scanned_directories.is_some());
   let shown=report.label(phase);
   let mut row=div().w_full().min_w_0().flex().items_center().flex_wrap().gap_2()
    .child(div().w(px(72.)).flex_shrink_0().child(self.settings_available_choice((1u64<<44)+53900+i as u64,&path.display().to_string(),selected,enabled,move|s,cx|s.settings_search_index_update(|ui|{drive_batch_selection::toggle(&mut ui.live_checked_drives,path.clone());ui.live_selected_drive=Some(path.clone());},cx),cx)))
    .child(div().flex_1().min_w(px(120.)).child(
     self.settings_note(tr(shown),cx).id(("live-index-state",i as u64)).w_full().whitespace_normal()
      .tooltip({let detail = if installed && !queued { display_index_detail(&drive_live.label) }
      else { display_index_detail(&prep_message) };
      let detail = if detail.is_empty() { tr(shown).to_owned() } else { detail };let theme=self.theme.read(cx).clone();move|_,cx|cx.new(|_|ui_style::Hint{text:detail.clone(),theme:theme.clone()}).into()})));

   let action_root=drive.root.clone();
   let action=if queued{Some(self.settings_button(53950+i as u64,tr("取消排队"),true,move|s,cx|s.cancel_index_queue(Some(action_root.clone()),cx),cx))}
    else if drive_busy&&!installed{Some(self.settings_button(53950+i as u64,tr("取消准备"),true,move|s,cx|s.live_index_action_for(action_root.clone(),crate::lertaro_live_ui::Action::Cancel,cx),cx))}
    else if phase=="正在停止"{None}
    else if matches!(phase,"实时更新"|"尚未接入实时查询")&&drive_live.can_stop{Some(self.settings_button(54050+i as u64,tr("停止更新"),true,move|s,cx|s.live_index_action_for(action_root.clone(),crate::lertaro_live_ui::Action::Stop,cx),cx))}
    else if drive_live.can_cancel||drive_busy{Some(self.settings_button(54050+i as u64,tr("取消任务"),true,move|s,cx|s.live_index_action_for(action_root.clone(),crate::lertaro_live_ui::Action::Cancel,cx),cx))}
    else if let Some(want)=intent{Some(self.settings_button(54150+i as u64,tr(match want{index_presentation::Start::Resume=>"恢复实时更新",index_presentation::Start::Build=>"建立索引"}),valid&&start_ready&&!busy&&self.session_closing.is_none(),move|s,cx|s.start_lertaro_requests(vec![(action_root.clone(),want)],false,cx),cx))}
    else if phase=="日志已过期"&&saved.is_some()&&crate::lertaro_live_ui::retry_closed_for(&drive.root){Some(self.settings_button(54150+i as u64,tr("重新建立"),valid&&output_ready&&!busy&&self.session_closing.is_none(),move|s,cx|s.rebuild_lertaro_drive(action_root.clone(),cx),cx))}else{None};

   row=row.child(self.render_lertaro_compact_progress(i as u64,&drive_live,saved.as_ref(),phase,report,cx))
    .children(action);
   let detail = if matches!(phase, "可搜索 · 未实时更新" | "需要处理")
       && intent == Some(index_presentation::Start::Resume) && !prep_message.is_empty()
       && !prep_message.starts_with("本次启动阶段已结束，") {
    Some(prep_message.as_str())
    } else if phase == "同步超时" {
     Some("同步超时。可以重试。")
    } else if phase == "日志已过期" {
    if drive.supported && serving && !drive_busy && !queued && crate::lertaro_live_ui::retry_closed_for(&drive.root) {
     expired.push(drive.root.clone());
    }
    if drive_live.label.contains("代码 journal_recreated") {
     Some("磁盘日志已重置。重新建立可恢复更新。")
    } else {
     Some("所需日志已过期。重新建立可恢复更新。")
    }
    } else if phase=="内存预算不足" {
     Some("索引已达到内存上限。可以重试。")
    } else if phase=="等待授权" {
    Some("等待 Windows 授权。")
   } else if phase == "需要处理" && serving && crate::lertaro_live_ui::retry_closed_for(&drive.root) {
     Some("旧索引可搜索。实时更新需要授权。")
   } else if matches!(phase,"需要处理"|"内存分配失败"|"写入预算不足"|"磁盘空间不足"|"已取消") {
    if !drive_live.label.is_empty() && installed {Some(drive_live.label.as_str())}
    else {Some(prep_message.as_str()).filter(|message|!message.is_empty())}
   } else {None};
   body=body.child(div().w_full().min_w_0().flex().flex_col().gap(px(8.))
    .p(px(10.)).rounded(px(crate::ui_style::CornerRadii::new(&theme).surface)).bg(ui_style::surface(&theme,theme.panel))
    .border_1().border_color(rgba((theme.border<<8)|0x65))
    .child(row).children(detail.map(|message|self.settings_note(&display_index_detail(message),cx))));
  }
  if choices.loading{body=body.child(self.settings_note(tr("正在读取已连接磁盘…"),cx));}
  else if choices.drives.is_empty(){body=body.child(self.settings_note(tr("未发现已连接磁盘。请检查连接后刷新。"),cx));}
  if let Some(error)=choices.error{body=body.child(self.settings_note(&display_index_detail(&error),cx));}
  if let Some(root)=root.as_ref().filter(|p|!choices.drives.iter().any(|d|&d.root==*p)){body=body.child(self.settings_note(&localized("找不到磁盘 {path}。", &[("path", root.display().to_string())]),cx));}
  // Natural-width actions wrap on narrow cards without changing command routes.
  let actions=div().w_full().min_w_0().flex().flex_wrap().items_center().gap_2()
   .child(div().flex_none().max_w_full().font_weight(FontWeight::SEMIBOLD).child(self.settings_button(53686,&local_text(&index_presentation::batch_label(batch.len())),valid&&!batch.is_empty()&&!busy&&self.session_closing.is_none()&&crate::lertaro_live_setup::payload_available(),move|s,cx|s.start_lertaro_requests(batch.clone(),true,cx),cx)))
   .child(div().flex_none().max_w_full().child(self.settings_button(53693,tr("刷新磁盘列表"),!choices.loading,|_,cx|{crate::lertaro_live_setup::drive_choices::refresh();cx.notify();},cx)))
   .when(queued_count>0,|d|d.child(div().flex_none().max_w_full().child(self.settings_button(53695,&localized("取消排队（{count} 盘）", &[("count", queued_count.to_string())]),!busy,|s,cx|s.cancel_index_queue(None,cx),cx))));
   let mut actions=actions;
   if !all_ready.is_empty() {
    let label = localized("建立全部索引（{count} 盘）", &[("count", all_ready.len().to_string())]);
    actions = actions.child(div().flex_none().max_w_full().child(self.settings_button(
      53697,&label,valid&&!busy&&self.session_closing.is_none()&&crate::lertaro_live_setup::payload_available(),
      move |s,cx|s.start_lertaro_requests(all_ready.clone(),false,cx),cx)));
   }
   if resumable.len()>1 {
   let label=localized("恢复全部实时更新（{count} 盘）", &[("count", resumable.len().to_string())]);
   actions=actions.child(div().flex_none().max_w_full().child(self.settings_button(53696,&label,
     valid&&!busy&&self.session_closing.is_none()&&crate::lertaro_live_setup::payload_available(),
     move|s,cx|s.start_lertaro_requests(resumable.clone(),false,cx),cx)));
  }
  if expired.len() > 1 {
   let label = localized("重建过期索引（{count} 盘）", &[("count", expired.len().to_string())]);
   actions = actions.child(div().flex_none().max_w_full().child(self.settings_button(
     53698, &label, valid && output_ready && !busy && self.session_closing.is_none()
        && crate::lertaro_live_setup::payload_available(),
     move |s, cx| s.rebuild_lertaro_drives(expired.clone(), cx), cx)));
  }
  let notice=fm_settings::localization::render(&self.index_management.notice);
  if !notice.is_empty() && !fm_settings::localization::is_text("读取状态后可管理登记根",&notice) {
   body=body.child(self.settings_note(&display_index_detail(&notice),cx));
  }
  for(path,result) in page_state.live_batch_results {if !result.starts_with("已提交"){body=body.child(self.settings_note(&format!("{} · {}", path.display(), display_index_detail(&result)),cx));}}

  if fm_application::lertaro_query::source_ready(){actions=actions.child(div().flex_none().child(self.settings_button(53681,tr("打开搜索"),true,|s,cx|s.open_global_search_page(cx),cx)));}
  actions=actions.child(div().flex_none().child(self.settings_button(53692,tr(if advanced{"收起详情"}else{"详情与设置"}),true,|s,cx|s.settings_search_index_update(|ui|ui.live_advanced_open=!ui.live_advanced_open,cx),cx)));
  body=body.child(actions);
  if advanced {
   for (i,drive) in choices.drives.iter().enumerate(){
    body=body.child(self.settings_subtitle(&localized("{path} 详情", &[("path", drive.root.display().to_string())]),cx));
    if let Some(summary)=crate::lertaro_startup::verified_summary_for(&drive.root).filter(|_|crate::lertaro_startup::serving_static_for(&drive.root)){
     let visible=summary.counts_enabled;let compound=summary.compound;let root=drive.root.clone();let rebuild=root.clone();
     if drive.supported&&(!crate::lertaro_live_ui::installed_for(&root)||crate::lertaro_live_ui::retry_closed_for(&root)){
        body=body.child(self.settings_button(54400+i as u64,tr("重新建立"),valid&&output_ready&&!busy&&!crate::lertaro_live_setup::busy_for(&root)&&self.session_closing.is_none(),move|s,cx|s.rebuild_lertaro_drive(rebuild.clone(),cx),cx));
     }
     body=body.child(self.settings_note(tr("快照条目按整盘统计，可能包含无法打开的项目；不改变搜索权限。"),cx))
      .child(self.settings_button(54300+i as u64,tr(if visible{"隐藏此盘总数"}else{"显示此盘总数"}),true,move|s,cx|{
       if s.send_index_control(IndexControl::AllowCounts { root: root.clone(), allow: !visible }, cx, |_, _, _| {}) { return; }
       let result=crate::lertaro_startup::active_verified_v1_seed_for(&root).ok_or_else(||"当前快照来源已变更，请刷新。".to_string()).and_then(|ticket|if visible{crate::lertaro_startup::revoke_snapshot_counts_for_verified_source(&ticket)}else{crate::lertaro_startup::allow_snapshot_counts_for_verified_source(&ticket)});
       match result{Err(err)=>s.index_management.notice=UiText::from(err),Ok(()) if compound&&!visible=>s.index_management.notice=UiText::from("已允许此盘统计；下次打开此索引时显示。".to_string()),Ok(())=>{}}cx.notify();
      },cx));
    }
    if let Some(output)=crate::lertaro_live_setup::output_path_for(&drive.root){body=body.child(self.settings_note(&localized("索引位置：{path}", &[("path", output.display().to_string())]),cx));}
    body=body.child(self.settings_note(&display_index_detail(&crate::lertaro_live_setup::message_for(&drive.root)),cx));
    if crate::lertaro_live_ui::installed_for(&drive.root){body=body.child(self.render_lertaro_index_stats(&drive.root,cx));}
   }
   body=body.child(self.render_live_protection(cx))
    .child(self.settings_button(53680,tr("导入已有索引配置（重启后生效）"),!busy,|s,cx|s.choose_lertaro_source(cx),cx));
  }
  body.into_any_element()
 }

 fn render_lertaro_compact_progress(&self,id:u64,live:&crate::lertaro_live_ui::Snapshot,saved:Option<&crate::lertaro_startup::VerifiedSummary>,phase:&'static str,report:index_presentation::ScanReport,cx:&mut Context<Self>)->AnyElement{
  let t=&live.telemetry;
  let metrics=index_presentation::metric_cells(phase,(t.scanned_files,t.scanned_directories),(t.indexed_files,t.indexed_directories,t.published_snapshot_bytes),saved.map(|s|(s.indexed_files,s.indexed_directories,s.snapshot_bytes)),t.stale);
   let step=index_presentation::step(phase);
  if step.is_none()&&metrics.is_empty()&&phase!="实时更新"{return div().into_any_element()}
  let theme=self.theme.read(cx).clone();let hint_theme=theme.clone();
  let mut hint=vec![tr(report.label(phase)).to_owned()];
   if t.stale { hint.push(tr("显示上次收到的数值").into()); }
  let mut row=div().id(("live-index-progress",id)).min_w_0().flex().flex_wrap().items_center().gap_2();
   if phase=="同步变更" {
    row=row.child(div().text_color(rgb(theme.muted)).child(
      local_text(&index_presentation::sync_progress_label(t.sync_progress_percent,t.sync_idle_ms,t.stale))));
   }
  if let Some(current)=step{
   // A phase indicator, not a percentage. Restores can skip enumeration entirely.
   // Do not imply previous phases ran, or that elapsed time is scan activity.
   let lit=report.permits_highlight();
   row=row.child(div().flex().items_center().gap(px(2.)).children((0..3).map(|i|
    div().w(px(10.)).h(px(3.)).rounded(px(1.)).bg(rgb(if lit&&i==current{theme.accent}else{theme.border}))
   )));
   hint.push(tr("扫描 / 保存 / 同步").to_owned());
  }
  if phase=="扫描中"&&!t.stale{if let Some(age)=t.scan_heartbeat_age_ms{hint.push(localized("上次扫描回报 · {seconds} 秒前", &[("seconds", (age / 1000).to_string())]));}}
   let mut metrics = metrics;
   if phase=="实时更新" && !metrics.iter().any(|(label,_)| *label=="快照大小") {
    if let Some(bytes) = t.loaded_index_bytes {
     metrics.push(("载入快照",index_presentation::bytes(bytes)));
    } else {
     metrics.push(("快照大小","未回报".into()));
    }
   }
   for(label,value)in metrics{
   let label = tr(match label {
       "文件" => "index.count.files",
       "文件夹" => "index.count.folders",
       key => key,
   });
   let value = lookup(fm_settings::localization::current(), &value).unwrap_or(&value).to_owned();
   hint.push(format!("{label} · {value}"));
   row=row.child(div().flex().items_center().gap(px(3.))
    .child(div().text_size(px((theme.details_font_size-1.).max(10.))).text_color(rgb(theme.muted)).child(label))
    .child(div().text_size(px(theme.details_font_size)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(theme.text)).child(value)));
  }
  let hint=hint.join(" · ");
  row.tooltip(move|_,cx|cx.new(|_|ui_style::Hint{text:hint.clone(),theme:hint_theme.clone()}).into()).into_any_element()
 }
 pub(crate) fn render_lertaro_index_stats(&self,root:&std::path::Path,cx:&mut Context<Self>)->AnyElement{
  let live=crate::lertaro_live_ui::snapshot_for(root);let t=live.telemetry;
  let ordinary=t.telemetry_scope.as_deref()==Some("ordinary_visible_unaggregated");
  let count=|v:Option<u64>|v.map(|n|n.to_string()).unwrap_or_else(||tr(if ordinary{"尚未统计可访问范围"}else{"未提供"}).into());
  let duration=|v:Option<u64>|v.map(|ms|localized("{seconds} 秒", &[("seconds", format!("{:.1}", ms as f64 / 1000.))])).unwrap_or_else(||tr("尚未收到回报").into());
  let rows=[("本次任务耗时",duration(t.operation_elapsed_ms)),("距最近扫描回报",duration(t.scan_heartbeat_age_ms)),("已索引文件",count(t.indexed_files)),("已索引文件夹",count(t.indexed_directories)),("已扫描文件条目",count(t.scanned_files)),("已扫描文件夹条目",count(t.scanned_directories)),("载入时索引大小",t.loaded_index_bytes.map(|n|format!("{:.2} MiB",n as f64/1048576.)).unwrap_or_else(||tr("未提供").into()))];
  let mut stats=div().w_full().min_w_0().flex().flex_col().gap_2().child(self.settings_note(&display_index_detail(&live.label),cx));
  if t.stale{stats=stats.child(self.settings_note(tr("上次已验证回报，数值未继续更新。"),cx));}for (name,value) in [("本盘托管内存额度",t.managed_memory_budget_bytes),("托管堆采样峰值",t.peak_managed_heap_sample_bytes),("回收后活跃托管堆",t.last_post_gc_heap_bytes)]{if let Some(n)=value{stats=stats.child(self.settings_note(&format!("{} · {}", tr(name), index_presentation::bytes(n)),cx));}}
  if let Some((used,limit,fraction))=index_presentation::measured_heap(t.last_post_gc_heap_bytes,t.managed_memory_budget_bytes,t.stale){
   let theme=self.theme.read(cx).clone();
   stats=stats.child(div().w_full().flex().flex_col().gap(px(3.))
    .child(self.settings_note(&localized("托管内存：{used} / {limit}", &[("used", index_presentation::bytes(used)), ("limit", index_presentation::bytes(limit))]),cx))
    .child(div().w_full().h(px(3.)).bg(rgb(theme.border))
     .child(div().w(gpui::relative(fraction)).h(px(3.)).bg(rgb(theme.accent)))));
  }
  for(label,value) in rows {if label=="距最近扫描回报"&&!live.label.starts_with("正在建立索引"){continue}stats=stats.child(div().w_full().flex().justify_between().child(self.settings_note(tr(label),cx)).child(self.settings_note(&value,cx)));}
  stats.into_any_element()
 }

 fn rebuild_lertaro_drive(&mut self, root: std::path::PathBuf, cx: &mut Context<Self>) {
  self.rebuild_lertaro_drives(vec![root], cx);
 }

 fn rebuild_lertaro_drives(&mut self, roots: Vec<std::path::PathBuf>, cx: &mut Context<Self>) {
  if roots.is_empty() || self.session_closing.is_some() || self.index_management.picker.is_some() {
   return;
  }
  let target = self.selected_lertaro_output_parent(cx);
  if crate::search_process::manager() {
    match self.live_protection(cx) {
        Ok(protection) => { self.send_index_control(IndexControl::Rebuild { roots, protection, output: target }, cx, Self::index_batch_feedback); }
        Err(error) => { self.index_management.notice = UiText::from(error); cx.notify(); }
    }
    return;
  }
  let result = self.live_protection(cx).and_then(|protection| {
   crate::lertaro_live_ui::output_preference::check(&target)?;
   Ok(protection)
  });
  let protection = match result {
   Ok(protection) => protection,
   Err(error) => {
    self.index_management.notice = UiText::from(error);
    cx.notify();
    return;
   }
  };
  let choices = crate::lertaro_live_setup::drive_choices::snapshot();
  let (ready, unavailable): (Vec<_>, Vec<_>) = roots.into_iter().partition(|root| {
   choices.drives.iter().any(|drive| drive.supported && drive.root == *root)
      && !crate::lertaro_live_setup::busy_for(root)
  });
  let approval = match crate::lertaro_approved_launcher::ApprovalBatch::new(ready.iter().map(|root| root.as_path())) {
   Ok(approval) => approval,
   Err(error) => {
    self.index_management.notice = UiText::from(error);
    cx.notify();
    return;
   }
  };
  let mut results = unavailable.into_iter().map(|root| (root, "磁盘不可用或正在处理".to_string())).collect::<Vec<_>>();
  let mut submitted = 0;
  for root in ready {
   let status = match crate::lertaro_live_setup::enqueue_rebuild_at(root.clone(), protection, target.clone(), approval.clone()) {
    Ok(()) => {
     submitted += 1;
     "已提交".into()
    }
    Err(error) => error,
   };
   results.push((root, status));
  }
  self.index_management.notice = if submitted == 0 { UiText::default() } else {
   UiText::from(format!("已提交 {submitted} 盘重建，期间仍可搜索已保存的快照。"))
  };
  self.settings_search_index_update(|ui| ui.live_batch_results = results, cx);
  cx.notify();
 }
 fn start_lertaro_requests(&mut self, mut requested: Vec<(PathBuf, index_presentation::Start)>, batch: bool, cx: &mut Context<Self>) {
    if batch {
        let checked = self.settings_search_index_state(cx).live_checked_drives;
        requested.retain(|(root, _)| drive_batch_selection::contains(&checked, root));
    }
    self.index_management.notice = UiText::default();
    if crate::search_process::manager() {
        match self.live_protection(cx) {
            Ok(protection) => {
                let output = self.selected_lertaro_output_parent(cx);
                let entries = requested.into_iter().map(|(root, mode)| (root, mode == index_presentation::Start::Resume, None)).collect();
                self.send_index_control(IndexControl::Start { entries, protection, output }, cx, Self::index_batch_feedback);
            }
            Err(error) => { self.index_management.notice = UiText::from(error); cx.notify(); }
        }
        return;
    }
    let requested = requested.into_iter().map(|(root, mode)| (root, mode, None)).collect();
    let result = self.live_protection(cx).and_then(|protection| {
        self.enqueue_lertaro_requests(requested, protection, cx)
    });
    match result {
        Ok(results) => {
            self.settings_search_index_update(|ui| {
                ui.live_checked_drives.retain(|root| !results.iter().any(|(accepted, result)| accepted == root && result.is_ok()));
                ui.live_batch_results = results.into_iter().map(|(root, result)| {
                    (root, result.err().unwrap_or_else(|| "已提交".into()))
                }).collect();
            }, cx);
        }
        Err(error) => self.index_management.notice = UiText::from(error),
    }
    cx.notify();
 }

 fn toggle_index_resume(&mut self, cx: &mut Context<Self>) {
    use crate::lertaro_approved_launcher::index_access;
    if crate::search_process::manager() {
        let enable = crate::search_process_index::observe(|view| !view.approval_enabled);
        self.send_index_control(IndexControl::Approval(enable), cx, |_, _, _| {});
        return;
    }
    if index_access::status().enabled() {
        index_access::revoke();
    } else {
        index_access::grant(self.preferences.read(cx).prefs.search.live_resume_intents.clone());
    }
    cx.notify();
 }


 fn index_start_available(root: &Path, choices: &crate::lertaro_live_setup::drive_choices::Snapshot) -> Option<index_presentation::Start> {
    let supported = choices.drives.iter().any(|drive| drive.supported && drive.root == root);
    let live = crate::lertaro_live_ui::snapshot_for(root);
    let installed = crate::lertaro_live_ui::installed_for(root);
    let serving = crate::lertaro_startup::serving_static_for(root);
    let phase = index_presentation::phase(false, false, installed, &live.label, "", serving, supported);
    let can_resume = live.can_start || (phase != "日志已过期" && serving && crate::lertaro_live_ui::retry_closed_for(root));
    index_presentation::eligible(supported,
        crate::lertaro_live_setup::busy_for(root) || crate::lertaro_live_setup::queued_for(root),
        installed, crate::lertaro_startup::verified_summary_for(root).is_some(), serving, live.can_build, can_resume)
 }



 fn enqueue_lertaro_requests(
    &self, requested: Vec<(PathBuf, index_presentation::Start, Option<String>)>,
    protection: crate::lertaro_live_setup::SnapshotProtection, cx: &mut Context<Self>,
 ) -> Result<Vec<(PathBuf, Result<(), String>)>, String> {
    if requested.is_empty() || self.session_closing.is_some() || self.index_management.picker.is_some() {
        return Ok(Vec::new());
    }
    let choices = crate::lertaro_live_setup::drive_choices::snapshot();
    let mut ready = Vec::new();
    let mut results = Vec::new();
    for (root, want, identity) in requested {
        if Self::index_start_available(&root, &choices) == Some(want) {
            ready.push((root, want, identity));
        } else {
            results.push((root, Err("磁盘状态已变化，请刷新后重试".into())));
        }
    }
    use crate::lertaro_approved_launcher::{ApprovalBatch, index_access};
    let automatic = index_access::status().enabled();
    let reuse = |want| automatic && want == index_presentation::Start::Resume;
    let approval = ApprovalBatch::new(ready.iter().filter(|(_, want, _)| !reuse(*want))
        .map(|(root, _, _)| root.as_path()))?;
    let saved_approval = ApprovalBatch::for_automatic(ready.iter().filter(|(_, want, _)| reuse(*want))
        .map(|(root, _, _)| root.as_path()))?;
    for (root, want, identity) in ready {
        let preferred = self.output_for_lertaro_start(&root, cx);
        let path = match (want, preferred) {
            (index_presentation::Start::Resume, Some(preferred)) => match
                crate::lertaro_startup::resume_output_parent(&root, Some(&preferred)) {
                    Some(path) => Some(path),
                    None => {
                        results.push((root, Err("已保存快照的输出位置不可用，请重新选择".into())));
                        continue;
                    }
                },
            (_, path) => path,
        };
        let batch = if reuse(want) { saved_approval.clone() } else { approval.clone() };
        let outcome = crate::lertaro_live_setup::enqueue_batch_at(root.clone(), protection, path,
            want == index_presentation::Start::Resume, identity, batch);
        results.push((root, outcome));
    }
    Ok(results)
 }
 pub(crate) fn build_selected_lertaro_drive(&mut self,cx:&mut Context<Self>){
  if self.session_closing.is_some()||self.index_management.picker.is_some(){return}
  let Some(root)=self.settings_search_index_state(cx).live_selected_drive else{return};
  if crate::search_process::manager() {
      self.start_lertaro_requests(vec![(root, index_presentation::Start::Build)], false, cx);
      return;
  }
  if crate::lertaro_live_setup::busy_for(&root)||crate::lertaro_live_ui::installed_for(&root)||crate::lertaro_startup::active_verified_v1_seed_for(&root).is_some(){return}
  if !crate::lertaro_live_setup::drive_choices::snapshot().drives.iter().any(|d|d.supported&&d.root==root){self.index_management.notice=UiText::from("所选磁盘已断开或不受支持，请刷新磁盘列表".to_string());cx.notify();return}
  let protection=match self.live_protection(cx){Ok(v)=>v,Err(e)=>{self.index_management.notice=UiText::from(e);cx.notify();return}};
  if let Err(e)=crate::lertaro_live_setup::enqueue_selected_at(root.clone(),protection,self.output_for_lertaro_start(&root,cx)){self.index_management.notice=UiText::from(e)}cx.notify();
 }
 fn output_for_lertaro_start(&self,root:&std::path::Path,cx:&mut Context<Self>)->Option<std::path::PathBuf>{if crate::lertaro_live_ui::installed_for(root) && !crate::lertaro_live_ui::retry_closed_for(root){None}else{Some(self.selected_lertaro_output_parent(cx))}}
 fn selected_lertaro_output_parent(&self,cx:&mut Context<Self>)->std::path::PathBuf{drive_batch_selection::output_parent(self.settings_search_index_state(cx).live_output_parent.or_else(crate::lertaro_live_ui::output_preference::saved))}
 fn choose_lertaro_output_parent(&mut self,cx:&mut Context<Self>){
  if self.index_management.picker.is_some()||self.session_closing.is_some()||crate::lertaro_live_setup::busy()||crate::lertaro_live_ui::installed(){return}
  let session=self.tabs[self.active].session.id;
  let response=cx.prompt_for_paths(PathPromptOptions{files:false,directories:true,multiple:false,prompt:Some("选择保存索引的现有文件夹；程序将在其下创建私有子目录".into())});
  self.index_management.picker=Some(cx.spawn(async move|host,cx|{
   let selected=match response.await{Ok(Ok(Some(paths)))if paths.len()==1=>Some(paths[0].clone()),_=>None};
   let _=host.update(cx,|host,cx|{host.index_management.picker=None;
    if host.session_closing.is_some()||crate::lertaro_live_setup::busy()||crate::lertaro_live_ui::installed()||!host.tabs.get(host.active).is_some_and(|t|t.kind==TabKind::Settings&&t.session.id==session){cx.notify();return}
    if let Some(parent)=selected{
      let committed = parent.clone();
      if host.send_index_control(IndexControl::SetOutput(parent.clone()),cx, move |host, _, cx| {
          host.settings_search_index_update(|ui| ui.live_output_parent = Some(committed), cx);
      }) { return; }
      match crate::lertaro_live_ui::output_preference::set(&parent){Ok(())=>host.settings_search_index_update(|ui|ui.live_output_parent=Some(parent),cx),Err(err)=>host.index_management.notice=UiText::from(err)}}cx.notify();
   });
  }));cx.notify();
 }
 fn selected_lertaro_drive(&self,cx:&mut Context<Self>)->Option<std::path::PathBuf>{self.settings_search_index_state(cx).live_selected_drive.or_else(crate::lertaro_startup::active_verified_v1_root)}
 fn resume_selected_lertaro_drive(&mut self,cx:&mut Context<Self>){
  let Some(root)=self.selected_lertaro_drive(cx)else{return};
  if self.session_closing.is_some()||self.index_management.picker.is_some()||crate::lertaro_live_setup::busy_for(&root)||crate::lertaro_live_ui::installed_for(&root){return}
  if crate::search_process::manager() {
      self.start_lertaro_requests(vec![(root, index_presentation::Start::Resume)], false, cx);
      return;
  }
  let Some(seed)=crate::lertaro_startup::active_verified_v1_seed_for(&root)else{return};
  let protection=match self.live_protection(cx){Ok(v)=>v,Err(e)=>{self.index_management.notice=UiText::from(e);cx.notify();return}};
  if let Err(e)=crate::lertaro_live_setup::enqueue_resume_at(seed.root(),protection,self.output_for_lertaro_start(&root,cx)){self.index_management.notice=UiText::from(e)}cx.notify();
 }
 fn cancel_queued_lertaro_drive(&mut self,root:std::path::PathBuf,cx:&mut Context<Self>){
  let cancelled=crate::lertaro_live_setup::cancel_queued_for(&root);
  self.index_management.notice=UiText::from(if cancelled{format!("已取消 {} 排队；不会启动该盘。",root.display())}else{format!("{} 已不在排队状态，未停止该盘；如需停止，请使用该盘的停止按钮。",root.display())});cx.notify();
 }
 pub(crate) fn live_index_action(&mut self,action:crate::lertaro_live_ui::Action,cx:&mut Context<Self>){
  let Some(root)=self.selected_lertaro_drive(cx)else{return};self.live_index_action_for(root,action,cx);
 }
 fn live_index_action_for(&mut self,root:std::path::PathBuf,action:crate::lertaro_live_ui::Action,cx:&mut Context<Self>){
  if crate::search_process::manager() {
    if let Some(mode) = match action {
        crate::lertaro_live_ui::Action::Build => Some(index_presentation::Start::Build),
        crate::lertaro_live_ui::Action::EnableLive => Some(index_presentation::Start::Resume),
        _ => None,
    } {
        self.start_lertaro_requests(vec![(root, mode)], false, cx);
    } else {
        self.send_index_control(IndexControl::Action { root, action }, cx, |host, outcome, cx| {
            if let Some((letter, key)) = outcome.stopped {
                host.preferences.update(cx, |state, cx| {
                    if state.prefs.search.live_resume_intents.contains(letter, &key) {
                        state.change(|prefs| prefs.search.live_resume_intents.set(letter, &key, false), cx);
                    }
                });
            }
        });
    }
    return;
  }
  if matches!(action,crate::lertaro_live_ui::Action::Build|crate::lertaro_live_ui::Action::EnableLive){
   let protection=match self.live_protection(cx){Ok(v)=>v,Err(e)=>{self.index_management.notice=UiText::from(e);cx.notify();return}};
   let out=self.output_for_lertaro_start(&root,cx);let queued=if action==crate::lertaro_live_ui::Action::EnableLive{crate::lertaro_live_setup::enqueue_resume_at(root.clone(),protection,out)}else{crate::lertaro_live_setup::enqueue_selected_at(root.clone(),protection,out)};
   if let Err(e)=queued{self.index_management.notice=UiText::from(e)}cx.notify();return
  }
  if action==crate::lertaro_live_ui::Action::Cancel&&crate::lertaro_live_setup::busy_for(&root){crate::lertaro_live_setup::cancel_for(&root);cx.notify();return}
  match crate::lertaro_live_ui::submit_for(&root, action) {
     Ok(()) if action == crate::lertaro_live_ui::Action::Stop => {
         if let Some((letter, key)) = crate::lertaro_live_ui::owner_intent_key(&root) {
             crate::lertaro_live_ui::discard_established_intent(&(letter, key.clone()));
             self.preferences.update(cx, |state, cx| {
                 if state.prefs.search.live_resume_intents.contains(letter, &key) {
                     state.change(|prefs| prefs.search.live_resume_intents.set(letter, &key, false), cx);
                 }
             });
         }
     }
     Err(error) => self.index_management.notice = UiText::from(error),
     _ => {}
   }
   cx.notify();
 }
 fn choose_lertaro_source(&mut self,cx:&mut Context<Self>){
  if self.index_management.picker.is_some()||self.session_closing.is_some(){return}
  let session=self.tabs[self.active].session.id;
  let response=cx.prompt_for_paths(PathPromptOptions{files:true,directories:false,multiple:false,prompt:Some("选择现有 SourceRecord JSON 源配置".into())});
  self.index_management.picker=Some(cx.spawn(async move|host,cx|{
   let selected=match response.await{Ok(Ok(Some(paths)))if paths.len()==1=>Ok(Some(paths[0].clone())),Ok(Ok(None))=>Ok(None),_=>Err("未能选择单个源配置文件".to_string())};
   let _=host.update(cx,|host,cx|{
    host.index_management.picker=None;
    if host.session_closing.is_some()||!host.tabs.get(host.active).is_some_and(|t|t.kind==TabKind::Settings&&t.session.id==session){cx.notify();return}
    if let Ok(Some(path)) = &selected {
        if host.send_index_control(IndexControl::SelectSource(path.clone()), cx, |host, _, _| {
            host.index_management.notice = UiText::message("来源选择已保存；重启后校验并启用，当前搜索未切换");
        }) { return; }
    }
    match selected{Ok(Some(path))=>match crate::lertaro_startup::save_selection(path){Ok(())=>{crate::lertaro_retired_preview::clear_target();host.index_management.notice=UiText::message("来源选择已保存；重启后校验并启用，当前搜索未切换")},Err(e)=>{crate::lertaro_startup::selection_error(&e);host.index_management.notice=UiText::from(e)}},Ok(None)=>{},Err(e)=>{crate::lertaro_startup::selection_error(&e);host.index_management.notice=UiText::from(e)}}
    cx.notify();
   });
  }));cx.notify();
 }
}

impl Browser{fn prepare_lertaro_live_source(&mut self,cx:&mut Context<Self>){
 if !prepare_allowed(self.index_management.picker.is_some(),self.session_closing.is_some(),crate::lertaro_live_setup::busy(),crate::lertaro_live_ui::installed()){return}
 if !crate::lertaro_live_setup::payload_available(){self.index_management.notice=UiText::from("实时后台组件尚未完整安装或验证，未请求系统授权".to_string());cx.notify();return}
 let protection=match self.live_protection(cx){Ok(v)=>v,Err(e)=>{self.index_management.notice=UiText::from(e);cx.notify();return}};
 let session=self.tabs[self.active].session.id;let page=self.active_settings_presentation().map(|p|p.entity_id());
 let response=cx.prompt_for_paths(PathPromptOptions{files:false,directories:true,multiple:false,prompt:Some("明确选择一个盘根；此步仅普通权限检查，不建立索引".into())});
 self.index_management.picker=Some(cx.spawn(async move|host,cx|{let root=match response.await{Ok(Ok(Some(paths)))if paths.len()==1=>Some(paths[0].clone()),_=>None};let _=host.update(cx,|host,cx|{host.index_management.picker=None;if !reply_allowed(root.is_some(),host.session_closing.is_some(),host.tabs.get(host.active).is_some_and(|t|t.kind==TabKind::Settings&&t.session.id==session),host.active_settings_presentation().map(|p|p.entity_id())==page){return}if let Some(root)=root{
   if host.send_index_control(IndexControl::Prepare { root: Some(root.clone()), protection }, cx, |_, _, _| {}) { return; }
   if let Err(e)=crate::lertaro_live_setup::prepare_new(root,protection){host.index_management.notice=UiText::from(e)}}cx.notify();});}));cx.notify();}}

impl Browser{
 pub(crate) fn live_protection(&self,cx:&App)->Result<crate::lertaro_live_setup::SnapshotProtection,String>{
  let page=self.active_settings_presentation().ok_or("请先打开设置页面")?;let p=page.read(cx);let a=p.live_write_budget.read(cx);let b=p.live_free_reserve.read(cx);
  if a.buffer.marked.is_some()||b.buffer.marked.is_some(){return Err("请完成数值输入".into())}
  crate::lertaro_live_setup::SnapshotProtection::from_gib(&a.buffer.text,&b.buffer.text)
 }
 fn render_live_protection(&self,cx:&mut Context<Self>)->AnyElement{
  let Some(page)=self.active_settings_presentation()else{return div().into_any_element()};
  let inputs=[(53687,"每盘索引累计快照写入预算（GiB）",page.read(cx).live_write_budget.clone()),(53688,"索引输出所在卷最小空闲余量（GiB）",page.read(cx).live_free_reserve.clone())];
  let d=self.settings_design(cx);let frame=self.accessibility_frame.as_ref().expect("settings frame");let mut body=div().w_full().min_w_0().flex().flex_col().gap_2();
  for(id,label,input)in inputs{input.update(cx,|i,_|{i.role=crate::input::InputRole::SettingsOverviewControl;i.settings_overview_metrics=Some((d.field,d.control_height));});
   let field=crate::semantic::element(input.clone(),id,1,fm_platform_windows::accessibility::Role::TextInput,tr(label),Some(crate::semantic::Route::InputEntity(input.clone())),Some(input.read(cx).focus.clone()),frame).value(input.read(cx).buffer.text.clone()).into_any_element();
   body=body.child(self.settings_note(tr(label),cx)).child(field);
  }
  body=body.child(self.settings_note(tr("写入上限按磁盘计算，下次启动索引时生效。达到限制时会暂停更新。"),cx));
  if let Err(e)=self.live_protection(cx){body=body.child(self.settings_note(&e,cx));}body.into_any_element()
 }
}

fn prepare_allowed(picker:bool,closing:bool,busy:bool,installed:bool)->bool{!picker&&!closing&&!busy&&!installed}
fn reply_allowed(selected:bool,closing:bool,same_session:bool,same_page:bool)->bool{selected&&!closing&&same_session&&same_page}
#[cfg(test)]mod protection_flow_tests{use super::*;
 #[test]fn cancel_or_newer_page_never_prepares(){assert!(reply_allowed(true,false,true,true));for args in [(false,false,true,true),(true,true,true,true),(true,false,false,true),(true,false,true,false)]{assert!(!reply_allowed(args.0,args.1,args.2,args.3));}}
 #[test]fn repeated_or_running_preparation_is_rejected(){assert!(prepare_allowed(false,false,false,false));for args in [(true,false,false,false),(false,true,false,false),(false,false,true,false),(false,false,false,true)]{assert!(!prepare_allowed(args.0,args.1,args.2,args.3));}}
}
#[cfg(test)]impl Browser{
 pub(crate) fn test_live_protection_form(&mut self,cx:&mut Context<Self>){
  let page=self.active_settings_presentation().expect("real settings presentation");let a=page.read(cx).live_write_budget.clone();let b=page.read(cx).live_free_reserve.clone();
  assert_eq!(a.read(cx).buffer.text,"8");assert_eq!(b.read(cx).buffer.text,"20");assert!(self.live_protection(cx).is_ok());
  let frame=self.accessibility_frame.as_ref().unwrap().borrow();
  let advanced=self.settings_search_index_state(cx).live_advanced_open;
  for(id,label)in [(53687,"每盘索引累计快照写入预算（GiB）"),(53688,"索引输出所在卷最小空闲余量（GiB）")]{
   let node=frame.nodes.get(&fm_platform_windows::accessibility::NodeId(id));
   if advanced{assert_eq!(node.expect("expanded protection control").0.label(),Some(tr(label)));}else{assert!(node.is_none(),"advanced controls must not clutter initial page");}
  }
  let node=frame.nodes.get(&fm_platform_windows::accessibility::NodeId(53686)).expect("batch selection entry");assert_eq!(node.0.label(),Some(local_text(&index_presentation::batch_label(0)).as_str()));

  drop(frame);
  b.update(cx,|i,cx|{i.buffer.text="150".into();cx.notify();});assert_eq!(self.live_protection(cx).unwrap(),crate::lertaro_live_setup::SnapshotProtection::from_gib("8","150").unwrap());
  a.update(cx,|i,cx|{i.buffer.text="".into();cx.notify();});assert!(self.live_protection(cx).is_err());self.prepare_lertaro_live_source(cx);assert!(self.index_management.picker.is_none());assert!(!crate::lertaro_live_setup::busy());
  a.update(cx,|i,cx|{i.buffer.text="8".into();cx.notify();});b.update(cx,|i,cx|{i.buffer.text="20".into();cx.notify();});assert!(self.live_protection(cx).is_ok());
  self.test_compound_entry_handler_without_launch(cx);
  eprintln!("PROTECTION_UI actual rendered labels/defaults/edit150/invalid_no_picker/no_prepare passed; no Build or Enable invoked");
 }
}

fn compound_prepare_allowed(verified_seed:bool,valid_budget:bool,picker:bool,closing:bool,busy:bool,installed:bool)->bool{verified_seed&&valid_budget&&prepare_allowed(picker,closing,busy,installed)}
impl Browser{
 fn prepare_lertaro_compound_source(&mut self,cx:&mut Context<Self>){
    if crate::search_process::manager() {
        match self.live_protection(cx) {
            Ok(protection) => { self.send_index_control(IndexControl::Prepare { root: None, protection }, cx, |_, _, _| {}); }
            Err(error) => { self.index_management.notice = UiText::from(error); cx.notify(); }
        }
        return;
    }
    self.prepare_lertaro_compound_source_with(cx,crate::lertaro_live_setup::prepare_compound);
 }
 fn prepare_lertaro_compound_source_with(&mut self,cx:&mut Context<Self>,prepare:impl FnOnce(crate::lertaro_startup::VerifiedSeed,crate::lertaro_live_setup::SnapshotProtection)->Result<(),String>){
  let seed=crate::lertaro_startup::active_verified_v1_seed();let payload=crate::lertaro_live_setup::payload_available();
  self.prepare_lertaro_compound_source_with_eligibility(cx,seed,payload,prepare);
 }
 // Same production handler; test injection substitutes observations, not preparation authority.
 fn prepare_lertaro_compound_source_with_eligibility(&mut self,cx:&mut Context<Self>,root:Option<crate::lertaro_startup::VerifiedSeed>,payload:bool,prepare:impl FnOnce(crate::lertaro_startup::VerifiedSeed,crate::lertaro_live_setup::SnapshotProtection)->Result<(),String>){
  if !compound_prepare_allowed(root.is_some(),self.live_protection(cx).is_ok(),self.index_management.picker.is_some(),self.session_closing.is_some(),crate::lertaro_live_setup::busy(),crate::lertaro_live_ui::installed()){self.index_management.notice=UiText::from("增量准备不可用：需已有已验证来源、有效预算，且不能已有准备或运行任务".to_string());cx.notify();return}
  if !payload{self.index_management.notice=UiText::from("后台组件尚未通过安装校验，未准备或请求系统授权".to_string());cx.notify();return}
  let protection=match self.live_protection(cx){Ok(v)=>v,Err(e)=>{self.index_management.notice=UiText::from(e);cx.notify();return}};
  if let Err(e)=prepare(root.unwrap(),protection){self.index_management.notice=UiText::from(e)}cx.notify();
 }
}
#[cfg(test)]mod compound_entry_tests{use super::*;
 #[test]fn no_verified_seed_or_invalid_budget_never_enables_compound(){assert!(compound_prepare_allowed(true,true,false,false,false,false));assert!(!compound_prepare_allowed(false,true,false,false,false,false));assert!(!compound_prepare_allowed(true,false,false,false,false,false));}
 #[test]fn active_preparation_picker_closing_or_installed_owner_disables_compound(){for(p,c,b,i)in[(true,false,false,false),(false,true,false,false),(false,false,true,false),(false,false,false,true)]{assert!(!compound_prepare_allowed(true,true,p,c,b,i));}}
}
#[cfg(test)]impl Browser{
 pub(crate) fn test_compound_entry_handler_without_launch(&mut self,cx:&mut Context<Self>){
  let frame=self.accessibility_frame.as_ref().unwrap().borrow();let node=frame.nodes.get(&fm_platform_windows::accessibility::NodeId(53691));if crate::lertaro_startup::active_verified_v1_root().is_some(){assert_eq!(node.expect("existing source recovery entry").0.label(),Some("恢复已有索引的实时更新"));}else{assert!(node.is_none(),"fresh users must not see recovery of a nonexistent source");}drop(frame);
  let eligible=compound_prepare_allowed(crate::lertaro_startup::active_verified_v1_root().is_some(),self.live_protection(cx).is_ok(),self.index_management.picker.is_some(),self.session_closing.is_some(),crate::lertaro_live_setup::busy(),crate::lertaro_live_ui::installed())&&crate::lertaro_live_setup::payload_available();
  let ready_with_payload=fm_application::lertaro_query::source_ready()&&crate::lertaro_live_setup::payload_available();
  if ready_with_payload{assert!(eligible,"real admitted static source plus packaged payload must enable compound entry after promotion");}
  let mut called=false;self.prepare_lertaro_compound_source_with(cx,|root,_|{called=true;assert_eq!(Some(root),crate::lertaro_startup::active_verified_v1_seed());Ok(())});assert_eq!(called,eligible);if ready_with_payload{assert!(called,"real eligible handler must pass its verified ticket to prepare");}assert!(!crate::lertaro_live_setup::busy());eprintln!("COMPOUND_UI rendered node 53691; handler eligible={eligible} called={called}; injected prepare only, no capture/host/UAC launched");
  // These are deterministic handler tests, not host/authentication/transport E2E.
  assert!(self.index_management.picker.is_none());assert!(self.session_closing.is_none());assert!(!crate::lertaro_live_ui::installed());
  let page=self.active_settings_presentation().unwrap();let a=page.read(cx).live_write_budget.clone();let b=page.read(cx).live_free_reserve.clone();
  let old_a=a.read(cx).buffer.text.clone();let old_b=b.read(cx).buffer.text.clone();
  a.update(cx,|i,cx|{i.buffer.text="8".into();cx.notify();});b.update(cx,|i,cx|{i.buffer.text="150".into();cx.notify();});
  let ticket=crate::lertaro_startup::VerifiedSeed::test_handler_fixture();let expected=ticket.clone();
  let budget=crate::lertaro_live_setup::SnapshotProtection::from_gib("8","150").unwrap();let mut positive_calls=0;
  self.prepare_lertaro_compound_source_with_eligibility(cx,Some(ticket.clone()),true,|actual,protection|{positive_calls+=1;assert_eq!(actual,expected);assert_eq!(protection,budget);Ok(())});assert_eq!(positive_calls,1);
  let mut negative_calls=0;
  self.prepare_lertaro_compound_source_with_eligibility(cx,None,true,|_,_|{negative_calls+=1;Ok(())});
  self.prepare_lertaro_compound_source_with_eligibility(cx,Some(ticket.clone()),false,|_,_|{negative_calls+=1;Ok(())});
  a.update(cx,|i,cx|{i.buffer.text="".into();cx.notify();});
  self.prepare_lertaro_compound_source_with_eligibility(cx,Some(ticket),true,|_,_|{negative_calls+=1;Ok(())});assert_eq!(negative_calls,0);
  a.update(cx,|i,cx|{i.buffer.text=old_a;cx.notify();});b.update(cx,|i,cx|{i.buffer.text=old_b;cx.notify();});
  assert!(!crate::lertaro_live_setup::busy());
  eprintln!("COMPOUND_HANDLER_DI positive=1 exact_ticket=true budget=8/150GiB negative=3 no_prepare; dependency-injected handler only, NOT host E2E");

 }
}

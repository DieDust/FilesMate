//! Compact labels only; never invent totals, percentages, or completion.
pub(crate) fn phase(queued:bool,busy:bool,installed:bool,label:&str,prep:&str,saved:bool,supported:bool)->&'static str{
 if queued{return "排队中"}
 if installed&&label.contains("磁盘变更日志已过期"){return "日志已过期"}
 if installed&&label.contains("代码 journal_catchup_stalled，"){return "同步超时"}
 if installed {
  if label.contains("代码 memory_budget_exceeded，"){return "内存预算不足"}
  if label.contains("代码 memory_allocation_failed，"){return "内存分配失败"}
  if label.contains("（代码 "){return "需要处理"}
 }
 if installed && saved && label.starts_with("实时索引已停止"){return "可搜索 · 未实时更新"}
 if installed{for(prefix,short)in[("正在建立索引","扫描中"),("正在恢复索引","恢复中"),("正在保存快照","保存中"),("正在保存检查点","保存中"),("已连接；索引尚未就绪","正在连接"),("正在追赶变更","同步变更"),("实时索引正在观察","实时更新"),("实时查询尚未接入","尚未接入实时查询"),("正在关闭","正在停止"),("实时索引已停止","已停止"),("等待系统授权","等待授权"),("正在启动索引后台","等待启动"),("正在校验来源","校验中"),("源已准备","准备中"),("来源已准备","准备中"),("已提交","等待启动")]{if label.starts_with(prefix){return short}}return "需要处理"}
 if prep.contains("已取消"){return "已取消"}if busy{return "准备中"}if saved&&(prep.is_empty()||prep.starts_with("本次启动阶段已结束，")){return "可搜索 · 未实时更新"}if !prep.is_empty(){return "需要处理"}if supported{"未建立"}else{"不支持"}
}
#[cfg(test)]mod tests{use super::*;
 #[test]fn actual_stopping_overrides_generic_preparation_text(){assert_eq!(phase(false,true,true,"正在关闭，等待后台实际退出","此盘正在启动/构建",false,true),"正在停止");}
 #[test]fn queued_and_cancelled_are_not_running(){assert_eq!(phase(true,true,false,"","",false,true),"排队中");assert_eq!(phase(false,false,false,"","已取消排队，未启动此磁盘",false,true),"已取消");}
 #[test]fn errors_do_not_become_ready_or_zero_progress(){assert_eq!(phase(false,false,true,"实时后台不可用","",true,true),"需要处理");assert_eq!(phase(false,false,false,"","磁盘空间不足",false,true),"需要处理");}
}

#[cfg(test)]mod real_labels{use super::*;
 #[test]fn running_phases_are_not_errors_and_failed_restore_survives_graceful_stop(){assert_eq!(phase(false,true,true,"正在保存检查点","",true,true),"保存中");assert_eq!(phase(false,true,true,"已连接；索引尚未就绪","",true,true),"正在连接");assert_eq!(phase(false,false,true,"实时索引已停止；磁盘变更日志已过期，旧索引不能接续更新","",true,true),"日志已过期");}
}

#[cfg(test)]mod physical_regressions{use super::*;
 #[test]fn actual_budget_failure_does_not_degrade_to_user_stop(){assert_eq!(phase(false,false,true,"实时索引已停止；本盘内存预算已达到（代码 memory_budget_exceeded，阶段 building）；未自动重建","",false,true),"内存预算不足");assert_eq!(phase(false,false,true,"实时索引已停止","",false,true),"已停止");}
 #[test]fn verified_cold_source_is_searchable_without_claiming_live(){assert_eq!(phase(false,false,false,"","",true,true),"可搜索 · 未实时更新");}
}
pub(crate) fn bytes(n:u64)->String{let v=n as f64;if n>=1<<30{format!("{:.2} GiB",v/1073741824.)}else if n>=1<<20{format!("{:.1} MiB",v/1048576.)}else if n>=1024{format!("{:.1} KiB",v/1024.)}else{format!("{n} B")}}
pub(crate) fn group(n:u64)->String{let s=n.to_string();let mut out=String::new();for(i,c)in s.chars().enumerate(){if i>0&&(s.len()-i)%3==0{out.push(',')}out.push(c);}out}
#[cfg(test)]mod units{use super::*;#[test]fn real_zero_and_large_values(){assert_eq!(group(0),"0");assert_eq!(group(2853418),"2,853,418");assert_eq!(bytes(0),"0 B");assert_eq!(bytes(286328368),"273.1 MiB");}}

// Drives may keep a controller after it has stopped. Installed alone never means live,
// and a highlighted drive is not necessarily eligible to start.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]pub(super) enum Start{Build,Resume}
pub(super) fn start(supported:bool,claimed:bool,installed:bool,has_saved:bool,can_build:bool,can_start:bool)->Option<Start>{
 if !supported||claimed{return None}
 if installed{if can_start{Some(Start::Resume)}else if can_build&&!has_saved{Some(Start::Build)}else{None}}
 else if has_saved{Some(Start::Resume)}else{Some(Start::Build)}
}
// A cached summary is not a serving search route. It may precede route registration.
pub(super) fn eligible(supported:bool,claimed:bool,installed:bool,metadata:bool,serving:bool,can_build:bool,can_start:bool)->Option<Start>{
 if !serving&&(metadata||can_start){return None}
 start(supported,claimed,installed,serving,can_build,can_start)
}
pub(super) fn batch_label(count:usize) -> fm_contracts::UiText {
    use fm_contracts::UiText;
    if count == 0 { UiText::message("启动所选磁盘") }
    else { UiText::format("启动所选（{count} 盘）", &[("count", count.to_string())]) }
}
pub(super) fn summary_line(phase:&str,live:(Option<u64>,Option<u64>,Option<u64>),scan:(Option<u64>,Option<u64>),saved:Option<(Option<u64>,Option<u64>,Option<u64>)>,stale:bool,ms:Option<u64>)->String{
 let mut out=Vec::new();let mut parts=|f:Option<u64>,d:Option<u64>,b:Option<u64>,prefix:&str|{
    let mut v=Vec::new();if let Some(n)=f{v.push(format!("{} 文件",group(n)))}if let Some(n)=d{v.push(format!("{} 文件夹",group(n)))}if let Some(n)=b{v.push(format!("索引 {}",bytes(n)))}if !v.is_empty(){out.push(format!("{prefix}{}",v.join(" · ")))}
 };
 // Terminal telemetry belongs to the closed live session, never to the rebound
 // static reader. Use only the latter's optional, authorized per-generation data.
 if matches!(phase,"已停止"|"可搜索 · 未实时更新"){
    if let Some((f,d,b))=saved{parts(f,d,b,"");if out.is_empty(){out.push("未提供统计".into())}}
    return out.join(" · ")
 }
 let active=matches!(phase,"扫描中"|"保存中"|"恢复中"|"同步变更");
 if active&&(scan.0.is_some()||scan.1.is_some()){
    // Scan callbacks count entries, not unique files and not a completion percentage.
    let mut x=Vec::new();if let Some(n)=scan.0{x.push(format!("{} 文件条目",group(n)))}if let Some(n)=scan.1{x.push(format!("{} 文件夹条目",group(n)))}
    out.push(format!("{}{}",if stale{"上次扫描："}else{"已扫描 "},x.join(" · ")));
 }else if live.0.is_some()||live.1.is_some()||live.2.is_some(){
    parts(live.0,live.1,live.2,if stale{"上次回报："}else{""});
    // Never graft bytes from a different static generation onto live counts.
 }else if active{out.push(if stale{"未收到新的进度".into()}else{"等待进度回报".into()})}
 else if let Some((f,d,b))=saved{parts(f,d,b,"");if out.is_empty(){out.push("未提供统计".into());}}
 if active&&!stale{if let Some(n)=ms{out.push(format!("已用 {}:{:02}",n/60000,n/1000%60))}}
 out.join(" · ")
}
#[cfg(test)]mod drive_action_model{use super::*;
 #[test]fn observing_e_not_in_batch_restorable_c_d_are_not_rebuilds(){
  let drives=[start(true,false,false,true,false,false),start(true,false,false,true,false,false),start(true,false,true,true,false,false)];
  assert_eq!(drives,[Some(Start::Resume),Some(Start::Resume),None]);assert_eq!(zh(&batch_label(drives[2..].iter().flatten().count())),"启动所选磁盘");assert_eq!(zh(&batch_label(drives.iter().flatten().count())),"启动所选（2 盘）");
  for installed in [false,true]{assert_eq!(start(true,true,installed,true,true,true),None);}
  assert_eq!(start(true,false,true,true,true,false),None);assert_eq!(start(true,false,true,true,false,true),Some(Start::Resume));assert_eq!(start(true,false,false,false,false,false),Some(Start::Build));
 }
 #[test]fn progress_uses_real_scan_units_not_old_snapshot_totals_or_an_invented_percent(){
  let old=Some((Some(100),Some(5),Some(3000)));let line=summary_line("扫描中",(None,None,None),(Some(12),Some(0)),old,false,Some(65000));
  assert_eq!(line,"已扫描 12 文件条目 · 0 文件夹条目 · 已用 1:05");assert!(!line.contains('%'));
  assert_eq!(summary_line("扫描中",(None,None,None),(None,None),old,false,None),"等待进度回报");
  assert_eq!(summary_line("未建立",(None,None,None),(None,None),None,false,None),"");
  assert_eq!(summary_line("已停止",(None,None,None),(None,None),Some((Some(0),Some(3),Some(1024))),false,None),"0 文件 · 3 文件夹 · 索引 1.0 KiB");
 }
}

#[cfg(test)]mod stop_handoff_tests{use super::*;
 #[test]fn successful_old_queue_note_does_not_hide_current_serving_static_route(){
  let done="本次启动阶段已结束，请查看此磁盘实时状态；后续排队磁盘可继续";
  assert_eq!(phase(false,false,false,"",done,true,true),"可搜索 · 未实时更新");
  assert_ne!(phase(false,false,false,"",done,false,true),"可搜索 · 未实时更新");
  assert_eq!(phase(false,false,true,"实时索引已停止","",false,true),"已停止");
  assert_eq!(phase(false,false,true,"实时索引已停止","",true,true),"可搜索 · 未实时更新");
  assert_eq!(phase(false,false,true,"实时索引已停止；本盘内存预算已达到（代码 memory_budget_exceeded，阶段 building）","",true,true),"内存预算不足");
 }
 #[test]fn no_resume_or_build_for_ticket_without_query_binding(){
  assert_eq!(eligible(true,false,false,true,false,false,false),None);
  assert_eq!(eligible(true,false,true,false,false,true,true),None);
  assert_eq!(eligible(true,false,false,true,true,false,false),Some(Start::Resume));
  assert_eq!(eligible(true,false,true,true,true,false,false),None);
  assert_eq!(eligible(true,false,false,false,false,false,false),Some(Start::Build));
 }
 #[test]fn stopped_statistics_use_only_rebound_authorized_generation(){
  let live=(Some(99),Some(99),Some(99));let cur=Some((Some(3),Some(0),Some(1024)));
  for phase in ["可搜索 · 未实时更新","已停止"]{
   assert_eq!(summary_line(phase,live,(None,None),None,true,None),"");
   assert_eq!(summary_line(phase,live,(None,None),cur,true,None),"3 文件 · 0 文件夹 · 索引 1.0 KiB");
  }
  assert_eq!(summary_line("实时更新",(Some(1),None,None),(None,None),cur,false,None),"1 文件");
 }
}

/// No percentage: enumeration has no trustworthy denominator; write has no byte-progress counter.
pub(super) fn row_metric(phase:&str,scan:(Option<u64>,Option<u64>),live:(Option<u64>,Option<u64>,Option<u64>),saved:Option<(Option<u64>,Option<u64>,Option<u64>)>,stale:bool)->String{
 if stale{return "等待状态回报".into()}
 let counts=|a:Option<u64>,b:Option<u64>|match(a,b){
  (Some(x),Some(y))=>format!("{} 文件 · {} 文件夹",group(x),group(y)),
  (Some(x),None)=>format!("{} 文件",group(x)),(None,Some(y))=>format!("{} 文件夹",group(y)),_=>String::new()};
 match phase{
  "扫描中"=>counts(scan.0,scan.1),
  "保存中"=>"正在写入快照".into(),
  "同步变更"=>"正在追赶磁盘变更".into(),
  "恢复中"=>"正在载入已存快照".into(),
  "实时更新"=>counts(live.0,live.1),
  "可搜索 · 未实时更新"=>saved.map(|(f,d,b)|{let n=counts(f,d);if n.is_empty(){b.map(bytes).unwrap_or_default()}else{n}}).unwrap_or_default(),
  _=>String::new()
 }
}
pub(super) fn step(phase:&str)->Option<usize>{match phase{"扫描中"=>Some(0),"保存中"=>Some(1),"同步变更"=>Some(2),_=>None}}
#[cfg(test)]mod compact_progress_tests{use super::*;
 #[test]fn save_does_not_misrepresent_final_enumeration_as_moving_file_count(){
  assert_eq!(row_metric("保存中",(Some(5491051),Some(626571)),(None,None,None),None,false),"正在写入快照");
  assert_eq!(step("保存中"),Some(1));assert_eq!(step("实时更新"),None);
 }
 #[test]fn cold_counts_only_from_verified_static_and_restricted_does_not_leak_scan(){
  let scan=(Some(99),Some(11));let live=(Some(99),Some(11),Some(1024));
  assert_eq!(row_metric("可搜索 · 未实时更新",scan,live,Some((Some(4),Some(0),None)),false),"4 文件 · 0 文件夹");
  assert_eq!(row_metric("可搜索 · 未实时更新",scan,live,None,false),"");
  assert_eq!(row_metric("扫描中",(None,None),live,None,false),"");
 }
}
/// Presentation values preserve their actual generation and units. No invented denominator.
pub(super) fn metric_cells(phase:&str,scan:(Option<u64>,Option<u64>),live:(Option<u64>,Option<u64>,Option<u64>),saved:Option<(Option<u64>,Option<u64>,Option<u64>)>,stale:bool)->Vec<(&'static str,String)>{
 if matches!(phase, "日志已过期" | "同步超时") {
     let availability = if saved.is_some() { "旧快照仍可用" } else { "旧快照未接入" };
     return vec![("文件名搜索", availability.into())];
 }
 let cold=matches!(phase,"已停止"|"可搜索 · 未实时更新");
 let mut out=Vec::new();
 let (f,d,b)=if cold{saved.unwrap_or((None,None,None))}else if matches!(phase,"扫描中"|"保存中"){(scan.0,scan.1,None)}else if phase=="实时更新"{live}else if stale{return vec![("状态","未获新回报".into())]}else{return out};
 let scanning=matches!(phase,"扫描中"|"保存中")&&!cold;
 if let Some(n)=f{out.push((if scanning{"已扫描文件条目"}else{"文件"},group(n)))}
 if let Some(n)=d{out.push((if scanning{"已扫描文件夹条目"}else{"文件夹"},group(n)))}
 if let Some(n)=b{out.push(("快照大小",bytes(n)))}
 out
}

pub(super) fn sync_progress_label(percent:Option<u64>,idle_ms:Option<u64>,stale:bool) -> fm_contracts::UiText {
    use fm_contracts::UiText;
    if stale { return UiText::message("等待同步回报"); }
    if idle_ms.is_some_and(|age| age >= 15_000) { return UiText::message("等待磁盘响应"); }
    percent.filter(|value| *value <= 100)
        .map(|value| UiText::format("已同步 {value}%", &[("value", value.to_string())]))
        .unwrap_or_else(|| UiText::message("正在同步磁盘变更"))
}

#[cfg(test)]
fn zh(message: &fm_contracts::UiText) -> String {
    fm_settings::localization::render_at(fm_settings::localization::Language::ZhCn, message)
}

#[cfg(test)]
mod synchronization_tests {
    use super::*;
    #[test]
    fn progress_and_unresponsive_states_follow_the_sample() {
        assert_eq!(zh(&sync_progress_label(Some(38),Some(0),false)), "已同步 38%");
        assert_eq!(zh(&sync_progress_label(Some(38),Some(15_000),false)), "等待磁盘响应");
        assert_eq!(zh(&sync_progress_label(Some(38),Some(30_000),true)), "等待同步回报");
        assert_eq!(zh(&sync_progress_label(None,None,false)), "正在同步磁盘变更");
    }
    #[test]
    fn timeout_keeps_the_saved_search_and_retry_distinct_from_expiration() {
        assert_eq!(phase(false,false,true,"实时索引已停止（代码 journal_catchup_stalled，阶段 catching_up）","",true,true),"同步超时");
        assert_eq!(eligible(true,false,true,true,true,false,true),Some(Start::Resume));
        assert_eq!(metric_cells("同步超时",(None,None),(None,None,None),Some((None,None,None)),false)[0].1,"旧快照仍可用");
    }
}
#[cfg(test)]mod metric_cells_tests{use super::*;
 #[test]fn cold_uses_only_authorized_snapshot_even_with_stale_live(){
 assert_eq!(metric_cells("可搜索 · 未实时更新",(Some(8),Some(9)),(Some(99),Some(99),Some(99)),Some((Some(0),Some(3),Some(1024))),true),vec![("文件","0".into()),("文件夹","3".into()),("快照大小","1.0 KiB".into())]);
 assert!(metric_cells("已停止",(Some(8),None),(Some(99),None,None),None,false).is_empty());
 }
 #[test]fn journal_gap_reports_snapshot_availability_even_without_new_telemetry(){
     for (saved, message) in [
         (Some((None,None,None)), "旧快照仍可用"),
         (None, "旧快照未接入"),
     ] {
         assert_eq!(metric_cells("日志已过期",(None,None),(None,None,None),saved,true),
             vec![("文件名搜索",message.into())]);
     }
 }
 #[test]fn scan_units_and_unknowns_are_not_totals(){
 assert_eq!(metric_cells("扫描中",(Some(2),None),(Some(99),Some(99),Some(99)),None,false),vec![("已扫描文件条目","2".into())]);
 assert!(metric_cells("未建立",(None,None),(None,None,None),None,false).is_empty());
 assert_eq!(metric_cells("扫描中",(Some(2),None),(None,None,None),None,true),vec![("已扫描文件条目","2".into())]);
 }
}

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(super) enum ScanReport{Other,Waiting,Undated,Recent,Delayed}
pub(super) fn scan_report(phase:&str,stale:bool,age_ms:Option<u64>,has_counts:bool)->ScanReport{
 if phase!="扫描中"{return ScanReport::Other}
 if stale{return ScanReport::Waiting}
 match age_ms{None if has_counts=>ScanReport::Undated,None=>ScanReport::Waiting,Some(age)if age>=30_000=>ScanReport::Delayed,Some(_)=>ScanReport::Recent}
}
impl ScanReport{
 pub(super) fn label<'a>(self,phase:&'a str)->&'a str{match self{
  Self::Waiting=>"等待扫描回报",Self::Undated=>"扫描回报时间未知",Self::Delayed=>"扫描回报延迟",_=>phase
 }}
 pub(super) fn permits_highlight(self)->bool{matches!(self,Self::Recent|Self::Other)}
}
#[cfg(test)]mod truthful_progress_tests{
 use super::*;
 #[test]fn no_scan_heartbeat_or_stale_never_lights_scan(){
  for(stale,age,expected)in [(false,None,ScanReport::Waiting),(true,Some(0),ScanReport::Waiting),
    (false,Some(29_999),ScanReport::Recent),(false,Some(30_000),ScanReport::Delayed),(false,Some(u64::MAX),ScanReport::Delayed)]{
   let actual=scan_report("扫描中",stale,age,false);assert_eq!(actual,expected);
   assert_eq!(actual.permits_highlight(),actual==ScanReport::Recent);
   assert!(!actual.label("扫描中").contains("停止"));
  }
 }
 #[test]fn real_counts_without_a_timestamp_are_not_called_missing_or_recent(){
  let observed=scan_report("扫描中",false,None,true);assert_eq!(observed.label("扫描中"),"扫描回报时间未知");
  assert!(!observed.permits_highlight());assert_eq!(scan_report("扫描中",true,None,true),ScanReport::Waiting);
 }
 #[test]fn a_new_callback_recovers_and_a_non_scan_phase_does_not_inherit_it(){
  assert_eq!(scan_report("扫描中",false,Some(31_000),true).label("扫描中"),"扫描回报延迟");
  assert_eq!(scan_report("扫描中",false,Some(0),true).label("扫描中"),"扫描中");
  for p in ["保存中","同步变更","排队中","已停止","实时更新"]{assert_eq!(scan_report(p,false,Some(99_000),true).label(p),p);}
 }
 #[test]fn unpublished_query_not_live_and_deferred_counts_not_published(){
  let old=Some((Some(77),Some(7),Some(777)));
  let live=(Some(1),Some(0),Some(1024));let scan=(Some(9),Some(0));
  for(p,lab)in [("实时查询尚未接入","尚未接入实时查询"),("实时索引正在观察变更","实时更新")]{
   assert_eq!(phase(false,false,true,p,"",true,true),lab);
  }
  for p in ["尚未接入实时查询","排队中","同步变更","恢复中","等待启动","需要处理"]{
   assert!(metric_cells(p,scan,live,old,false).is_empty());
  }
  assert_eq!(metric_cells("扫描中",scan,live,old,false),metric_cells("保存中",scan,live,old,false));
  assert_eq!(metric_cells("扫描中",scan,live,old,false),vec![("已扫描文件条目","9".into()),("已扫描文件夹条目","0".into())]);
 }
}

// A real numerator and denominator in bytes from the same authenticated sample.
// This chart is memory occupancy, never disk usage, scanner completion or ETA.
pub(super) fn measured_heap(used:Option<u64>,limit:Option<u64>,stale:bool)->Option<(u64,u64,f32)>{
 if stale{return None}
 let(used,limit)=(used?,limit?);if limit==0{return None}
 Some((used,limit,(used as f64/limit as f64).min(1.) as f32))
}
#[cfg(test)]mod measured_heap_tests{use super::*;
 #[test]fn requires_two_current_measurements_and_a_positive_budget(){
  for (u,b,s) in [(None,Some(8),false),(Some(4),None,false),(Some(4),Some(0),false),(Some(4),Some(8),true)]{assert_eq!(measured_heap(u,b,s),None);}
  assert_eq!(measured_heap(Some(0),Some(8),false),Some((0,8,0.)));
  assert_eq!(measured_heap(Some(2),Some(8),false),Some((2,8,0.25)));
  assert_eq!(measured_heap(Some(u64::MAX),Some(8),false),Some((u64::MAX,8,1.)));
 }
}

#[cfg(test)]
mod localization_tests {
    use super::*;
    use fm_settings::localization::{Language, lookup, render_at};

    #[test]
    fn running_and_inactive_statuses_have_translations_in_every_language() {
        let labels = [
            phase(true, false, false, "", "", false, true),
            phase(false, false, false, "", "", true, true),
            phase(false, false, true, "正在追赶变更", "", true, true),
            phase(false, false, true, "实时索引正在观察变更", "", true, true),
        ];
        for language in Language::ALL {
            for label in labels {
                assert!(lookup(language, label).is_some(), "{} · {label}", language.tag());
            }
            let value = render_at(language, &sync_progress_label(Some(42), None, false));
            assert!(value.contains("42%"));
            assert!(!value.contains("{value}"));
            if language == Language::En {
                assert_eq!(value, "42% synced");
            }
        }
    }
}

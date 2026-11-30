//! Pure display/classification helpers. Never launch, query or retry a process.
pub(crate) fn shell_no_process_failure(ok:bool,code:Option<i32>)->(bool,String){
    if !ok&&code==Some(1223){(false,"系统授权流程未完成（Windows 错误 1223），后台未启动；未自动重试。".into())}
    else{(true,format!("系统启动结果未确认（返回成功：{ok}，Windows 错误：{code:?}，未取得进程句柄）；禁止重复启动。"))}
}
pub(crate) fn launch_failure_notice(stage:&str,unknown:bool,detail:&str)->String{
    let phase=if stage=="request"{"请求阶段"}else{"授权返回阶段"};
    // All current producers use fixed application text + numeric OS codes, never command arguments.
    // Bound/control-filter the detail so a malformed failure cannot disrupt the status surface.
    let detail:String=detail.chars().filter(|c|!c.is_control()).take(240).collect();
    let state=if unknown{"启动结果未知；不会重复启动"}else{"后台未启动；未自动重试"};
    format!("{state}（{phase}）：{detail}")
}
pub(crate) fn checkpoint_failure_notice(code:&str)->Option<&'static str>{match code{
    "compaction_needed"=>Some("索引需要安全合并，本次未能完成；实时更新已停止，已显示结果可能过时。已保存版本保留，未自动重试或回收文件。"),
    "compound_reconciliation_required"|"compound_commit_outcome_unknown"=>Some("索引提交状态尚待核对；实时更新已停止，已显示结果可能过时。现有文件保留，未自动重试或回收文件。"),
    _=>None,
}}
#[cfg(test)]mod tests{use super::*;
 #[test]fn cancelled_result_does_not_assign_user_blame(){let(u,d)=shell_no_process_failure(false,Some(1223));assert!(!u);assert!(d.contains("1223"));assert!(d.contains("授权流程未完成"));assert!(!d.contains("用户取消"));}
 #[test]fn unknown_result_stays_unknown(){for(ok,code)in [(false,Some(5)),(false,None),(true,None)]{let(u,d)=shell_no_process_failure(ok,code);assert!(u);assert!(d.contains("未确认"));}}
 #[test]fn request_and_receipt_keep_detail(){for stage in ["request","receipt"]{let s=launch_failure_notice(stage,false,"payload_hash_mismatch");assert!(s.contains("payload_hash_mismatch"));assert!(s.contains("后台未启动"));assert!(!s.contains("正在追赶"));}}
 #[test]fn unknown_notice_does_not_claim_stopped_process(){let s=launch_failure_notice("receipt",true,"launch_receipt_disconnected");assert!(s.contains("启动结果未知"));assert!(s.contains("不会重复启动"));assert!(!s.contains("后台未启动"));}
 #[test]fn detail_is_bounded_and_control_filtered(){let s=launch_failure_notice("request",false,&format!("{}\n\r", "x".repeat(1000)));assert_eq!(s.chars().filter(|c|*c=='x').count(),240);assert!(!s.contains('\n'));}
 #[test]fn maintenance_failure_never_claims_reclamation(){for code in ["compaction_needed","compound_reconciliation_required","compound_commit_outcome_unknown"]{let n=checkpoint_failure_notice(code).unwrap();assert!(n.contains("实时更新已停止"));assert!(n.contains("可能过时"));assert!(n.contains("未自动重试或回收"));assert!(!n.contains("已回收"));}assert!(checkpoint_failure_notice("observer_ended").is_none());}
}

/// Protocol diagnostic identifiers only: never exception text, paths, endpoints or credentials.
pub(crate) fn diagnostic_token(value:&str)->Option<&str>{(!value.is_empty()&&value.len()<=64&&value.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||b==b'_')).then_some(value)}
pub(crate) fn status_diagnostic(v:&serde_json::Value)->Option<String>{
 let phase=diagnostic_token(v["phase"].as_str().unwrap_or("")).unwrap_or("unknown_phase");
 let failure=diagnostic_token(v["failure"].as_str().unwrap_or(""));
 if failure.is_none()&&phase!="needs_attention"&&phase!="failed"&&!(phase=="observing"&&(v["ready"]!=true||v["continuous_observer"]!=true)){return None}
 let code=failure.unwrap_or("readiness_unconfirmed");
 let stage=diagnostic_token(v["failure_stage"].as_str().unwrap_or("")).unwrap_or(phase);
 let summary=match code {
     "journal_gap" if matches!(stage,"restoring"|"catching_up"|"observing") => "磁盘变更日志已过期。Windows 已清理部分记录。请点此盘的“重新建立”",
     "journal_recreated" if matches!(stage,"restoring"|"catching_up"|"observing") => "磁盘变更日志已过期。Windows 已重置日志。请点此盘的“重新建立”",
     "checkpoint_ahead_of_journal" => "已保存的索引进度超出 Windows 日志的当前范围",
     "journal_state_invalid" => "Windows 返回的磁盘日志范围异常",
     "journal_query_unavailable" => "暂时无法读取 Windows 的磁盘变更日志",
     "journal_catchup_stalled" => "长时间没有收到磁盘变更进度",
     "source_identity_changed" => "磁盘身份已变化，请检查连接后重试",
     "memory_budget_exceeded" => "本盘内存预算已达到",
     "index_storage_limit" => "已达到索引存储上限",
     "memory_allocation_failed" => "后台内存分配失败",
     "observer_ended" => "实时观察已结束",
     "checkpoint_failure"|"final_checkpoint_failure" => "保存检查点失败",
     "transport_ended" => "后台连接已结束",
     _ => "后台状态需要检查",
 };
 let os=v["os_code"].as_i64().filter(|n|i32::try_from(*n).is_ok()).map(|n|format!("，Windows代码 {n}")).unwrap_or_default();
 Some(format!("{summary}（代码 {code}，阶段 {stage}{os}）；未自动重建"))
}
pub(crate) fn control_error_diagnostic(error:&str)->String{
 let code=match error{"实时控制连接失败"=>"control_connection_failed","实时控制请求被拒绝"=>"control_request_rejected","实时状态格式错误"=>"status_format_invalid","实时状态身份失效"=>"status_identity_invalid","实时后台握手失败"=>"bootstrap_handshake_failed","取消已请求，仍在等待后台实际退出"=>"cancel_close_pending","增量状态绑定格式无效"=>"compound_status_binding_invalid","增量来源尚未完成恢复与追赶"=>"compound_catchup_incomplete","恢复来源回执不一致"=>"restore_receipt_mismatch","后台恢复了未授权或不匹配的来源代"=>"restore_generation_unauthorized","后台不支持请求的增量检查点协议"=>"compound_protocol_unsupported","后台选择的检查点模式与请求不一致"=>"checkpoint_mode_mismatch","无法确认后台退出"=>"child_exit_unconfirmed","无法确认后台进程身份"=>"child_identity_unconfirmed",_=>diagnostic_token(error).unwrap_or("controller_validation_failed")};
 format!("实时控制或校验未完成（代码 {code}）；未自动重建或切换其他盘")
}
#[cfg(test)]mod diagnostic_tests{use super::*;
 #[test]fn exact_status_code_stage_and_os_are_visible(){let v=serde_json::json!({"phase":"needs_attention","failure":"observer_ended","failure_stage":"observing","os_code":5});let n=status_diagnostic(&v).unwrap();assert!(n.contains("observer_ended")&&n.contains("observing")&&n.contains("5"));assert!(!n.contains("内存"));}
 #[test]fn raw_paths_and_exception_text_never_surface(){let v=serde_json::json!({"phase":"needs_attention","failure":"C:\\private\\secret.txt","failure_stage":"token=secret"});let n=status_diagnostic(&v).unwrap();assert!(!n.contains("private")&&!n.contains("secret"));assert!(!control_error_diagnostic("C:\\private\\secret.txt").contains("private"));}
 #[test]fn healthy_status_has_no_failure_and_unknown_is_not_oom(){assert!(status_diagnostic(&serde_json::json!({"phase":"observing","ready":true,"continuous_observer":true})).is_none());let n=status_diagnostic(&serde_json::json!({"phase":"observing","ready":false})).unwrap();assert!(n.contains("readiness_unconfirmed")&&!n.contains("内存"));}
}

#[cfg(test)]mod journal_gap_message_tests{use super::*;
 #[test]fn offer_explicit_rebuild_only_for_verified_journal_loss(){for (code,stage,expected) in [("journal_gap","restoring",true),("journal_gap","catching_up",true),("journal_recreated","observing",true),("journal_query_unavailable","restoring",false),("checkpoint_ahead_of_journal","restoring",false),("journal_gap","verifying",false)]{let n=status_diagnostic(&serde_json::json!({"phase":"needs_attention","failure":code,"failure_stage":stage})).unwrap();assert_eq!(n.contains("请点此盘"),expected);}}
}

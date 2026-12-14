//! Read-only diagnostic presentation. Never infers an OS permission from prose.
use fm_contracts::{DirectoryDiagnostics,DirectoryProblem,DirectoryProblemKind,Ticket};
use std::path::PathBuf;
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct Key{pub path:PathBuf,pub kind:DirectoryProblemKind,pub reason:String}
pub fn key(p:&DirectoryProblem)->Key{Key{path:p.path.clone(),kind:p.kind,reason:p.reason.clone()}}
pub use fm_application::directory_diagnostics_route::{Token,accepts};
#[derive(Default)]pub struct Selection{pub key:Option<Key>}
impl Selection{
    pub fn toggle(&mut self,report:&DirectoryDiagnostics,wanted:Key)->bool{
        if report.problems.iter().take(64).filter(|p|key(p)==wanted).count()!=1{self.key=None;return false;}
        if self.key.as_ref()==Some(&wanted){self.key=None;}else{self.key=Some(wanted);}true
    }
    pub fn clear(&mut self){self.key=None;}
}
pub fn incomplete(report:&DirectoryDiagnostics)->usize{report.metadata.pending.saturating_add(report.metadata.failed)}
pub fn headline(report:&DirectoryDiagnostics)->&'static str{
    if report.enumeration_failures>0{fm_settings::localization::tr("部分文件夹内容读取失败")}
    else if report.metadata.failed>0&&report.files.saturating_add(report.folders)>0{fm_settings::localization::tr("部分文件信息缺失，已列出的项目仍可浏览")}
    else if report.metadata.failed>0{fm_settings::localization::tr("部分文件信息读取失败")}
    else if report.metadata.pending>0{fm_settings::localization::tr("未发现读取错误，部分信息会按需读取")}
    else{fm_settings::localization::tr("已读取的内容未发现问题")}
}
pub fn missing_native_detail(problem:&DirectoryProblem)->bool{
    let prefix=format!("metadata.resolve: {}",problem.path.display());
    problem.kind==DirectoryProblemKind::Metadata&&problem.reason.chars().count()==240&&prefix.starts_with(&problem.reason)
}
fn problem_code(problem:&DirectoryProblem)->Option<i32>{
    if let Some(record)=fm_application::NativeReadFailure::decode(&problem.reason){
        return (record.path==problem.path).then_some(record.raw_os_error).flatten();
    }
    crate::directory_read_status::native_code(&problem.reason)
}
pub fn technical_text(problem:&DirectoryProblem)->String{
    let text=crate::directory_read_status::native_message(&problem.reason);
    if text.chars().count()<=4096{return text;}
    fm_settings::localization::format("{}\n（界面已截短，复制详情含完整原始诊断）", &[("0", (text.chars().take(4096).collect::<String>()).to_string())])
}
pub fn label(problem:&DirectoryProblem)->&'static str{
    if missing_native_detail(problem){return fm_settings::localization::tr("诊断信息不完整");}
    match (problem.kind,problem_code(problem)){
        (DirectoryProblemKind::Metadata,Some(5))=>fm_settings::localization::tr("补充信息受限"),
        (DirectoryProblemKind::Metadata,Some(32))=>fm_settings::localization::tr("补充信息被占用"),
        (DirectoryProblemKind::Metadata,_)=>fm_settings::localization::tr("补充信息读取失败"),
        (DirectoryProblemKind::Enumeration,Some(5))=>fm_settings::localization::tr("目录访问受限"),
        (DirectoryProblemKind::Enumeration,Some(32))=>fm_settings::localization::tr("目录读取遇到占用"),
        (DirectoryProblemKind::Enumeration,Some(2|3))=>fm_settings::localization::tr("目录路径不可用"),
        (DirectoryProblemKind::Enumeration,_)=>fm_settings::localization::tr("目录读取问题"),
    }
}
pub fn cause(problem:&DirectoryProblem)->&'static str{
    if missing_native_detail(problem){return fm_settings::localization::tr("此条诊断只提供了长路径前缀，原始错误原因尚不完整，暂不能判断具体类型。");}
    match (problem.kind,problem_code(problem)){
        (DirectoryProblemKind::Metadata,Some(5))=>fm_settings::localization::tr("系统拒绝了此项的补充信息请求；这不等同于目录内容无法列出。"),
        (DirectoryProblemKind::Metadata,Some(32))=>fm_settings::localization::tr("补充信息读取遇到文件共享冲突；已取得的字段仍按原有来源保留。"),
        (DirectoryProblemKind::Metadata,_)=>fm_settings::localization::tr("此项补充信息未能读取；具体原因以原始技术详情为准。"),
        (DirectoryProblemKind::Enumeration,Some(5))=>fm_settings::localization::tr("系统拒绝了此目录内容的读取请求；不影响其他已读取目录的诊断结论。"),
        (DirectoryProblemKind::Enumeration,Some(32))=>fm_settings::localization::tr("读取此目录内容时遇到共享冲突。"),
        (DirectoryProblemKind::Enumeration,Some(2|3))=>fm_settings::localization::tr("读取目录时路径不存在或已变化；请核对原始路径。"),
        (DirectoryProblemKind::Enumeration,_)=>fm_settings::localization::tr("此目录内容的读取报告了问题；不能仅凭提示文字判定权限原因。"),
    }
}
pub fn copy_text(report:&DirectoryDiagnostics)->String{
    let mut text=fm_settings::localization::format("读取详情 · {}\n{}\n当前展开范围：{} 个文件，{} 个文件夹\n信息未完整 {} 项（未读取 {}，失败 {}）\n目录内容读取问题 {} 条\n", &[("0", (report.scope.display()).to_string()), ("1", (headline(report)).to_string()), ("2", (report.files).to_string()), ("3", (report.folders).to_string()), ("4", (incomplete(report)).to_string()), ("5", (report.metadata.pending).to_string()), ("6", (report.metadata.failed).to_string()), ("7", (report.enumeration_failures).to_string())]);
    for p in report.problems.iter().take(64){text.push_str(&fm_settings::localization::format("\n{} · {}\n原因：{}\n技术详情：{}\n", &[("0", (p.path.display()).to_string()), ("1", (label(p)).to_string()), ("2", (cause(p)).to_string()), ("3", (crate::directory_read_status::native_message(&p.reason)).to_string())]));}
    if report.truncated||report.problems.len()>64{text.push_str(fm_settings::localization::tr("\n此处最多展示 64 条；计数包含其余问题。\n"));}text
}
#[cfg(test)]mod tests{
    use super::*;use fm_contracts::MetadataStatus;
    fn report()->DirectoryDiagnostics{DirectoryDiagnostics{scope:"E:/owned".into(),files:2,folders:1,metadata:MetadataStatus{pending:0,failed:0},enumeration_failures:0,problems:vec![],truncated:false}}
    fn problem(kind:DirectoryProblemKind,code:i32)->DirectoryProblem{DirectoryProblem{path:"E:/owned/item".into(),kind,reason:format!("metadata.resolve: E:/owned/item: observed [io_kind=Other; raw_os_error=Some({code})]")}}
    #[test]fn metadata_denial_does_not_claim_directory_unreadable(){let mut r=report();r.metadata.failed=3;assert!(headline(&r).contains("仍可浏览"));let p=problem(DirectoryProblemKind::Metadata,5);assert_eq!(label(&p),"补充信息受限");assert!(cause(&p).contains("不等同"));r.enumeration_failures=1;assert!(!headline(&r).contains("仍可浏览"));}
    #[test]fn zero_rows_and_pending_do_not_make_unproven_browsability_claims(){let mut r=report();r.files=0;r.folders=0;r.metadata.failed=2;assert!(!headline(&r).contains("仍可浏览"));r.metadata.failed=0;r.metadata.pending=2;assert_eq!(incomplete(&r),2);assert!(headline(&r).contains("按需"));r.metadata.pending=0;assert!(headline(&r).contains("未发现"));}
    #[test]fn share_denial_enumeration_and_unknown_prose_stay_distinct(){assert_eq!(label(&problem(DirectoryProblemKind::Metadata,32)),"补充信息被占用");assert_eq!(label(&problem(DirectoryProblemKind::Enumeration,5)),"目录访问受限");assert_eq!(label(&problem(DirectoryProblemKind::Enumeration,3)),"目录路径不可用");let mut p=problem(DirectoryProblemKind::Metadata,5);p.reason="access denied (os error 5), link not recursed".into();assert_eq!(label(&p),"补充信息读取失败");}
    #[test]fn row_identity_includes_kind_and_raw_reason_not_position(){let mut r=report();let a=problem(DirectoryProblemKind::Metadata,5);let b=problem(DirectoryProblemKind::Enumeration,32);r.problems=vec![a.clone(),b];let mut s=Selection::default();assert!(s.toggle(&r,key(&a)));r.problems.reverse();assert_eq!(s.key,Some(key(&a)));assert!(s.toggle(&r,key(&a)));assert_eq!(s.key,None);}
    #[test]fn changed_or_duplicate_problem_cannot_expand_wrong_item(){let mut r=report();let a=problem(DirectoryProblemKind::Metadata,5);let b=problem(DirectoryProblemKind::Metadata,32);r.problems=vec![b];let mut s=Selection::default();assert!(!s.toggle(&r,key(&a)));r.problems=vec![a.clone(),a.clone()];assert!(!s.toggle(&r,key(&a)));assert_eq!(s.key,None);}
    #[test]fn copy_keeps_original_error_counts_and_bounded_detail_list(){let mut r=report();r.metadata.failed=70;r.problems=(0..70).map(|i|{let mut p=problem(DirectoryProblemKind::Metadata,5);p.path=format!("E:/owned/{i}").into();p}).collect();r.truncated=true;let text=copy_text(&r);assert!(text.contains("失败 70"));assert!(text.contains(&r.problems[0].reason));assert_eq!(text.matches("技术详情：").count(),64);assert!(text.contains("计数包含其余"));}
    #[test]fn old_scope_revision_generation_or_request_is_never_accepted(){use fm_contracts::Lane;let token=Token{ticket:Ticket{session:9,lane:Lane::Directory,generation:2},revision:3,query_generation:4,request:5};assert!(accepts(true,Some(token),token));assert!(!accepts(false,Some(token),token));assert!(!accepts(true,None,token));for changed in [Token{revision:4,..token},Token{request:6,..token},Token{query_generation:5,..token},Token{ticket:Ticket{generation:3,..token.ticket},..token}]{assert!(!accepts(true,Some(token),changed));}}
    #[test]fn path_only_truncated_source_is_explicitly_incomplete_not_a_permission_claim(){let path=PathBuf::from(format!("E:/owned/{}","long-path/".repeat(30)));let prefix=format!("metadata.resolve: {}",path.display());let p=DirectoryProblem{path,kind:DirectoryProblemKind::Metadata,reason:prefix.chars().take(240).collect()};assert!(missing_native_detail(&p));assert_eq!(label(&p),"诊断信息不完整");assert!(cause(&p).contains("暂不能判断"));}

    #[test]fn native_record_path_identity_and_raw_export_are_independent_of_display_limit(){
        use fm_application::NativeReadFailure;use std::io;
        let path=PathBuf::from(format!("E:/{}","long-path/".repeat(600)));
        let record=NativeReadFailure::from_io("metadata.resolve",&path,&io::Error::from_raw_os_error(5));
        let p=DirectoryProblem{path:path.clone(),kind:DirectoryProblemKind::Metadata,reason:record.encode()};
        assert_eq!(label(&p),"补充信息受限");assert_eq!(key(&p).path,path);assert!(technical_text(&p).contains("界面已截短"));
        let mut r=report();r.problems=vec![p.clone()];let copied=copy_text(&r);assert!(copied.contains(&path.display().to_string()));assert!(copied.contains(&record.message));
        let mut wrong=p;wrong.path="E:/another-item".into();assert_eq!(label(&wrong),"补充信息读取失败");
    }

}

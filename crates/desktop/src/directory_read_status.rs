//! Presentation of retained directory records, never authority to operate on a path.
use fm_contracts::EntryVerification;

/// Only the canonical suffix emitted by read_failure::native is interpreted.
/// English/localized messages, HRESULT text and truncated reasons are not OS evidence.
pub(crate) fn native_code(reason: &str) -> Option<i32> {
    if let Some(record)=fm_application::NativeReadFailure::decode(reason){return record.raw_os_error;}
    // Backward-compatible canonical records only; partial suffixes and prose
    // remain unknown. New metadata results always use the typed record above.
    let (prefix, code) = reason.rsplit_once("; raw_os_error=Some(")?;
    if !prefix.contains(" [io_kind=") { return None; }
    code.strip_suffix(")]")?.parse().ok()
}

pub(crate) fn native_message(reason:&str)->String{
    fm_application::NativeReadFailure::decode(reason).map(|record|record.full_text()).unwrap_or_else(||reason.to_owned())
}
pub(crate) fn notice(_verification:&EntryVerification)->Option<String>{None}

pub(crate) fn retained_metadata_fields(verification: &EntryVerification, attributes: Option<u32>) -> bool {
    matches!(verification, EntryVerification::Failed(reason)
        if attributes.is_some() && (fm_application::NativeReadFailure::decode(reason).is_some_and(|record|record.phase=="metadata.resolve") || reason.starts_with("metadata.resolve: "))
        && matches!(native_code(reason), Some(5 | 32)))
}

/// Usable display data is not handle proof or operation authority.
pub(crate) fn usable_metadata_fields(verification:&EntryVerification,attributes:Option<u32>)->bool {
    verification.verified() || (matches!(verification,EntryVerification::DirectorySnapshot) && attributes.is_some())
        || retained_metadata_fields(verification,attributes)
}

pub(crate) fn metadata_label(_verification:&EntryVerification)->Option<&'static str>{None}
/// Exact local actor admission failure, never inferred from path/error prose.
pub(crate) fn capacity_exhausted(reason:&str)->bool{reason==fm_contracts::DIRECTORY_CAPACITY_ERROR||reason=="directory panel budget exhausted (8)"}
/// Only errors opening the requested directory carry evidence about that folder.
/// An auxiliary worker or a child entry failing does not make the folder inaccessible.
fn directory_error_labels(reason: &str) -> (&'static str, &'static str) {
    if capacity_exhausted(reason) {
        return ("目录会话容量已满，请关闭不用的目录标签后重试", " · 目录会话容量已满");
    }
    if reason == "Read outside explicit private roots" {
        return ("超出当前读取范围", " · 超出读取范围");
    }
    let record = fm_application::NativeReadFailure::decode(reason);
    let phase = record.as_ref().map(|e| e.phase.as_str()).or_else(|| reason.split_once(": ").map(|(phase, _)| phase));
    let directory_open = matches!(phase, Some("root.authorize" | "root.inspect" | "root.prepare" | "scan.directory_lease" |
        "scan.read_dir" | "scan.verify_root" | "snapshot.resolve_root" | "snapshot.directory_lease" |
        "snapshot.open" | "snapshot.verify_root" | "provisional.open_root" | "provisional.open_target"));
    let code = if !directory_open { None } else if let Some(record) = record {
        record.raw_os_error
    } else {
        // read_failure::native's full canonical suffix, not an OS number in free-form text.
        let parsed = native_code(reason);
        parsed.filter(|code| reason.ends_with(&format!(" [io_kind={:?}; raw_os_error=Some({code})]",
            std::io::Error::from_raw_os_error(*code).kind())))
    };
    match code {
        Some(2 | 3) => ("找不到此文件夹", " · 找不到文件夹"),
        Some(5) => ("没有读取权限", " · 没有读取权限"),
        Some(32 | 33) => ("文件夹正被占用", " · 正被占用"),
        _ => ("读取失败", " · 读取失败"),
    }
}
pub(crate) fn directory_label(reason: &str) -> &'static str { directory_error_labels(reason).0 }
pub(crate) fn directory_status_suffix(reason: &str) -> &'static str { directory_error_labels(reason).1 }
pub(crate) fn directory_message(reason:&str)->String{fm_settings::localization::tr(directory_label(reason)).into()}

#[cfg(test)]
mod tests {
    use super::*;
    fn reason(code: i32) -> String {
        format!("metadata.resolve: C:\\owned\\item: native message [io_kind=PermissionDenied; raw_os_error=Some({code})]")
    }
    #[test]
    fn raw_codes_are_not_guessed_from_error_words_or_partial_suffixes() {
        assert_eq!(native_code("access denied (os error 5)"), None);
        assert_eq!(native_code("raw_os_error=Some(5)"), None);
        assert_eq!(native_code("metadata.resolve: C:\\item [io_kind=Other; raw_os_error=None]"), None);
        assert_eq!(native_code(&(reason(5)+" trailing")), None);
        assert_eq!(native_code(&reason(32)), Some(32));
    }
    #[test]
    fn denied_and_sharing_failures_keep_observed_values_without_becoming_verified() {
        for code in [5,32] {
            let failed=EntryVerification::Failed(reason(code));
            assert!(retained_metadata_fields(&failed, Some(32)));
            assert!(!failed.verified()); assert!(!failed.pending());
            assert!(!retained_metadata_fields(&failed, None));
        }
        assert!(!retained_metadata_fields(&EntryVerification::Failed(reason(3)),Some(32)));
        assert!(!retained_metadata_fields(&EntryVerification::Failed("identity changed".into()),Some(32)));
    }
    #[test]
    fn supplemental_failures_and_directory_content_failures_are_distinct() {
        let denied=reason(5); let sharing=reason(32);
        assert_eq!(metadata_label(&EntryVerification::Failed(denied.clone())),None);
        assert_eq!(metadata_label(&EntryVerification::Failed(sharing)),None);
        assert_eq!(directory_message(&denied),"读取失败");
        assert!(native_message(&denied).contains("raw_os_error"));
        assert_eq!(directory_label("access denied model"),"读取失败");
    }
    #[test]fn typed_native_values_win_over_message_prose_and_display_truncation(){
        use fm_application::NativeReadFailure;use std::{io,path::Path};
        let path=std::path::PathBuf::from(format!("E:/{}","long/".repeat(100)));
        for code in [5,32,3,12345]{let record=NativeReadFailure::from_io("metadata.resolve",&path,&io::Error::from_raw_os_error(code));let encoded=record.encode();assert_eq!(native_code(&encoded),Some(code));assert!(native_message(&encoded).contains(&record.message));assert!(native_message(&encoded).contains(&path.display().to_string()));assert_eq!(native_code(&encoded.chars().take(240).collect::<String>()),None);}
        let unknown=NativeReadFailure::from_io("metadata.resolve",Path::new("E:/owned"),&io::Error::new(io::ErrorKind::Other,"access denied (os error 5)"));assert_eq!(native_code(&unknown.encode()),None);
        assert!(retained_metadata_fields(&EntryVerification::Failed(NativeReadFailure::from_io("metadata.resolve",&path,&io::Error::from_raw_os_error(5)).encode()),Some(32)));
    }

}


/// Only recognized worker message keys; never guess an OS code from prose.
pub(crate) fn read_failure_text(text:&fm_contracts::UiText)->bool {
    use fm_contracts::UiText;
    match text {
        UiText::Message{key,args}=>*key=="系统拒绝读取此文件（错误 {code}）。" || args.iter().any(|(_,value)|read_failure_text(value)),
        UiText::Sequence(values)=>values.iter().any(read_failure_text),
        UiText::Verbatim(_)=>false,
    }
}
pub(crate) fn preview_text(text:&fm_contracts::UiText)->String {
    if read_failure_text(text){fm_settings::localization::tr("无法访问").into()}
    else{fm_settings::localization::render(text)}
}
pub(crate) fn supplemental_only_partial(view:&fm_contracts::ViewSummary)->bool {
    // This exact canonical service state describes supplemental failure only.
    // Enumeration problems, watcher gaps and incomplete exact ordering remain visible.
    matches!(&view.state,fm_contracts::LoadState::Partial(reason)
        if view.issues==0 && view.metadata.failed>0
        && reason==&format!("{} 项信息核实失败",view.metadata.failed))
}

#[cfg(test)]mod permission166_tests {
 use super::*;use fm_contracts::*;
 #[test]fn default_surfaces_do_not_expose_native_failure_details(){
  for code in [5,32,3,12345]{let reason=format!("metadata.resolve: C:\\owned: native [io_kind=Other; raw_os_error=Some({code})]");let v=EntryVerification::Failed(reason.clone());assert!(notice(&v).is_none());assert!(metadata_label(&v).is_none());assert_eq!(directory_message(&reason),"读取失败");assert!(native_message(&reason).contains("raw_os_error"));}
 }
 #[test]fn observed_fields_stay_usable_without_claiming_verification(){
  for code in [5,32]{let v=EntryVerification::Failed(format!("metadata.resolve: C:\\owned [io_kind=Other; raw_os_error=Some({code})]"));assert!(usable_metadata_fields(&v,Some(32)));assert!(!usable_metadata_fields(&v,None));assert!(!v.verified());}
 }
 #[test]fn only_structured_native_read_errors_become_concise(){
  let text=UiText::format("系统拒绝读取此文件（错误 {code}）。",&[("code","5".into())]);assert!(read_failure_text(&text));assert_eq!(preview_text(&text),"无法访问");
  let arbitrary=UiText::Verbatim("os error 5 in a normal document".into());assert!(!read_failure_text(&arbitrary));assert_eq!(preview_text(&arbitrary),"os error 5 in a normal document");
 }
}

#[cfg(test)]mod wrapped_permission168_tests {
 use super::*;use fm_contracts::UiText;
 #[test]fn actual_application_wrapper_keeps_native_permission_kind(){
  let inner=UiText::format("系统拒绝读取此文件（错误 {code}）。",&[("code","5".into())]);
  let outer=UiText::with("预览不可用：{e}",&[("e",inner)]);
  assert!(read_failure_text(&outer));assert_eq!(preview_text(&outer),"无法访问");
 }
 #[test]fn unsupported_or_decoder_failure_is_not_a_permission_claim(){
  for e in [UiText::message("ZIP legacy/Unicode-extra filename encoding is not supported"),UiText::Verbatim("unsupported format (os error5 in prose)".into())]{
   let outer=UiText::with("预览不可用：{e}",&[("e",e)]);assert!(!read_failure_text(&outer));assert_ne!(preview_text(&outer),"无法访问");
  }
 }
}

/// Only structured native read records become the quiet opening notice.
pub(crate) fn native_operation_notice(message:&str)->Option<String>{
 fm_application::NativeReadFailure::decode(message).map(|_|fm_settings::localization::tr("无法访问").to_owned())
}
pub(crate) fn native_operation_details(message:&str)->String{native_message(message)}

#[cfg(test)]mod operation169_tests {
 use super::*;use std::{io,path::Path};
 #[test]fn typed_open_failure_is_concise_and_details_are_readable(){
  let raw=fm_application::NativeReadFailure::from_io("metadata.resolve",Path::new(r"C:\owned"),&io::Error::from_raw_os_error(5)).encode();
  assert_eq!(native_operation_notice(&raw).as_deref(),Some("无法访问"));
  let details=native_operation_details(&raw);assert!(details.contains("metadata.resolve"));assert!(details.contains("raw_os_error=Some(5)"));assert!(!details.contains("\"schema\""));
 }
 #[test]fn arbitrary_documents_and_other_operation_errors_are_not_reclassified(){
  for text in ["ZIP legacy filename unsupported","literal os error 5","target changed",""]{
   assert_eq!(native_operation_notice(text),None);assert_eq!(native_operation_details(text),text);
  }
 }
}

#[cfg(test)] mod capacity_classification_tests {
 use super::*;
 #[test]fn only_exact_actor_budget_error_is_capacity(){assert!(capacity_exhausted("directory panel budget exhausted (8)"));for reason in ["access denied","C:/directory panel budget exhausted (8)","directory panel budget exhausted (8) trailing"]{assert!(!capacity_exhausted(reason));assert_eq!(directory_label(reason),"读取失败");}}
 #[test]fn capacity_is_not_rendered_as_path_access_failure(){assert_ne!(directory_label("directory panel budget exhausted (8)"),"无法访问");assert_eq!(directory_status_suffix("directory panel budget exhausted (8)")," · 目录会话容量已满");}
}

#[cfg(test)] mod resident_capacity_tests { #[test] fn current_capacity_is_not_an_access_error(){assert!(super::capacity_exhausted(fm_contracts::DIRECTORY_CAPACITY_ERROR));assert!(!super::capacity_exhausted(&format!("{} extra",fm_contracts::DIRECTORY_CAPACITY_ERROR)));} }

#[cfg(all(test,windows))]
mod directory_path_failure_tests {
    use super::*;
    use std::{fs, io, path::Path};

    fn record(phase: &str, path: &Path, error: &io::Error) -> String {
        fm_application::NativeReadFailure::from_io(phase, path, error).encode()
    }
    fn legacy(phase: &str, path: &Path, code: i32) -> String {
        let e = io::Error::from_raw_os_error(code);
        format!("{phase}: {}: {e} [io_kind={:?}; raw_os_error={:?}]", path.display(), e.kind(), e.raw_os_error())
    }
    #[test]
    fn missing_directory_observed_by_windows_is_not_a_permission_failure() {
        let path=std::env::temp_dir().join(format!("missing-FilesMate-dir-{}-{}",std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos())).join("inbox");
        let error=fs::read_dir(&path).unwrap_err(); assert!(matches!(error.raw_os_error(),Some(2|3)));
        let reason=record("root.inspect",&path,&error);
        assert_eq!(directory_label(&reason),"找不到此文件夹"); assert_eq!(directory_status_suffix(&reason)," · 找不到文件夹");
        assert!(native_message(&reason).contains(&path.display().to_string()));
    }
    #[test]
    fn current_and_legacy_root_failures_keep_their_native_meaning() {
        let p=Path::new(r"C:\sample\path");
        for (code,body,suffix) in [(2,"找不到此文件夹"," · 找不到文件夹"),(3,"找不到此文件夹"," · 找不到文件夹"),
            (5,"没有读取权限"," · 没有读取权限"),(32,"文件夹正被占用"," · 正被占用"),(33,"文件夹正被占用"," · 正被占用"),
            (1117,"读取失败"," · 读取失败")] {
            for reason in [record("root.inspect",p,&io::Error::from_raw_os_error(code)),legacy("root.inspect",p,code)] {
                assert_eq!(directory_label(&reason),body);assert_eq!(directory_status_suffix(&reason),suffix);
            }
        }
    }
    #[test]
    fn ambiguous_children_malformed_errors_and_prose_do_not_diagnose_the_root() {
        assert_eq!(directory_label("Read outside explicit private roots"),"超出当前读取范围");
        assert_eq!(directory_label("系统找不到指定的文件。 (os error 2)"),"读取失败");
        assert_eq!(directory_label("Read outside explicit private roots plus text"),"读取失败");
        let p=Path::new(r"C:\not found (os error 5)");
        for reason in [record("scan.inspect_entry",p,&io::Error::from_raw_os_error(3)),
            record("root.inspect",p,&io::Error::other("permission denied (os error 5)")),
            legacy("read.spawn",p,5),format!("{} trailing",legacy("root.inspect",p,2)),
            "root.inspect: C:\\folder: os error 5".into(),"access denied".into(),
            "root.inspect: fake [io_kind=PermissionDenied; raw_os_error=Some(2)]".into()] {
            assert_eq!(directory_error_labels(&reason),("读取失败"," · 读取失败"));
        }
    }
}

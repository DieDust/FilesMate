//! Presentation-only checkbox identity. It does not authorize a file operation.
use fm_contracts::{Entry,LocatedFile,RowId};
pub(crate) fn validate(row:RowId,expected:&LocatedFile,current:&[(RowId,Entry)])->Result<(),String>{
    if expected.id.volume==0||expected.id.object==0{return Err("Checkbox requires a known item identity".into());}
    if current.len()!=1||current[0].0!=row||current[0].1.file!=*expected{return Err("Checkbox target is no longer the same visible item".into());}
    Ok(())
}
#[cfg(test)]mod tests{
    use super::*;use fm_contracts::*;
    fn entry()->Entry{Entry{file:LocatedFile{id:FileId{volume:1,object:9},path:"E:/owned/data".into()},name:"data".into(),is_dir:true,is_link:false,size:0,modified_ms:1,details:EntryDetails{verification:EntryVerification::DirectorySnapshot,created_ms:Some(1),accessed_ms:Some(1),attributes:Some(16)}}}
    #[test]fn same_identity_survives_rank_and_display_metadata_changes(){let old=entry();let mut current=old.clone();current.modified_ms=20;current.size=50;current.details.verification=EntryVerification::HandleVerified;assert!(validate(RowId(5),&old.file,&[(RowId(5),current)]).is_ok());}
    #[test]fn unknown_identity_is_never_rebased(){for volume in [true,false]{let mut old=entry();if volume{old.file.id.volume=0}else{old.file.id.object=0};assert!(validate(RowId(5),&old.file,&[(RowId(5),old.clone())]).is_err());}}
    #[test]fn replacement_file_identity_rejects(){let old=entry();let mut now=old.clone();now.file.id.object+=1;assert!(validate(RowId(5),&old.file,&[(RowId(5),now)]).is_err());}
    #[test]fn renamed_path_rejects(){let old=entry();let mut now=old.clone();now.file.path="E:/owned/renamed".into();assert!(validate(RowId(5),&old.file,&[(RowId(5),now)]).is_err());}
    #[test]fn missing_other_row_and_multiple_rows_reject(){let old=entry();assert!(validate(RowId(5),&old.file,&[]).is_err());assert!(validate(RowId(5),&old.file,&[(RowId(6),old.clone())]).is_err());assert!(validate(RowId(5),&old.file,&[(RowId(5),old.clone()),(RowId(6),old.clone())]).is_err());}
    #[test]fn selection_does_not_dereference_links_or_require_folder_kind(){let mut old=entry();old.is_dir=false;old.is_link=true;assert!(validate(RowId(5),&old.file,&[(RowId(5),old.clone())]).is_ok());}
}

use super::*;
use fm_contracts::*;
fn file()->LocatedFile{LocatedFile{id:FileId{volume:1,object:22},path:"C:/owned/tree/picture.png".into()}}
fn entry()->Entry{Entry{file:file(),name:"picture.png".into(),is_dir:false,is_link:false,size:42,modified_ms:1,details:EntryDetails{verification:EntryVerification::DirectorySnapshot,created_ms:Some(1),accessed_ms:Some(1),attributes:Some(32)}}}
#[test]fn same_member_is_independent_of_display_rank_and_metadata(){let mut e=entry();e.size=99;e.modified_ms=5;assert!(visible_member(RowId(44),&file(),&[(RowId(44),e)]).is_ok());}
#[test]fn replacement_and_rename_are_not_the_same_member(){let old=file();let mut new=old.clone();new.id.object+=1;assert!(same_member(&old,&new).is_err());new=old.clone();new.path="C:/owned/tree/other.png".into();assert!(same_member(&old,&new).is_err());}
#[test]fn unknown_identity_never_rebases(){for volume in [true,false]{let mut f=file();if volume{f.id.volume=0}else{f.id.object=0};assert!(same_member(&f,&f).is_err());}}
#[test]fn missing_replaced_row_or_collapsed_member_rejects(){assert!(visible_member(RowId(44),&file(),&[]).is_err());assert!(visible_member(RowId(44),&file(),&[(RowId(45),entry())]).is_err());assert!(visible_member(RowId(-44),&file(),&[(RowId(-44),entry())]).is_err());}

#[test]fn temporary_epoch_must_be_rendered_nonzero_epoch(){
 assert!(temporary_epoch(Some(9),9).is_ok());
 for expected in [None,Some(0),Some(8),Some(10)]{assert!(temporary_epoch(expected,9).is_err());}
 assert!(temporary_epoch(Some(0),0).is_err());
}

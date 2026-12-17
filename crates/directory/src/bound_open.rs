//! Navigation binding only. Native resolution still rereads the complete Entry.
use fm_contracts::{Entry,RowId};

pub(crate) fn validate(row:RowId,expected:&Entry,current:&[(RowId,Entry)])->Result<(),String> {
    if !expected.is_dir || expected.is_link || expected.file.id.volume==0 || expected.file.id.object==0 {
        return Err("directory open requires a known plain-directory identity".into());
    }
    if current.len()!=1 || current[0].0!=row || !expected.same_file_version(&current[0].1) {
        return Err("directory open target changed; retry with the current item".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use fm_contracts::*;
    fn entry()->Entry {Entry{file:LocatedFile{id:FileId{volume:1,object:7},path:"E:/owned/files".into()},name:"files".into(),is_dir:true,is_link:false,size:0,modified_ms:9,details:EntryDetails{verification:EntryVerification::DirectorySnapshot,created_ms:Some(2),accessed_ms:Some(3),attributes:Some(16)}}}
    #[test]fn same_directory_survives_unrelated_projection_and_rank_changes(){let e=entry();assert!(validate(RowId(4),&e,&[(RowId(4),e.clone())]).is_ok());}
    #[test]fn identity_and_path_are_both_required(){let e=entry();for which in 0..3{let mut c=e.clone();match which{0=>c.file.id.object+=1,1=>c.file.id.volume+=1,_=>c.file.path="E:/owned/renamed".into()};assert!(validate(RowId(4),&e,&[(RowId(4),c)]).is_err());}}
    #[test]fn unknown_identity_is_not_an_equal_known_identity(){for which in 0..2{let mut e=entry();if which==0{e.file.id.volume=0}else{e.file.id.object=0};assert!(validate(RowId(4),&e,&[(RowId(4),e.clone())]).is_err());}}
    #[test]fn removal_different_row_multiple_items_and_link_are_rejected(){let e=entry();assert!(validate(RowId(4),&e,&[]).is_err());assert!(validate(RowId(4),&e,&[(RowId(5),e.clone())]).is_err());assert!(validate(RowId(4),&e,&[(RowId(4),e.clone()),(RowId(5),e.clone())]).is_err());let mut c=e.clone();c.is_link=true;assert!(validate(RowId(4),&e,&[(RowId(4),c)]).is_err());}
    #[test]
    fn real_metadata_version_changes_are_not_silently_adopted() {
        let expected = entry();
        for which in 0..5 {
            let mut changed = expected.clone();
            match which {
                0 => changed.modified_ms += 1,
                1 => changed.details.created_ms = None,
                2 => changed.details.created_ms = Some(5),
                3 => changed.details.attributes = Some(18),
                _ => changed.is_dir = false,
            }
            assert!(validate(RowId(4), &expected, &[(RowId(4), changed)]).is_err());
        }
    }

    #[test]
    fn handle_allocation_is_not_the_length_of_a_plain_directory() {
        let expected = entry();
        let mut observed = expected.clone();
        observed.size = 4096;
        observed.details.verification = EntryVerification::HandleVerified;
        assert!(validate(RowId(4), &expected, &[(RowId(4), observed)]).is_ok());
    }
    #[test]fn verification_provenance_and_read_access_time_are_not_file_version(){let e=entry();let mut c=e.clone();c.details.verification=EntryVerification::HandleVerified;c.details.accessed_ms=Some(99);assert!(validate(RowId(4),&e,&[(RowId(4),c)]).is_ok());}
}

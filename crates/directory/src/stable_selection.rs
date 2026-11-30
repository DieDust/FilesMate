//! Identity-only plain selection. Does not authorize opening or file operations.
use fm_contracts::{Entry,LocatedFile,RowId};
pub(super) fn same_member(expected:&LocatedFile,current:&LocatedFile)->Result<(),String>{
    if expected.id.volume==0 || expected.id.object==0 || expected!=current {
        Err("Selected item identity or path changed".into())
    } else {Ok(())}
}
pub(super) fn visible_member(row:RowId,expected:&LocatedFile,current:&[(RowId,Entry)])->Result<(),String>{
    if row.0<=0 || current.len()!=1 || current[0].0!=row {return Err("Selected item is no longer visible".into());}
    same_member(expected,&current[0].1.file)
}
#[cfg(test)] #[path="stable_selection_tests.rs"] mod tests;

pub(super) fn temporary_epoch(expected:Option<u64>,current:u64)->Result<(),String>{
    if expected==Some(current)&&current!=0 {Ok(())}else{Err("Temporary selection epoch changed".into())}
}

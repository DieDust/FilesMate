//! Fixed-cardinality diagnostics. No paths, filenames, or arbitrary error messages.
#[derive(Clone,Copy,Debug)]pub(crate) enum Stage{Admission,Metadata,Directory,Iteration,Depth}
#[derive(Clone,Copy,Debug)]enum Category{Permission,Missing,Sharing,Reparse,Hardlink,AdmissionOther,Depth,Io}
#[derive(Clone,Copy,Debug)]struct First{stage:Stage,category:Category,os:Option<i32>}
#[derive(Clone,Copy,Debug,Default)]pub(crate) struct Summary{permission:u64,missing:u64,sharing:u64,reparse:u64,hardlink:u64,admission_other:u64,depth:u64,io:u64,excluded:u64,stages:[u64;5],first:Option<First>}
impl Summary{
 pub(crate) fn excluded(&mut self){self.excluded=self.excluded.saturating_add(1)}
 fn add(&mut self,stage:Stage,category:Category,os:Option<i32>){let slot=match stage{Stage::Admission=>0,Stage::Metadata=>1,Stage::Directory=>2,Stage::Iteration=>3,Stage::Depth=>4};self.stages[slot]=self.stages[slot].saturating_add(1);let n=match category{Category::Permission=>&mut self.permission,Category::Missing=>&mut self.missing,Category::Sharing=>&mut self.sharing,Category::Reparse=>&mut self.reparse,Category::Hardlink=>&mut self.hardlink,Category::AdmissionOther=>&mut self.admission_other,Category::Depth=>&mut self.depth,Category::Io=>&mut self.io};*n=n.saturating_add(1);if self.first.is_none(){self.first=Some(First{stage,category,os})}}
 pub(crate) fn error(&mut self,stage:Stage,e:&std::io::Error){
  use crate::read_scope::PolicyRefusal;
  let refusal=e.get_ref().and_then(|inner|inner.downcast_ref::<PolicyRefusal>());
  let category=match refusal{Some(PolicyRefusal::Reparse)=>Category::Reparse,Some(PolicyRefusal::Hardlink)=>Category::Hardlink,None=>match (e.kind(),e.raw_os_error()){
   (std::io::ErrorKind::PermissionDenied,_)=>Category::Permission,
   (std::io::ErrorKind::NotFound,_)=>Category::Missing,
   (_,Some(32|33))=>Category::Sharing,
   (std::io::ErrorKind::Other,_)if matches!(stage,Stage::Admission)=>Category::AdmissionOther,
   _=>Category::Io,
  }};self.add(stage,category,e.raw_os_error());
 }
 pub(crate) fn depth(&mut self){self.add(Stage::Depth,Category::Depth,None)}
 pub(crate) fn describe(&self)->String{let first=self.first.map(|f|format!("{:?}/{:?}/os={:?}",f.stage,f.category,f.os)).unwrap_or_else(||"none".into());format!("read_categories(permission={}, disappeared={}, sharing={}, policy_reparse_refused={}, policy_hardlink_refused={}, admission_other={}, depth={}, other_io={}); policy_excluded={}; read_stages(admission={}, metadata={}, directory={}, iteration={}, depth={}); first_error={first}",self.permission,self.missing,self.sharing,self.reparse,self.hardlink,self.admission_other,self.depth,self.io,self.excluded,self.stages[0],self.stages[1],self.stages[2],self.stages[3],self.stages[4])}
}
#[cfg(test)]mod tests{
 use super::*;
 #[test]fn typed_policy_refusals_are_distinct_from_exclusions_and_io(){
  let mut d=Summary::default();d.error(Stage::Admission,&std::io::Error::other(crate::read_scope::PolicyRefusal::Hardlink));d.error(Stage::Metadata,&std::io::Error::other(crate::read_scope::PolicyRefusal::Reparse));d.error(Stage::Admission,&std::io::Error::other("Private read rejects hard-link aliases"));
  assert_eq!(d.hardlink,1);assert_eq!(d.reparse,1);assert_eq!(d.admission_other,1);assert_eq!(d.excluded,0);assert_eq!(d.stages,[2,1,0,0,0]);assert!(d.describe().contains("Admission/Hardlink"));
 }
 #[test]fn native_error_categories_and_refusal_counts_are_bounded(){
  let mut d=Summary::default();for code in [5,32,33,2,3]{d.error(Stage::Admission,&std::io::Error::from_raw_os_error(code));}assert_eq!(d.permission,1);assert_eq!(d.sharing,2);assert_eq!(d.missing,2);
  d.hardlink=u64::MAX;d.error(Stage::Admission,&std::io::Error::other(crate::read_scope::PolicyRefusal::Hardlink));assert_eq!(d.hardlink,u64::MAX);assert!(d.describe().len()<768);
 }

 #[test]fn privacy_categories_preserve_first_without_retaining_error_text(){let mut d=Summary::default();d.error(Stage::Metadata,&std::io::Error::new(std::io::ErrorKind::PermissionDenied,r"C:\private\secret.txt"));d.error(Stage::Iteration,&std::io::Error::from_raw_os_error(32));d.error(Stage::Admission,&std::io::Error::new(std::io::ErrorKind::NotFound,"private missing"));d.excluded();let text=d.describe();assert!(text.contains("permission=1"));assert!(text.contains("disappeared=1"));assert!(text.contains("sharing=1"));assert!(text.contains("Metadata/Permission"));assert!(!text.contains("secret"));assert!(!text.contains("private"));}
 #[test]fn exclusions_are_not_read_failures_and_counts_saturate(){let mut d=Summary::default();d.excluded=u64::MAX;d.excluded();assert_eq!(d.excluded,u64::MAX);assert!(d.first.is_none());d.depth();assert_eq!(d.depth,1);assert!(d.describe().len()<512);}
 #[test]fn stage_counts_separate_admission_from_metadata_and_directory(){let mut d=Summary::default();for stage in [Stage::Admission,Stage::Metadata,Stage::Directory,Stage::Iteration]{d.error(stage,&std::io::Error::new(std::io::ErrorKind::PermissionDenied,"hidden"));}d.depth();d.excluded();assert_eq!(d.stages,[1,1,1,1,1]);assert_eq!(d.permission,4);assert!(d.describe().contains("read_stages(admission=1, metadata=1, directory=1, iteration=1, depth=1)"));assert!(!d.describe().contains("hidden"));}
 #[test]fn stage_counts_saturate_and_remain_constant_size(){let mut d=Summary::default();d.stages=[u64::MAX;5];d.permission=u64::MAX;d.error(Stage::Admission,&std::io::Error::new(std::io::ErrorKind::PermissionDenied,"private"));assert_eq!(d.stages,[u64::MAX;5]);assert_eq!(d.permission,u64::MAX);assert!(d.describe().len()<768);}

}

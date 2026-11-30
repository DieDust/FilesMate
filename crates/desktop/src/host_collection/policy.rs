//! Row menus keep their own target; current directory/collection selection is unrelated.
#[derive(Clone)]
pub struct RowBinding<T>{pub nonce:u64,pub epoch:u64,pub revision:u64,pub id:u64,pub file:T}
impl<T:PartialEq> RowBinding<T>{
 pub fn current<'a>(&self,nonce:Option<u64>,epoch:u64,revision:u64,item:Option<(u64,&'a T)>)->bool where T:'a {
  nonce==Some(self.nonce)&&epoch==self.epoch&&revision==self.revision&&item.is_some_and(|(id,file)|id==self.id&&file==&self.file)
 }
}
#[cfg(test)]mod tests{
 use super::*;
 #[test]fn row_menu_never_substitutes_current_selection(){let b=RowBinding{nonce:9,epoch:3,revision:8,id:2,file:"second"};assert!(b.current(Some(9),3,8,Some((2,&"second"))));assert!(!b.current(Some(9),3,8,Some((1,&"first"))));}
 #[test]fn new_menu_or_revision_or_same_path_replacement_revokes_old_command(){let b=RowBinding{nonce:9,epoch:3,revision:8,id:2,file:("same-path",15)};for(n,e,r,id,file)in[(Some(10),3,8,2,("same-path",15)),(Some(9),4,8,2,("same-path",15)),(Some(9),3,9,2,("same-path",15)),(Some(9),3,8,2,("same-path",16)),(None,3,8,2,("same-path",15))]{assert!(!b.current(n,e,r,Some((id,&file))));}assert!(!b.current(Some(9),3,8,None));}
}

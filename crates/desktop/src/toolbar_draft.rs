//! Local edit transaction. Persistence is owned by the host's one explicit finish.
#[derive(Clone)]
pub(crate) struct Draft<T> { baseline:T, pub value:T }
impl<T:Clone+PartialEq> Draft<T> {
    pub fn new(value:T)->Self{Self{baseline:value.clone(),value}}
    pub fn finish(&self,current:&T)->Result<T,&'static str>{
        if current!=&self.baseline {return Err("Toolbar settings changed in another window; cancel and reopen the editor");}
        Ok(self.value.clone())
    }
}

#[cfg(test)]mod tests {
    use super::*;
    #[derive(Clone,PartialEq,Debug)]struct Settings{order:Vec<u8>,label:Option<String>,visible:bool}
    fn initial()->Settings{Settings{order:vec![1,2],label:None,visible:true}}
    #[test]fn draft_is_live_but_does_not_modify_saved_settings(){
        let saved=initial();let mut draft=Draft::new(saved.clone());
        draft.value.order.reverse();draft.value.label=Some(String::new());draft.value.visible=false;
        assert_eq!(saved,initial());assert_eq!(draft.value.order,vec![2,1]);
        assert_eq!(draft.value.label.as_deref(),Some(""));
        drop(draft);assert_eq!(saved,initial());
    }
    #[test]fn finish_commits_all_fields_together(){
        let saved=initial();let mut draft=Draft::new(saved.clone());
        draft.value.order.reverse();draft.value.label=Some("Rename".into());draft.value.visible=false;
        let committed=draft.finish(&saved).unwrap();assert_eq!(committed,draft.value);
    }
    #[test]fn concurrent_changes_are_not_overwritten(){
        let saved=initial();let mut draft=Draft::new(saved.clone());draft.value.label=Some("mine".into());
        let mut current=saved.clone();current.visible=false;
        assert!(draft.finish(&current).is_err());assert!(!current.visible);
        assert_eq!(draft.value.label.as_deref(),Some("mine"));
    }
}

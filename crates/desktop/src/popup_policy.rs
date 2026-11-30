//! Logical opening/closing rules, independent of rendering and command execution.
pub(crate) fn should_close(key:&str,pending:Option<&str>,current:Option<&str>,open:bool)->bool {
    pending==Some(key) || (open && current==Some(key))
}
pub(crate) fn context_changed<T:PartialEq>(previous:&mut Option<T>,current:T)->bool {
    if previous.as_ref()==Some(&current){return false;}
    previous.replace(current).is_some()
}
#[cfg(test)]mod tests {
    use super::*;
    #[test]fn first_press_opens_second_press_closes_pending_or_painted_popup(){
        assert!(!should_close("sort",None,None,false));
        assert!(should_close("sort",Some("sort"),None,false));
        assert!(should_close("sort",None,Some("sort"),true));
        assert!(!should_close("view",None,Some("sort"),true));
        assert!(!should_close("sort",None,Some("sort"),false));
    }
    #[test]fn switching_a_pending_menu_replaces_it_instead_of_closing_the_other_key(){
        assert!(!should_close("view",Some("sort"),Some("sort"),true));
    }
    #[test]fn context_is_bound_to_session_path_and_page_kind(){
        let mut previous=None;
        assert!(!context_changed(&mut previous,(1,"A",0)));
        assert!(!context_changed(&mut previous,(1,"A",0)));
        assert!(context_changed(&mut previous,(1,"B",0)));
        assert!(context_changed(&mut previous,(2,"B",0)));
        assert!(context_changed(&mut previous,(2,"B",1)));
    }
}

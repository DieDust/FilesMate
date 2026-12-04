//! Small navigation decisions shared by the host and lightweight regressions.
use std::{ops::Range, path::{Path, PathBuf}};

pub(super) fn address_selection(has_address: bool, input_busy: bool, text: &str) -> Option<Range<usize>> {
    (has_address && !input_busy).then_some(0..text.len())
}

pub(super) fn context_menu_key(key: &str, shift: bool, other_modifiers: bool) -> bool {
    !other_modifiers && if shift { key == "f10" } else { matches!(key, "apps" | "menu") }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum ParentTarget { Stay, Home, Directory(PathBuf) }

pub(super) fn parent_target(path: &Path, directory: bool, navigation_pending: bool) -> ParentTarget {
    if !directory || navigation_pending { return ParentTarget::Stay; }
    path.parent().map_or(ParentTarget::Home, |p| ParentTarget::Directory(p.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn address_focus_preserves_draft_and_selects_unicode_on_every_invocation() {
        let draft = String::from("C:\\测试\\未提交");
        let before = draft.clone();
        for _ in 0..3 {
            assert_eq!(address_selection(true, false, &draft), Some(0..draft.len()));
            assert_eq!(draft, before);
        }
    }

    #[test]
    fn address_command_does_not_interrupt_inline_name_edit_or_pages_without_an_address() {
        assert_eq!(address_selection(true, true, "new name.txt"), None);
        assert_eq!(address_selection(false, false, ""), None);
    }

    #[test]
    fn only_the_menu_key_and_shift_f10_open_context_menus() {
        assert!(context_menu_key("apps", false, false));
        assert!(context_menu_key("menu", false, false));
        assert!(context_menu_key("f10", true, false));
        assert!(!context_menu_key("f10", false, false));
        assert!(!context_menu_key("f10", true, true));
        assert!(!context_menu_key("menu", true, false));
    }

    #[test]
    fn parent_navigation_waits_for_pending_navigation_and_stays_on_home() {
        let child = Path::new("C:\\fixtures\\small");
        assert_eq!(parent_target(child, true, false), ParentTarget::Directory(PathBuf::from("C:\\fixtures")));
        assert_eq!(parent_target(child, true, true), ParentTarget::Stay);
        assert_eq!(parent_target(child, false, false), ParentTarget::Stay);
    }

    #[test]
    fn drive_and_share_roots_go_home_without_constructing_invalid_parent() {
        for root in ["C:\\", "\\\\server\\share\\"] {
            assert_eq!(parent_target(Path::new(root), true, false), ParentTarget::Home);
            assert_eq!(parent_target(Path::new(root), false, false), ParentTarget::Stay);
        }
    }
}

/// Back to the direct parent selects the directory just left. Forward and
/// unrelated history entries retain their own saved selection/viewport.
pub(super) fn return_selects_child(source:&Path,target:&Path,forward:bool)->bool {
    !forward && source.parent()==Some(target)
}
#[cfg(test)]
mod parent_return_tests {
 use super::*;
 #[test] fn up_and_back_select_only_direct_child(){
  let source=Path::new("C:/fixtures/child");
  assert!(return_selects_child(source,Path::new("C:/fixtures"),false));
  assert!(!return_selects_child(source,Path::new("C:/other"),false));
  assert!(!return_selects_child(source,Path::new("C:/"),false));
  assert!(!return_selects_child(source,source,false));
 }
 #[test] fn forward_preserves_history_instead_of_overriding_selection(){
  assert!(!return_selects_child(Path::new("C:/fixtures/child"),Path::new("C:/fixtures"),true));
 }
 #[test] fn unicode_child_is_not_reconstructed_from_display_name(){
  assert!(return_selects_child(Path::new("C:/fixtures/文件夹 name"),Path::new("C:/fixtures"),false));
 }
}

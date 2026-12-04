//! Author identity changes with source/control lifetime, not progress labels.
pub(crate) fn directory_information_only(is_dir:bool,is_link:bool)->bool{is_dir&&is_link}
pub(crate) fn progress_changes_author(was_running:bool,running:bool)->bool{was_running!=running}
pub(crate)fn preview_button_command(command:u8)->bool{matches!(command,5..=8|17..=31)}
#[cfg(test)]mod tests{
 use super::*;
 #[test]fn cancellation_is_a_button_command(){assert!(preview_button_command(29));}
 #[test]fn fullscreen_routes_to_button_and_close_keeps_its_own_command(){
  assert!(preview_button_command(31));
  assert!(!preview_button_command(2));
 }
 #[test]fn ordinary_directory_is_admitted(){assert!(!directory_information_only(true,false));}
 #[test]fn directory_link_is_never_followed(){assert!(directory_information_only(true,true));}
 #[test]fn files_retain_existing_admission(){assert!(!directory_information_only(false,false));assert!(!directory_information_only(false,true));}
 #[test]fn progress_retains_inflight_author(){assert!(!progress_changes_author(true,true));}
 #[test]fn terminal_removes_old_author(){assert!(progress_changes_author(true,false));}
 #[test]fn new_task_changes_author(){assert!(progress_changes_author(false,true));}
 #[test]fn idle_label_does_not_create_new_author(){assert!(!progress_changes_author(false,false));}
}

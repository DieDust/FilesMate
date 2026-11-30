//! A captured preview selection may still refer to the previously shown file.
//! Only that same source's version may invalidate the current audio session.
use fm_application::preview_model::Selection;
use fm_contracts::LocatedFile;

pub(super) fn selected_version(file: &LocatedFile, selected: Option<&Selection>) -> Option<(u64,u64)> {
    selected.filter(|s| s.file.volume==file.id.volume && s.file.object==file.id.object && s.file.path==file.path)
        .map(|s| (s.version.size,s.version.modified_ms))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fm_application::preview_model::{FileKey,Owner,Version};
    use fm_contracts::FileId;
    fn file()->LocatedFile { LocatedFile{id:FileId{volume:4,object:9},path:r"E:\owned\b.wav".into()} }
    fn selection()->Selection {
        Selection{owner:Owner{window:1,tab:2,pane:3},file:FileKey{volume:4,object:9,path:file().path},
            version:Version{size:64,modified_ms:540,is_dir:false,is_link:false}}
    }
    #[test] fn current_source_supplies_its_observed_version() {assert_eq!(selected_version(&file(),Some(&selection())),Some((64,540)));}
    #[test] fn stale_previous_file_does_not_seed_new_audio_version() {
        let mut old=selection();old.file.object=8;old.file.path=r"E:\owned\a.wav".into();
        assert_eq!(selected_version(&file(),Some(&old)),None);
    }
    #[test] fn replacement_same_path_with_new_identity_is_not_current() {
        let mut old=selection();old.file.object=8;assert_eq!(selected_version(&file(),Some(&old)),None);
    }
    #[test] fn renamed_path_and_different_volume_do_not_cross_bind() {
        let mut old=selection();old.file.path=r"E:\owned\old-name.wav".into();assert_eq!(selected_version(&file(),Some(&old)),None);
        old=selection();old.file.volume=5;assert_eq!(selected_version(&file(),Some(&old)),None);
    }
    #[test] fn no_capture_is_unknown_and_same_file_changed_stamp_is_new() {
        assert_eq!(selected_version(&file(),None),None);
        let mut new=selection();new.version.modified_ms=541;new.version.size=128;
        assert_eq!(selected_version(&file(),Some(&new)),Some((128,541)));
    }
}

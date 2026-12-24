//! Pure production-plan regressions; Rust compilation/execution NOT_RUN in this phase.
// R1 hitbox -> paint source consumer probe lives in the focused repair check;
// these R2 definitions call the actual production admission and commit plans.
// Disambiguate the builtin attribute from gpui::test inherited via crate::*.
use ::core::prelude::v1::test;
use super::*;
use fm_contracts::FileId;
fn folder(id:u64)->LocatedFile {
    LocatedFile{id:FileId{volume:1,object:id},path:format!("C:/fixture/{id}").into()}
}
#[test]
fn folder_drop_opens_only_new_identities_in_input_order() {
    let a=folder(1);let b=folder(2);let c=folder(3);
    assert_eq!(tab_plan(&[b.clone(),a.clone(),b.clone(),c.clone()],&[(71,Some(a))]).unwrap(),
        vec![TabTarget::New(b),TabTarget::Existing(71),TabTarget::New(c)]);
}
#[test]
fn full_strip_still_selects_duplicate_without_allocating() {
    let existing=(1..=fm_settings::TAB_LIMIT as u64).map(|id|(id,Some(folder(id)))).collect::<Vec<_>>();
    assert_eq!(tab_plan(&[folder(1)],&existing).unwrap(),vec![TabTarget::Existing(1)]);
    assert!(tab_plan(&[folder(1),folder(99)],&existing).is_err());
    assert_eq!(existing.len(),fm_settings::TAB_LIMIT);
}
#[test]
fn empty_or_invalid_folder_batch_has_no_tab_plan() {
    assert!(tab_plan(&[],&[]).is_err());
    let mut bad=folder(1);bad.path="relative".into();
    assert!(tab_plan(&[folder(2),bad],&[]).is_err());
}
fn preferences(ids:&[u64])->fm_settings::Preferences {
    let mut p=fm_settings::Preferences::default();
    for id in ids {p.bookmark_command(fm_settings::bookmarks::Command::Add {
        directory:folder(*id),label:format!("Folder {id}")}).unwrap();}
    p
}
#[test]
fn pin_reorder_has_a_real_end_target_without_changing_other_settings() {
    let original=preferences(&[1,2,3]);let id=original.navigation.pins[0].id;
    let next=pin_reorder(&original,&original.navigation.pins,id,None).unwrap();
    assert_eq!(next.navigation.pins.iter().map(|p|p.location().unwrap().id.object).collect::<Vec<_>>(),vec![2,3,1]);
    let mut expected=original.clone();expected.navigation.pins=next.navigation.pins.clone();
    assert_eq!(serde_json::to_vec(&next).unwrap(),serde_json::to_vec(&expected).unwrap());
    assert_eq!(original.navigation.pins[0].location(),Some(&folder(1)));
}
#[test]
fn stale_pin_gesture_or_removed_anchor_cannot_change_order() {
    let original=preferences(&[1,2,3]);let id=original.navigation.pins[0].id;
    let mut stale=original.navigation.pins.clone();stale.swap(0,1);
    assert!(pin_reorder(&original,&stale,id,None).is_err());
    assert!(pin_reorder(&original,&original.navigation.pins,id,Some(999)).is_err());
    assert!(pin_reorder(&original,&original.navigation.pins,999,None).is_err());
}
#[test]
fn bar_order_accepts_metadata_updates_and_appends_when_visually_full() {
    use fm_settings::bookmarks::Surface;
    let mut original = surface_preferences(Surface::Bar, 32);
    let expected = original.navigation.references(Surface::Bar).to_vec();
    let id = expected[2].id;
    original.navigation.bookmarks.as_mut().unwrap()[2].unavailable = Some("Rebinding".into());
    let (more, added) = prepare_references(&original, Surface::Bar, &[folder(33)], None).unwrap();
    assert_eq!(more.navigation.references(Surface::Bar).len(), 33);
    assert_eq!(more.navigation.references(Surface::Bar).last().map(|pin| pin.id), added);
    let sorted = reference_reorder(&original, Surface::Bar, &expected, id, Some(expected[0].id)).unwrap();
    assert_eq!(sorted.navigation.references(Surface::Bar)[0].id, id);
    assert_eq!(sorted.navigation.references(Surface::Bar)[0].unavailable.as_deref(), Some("Rebinding"));
    assert!(reference_reorder(&more, Surface::Bar, &expected, id, None).is_err());
}

#[test]
fn pin_batch_inserts_before_anchor_and_selects_duplicates_by_identity() {
    let original=preferences(&[1,2]);let anchor=original.navigation.pins[1].id;
    let (next,selected)=prepare_pins(&original,&[folder(3),folder(1),folder(3)],Some(anchor)).unwrap();
    assert_eq!(next.navigation.pins.iter().map(|p|p.location().unwrap().id.object).collect::<Vec<_>>(),vec![3,1,2]);
    assert_eq!(selected,Some(next.navigation.pins[1].id));
}
#[test]
fn invalid_or_over_capacity_pin_batch_does_not_mutate_original() {
    let original=preferences(&(1..=fm_settings::PIN_LIMIT as u64).collect::<Vec<_>>());
    let bytes=serde_json::to_vec(&original).unwrap();
    assert!(prepare_pins(&original,&[folder(99)],None).is_err());
    assert!(prepare_pins(&original,&[],None).is_err());
    assert!(prepare_pins(&original,&[folder(1)],Some(999)).is_err());
    assert_eq!(serde_json::to_vec(&original).unwrap(),bytes);
}
#[test]
fn cancelled_or_superseded_drop_reply_never_reenters_commit() {
    assert!(!drop_reply_current(None,false,41));
    assert!(!drop_reply_current(Some(42),true,41));
    assert!(!drop_reply_current(Some(41),false,41));
    assert!(drop_reply_current(Some(41),true,41));
}
#[test]
fn pin_motion_uses_stable_ids_not_a_stale_index() {
    assert_eq!(pin_shift(&[10,20,30],&[20,30,10],10),-2);
    assert_eq!(pin_shift(&[10,20,30],&[20,30,10],20),1);
    assert_eq!(pin_shift(&[10,20,30],&[20,30,10],30),1);
    assert_eq!(pin_shift(&[10,20],&[20,99],20),0);
    assert_eq!(pin_shift(&[10,20],&[10,20],99),0);
}

#[test]
fn adjacent_pin_motion_starts_at_the_old_rendered_row() {
    for (font,pitch) in [(8.,37.),(13.,37.),(14.,38.),(18.,44.),(24.,53.)] {
        let mut theme=fm_contracts::ThemeSnapshot::new(fm_contracts::Skin::Light,1);
        theme.font_size=font;
        let rendered_pitch=crate::sidebar::presentation::metrics(&theme).row+PIN_ROW_GAP;
        assert_eq!(pin_row_pitch(&theme),rendered_pitch);
        assert_eq!(pin_row_pitch(&theme),pitch);
        let before=[10,20];let after=[20,10];
        for id in before {
            let from=before.iter().position(|value|*value==id).unwrap() as f32;
            let to=after.iter().position(|value|*value==id).unwrap() as f32;
            let offset=pin_motion_offset(pin_shift(&before,&after,id),pin_row_pitch(&theme),0.);
            assert_eq!(to*rendered_pitch+offset,from*rendered_pitch);
        }
    }
}

#[test]
fn cross_list_pin_motion_reaches_the_new_rendered_row() {
    let before=(1..=32).collect::<Vec<u64>>();
    let mut down=before.clone();down.rotate_left(1);
    let mut up=before.clone();up.rotate_right(1);
    for font in [13.,14.,18.,24.] {
        let mut theme=fm_contracts::ThemeSnapshot::new(fm_contracts::Skin::Light,1);
        theme.font_size=font;
        let rendered_pitch=crate::sidebar::presentation::metrics(&theme).row+PIN_ROW_GAP;
        for after in [&down,&up] {
            for id in &before {
                let from=before.iter().position(|value|value==id).unwrap() as f32;
                let to=after.iter().position(|value|value==id).unwrap() as f32;
                let delta=pin_shift(&before,after,*id);
                for progress in [0.,0.25,0.5,0.75,1.] {
                    let actual=to*rendered_pitch+pin_motion_offset(delta,pin_row_pitch(&theme),progress);
                    let expected=(from+(to-from)*progress)*rendered_pitch;
                    assert_eq!(actual,expected);
                }
                assert_eq!(pin_motion_offset(delta,pin_row_pitch(&theme),1.),0.);
            }
        }
    }
}

#[test]
fn unchanged_or_stale_pin_motion_remains_at_zero() {
    let theme=fm_contracts::ThemeSnapshot::new(fm_contracts::Skin::Light,1);
    for (before,after,id) in [(&[10,20][..],&[10,20][..],10),
        (&[10,20][..],&[20,99][..],20),(&[10,20][..],&[10,20][..],99)] {
        for progress in [0.,0.5,1.] {
            assert_eq!(pin_motion_offset(pin_shift(before,after,id),pin_row_pitch(&theme),progress),0.);
        }
    }
}

fn surface_preferences(surface:fm_settings::bookmarks::Surface,count:u64)->fm_settings::Preferences {
    let mut p=fm_settings::Preferences::default();
    for id in 1..=count {
        p.reference_command(surface,fm_settings::bookmarks::Command::Add {
            directory:folder(id),label:format!("Folder {id}")}).unwrap();
    }
    p
}
#[test]
fn both_surfaces_reject_known_overflow_and_keep_unknown_identity_neutral() {
    use fm_settings::bookmarks::Surface;
    for surface in [Surface::Bar,Surface::Sidebar] {
        let limit = if surface == Surface::Bar { fm_settings::BOOKMARK_LIMIT } else { fm_settings::PIN_LIMIT } as u64;
        for (count,files) in [(limit,vec![folder(999)]),(limit-1,vec![folder(998),folder(999)])] {
            let p=surface_preferences(surface,count);
            let bytes=serde_json::to_vec(&p).unwrap();
            assert_eq!(reference_incoming_preview(&p,surface,None,files.len(),Some(&files)),ReferenceDropPreview::Rejected);
            assert_eq!(reference_incoming_preview(&p,surface,None,files.len(),None),ReferenceDropPreview::Pending);
            assert!(prepare_references(&p,surface,&files,None).is_err());
            assert_eq!(serde_json::to_vec(&p).unwrap(),bytes);
        }
    }
}
#[test]
fn both_surfaces_allow_31_plus_one_and_deduplicate_before_counting_capacity() {
    use fm_settings::bookmarks::Surface;
    for surface in [Surface::Bar,Surface::Sidebar] {
        let p=surface_preferences(surface,31);let single=[folder(99)];
        assert_eq!(reference_incoming_preview(&p,surface,None,1,Some(&single)),ReferenceDropPreview::Pending);
        let (single_next,_)=prepare_references(&p,surface,&single,None).unwrap();
        assert_eq!(single_next.navigation.references(surface).len(),32);
        let files=[folder(99),folder(99)];
        assert_eq!(reference_incoming_preview(&p,surface,None,2,Some(&files)),ReferenceDropPreview::Pending);
        let (next,_)=prepare_references(&p,surface,&files,None).unwrap();
        assert_eq!(next.navigation.references(surface).len(),32);
        let other=if surface==Surface::Bar {Surface::Sidebar}else{Surface::Bar};
        assert_eq!(next.navigation.references(other),p.navigation.references(other));
        let full=surface_preferences(surface,32);let anchor=full.navigation.references(surface)[0].id;
        let files=[folder(2),folder(2)];
        assert_eq!(reference_incoming_preview(&full,surface,Some(anchor),2,Some(&files)),ReferenceDropPreview::Pending);
        let (next,_)=prepare_references(&full,surface,&files,Some(anchor)).unwrap();
        assert_eq!(next.navigation.references(surface).len(),32);
        assert_eq!(next.navigation.references(surface)[0].location(),Some(&folder(2)));
        assert_eq!(next.navigation.references(surface)[1].location(),Some(&folder(1)));
        assert_eq!(next.bookmark_next_id,full.bookmark_next_id);
    }
}
#[test]
fn both_surfaces_reject_invalid_sources_anchors_and_closed_targets() {
    use fm_settings::bookmarks::Surface;
    for surface in [Surface::Bar,Surface::Sidebar] {
        let p=surface_preferences(surface,2);let anchor=p.navigation.references(surface)[1].id;
        assert!(reference_target_open(&p,surface,Some(anchor),true,false));
        assert!(!reference_target_open(&p,surface,Some(anchor),false,false));
        assert!(!reference_target_open(&p,surface,Some(anchor),true,true));
        assert!(!reference_target_open(&p,surface,Some(999),true,false));
        assert_eq!(reference_incoming_preview(&p,surface,Some(999),1,None),ReferenceDropPreview::Rejected);
        assert_eq!(reference_incoming_preview(&p,surface,None,0,None),ReferenceDropPreview::Rejected);
        assert_eq!(reference_incoming_preview(&p,surface,None,DIRECTORY_OPERATION_LIMIT+1,None),ReferenceDropPreview::Rejected);
        let mut bad=folder(99);bad.path="relative".into();
        assert_eq!(reference_incoming_preview(&p,surface,None,1,Some(&[bad.clone()])),ReferenceDropPreview::Rejected);
        assert_eq!(reference_incoming_preview(&p,surface,None,2,Some(&[folder(99)])),ReferenceDropPreview::Rejected);
        let old=serde_json::to_vec(&p).unwrap();
        assert!(prepare_references(&p,surface,&[folder(1),bad],Some(anchor)).is_err());
        assert_eq!(serde_json::to_vec(&p).unwrap(),old);
    }
}

#[test]
fn grid_gap_pins_between_adjacent_tiles_without_changing_the_source() {
    let original = preferences(&[1, 2, 3, 4, 5, 6]);
    let ids: Vec<_> = original.navigation.pins.iter().map(|p| p.id).collect();
    let seam = pin_grid_slots(&ids, 3, false).nth(1).unwrap();
    assert_eq!(seam.before, Some(ids[1]));
    let target = ReferenceDropTarget::Sidebar(seam.before);
    let (next, _) = prepare_reference_drop(&original, target, &[folder(7), folder(8)]).unwrap();
    let order = |p: &fm_settings::Preferences| p.navigation.pins.iter()
        .map(|pin| pin.location().unwrap().id.object).collect::<Vec<_>>();
    assert_eq!(order(&next), [1, 7, 8, 2, 3, 4, 5, 6]);
    let moved = pin_reorder(&original, &original.navigation.pins, ids[4], seam.before).unwrap();
    assert_eq!(order(&moved), [1, 5, 2, 3, 4, 6]);
    assert_eq!(order(&original), [1, 2, 3, 4, 5, 6]);
}

#[test]
fn grid_boundaries_follow_row_wrap_and_include_unfilled_cells() {
    let order = [12, 42, 9, 71, 27];
    let first = pin_grid_slots(&order, 3, false).last().unwrap();
    let next = pin_grid_slots(&order[3..], 3, false).next().unwrap();
    assert_eq!(first.before, Some(71));
    assert_eq!(next.before, first.before);
    let tail = pin_grid_slots(&order[3..], 3, false).last().unwrap();
    assert!(tail.before.is_none() && tail.right == 0.);
    let line = tail.left + tail.line * (1. - tail.left - tail.right);
    assert!((line - 2. / 3.).abs() < 0.001);
    for columns in 1..=5 {
        let row = &order[..columns];
        for reordering in [true, false] {
            let slots = pin_grid_slots(row, columns, reordering).collect::<Vec<_>>();
            assert_eq!(slots.len(), columns + 1);
            for i in 0..columns {
                let (before, after) = (slots[i], slots[i + 1]);
                let center = (i as f32 + 0.5) / columns as f32;
                if reordering {
                    assert!((1. - before.right - center).abs() < 0.001);
                    assert!((after.left - center).abs() < 0.001);
                } else {
                    assert!(1. - before.right < center && center < after.left);
                }
                assert_eq!(before.before, Some(row[i]));
            }
            assert_eq!(slots.last().unwrap().before, None);
        }
    }
}

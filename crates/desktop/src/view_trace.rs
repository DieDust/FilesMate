//! Trace-only ViewSummary projection. Never visit or serialize cached row payloads.
use fm_contracts::ViewSummary;
use serde_json::{Map,Value};

pub(crate) fn summary(view:&ViewSummary)->Result<Value,serde_json::Error> {
    // Exhaustive destructuring makes added contract fields a compile-time reminder.
    let ViewSummary {
        cache_epoch,selection_revision,memory_revision,cached_rows:_,metadata,selection_size,
        ticket,revision,query_generation,root,root_file,rows,total,selected,state,issues,unknown,
        anchor_index,preview_changed,primary,primary_index,
    }=view;
    let mut fields=Map::new();
    macro_rules! field {($name:ident)=>{fields.insert(stringify!($name).to_owned(),serde_json::to_value($name)?);};}
    field!(cache_epoch);
    field!(selection_revision);
    field!(memory_revision);
    field!(metadata);
    field!(selection_size);
    field!(ticket);
    field!(revision);
    field!(query_generation);
    field!(root);
    field!(root_file);
    field!(rows);
    field!(total);
    field!(selected);
    field!(state);
    field!(issues);
    field!(unknown);
    field!(anchor_index);
    field!(preview_changed);
    field!(primary);
    field!(primary_index);
    Ok(Value::Object(fields))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fm_contracts::*;
    use std::{hint::black_box,path::PathBuf,time::Instant};

    fn entry(seed:u64,index:usize)->Entry {
        let name=format!("owned-{seed}-{index}-{}.txt","\u{6587}\u{4ef6}");
        Entry {file:LocatedFile{id:FileId{volume:seed,object:seed.wrapping_add(index as u64)},
            path:PathBuf::from("C:/owned-view-trace").join(&name)},name,is_dir:index%3==0,
            is_link:index%5==0,size:seed.wrapping_mul(97),modified_ms:seed,
            details:EntryDetails{verification:match index%3 {
                0=>EntryVerification::HandleVerified,1=>EntryVerification::DirectorySnapshot,
                _=>EntryVerification::Failed("owned failure".into())},
                created_ms:Some(seed),accessed_ms:None,attributes:Some(index as u32)}}
    }
    fn fixture(seed:u64,count:usize,state:LoadState)->ViewSummary {
        let primary=(seed&1!=0).then(||(RowId(8),entry(seed,8)));
        ViewSummary {cache_epoch:seed,selection_revision:seed.wrapping_mul(7),
            memory_revision:seed.wrapping_add(3),cached_rows:(0..count).map(|index|(index,
                DirectoryRow{tree_lines: None,id:RowId(index as i64),entry:entry(seed,index),depth:(index%4)as u32,
                    expanded:index%2==0,selected:index%3==0,available:index%5!=0,
                    state:LoadState::Complete})).collect(),
            metadata:MetadataStatus{pending:count/2,failed:count/3},
            selection_size:SelectionSize{bytes:seed,files:count,unknown_files:count/3,folders:2,
                folder_ids:vec![FileId{volume:1,object:seed}],overflow:seed&1!=0},
            ticket:Ticket{session:seed,lane:Lane::Directory,generation:seed.wrapping_add(1)},
            revision:seed.wrapping_add(2),query_generation:seed.wrapping_add(4),root:RowId(seed as i64),
            root_file:(seed&1==0).then(||entry(seed,0).file),rows:count,total:count,
            selected:count.min(3),state,issues:count/4,unknown:count/5,anchor_index:count/2,
            preview_changed:seed&1!=0,primary_index:primary.as_ref().map(|_|8),primary}
    }
    fn legacy(view:&ViewSummary)->Result<Value,serde_json::Error> {
        let mut value=serde_json::to_value(view)?;
        if let Some(fields)=value.as_object_mut(){fields.remove("cached_rows");}
        Ok(value)
    }
    #[test]
    fn lean_summary_matches_full_serialization_minus_cached_rows_for_real_contract_values() {
        let states=[LoadState::Unknown,LoadState::Loading,LoadState::Complete,LoadState::Empty,
            LoadState::Partial("owned partial".into()),LoadState::Failed("owned failure".into()),LoadState::Cancelled];
        for seed in [0,1,u32::MAX as u64,u64::MAX] {
            for count in [0,1,32,128,512] {
                for state in &states {
                    let view=fixture(seed,count,state.clone());
                    assert_eq!(summary(&view).unwrap(),legacy(&view).unwrap(),"seed={seed} count={count} state={state:?}");
                }
            }
        }
    }
    #[test]
    fn changing_cached_row_payloads_does_not_change_the_trace_summary() {
        let mut view=fixture(7,0,LoadState::Complete);let expected=summary(&view).unwrap();
        for count in [1,32,128,512] {
            view.cached_rows=fixture(9,count,LoadState::Failed("cached only".into())).cached_rows;
            assert_eq!(summary(&view).unwrap(),expected);
            assert_eq!(legacy(&view).unwrap(),expected);
        }
    }
    #[cfg(windows)]
    #[test]
    fn unpaired_utf16_cached_child_is_omitted_without_changing_platform_path_contract() {
        use std::{ffi::OsString,os::windows::ffi::OsStringExt};
        let units=[67u16,58,92,0xd800,120];
        let path=PathBuf::from(OsString::from_wide(&units));
        // Plain PathBuf serialization can fail; LocatedFile uses the existing UTF16-safe adapter.
        assert!(serde_json::to_value(&path).is_err());
        let mut view=fixture(0,1,LoadState::Complete);view.cached_rows[0].1.entry.file.path=path;
        let full=serde_json::to_value(&view).unwrap();
        assert_eq!(full["cached_rows"][0][1]["entry"]["file"]["path"]["utf16"],serde_json::json!(units));
        assert_eq!(summary(&view).unwrap(),legacy(&view).unwrap());
    }
    #[test]
    #[ignore="root-only serialization benchmark; no GUI, filesystem or OS calls"]
    fn benchmark_legacy_full_then_remove_against_lean_summary() {
        const ITERATIONS:usize=64;const BATCHES:usize=7;
        fn batch(view:&ViewSummary,lean:bool)->f64 {
            let began=Instant::now();
            for _ in 0..ITERATIONS {
                let value=if lean{summary(black_box(view))}else{legacy(black_box(view))}.unwrap();
                black_box(value);
            }
            began.elapsed().as_secs_f64()*1000.
        }
        for count in [32,128,512] {
            let view=fixture(7,count,LoadState::Complete);
            assert_eq!(summary(&view).unwrap(),legacy(&view).unwrap());
            for _ in 0..4 {black_box(legacy(&view).unwrap());black_box(summary(&view).unwrap());}
            let mut old=Vec::with_capacity(BATCHES);let mut lean=Vec::with_capacity(BATCHES);
            for index in 0..BATCHES {
                if index%2==0 {old.push(batch(&view,false));lean.push(batch(&view,true));}
                else {lean.push(batch(&view,true));old.push(batch(&view,false));}
            }
            println!("VIEW_TRACE_SERIALIZATION {}",serde_json::json!({"cached_rows":count,
                "iterations_per_batch":ITERATIONS,"batches":BATCHES,"legacy_batch_ms":old,
                "lean_batch_ms":lean,"clock":"monotonic_wall","scope":"pureserialization_allocation_drop",
                "GPU_or_GUI_included":false,"overall_recursive_speedup_proven":false}));
        }
    }
}

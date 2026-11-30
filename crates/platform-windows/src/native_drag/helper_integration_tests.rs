//! Real Shell image helper on its own STA. No mouse, clipboard or DoDragDrop.
//! This does not establish cross-process visual or Explorer drop acceptance.
use super::*;
#[test]
#[ignore = "explicit isolated FILESMATE_HELPER_TEST_ROOT and real Windows Shell required"]
fn real_shell_helper_roundtrips_private_formats_for_one_two_and_many_items() {
    std::thread::spawn(|| {
        unsafe { OleInitialize(None).unwrap(); }
        struct Ole;
        impl Drop for Ole { fn drop(&mut self) { unsafe { OleUninitialize(); } } }
        let _ole=Ole;
        let parent=std::env::var_os("FILESMATE_HELPER_TEST_ROOT").map(PathBuf::from)
            .expect("explicit isolated test fixture root is required");
        let root=parent.join(format!("helper-{}-{}",std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir(&root).unwrap();
        let mut all=Vec::new();
        for n in 0..4 {
            let path=root.join(format!("fixture-{n}.txt"));
            std::fs::write(&path,b"isolated native helper fixture").unwrap();
            all.push(crate::locate(&path).unwrap());
        }
        for count in [1,2,4] {
            let files=all[..count].to_vec();
            let (object,effects)=data(payload(&files).unwrap(),Some((files.clone(),None)));
            // No owner HWND needed for this no-input test: invalid HWND yields DPI 0,
            // which the production image model clamps to 96 DPI.
            let image=initialize_drag_image(0,&files,&object,&effects).expect("real Shell helper InitializeFromBitmap");
            assert!(!effects.accepting_helper_streams.get(),"initialization gate must close on success");
            let private:Vec<_>=effects.private_formats.borrow().formats().collect();
            assert!(!private.is_empty(),"Shell helper must actually publish metadata");
            let enumeration=unsafe {object.EnumFormatEtc(1)}.unwrap();
            let mut slots=[FORMATETC::default();16];let mut fetched=0;
            unsafe {enumeration.Next(&mut slots,Some(&mut fetched))}.ok().unwrap();
            for id in &private {
                let mut f=etc(*id);f.tymed=effects.private_formats.borrow().medium(*id).unwrap();
                assert_eq!(unsafe {object.QueryGetData(&f)},S_OK_);
                assert!(slots[..fetched as usize].iter().any(|s|s.cfFormat==*id));
                let expected=effects.private_formats.borrow().get(*id).unwrap().to_vec();
                unsafe {
                    let mut medium=object.GetData(&f).unwrap();
                    assert_eq!(medium.tymed,f.tymed);
                    if medium.tymed==4 {
                        let stream=(&*medium.u.pstm).as_ref().unwrap();
                        assert_eq!(private_streams::snapshot(stream).unwrap(),expected);
                        ReleaseStgMedium(&mut medium);
                        continue;
                    }
                    let size=GlobalSize(medium.u.hGlobal.0);
                    let ptr=GlobalLock(medium.u.hGlobal.0);assert!(!ptr.is_null());
                    assert!(size>=expected.len());
                    assert_eq!(std::slice::from_raw_parts(ptr as *const u8,expected.len()),expected);
                    GlobalUnlock(medium.u.hGlobal.0);ReleaseStgMedium(&mut medium);
                }
            }
            println!("count={count} helper_private_formats={private:?} initialized=true getdata_roundtrip=true");
            assert!(effects.performed.get().is_none());assert!(effects.logical.get().is_none());
            assert!(effects.paste.get().is_none());assert!(!effects.source_cleanup_rejected.get());
            drop(image);
        }
        for count in [1,2,3,4] {
            for dpi in [96,120,144,192,288] {
                let files=all[..count].to_vec();
                let preview=preview::compose("中文报告-ALL11-drag-1-非常长的文件名.txt",count,dpi,0xffffff,0xd9e0e9,0x172238,None).unwrap();
                let (object,effects)=data(payload(&files).unwrap(),Some((files.clone(),None)));
                let image=initialize_drag_image_preview(0,&files,&object,&effects,Some(&preview)).expect("shared capsule must initialize real helper");
                assert!(!effects.accepting_helper_streams.get());
                assert!(effects.private_formats.borrow().formats().count()>0);
                std::fs::write(root.join(format!("preview-{count}-{dpi}.bgra")),&preview.bgra).unwrap();
                std::fs::write(root.join(format!("preview-{count}-{dpi}.json")),serde_json::to_vec(&serde_json::json!({"width":preview.width,"height":preview.height,"dpi":dpi,"count":count,"hotspot":preview.hotspot})).unwrap()).unwrap();
                println!("shared_preview count={count} dpi={dpi} initialized=true bytes={}",preview.bgra.len());
                drop(image);
            }
        }
        let (object,effects)=data(vec![0;22],None);
        assert!(initialize_drag_image(0,&[],&object,&effects).is_err());
        assert!(!effects.accepting_helper_streams.get(),"initialization gate must close on failure");
        for file in &all {crate::verify(file).unwrap();assert_eq!(std::fs::read(&file.path).unwrap(),b"isolated native helper fixture");}
        println!("retained_fixture={}",root.display());
    }).join().unwrap();
}

//! Root-only native memory tests. No clipboard, CoCreateInstance, image helper or OLE drag.
use super::*;
use windows::core::{IUnknown, IUnknown_Vtbl, GUID};

#[repr(C)]
struct ReleaseWitness {
    vtable: *const IUnknown_Vtbl,
    refs: AtomicU32,
    global: Raw,
    stream: Option<IStream>,
    releases: Arc<AtomicU32>,
}
unsafe extern "system" fn query(this: Raw, iid: *const GUID, out: *mut Raw) -> HRESULT {
    if iid.is_null() || out.is_null() { return HRESULT(0x80004003u32 as i32); }
    unsafe { *out = std::ptr::null_mut(); }
    if unsafe { *iid } != IUnknown::IID { return HRESULT(0x80004002u32 as i32); }
    unsafe { *out = this; add_ref(this); }
    S_OK_
}
unsafe extern "system" fn add_ref(this: Raw) -> u32 {
    unsafe { &*(this as *const ReleaseWitness) }.refs.fetch_add(1, Ordering::Relaxed) + 1
}
unsafe extern "system" fn release(this: Raw) -> u32 {
    let witness = unsafe { &*(this as *const ReleaseWitness) };
    let left = witness.refs.fetch_sub(1, Ordering::AcqRel) - 1;
    if left == 0 {
        let witness = unsafe { Box::from_raw(this as *mut ReleaseWitness) };
        unsafe { GlobalFree(witness.global); }
        witness.releases.fetch_add(1, Ordering::SeqCst);
    }
    left
}
static WITNESS_VTABLE: IUnknown_Vtbl = IUnknown_Vtbl {
    QueryInterface: query, AddRef: add_ref, Release: release,
};
fn medium(bytes: &[u8]) -> (STGMEDIUM, Arc<AtomicU32>) {
    unsafe {
        let global = GlobalAlloc(2, bytes.len()); assert!(!global.is_null());
        let ptr = GlobalLock(global); assert!(!ptr.is_null());
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr as *mut u8, bytes.len());
        GlobalUnlock(global);
        let releases = Arc::new(AtomicU32::new(0));
        let witness = Box::new(ReleaseWitness { vtable: &WITNESS_VTABLE,
            refs: AtomicU32::new(1), global, stream:None, releases: releases.clone() });
        let unknown = IUnknown::from_raw(Box::into_raw(witness) as Raw);
        (STGMEDIUM { tymed: 1, u: STGMEDIUM_0 { hGlobal: HGLOBAL(global) },
            pUnkForRelease: std::mem::ManuallyDrop::new(Some(unknown)) }, releases)
    }
}
fn copied(object: &IDataObject, f: &FORMATETC) -> Vec<u8> {
    unsafe {
        let mut m = object.GetData(f).unwrap();
        let h = m.u.hGlobal.0; let size = GlobalSize(h);
        let ptr = GlobalLock(h); assert!(!ptr.is_null());
        let bytes = std::slice::from_raw_parts(ptr as *const u8, size).to_vec();
        GlobalUnlock(h); ReleaseStgMedium(&mut m); bytes
    }
}
#[test]
fn r30_private_false_deep_copies_and_enum_get_agree_without_clipboard() {
    let (object, effects) = data(vec![0; 22], None);
    let f = etc(format("FilesMate.R30.Test.Copy"));
    let (mut m, releases) = medium(&[7; 16]);
    unsafe { object.SetData(&f, &m, false).unwrap(); }
    assert_eq!(releases.load(Ordering::SeqCst), 0);
    unsafe {
        let ptr = GlobalLock(m.u.hGlobal.0); assert!(!ptr.is_null());
        *(ptr as *mut u8) = 99; GlobalUnlock(m.u.hGlobal.0);
        ReleaseStgMedium(&mut m);
    }
    assert_eq!(releases.load(Ordering::SeqCst), 1);
    assert_eq!(copied(&object, &f)[..16], [7; 16]);
    let enumeration = unsafe { object.EnumFormatEtc(1) }.unwrap();
    let mut slots = [FORMATETC::default(); 16]; let mut fetched = 0;
    unsafe { enumeration.Next(&mut slots, Some(&mut fetched)) }.ok().unwrap();
    assert!(slots[..fetched as usize].iter().any(|entry| entry.cfFormat == f.cfFormat));
    for entry in &slots[..fetched as usize] {
        assert_eq!(unsafe { object.QueryGetData(entry) }, S_OK_);
    }
    assert!(effects.performed.get().is_none()); assert!(!effects.source_cleanup_rejected.get());
}
#[test]
fn r30_private_true_releases_once_only_after_admission_and_rejection_keeps_caller() {
    let (object, effects) = data(vec![0; 22], None);
    let f = etc(format("FilesMate.R30.Test.Ownership"));
    let (m, releases) = medium(&[8; 16]);
    unsafe { object.SetData(&f, &m, true).unwrap(); }
    assert_eq!(releases.load(Ordering::SeqCst), 1);
    assert_eq!(copied(&object, &f)[..16], [8; 16]);
    let mut invalid = f; invalid.tymed = 3;
    let (mut m, rejected) = medium(&[9; 16]);
    assert!(unsafe { object.SetData(&invalid, &m, true) }.is_err());
    assert_eq!(rejected.load(Ordering::SeqCst), 0);
    unsafe { ReleaseStgMedium(&mut m); }
    assert_eq!(rejected.load(Ordering::SeqCst), 1);
    let protected = etc(format("Preferred DropEffect"));
    let (mut m, rejected) = medium(&[1; 16]);
    assert!(unsafe { object.SetData(&protected, &m, true) }.is_err());
    assert_eq!(rejected.load(Ordering::SeqCst), 0);
    unsafe { ReleaseStgMedium(&mut m); }
    assert_eq!(rejected.load(Ordering::SeqCst), 1);
    assert!(effects.performed.get().is_none()); assert!(effects.logical.get().is_none());
    assert!(effects.paste.get().is_none()); assert!(!effects.feedback_conflict.get());
}
#[test]
fn r30_private_oversized_or_wrong_aspect_rejects_without_consuming_or_replacing() {
    let (object, _) = data(vec![0; 22], None);
    let f = etc(format("FilesMate.R30.Test.Bounds"));
    let (m, accepted) = medium(&[3; 16]);
    unsafe { object.SetData(&f, &m, true).unwrap(); }
    assert_eq!(accepted.load(Ordering::SeqCst), 1);
    let (mut m, rejected) = medium(&vec![4; private_formats::MAX_SINGLE_BYTES + 1]);
    assert!(unsafe { object.SetData(&f, &m, true) }.is_err());
    assert_eq!(rejected.load(Ordering::SeqCst), 0);
    unsafe { ReleaseStgMedium(&mut m); }
    assert_eq!(rejected.load(Ordering::SeqCst), 1);
    let mut bad = f; bad.dwAspect = 2;
    let (mut m, rejected) = medium(&[5; 16]);
    assert!(unsafe { object.SetData(&bad, &m, true) }.is_err());
    assert_eq!(rejected.load(Ordering::SeqCst), 0);
    unsafe { ReleaseStgMedium(&mut m); }
    assert_eq!(rejected.load(Ordering::SeqCst), 1);
    assert_eq!(copied(&object, &f)[..16], [3; 16]);
}
#[test]
fn r30_private_copy_out_zeroes_all_hglobal_rounding_bytes() {
    let (object, effects) = data(vec![0; 22], None);
    let f = etc(format("FilesMate.R30.Test.ZeroPadding"));
    // SetData stores GlobalSize bytes, which may already be rounded. Seed the
    // exact odd-size production Store value to exercise outgoing rounding alone.
    effects.private_formats.borrow_mut().put(f.cfFormat, vec![6; 17]).unwrap();
    let bytes = copied(&object, &f);
    assert!(bytes.len() >= 17);
    assert_eq!(bytes[..17], [6; 17]);
    assert!(bytes[17..].iter().all(|&byte| byte == 0));
}

fn stream_medium(stream:IStream)->(STGMEDIUM,Arc<AtomicU32>){
    let releases=Arc::new(AtomicU32::new(0));
    // pUnkForRelease owns the sole transferred stream reference. The union is
    // a borrowed alias, deliberately ManuallyDrop, as required by STGMEDIUM.
    let alias=unsafe {IStream::from_raw(stream.as_raw())};
    let witness=Box::new(ReleaseWitness{vtable:&WITNESS_VTABLE,refs:AtomicU32::new(1),global:std::ptr::null_mut(),stream:Some(stream),releases:releases.clone()});
    let unknown=unsafe {IUnknown::from_raw(Box::into_raw(witness).cast())};
    (STGMEDIUM{tymed:4,u:STGMEDIUM_0{pstm:std::mem::ManuallyDrop::new(Some(alias))},pUnkForRelease:std::mem::ManuallyDrop::new(Some(unknown))},releases)
}
#[test]
fn helper_stream_ownership_copy_and_readback_are_exact(){
    let (object,effects)=data(vec![0;22],None);effects.accepting_helper_streams.set(true);
    let mut f=etc(format("FilesMate.Helper.Stream.Copy"));f.tymed=4;
    let stream=private_streams::from_bytes(&[7;32]).unwrap();
    let (mut m,releases)=stream_medium(stream.clone());
    unsafe {object.SetData(&f,&m,false).unwrap();}
    assert_eq!(releases.load(Ordering::SeqCst),0);
    unsafe {stream.Write([9u8;32].as_ptr().cast(),32,None).ok().unwrap();ReleaseStgMedium(&mut m);}
    assert_eq!(releases.load(Ordering::SeqCst),1);
    unsafe {let mut returned=object.GetData(&f).unwrap();assert_eq!(returned.tymed,4);assert_eq!(private_streams::snapshot((&*returned.u.pstm).as_ref().unwrap()).unwrap(),vec![7;32]);ReleaseStgMedium(&mut returned);}
    let (m,releases)=stream_medium(private_streams::from_bytes(&[3;16]).unwrap());
    unsafe {object.SetData(&f,&m,true).unwrap();}assert_eq!(releases.load(Ordering::SeqCst),1);
    assert_eq!(effects.private_formats.borrow().get(f.cfFormat),Some(&[3;16][..]));
    assert!(effects.performed.get().is_none());assert!(effects.logical.get().is_none());assert!(effects.paste.get().is_none());
}
#[test]
fn foreign_and_protected_streams_are_rejected_without_ownership_transfer(){
    let (object,effects)=data(vec![0;22],None);
    let mut f=etc(format("FilesMate.Helper.Stream.Guard"));f.tymed=4;
    let (mut m,releases)=stream_medium(private_streams::from_bytes(&[4;16]).unwrap());
    unsafe {assert!(object.SetData(&f,&m,true).is_err());}assert_eq!(releases.load(Ordering::SeqCst),0);
    effects.accepting_helper_streams.set(true);
    for id in [15,format("Preferred DropEffect"),format("Performed DropEffect"),format("Logical Performed DropEffect"),format("Paste Succeeded")] {
        f.cfFormat=id;unsafe {assert!(object.SetData(&f,&m,true).is_err());}assert_eq!(releases.load(Ordering::SeqCst),0);
    }
    unsafe {ReleaseStgMedium(&mut m);}assert_eq!(releases.load(Ordering::SeqCst),1);
}
#[test]
fn oversized_stream_is_rejected_and_preserves_previous_metadata(){
    let (object,effects)=data(vec![0;22],None);effects.accepting_helper_streams.set(true);
    let mut f=etc(format("FilesMate.Helper.Stream.Bounds"));f.tymed=4;
    effects.private_formats.borrow_mut().put_stream(f.cfFormat,vec![5;16]).unwrap();
    let stream=private_streams::from_bytes(&[1]).unwrap();unsafe {stream.SetSize((private_formats::MAX_SINGLE_BYTES+1) as u64).unwrap();}
    let (mut m,releases)=stream_medium(stream);
    unsafe {assert!(object.SetData(&f,&m,true).is_err());}assert_eq!(releases.load(Ordering::SeqCst),0);
    assert_eq!(effects.private_formats.borrow().get(f.cfFormat),Some(&[5;16][..]));
    unsafe {ReleaseStgMedium(&mut m);}assert_eq!(releases.load(Ordering::SeqCst),1);
}

#[test]
fn failed_production_initializer_closes_gate_before_foreign_stream(){
    let (object,effects)=data(vec![0;22],None);
    assert!(initialize_drag_image(0,&[],&object,&effects).is_err());
    assert!(!effects.accepting_helper_streams.get());
    let mut f=etc(format("FilesMate.Helper.Stream.AfterError"));f.tymed=4;
    let (mut m,releases)=stream_medium(private_streams::from_bytes(&[4;16]).unwrap());
    unsafe {assert!(object.SetData(&f,&m,true).is_err());}assert_eq!(releases.load(Ordering::SeqCst),0);
    unsafe {ReleaseStgMedium(&mut m);}assert_eq!(releases.load(Ordering::SeqCst),1);
}
#[test]
fn stream_total_budget_failure_keeps_old_bytes_type_and_caller_ownership(){
    let (object,effects)=data(vec![0;22],None);effects.accepting_helper_streams.set(true);
    let id=format("FilesMate.Helper.Stream.TotalBudget");
    {let mut store=effects.private_formats.borrow_mut();store.put(id,vec![5;16]).unwrap();
     store.put_stream(format("FilesMate.Helper.Stream.TotalSecond"),vec![2;private_formats::MAX_SINGLE_BYTES]).unwrap();
     store.put(format("FilesMate.Helper.Stream.TotalThird"),vec![3;private_formats::MAX_SINGLE_BYTES-16]).unwrap();}
    let mut f=etc(id);f.tymed=4;
    let (mut m,releases)=stream_medium(private_streams::from_bytes(&[9;17]).unwrap());
    unsafe {assert!(object.SetData(&f,&m,true).is_err());}assert_eq!(releases.load(Ordering::SeqCst),0);
    assert_eq!(effects.private_formats.borrow().get(id),Some(&[5;16][..]));assert_eq!(effects.private_formats.borrow().medium(id),Some(1));
    unsafe {ReleaseStgMedium(&mut m);}assert_eq!(releases.load(Ordering::SeqCst),1);
}
#[test]
fn thirteenth_stream_format_is_rejected_without_displacing_metadata(){
    let (object,effects)=data(vec![0;22],None);effects.accepting_helper_streams.set(true);
    let mut ids=Vec::new();for n in 0..private_formats::MAX_FORMATS {let id=format(&format!("FilesMate.Helper.Stream.Count{n}"));ids.push(id);effects.private_formats.borrow_mut().put(id,vec![n as u8]).unwrap();}
    let mut f=etc(format("FilesMate.Helper.Stream.Thirteenth"));f.tymed=4;
    let (mut m,releases)=stream_medium(private_streams::from_bytes(&[9;16]).unwrap());
    unsafe {assert!(object.SetData(&f,&m,true).is_err());}assert_eq!(releases.load(Ordering::SeqCst),0);
    assert_eq!(effects.private_formats.borrow().formats().count(),private_formats::MAX_FORMATS);
    assert!(effects.private_formats.borrow().get(f.cfFormat).is_none());
    for (n,id) in ids.into_iter().enumerate(){assert_eq!(effects.private_formats.borrow().get(id),Some(&[n as u8][..]));assert_eq!(effects.private_formats.borrow().medium(id),Some(1));}
    unsafe {ReleaseStgMedium(&mut m);}assert_eq!(releases.load(Ordering::SeqCst),1);
}

use super::*;
use windows::Win32::UI::Shell::{IShellItemArray, SHCreateShellItemArrayFromDataObject, SIGDN_FILESYSPATH};

struct Ole;
impl Ole { fn new() -> Self { unsafe { OleInitialize(None).unwrap(); } Self } }
impl Drop for Ole { fn drop(&mut self) { unsafe { OleUninitialize(); } } }
struct Fixture { root: PathBuf, parent: PathBuf }
impl Fixture {
    fn new() -> Self {
        let parent = std::env::temp_dir().canonicalize().unwrap();
        let root = parent.join(format!("fm-v47-shell-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir(&root).unwrap();
        for dir in ["left", "right"] { std::fs::create_dir(root.join(dir)).unwrap(); }
        for name in ["a.bin", "\u{5b50}.txt", "left/x.bin", "right/y.bin"] {
            std::fs::write(root.join(name), format!("owned {name}")).unwrap();
        }
        Self { root, parent }
    }
    fn file(&self, name: &str) -> LocatedFile { locate(&self.root.join(name)).unwrap() }
    fn object(&self, files: &[LocatedFile]) -> IDataObject {
        super::super::data(super::super::payload(files).unwrap(),
            Some((files.to_vec(), Some(vec![self.root.clone()])))).0
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        assert_eq!(self.root.canonicalize().unwrap().parent(), Some(self.parent.as_path()));
        assert!(self.root.file_name().unwrap().to_string_lossy().starts_with("fm-v47-shell-"));
        for name in ["a.bin", "\u{5b50}.txt", "original.bin", "left/x.bin", "right/y.bin"] {
            let path = self.root.join(name);
            if path.exists() { std::fs::remove_file(path).unwrap(); }
        }
        for dir in ["left", "right"] { std::fs::remove_dir(self.root.join(dir)).unwrap(); }
        std::fs::remove_dir(&self.root).unwrap();
    }
}

#[test]
fn flat_selection_exports_real_shell_items_without_a_preferred_effect() {
    let _ole = Ole::new();
    let fixture = Fixture::new();
    let files = vec![fixture.file("a.bin"), fixture.file("\u{5b50}.txt")];
    let object = fixture.object(&files);
    let shell_format = format("Shell IDList Array");
    assert_eq!(unsafe { object.QueryGetData(&etc(shell_format)) }, S_OK_);
    assert_ne!(unsafe { object.QueryGetData(&etc(format("Preferred DropEffect"))) }, S_OK_);
    let enumerator = unsafe { object.EnumFormatEtc(1) }.unwrap();
    let mut formats = [FORMATETC::default(); 2];
    let mut fetched = 0;
    assert_eq!(unsafe { enumerator.Next(&mut formats, Some(&mut fetched)) }, S_OK_);
    assert_eq!(fetched, 2);
    assert_eq!(formats.map(|entry| entry.cfFormat), [shell_format, 15]);
    // Exercise the real Windows consumer, rather than comparing our own bytes.
    let items: IShellItemArray = unsafe { SHCreateShellItemArrayFromDataObject(&object) }.unwrap();
    assert_eq!(unsafe { items.GetCount() }.unwrap(), 2);
    for index in 0..2 {
        let item = unsafe { items.GetItemAt(index) }.unwrap();
        let wide = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }.unwrap();
        let path = unsafe { wide.to_string() }.unwrap();
        unsafe { CoTaskMemFree(Some(wide.0 as *const _)); }
        let received = locate(Path::new(&path)).unwrap();
        assert!(files.iter().any(|file| file.id == received.id));
    }
    let asynchronous: IDataObjectAsyncCapability = object.cast().unwrap();
    assert_eq!(object.cast::<windows::core::IUnknown>().unwrap(),
        asynchronous.cast::<windows::core::IUnknown>().unwrap());
    assert!(files.iter().all(|file| verify_capture(std::slice::from_ref(file), None).is_ok()));
}

#[test]
fn cached_shell_identity_is_not_published_after_source_replacement() {
    let _ole = Ole::new();
    let fixture = Fixture::new();
    let original = fixture.file("a.bin");
    let object = fixture.object(std::slice::from_ref(&original));
    assert_eq!(unsafe { object.QueryGetData(&etc(format("Shell IDList Array"))) }, S_OK_);
    std::fs::rename(&original.path, fixture.root.join("original.bin")).unwrap();
    std::fs::write(&original.path, b"replacement source").unwrap();
    assert!(unsafe { object.GetData(&etc(format("Shell IDList Array"))) }.is_err());
    assert!(unsafe { object.GetData(&etc(15)) }.is_err());
    assert_eq!(std::fs::read(fixture.root.join("original.bin")).unwrap(), b"owned a.bin");
    assert_eq!(std::fs::read(&original.path).unwrap(), b"replacement source");
}

#[test]
fn mixed_parent_selection_keeps_the_existing_hdrop_fallback() {
    let _ole = Ole::new();
    let fixture = Fixture::new();
    let files = vec![fixture.file("left/x.bin"), fixture.file("right/y.bin")];
    let object = fixture.object(&files);
    assert_ne!(unsafe { object.QueryGetData(&etc(format("Shell IDList Array"))) }, S_OK_);
    let medium = Medium(unsafe { object.GetData(&etc(15)) }.unwrap());
    assert_eq!(medium.0.tymed, 1);
    let enumerator = unsafe { object.EnumFormatEtc(1) }.unwrap();
    let mut formats = [FORMATETC::default(); 2];
    let mut fetched = 0;
    assert_eq!(unsafe { enumerator.Next(&mut formats, Some(&mut fetched)) }, S_FALSE_);
    assert_eq!(fetched, 1);
    assert_eq!(formats[0].cfFormat, 15);
    // UNC is rejected lexically before any Shell or network resolution.
    let remote = LocatedFile { id: FileId { volume: 1, object: 1 }, path: r"\\server\share\a.bin".into() };
    assert!(payload(&[remote]).is_none());
    let mut changed = fixture.file("a.bin");
    changed.id.object = changed.id.object.wrapping_add(1);
    assert!(payload(&[changed]).is_none());
}

#[test]
fn malformed_cida_never_becomes_an_advertised_shell_format() {
    let valid = [1,0,0,0,12,0,0,0,14,0,0,0,0,0,2,0,0,0];
    assert!(valid_cida(&valid, 1));
    assert!(!valid_cida(&valid, 2));
    assert!(!valid_cida(&valid[..10], 1));
    assert!(!valid_cida(&valid[..16], 1));
    for (offset, value) in [(4, 0), (8, 255), (12, 1), (14, 255)] {
        let mut bad = valid;
        bad[offset] = value;
        assert!(!valid_cida(&bad, 1), "offset {offset}");
    }
    assert!(!valid_cida(&valid, usize::MAX));
}

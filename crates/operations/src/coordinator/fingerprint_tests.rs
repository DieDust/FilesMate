//! FM-067/FM-006 source-stage regressions. NOT_RUN: no compiler/native permission.
//! These call the production hash/manifest functions, not a Python model.
//! Reader doubles inject short reads, cancellation and I/O errors only.
//! File tests retain their uniquely created fixtures; no delete or Shell calls.
use super::*;
use std::io::Cursor;

const CHUNK: usize = 128 * 1024;

fn hex(value: [u8; 32]) -> String {
    value.iter().map(|byte| format!("{byte:02x}")).collect()
}

struct Reader {
    input: Cursor<Vec<u8>>,
    max_read: usize,
    calls: usize,
    buffers: Vec<(usize, usize)>,
    cancel_on_first: Option<Cancel>,
    fail_on: Option<usize>,
}
impl Reader {
    fn new(bytes: Vec<u8>, max_read: usize) -> Self {
        Self {
            input: Cursor::new(bytes),
            max_read,
            calls: 0,
            buffers: Vec::new(),
            cancel_on_first: None,
            fail_on: None,
        }
    }
}
impl Read for Reader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.calls += 1;
        self.buffers.push((buffer.as_ptr() as usize, buffer.len()));
        if self.fail_on == Some(self.calls) {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "injected read denial"));
        }
        let length = buffer.len().min(self.max_read);
        let result = self.input.read(&mut buffer[..length]);
        if self.calls == 1 && result.is_ok() {
            if let Some(cancel) = &self.cancel_on_first {
                cancel.cancel();
            }
        }
        result
    }
}

#[test]
fn fingerprint_reuses_the_same_fixed_read_storage_for_many_files() {
    let mut buffer = Vec::new();
    let mut allocation = None;
    for size in 0..256 {
        let bytes = vec![size as u8; size];
        let expected: [u8; 32] = Sha256::digest(&bytes).into();
        let mut reader = Reader::new(bytes, CHUNK);
        assert_eq!(fingerprint(&mut reader, &Cancel::default(), &mut buffer).unwrap(), expected);
        assert_eq!(buffer.len(), CHUNK);
        let current = (buffer.as_ptr() as usize, buffer.capacity());
        if let Some(previous) = allocation {
            assert_eq!(current, previous, "do not allocate a new read buffer for each file");
        } else {
            allocation = Some(current);
        }
        assert!(reader.buffers.iter().all(|&(pointer, length)| {
            pointer == current.0 && length == CHUNK
        }), "all reads, including EOF, must use the supplied fixed-length storage");
    }
}

#[test]
fn fingerprint_matches_independent_boundary_digests() {
    // SHA256 literals generated with Python hashlib, not this Rust function.
    let cases = [
        (0, "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"),
        (1, "bbeebd879e1dff6918546dc0c179fdde505f2a21591c9a9c96e36b054ec5af83"),
        (131071, "293c561509220b48638d0e9c450c629ed6109e8655647227291044d480291726"),
        (131072, "4742cc452b30002f46343efd2714e07f0dd467da4a83d396a025468f5e8ba495"),
        (131073, "02bea565a35f177fd8fab0d67196733ae5e4f4f426a78a72fca910fe273c4e38"),
        (262161, "d81aefe69f6472b3879355cdb1f09b7b12c0ef06a3e096b5afbda40dfdac36eb"),
    ];
    let mut buffer = Vec::new();
    for (size, expected) in cases {
        let mut input = Cursor::new(vec![0x5a; size]);
        assert_eq!(hex(fingerprint(&mut input, &Cancel::default(), &mut buffer).unwrap()), expected);
        assert_eq!(input.position(), size as u64, "read all content, never sample a prefix");
    }
}

#[test]
fn fingerprint_long_then_short_then_empty_does_not_hash_stale_tail() {
    let mut buffer = Vec::new();
    fingerprint(&mut Cursor::new(vec![0x5a; CHUNK * 2 + 17]), &Cancel::default(), &mut buffer).unwrap();
    assert_eq!(hex(fingerprint(&mut Cursor::new(b"abc"), &Cancel::default(), &mut buffer).unwrap()),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    assert_eq!(hex(fingerprint(&mut Cursor::new(b""), &Cancel::default(), &mut buffer).unwrap()),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
}

#[test]
fn fingerprint_short_reads_still_hash_every_byte_to_eof() {
    let mut reader = Reader::new(vec![0x5a; CHUNK * 2 + 17], 8191);
    let mut buffer = Vec::new();
    assert_eq!(hex(fingerprint(&mut reader, &Cancel::default(), &mut buffer).unwrap()),
        "d81aefe69f6472b3879355cdb1f09b7b12c0ef06a3e096b5afbda40dfdac36eb");
    assert_eq!(reader.input.position(), (CHUNK * 2 + 17) as u64);
    assert!(reader.calls > 3);
}

#[test]
fn fingerprint_precancelled_returns_interrupted_without_reading() {
    let cancel = Cancel::default();
    cancel.cancel();
    let mut reader = Reader::new(b"original".to_vec(), CHUNK);
    let failure = fingerprint(&mut reader, &cancel, &mut Vec::new()).unwrap_err();
    assert_eq!(failure.kind(), io::ErrorKind::Interrupted);
    assert_eq!(failure.to_string(), "cancelled");
    assert_eq!(reader.calls, 0);
}

#[test]
fn fingerprint_cancel_after_a_chunk_never_returns_partial_success() {
    let cancel = Cancel::default();
    let mut reader = Reader::new(vec![0x5a; CHUNK * 2], CHUNK);
    reader.cancel_on_first = Some(cancel.clone());
    let mut buffer = Vec::new();
    let failure = fingerprint(&mut reader, &cancel, &mut buffer).unwrap_err();
    assert_eq!(failure.kind(), io::ErrorKind::Interrupted);
    assert_eq!(reader.calls, 1, "cancellation must be checked before the next read");
    assert_eq!(hex(fingerprint(&mut Cursor::new(b"abc"), &Cancel::default(), &mut buffer).unwrap()),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
}

#[test]
fn fingerprint_keeps_the_existing_cancellation_at_eof_boundary() {
    let cancel = Cancel::default();
    let mut reader = Reader::new(Vec::new(), CHUNK);
    reader.cancel_on_first = Some(cancel.clone());
    let digest = fingerprint(&mut reader, &cancel, &mut Vec::new()).unwrap();
    // Existing loop checks before read, not after a zero-byte EOF read.
    assert!(cancel.is_cancelled());
    assert_eq!(reader.calls, 1);
    assert_eq!(hex(digest), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
}

#[test]
fn fingerprint_propagates_first_and_later_read_errors_without_retry() {
    let mut buffer = Vec::new();
    for failed_call in [1, 2] {
        let mut reader = Reader::new(vec![0x5a; CHUNK * 2], CHUNK);
        reader.fail_on = Some(failed_call);
        let failure = fingerprint(&mut reader, &Cancel::default(), &mut buffer).unwrap_err();
        assert_eq!(failure.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(failure.to_string(), "injected read denial");
        assert_eq!(reader.calls, failed_call);
    }
    assert_eq!(hex(fingerprint(&mut Cursor::new(b"abc"), &Cancel::default(), &mut buffer).unwrap()),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
}

fn retained_fixture() -> PathBuf {
    let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let root = std::env::temp_dir().join(format!("fm-hash-buffer-{}-{nonce}-{}",
        std::process::id(), IDS.fetch_add(1, Ordering::Relaxed)));
    fs::create_dir(&root).unwrap(); // fail if it already exists; never reuse user data
    root
}

#[test]
fn manifest_keeps_full_content_identity_and_change_rejection_with_reused_storage() {
    let root = retained_fixture();
    fs::write(root.join("long.bin"), vec![0x5a; CHUNK * 2 + 17]).unwrap();
    fs::write(root.join("short.txt"), b"abc").unwrap();
    fs::OpenOptions::new().write(true).open(root.join("short.txt")).unwrap()
        .set_modified(std::time::UNIX_EPOCH + std::time::Duration::new(1_700_000_000, 123_456_700)).unwrap();
    fs::write(root.join("zero.txt"), b"").unwrap();
    fs::create_dir(root.join("empty")).unwrap();
    let source = platform::locate(&root).unwrap();
    let initial = manifest(&source, &Cancel::default()).unwrap();
    assert_eq!(initial.len(), 5);
    for (name, expected) in [
        ("long.bin", "d81aefe69f6472b3879355cdb1f09b7b12c0ef06a3e096b5afbda40dfdac36eb"),
        ("short.txt", "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"),
        ("zero.txt", "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"),
    ] {
        let stamp = initial.iter().find(|s| s.relative.path == Path::new(name)).unwrap();
        let path = root.join(name);
        assert_eq!(stamp.file.id, platform::locate(&path).unwrap().id);
        let legacy_modified = fs::symlink_metadata(&path).unwrap().modified().unwrap()
            .duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() as u64;
        assert_eq!(stamp.modified, legacy_modified);
        assert_eq!(hex(stamp.digest), expected);
    }
    assert!(same_tree(&initial, &manifest(&source, &Cancel::default()).unwrap(), true));
    // Same-length edit must still be detected by a full-content digest.
    fs::write(root.join("short.txt"), b"xyz").unwrap();
    let changed = manifest(&source, &Cancel::default()).unwrap();
    let old = initial.iter().find(|s| s.relative.path == Path::new("short.txt")).unwrap();
    let new = changed.iter().find(|s| s.relative.path == Path::new("short.txt")).unwrap();
    assert_eq!(old.file.id, new.file.id);
    assert_eq!(old.size, new.size);
    assert_ne!(old.digest, new.digest);
    assert!(!same_tree(&initial, &changed, true));
    // Identity differences are still rejected even if digest/size/time match.
    let mut substituted = changed.clone();
    substituted[0].file.id.object ^= 1;
    assert!(!same_tree(&changed, &substituted, true));
    assert!(same_tree(&changed, &substituted, false));
    assert_eq!(fs::read(root.join("short.txt")).unwrap(), b"xyz");
    assert_eq!(fs::read(root.join("long.bin")).unwrap(), vec![0x5a; CHUNK * 2 + 17]);
}

#[test]
fn copy_verification_allows_volume_timestamp_precision_only() {
    let root = retained_fixture();
    fs::write(root.join("clock.txt"), b"same bytes").unwrap();
    let file = platform::locate(&root.join("clock.txt")).unwrap();
    let original = manifest(&file, &Cancel::default()).unwrap();
    let mut copied = original.clone();
    copied[0].modified -= 1_500_000_000;
    copied[0].file.id.object ^= 1;
    assert!(compare_tree(&original, &copied, false, copy_time_tolerance("fat32", false)));
    assert!(compare_tree(&original, &copied, false, copy_time_tolerance("NTFS", true)));
    assert!(!compare_tree(&original, &copied, false, copy_time_tolerance("NTFS", false)));
    assert!(!compare_tree(&original, &copied, false, copy_time_tolerance("exFAT", false)));
    assert!(!compare_tree(&original, &copied, true, copy_time_tolerance("FAT32", false)));
    copied[0].digest[0] ^= 1;
    assert!(!compare_tree(&original, &copied, false, copy_time_tolerance("FAT32", false)));
    copied[0].digest[0] ^= 1;
    copied[0].modified -= 500_000_001;
    assert!(!compare_tree(&original, &copied, false, copy_time_tolerance("FAT32", false)));
}

#[test]
fn manifest_precancelled_keeps_fixture_content_untouched() {
    let root = retained_fixture();
    fs::write(root.join("original.txt"), b"original").unwrap();
    let source = platform::locate(&root).unwrap();
    let cancel = Cancel::default();
    cancel.cancel();
    let failure = match manifest(&source, &cancel) {
        Ok(_) => panic!("cancelled manifest must not report success"),
        Err(failure) => failure,
    };
    assert_eq!(failure.kind(), io::ErrorKind::Interrupted);
    assert_eq!(fs::read(root.join("original.txt")).unwrap(), b"original");
}

//! Read-only checks after a failed Shell call. No second mutation, even when
//! the volume cannot report a Recycle Bin. Diagnostics use the same facts.
use fm_contracts::LocatedFile;
use std::{
    fs::{self, OpenOptions},
    io,
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::Path,
};
use windows::{
    Win32::{
        Foundation::E_FAIL,
        Storage::FileSystem::*,
        System::SystemServices::FILE_READ_ONLY_VOLUME,
        UI::Shell::{SHQUERYRBINFO, SHQueryRecycleBinW},
    },
    core::{HRESULT, PCWSTR},
};

pub(super) const REMOVABLE: u32 = 2;
pub(super) const FIXED: u32 = 3;

#[derive(Clone, Copy)]
pub(super) enum QueryBin {
    Skip,
    Removable,
    Local,
}

pub(super) struct Volume {
    pub mount: [u16; 512],
    pub kind: u32,
    pub filesystem: Result<Filesystem, HRESULT>,
    pub bin: Option<Result<(), HRESULT>>,
}

pub(super) struct Filesystem {
    // Compare locally only. This identifier must never enter diagnostics.
    serial: u32,
    pub name: [u16; 64],
    pub read_only: bool,
}

impl Volume {
    pub fn read(path: &Path, query: QueryBin) -> Result<Self, HRESULT> {
        let parent = path.parent().ok_or(E_FAIL)?;
        let name: Vec<u16> = parent.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut mount = [0u16; 512];
        unsafe { GetVolumePathNameW(PCWSTR(name.as_ptr()), &mut mount) }.map_err(|e| e.code())?;
        let root = PCWSTR(mount.as_ptr());
        let kind = unsafe { GetDriveTypeW(root) };
        if !matches!(kind, REMOVABLE | FIXED) {
            return Ok(Self {
                mount,
                kind,
                filesystem: Err(E_FAIL),
                bin: None,
            });
        }
        let mut fs_name = [0u16; 64];
        let (mut serial, mut flags) = (0, 0);
        let filesystem = unsafe {
            GetVolumeInformationW(
                root,
                None,
                Some(&mut serial),
                None,
                Some(&mut flags),
                Some(&mut fs_name),
            )
        }
        .map(|()| Filesystem {
            serial,
            name: fs_name,
            read_only: flags & FILE_READ_ONLY_VOLUME != 0,
        })
        .map_err(|e| e.code());
        let bin = matches!(
            (query, kind),
            (QueryBin::Local, _) | (QueryBin::Removable, REMOVABLE)
        )
        .then(|| {
            let mut info = SHQUERYRBINFO {
                cbSize: size_of::<SHQUERYRBINFO>() as u32,
                i64Size: 0,
                i64NumItems: 0,
            };
            unsafe { SHQueryRecycleBinW(root, &mut info) }.map_err(|e| e.code())
        });
        Ok(Self {
            mount,
            kind,
            filesystem,
            bin,
        })
    }

    pub fn matches_refusal(&self, source: &LocatedFile) -> bool {
        self.kind == REMOVABLE
            && self.bin == Some(Err(E_FAIL))
            && source.id.volume != 0
            && source.id.object != 0
            && self
                .filesystem
                .as_ref()
                .is_ok_and(|fs| !fs.read_only && u64::from(fs.serial) == source.id.volume)
    }
}

pub(super) struct Access {
    pub attrs: Option<u32>,
    pub delete: io::Result<()>,
    pub parent_delete_child: Option<io::Result<()>>,
}

impl Access {
    pub fn read(path: &Path) -> Self {
        // These opens set no disposition, write data or create files.
        let check = |p: &Path, mask| {
            OpenOptions::new()
                .access_mode(mask)
                .share_mode(7)
                .custom_flags(0x02200000)
                .open(p)
                .map(drop)
        };
        Self {
            attrs: fs::symlink_metadata(path).ok().map(|m| m.file_attributes()),
            delete: check(path, 0x10000),
            parent_delete_child: path.parent().map(|p| check(p, 0x40)),
        }
    }

    pub fn writable(&self) -> bool {
        self.attrs
            .is_some_and(|a| a & (FILE_ATTRIBUTE_READONLY.0 | FILE_ATTRIBUTE_REPARSE_POINT.0) == 0)
            && self.delete.is_ok()
            && self.parent_delete_child.as_ref().is_some_and(Result::is_ok)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mutations::{RecycleRefusal, recycle_diagnostics::Callbacks, recycle_refusal};
    use fm_contracts::FileId;

    #[test]
    fn removable_bin_requires_matching_writable_media_and_failed_query() {
        // Sanitized shape of two FAT32 root files. A zero object for the
        // parent volume root is valid. Each selected file still needs an ID.
        let mut file = LocatedFile {
            path: r"F:\example.txt".into(),
            id: FileId {
                volume: 21,
                object: 1,
            },
        };
        let mut v = Volume {
            mount: [0; 512],
            kind: REMOVABLE,
            bin: Some(Err(E_FAIL)),
            filesystem: Ok(Filesystem {
                serial: 21,
                name: [0; 64],
                read_only: false,
            }),
        };
        for object in [1, 2] {
            file.id.object = object;
            assert!(v.matches_refusal(&file));
        }
        file.id.object = 0;
        assert!(!v.matches_refusal(&file));
        file.id.object = 1;
        for kind in [0, 1, FIXED, 4, 5, 6] {
            v.kind = kind;
            assert!(!v.matches_refusal(&file));
        }
        v.kind = REMOVABLE;
        for bin in [None, Some(Ok(())), Some(Err(HRESULT(0x80070005u32 as i32)))] {
            v.bin = bin;
            assert!(!v.matches_refusal(&file));
        }
        v.bin = Some(Err(E_FAIL));
        v.filesystem.as_mut().unwrap().serial = 22;
        assert!(!v.matches_refusal(&file));
        v.filesystem.as_mut().unwrap().serial = 21;
        v.filesystem.as_mut().unwrap().read_only = true;
        assert!(!v.matches_refusal(&file));
        v.filesystem = Err(E_FAIL);
        assert!(!v.matches_refusal(&file));
    }

    #[test]
    fn removable_bin_does_not_override_specific_failures_or_cancellation_with_debug_off() {
        assert_eq!(recycle_refusal(E_FAIL, false, false), None);
        assert_eq!(
            recycle_refusal(E_FAIL, true, true),
            Some(RecycleRefusal::Cancelled)
        );
        assert_eq!(
            recycle_refusal(E_FAIL, true, false),
            Some(RecycleRefusal::Unspecified)
        );
        for (name, code) in [
            ("FileFailure", 0x80070020u32),
            ("FileFailure", 0x80270027),
            ("FileFailure", 0x80070005),
            ("FileFailure", 0x800704c7),
            ("PropertyFailure", 0x80004005),
            ("SubStreamFailure", 0x80004005),
        ] {
            let cb = Callbacks::capture();
            assert!(!cb.tracing() && !cb.only_generic_file_failure());
            cb.failure("FileFailure", E_FAIL);
            assert!(cb.only_generic_file_failure());
            let other = cb.clone();
            std::thread::spawn(move || other.failure(name, HRESULT(code as i32)))
                .join()
                .unwrap();
            cb.failure("FileFailure", E_FAIL);
            assert!(!cb.only_generic_file_failure());
        }
    }

    #[test]
    fn removable_bin_access_requires_both_rights_and_excludes_readonly_and_links() {
        let mut facts = Access {
            attrs: Some(32),
            delete: Ok(()),
            parent_delete_child: Some(Ok(())),
        };
        assert!(facts.writable());
        facts.attrs = Some(16);
        assert!(facts.writable());
        for attrs in [None, Some(1), Some(33), Some(0x410)] {
            facts.attrs = attrs;
            assert!(!facts.writable());
        }
        facts.attrs = Some(32);
        for error in [5, 19, 32, 33] {
            facts.delete = Err(io::Error::from_raw_os_error(error));
            assert!(!facts.writable());
        }
        facts.delete = Ok(());
        facts.parent_delete_child = None;
        assert!(!facts.writable());
        facts.parent_delete_child = Some(Err(io::Error::from_raw_os_error(5)));
        assert!(!facts.writable());
    }
}

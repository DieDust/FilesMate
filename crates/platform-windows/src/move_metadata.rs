//! NTFS metadata for verified cross-volume moves. Writes are limited to
//! owned stage objects and proven identities just restored by the Shell.
use super::{metadata_windows_error as win_error, source_snapshot, *};
use sha2::{Digest, Sha256};
use std::os::windows::io::FromRawHandle;
use windows::{
    Win32::{
        Foundation::{GENERIC_READ, GENERIC_WRITE, HLOCAL, LocalFree},
        Security::{
            ACE_HEADER, ACL,
            Authorization::{GetSecurityInfo, SE_FILE_OBJECT},
            DACL_SECURITY_INFORMATION, DeleteAce, GROUP_SECURITY_INFORMATION, GetAce, GetLengthSid,
            GetSecurityDescriptorControl, INHERITED_ACE, IsValidAcl, IsValidSid,
            OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SE_DACL_AUTO_INHERIT_REQ,
            SE_DACL_AUTO_INHERITED, SE_DACL_PROTECTED, SECURITY_ATTRIBUTES,
            SetKernelObjectSecurity, SetSecurityDescriptorControl,
        },
        Storage::FileSystem::*,
    },
    core::PCWSTR,
};

pub const SPECIAL: &str = "cross_move.special";
pub const LINKS: &str = "cross_move.hard_links";
pub const PERMISSIONS: &str = "cross_move.permissions";
pub const CHANGED: &str = "cross_move.metadata_changed";

const BASIC: u32 = FILE_ATTRIBUTE_READONLY.0
    | FILE_ATTRIBUTE_HIDDEN.0
    | FILE_ATTRIBUTE_SYSTEM.0
    | FILE_ATTRIBUTE_ARCHIVE.0
    | FILE_ATTRIBUTE_NOT_CONTENT_INDEXED.0;
const DIRECTORY: u32 = FILE_ATTRIBUTE_DIRECTORY.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Metadata {
    pub created: u64,
    pub modified: u64,
    pub attributes: u32,
    pub access: [u8; 32],
    pub protected: bool,
    explicit: bool,
    /// One bit per explicit grant in an older non-auto-inheriting DACL.
    pub legacy_explicit: u64,
}

struct Descriptor {
    ptr: PSECURITY_DESCRIPTOR,
    control: u16,
    acl: *mut ACL,
    principals: [u8; 32],
}

impl Drop for Descriptor {
    fn drop(&mut self) {
        // GetSecurityInfo owns one allocation containing the two SIDs and ACL.
        unsafe {
            let _ = LocalFree(Some(HLOCAL(self.ptr.0)));
        }
    }
}

fn permissions() -> io::Error {
    io::Error::other(PERMISSIONS)
}

fn open(file: &LocatedFile, write: bool) -> io::Result<File> {
    open_with(file, if write { FILE_WRITE_ATTRIBUTES.0 } else { 0 })
}

fn open_with(file: &LocatedFile, extra: u32) -> io::Result<File> {
    let access = READ_CONTROL.0 | FILE_READ_ATTRIBUTES.0 | extra;
    let handle = OpenOptions::new()
        .access_mode(access)
        .share_mode(3)
        .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
        .open(&file.path)?;
    if identity(&handle)? != file.id {
        return Err(io::Error::other(CHANGED));
    }
    Ok(handle)
}

// Compare plain allow lists only. The Shell can split, merge, reorder or
// duplicate grants during restore. Compare access to the object separately
// from propagation, by exact SID and flags. This is an additional guard:
// the unmodified ordered hash of the original must still match before use.
fn grants(sd: &Descriptor) -> io::Result<std::collections::BTreeMap<(Vec<u8>, u8), u32>> {
    let mut rights = std::collections::BTreeMap::new();
    // SAFETY: GetSecurityInfo owns this validated ACL for the life of sd.
    unsafe {
        for index in 0..(*sd.acl).AceCount {
            let mut raw = std::ptr::null_mut();
            GetAce(sd.acl, index.into(), &mut raw).map_err(|_| permissions())?;
            let head = raw.cast::<ACE_HEADER>().read();
            if head.AceType != 0 || head.AceSize < 16 {
                return Err(permissions());
            }
            let bytes = std::slice::from_raw_parts(raw.cast::<u8>(), head.AceSize as usize);
            let mask = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
            let sid = &bytes[8..];
            let flags = head.AceFlags & !(INHERITED_ACE.0 as u8);
            const INHERIT_ONLY: u8 = 8;
            if flags & !0x0f != 0 {
                return Err(permissions());
            }
            if flags & INHERIT_ONLY == 0 {
                *rights.entry((sid.to_vec(), 0)).or_insert(0) |= mask;
            }
            let propagation = flags & !INHERIT_ONLY;
            if propagation != 0 {
                *rights.entry((sid.to_vec(), propagation)).or_insert(0) |= mask;
            }
        }
    }
    Ok(rights)
}

#[derive(Clone, Copy)]
pub enum RestoreLayout<'a> {
    Protected,
    Legacy(u64, &'a LocatedFile),
}

#[derive(Clone, Copy)]
enum Projection {
    Protected,
    Legacy(u64),
}

fn project_grants(acl: *mut ACL, mode: Projection) -> io::Result<()> {
    let inherited = INHERITED_ACE.0 as u8;
    let mut grants = std::collections::HashSet::new();
    // SAFETY: only mutate the private copy of a validated DACL. Never keep
    // an ACE pointer across DeleteAce, which can shift remaining entries.
    unsafe {
        let count = (*acl).AceCount;
        if let Projection::Legacy(mask) = mode
            && (count > 64 || mask == 0 || mask.checked_shr(count.into()).unwrap_or(0) != 0)
        {
            return Err(permissions());
        }
        for i in 0..count {
            let mut raw = std::ptr::null_mut();
            GetAce(acl, i.into(), &mut raw).map_err(|_| permissions())?;
            if (*raw.cast::<ACE_HEADER>()).AceType != 0 {
                return match mode {
                    Projection::Protected => Ok(()),
                    Projection::Legacy(_) => Err(permissions()),
                };
            }
            if let Projection::Legacy(mask) = mode {
                let flags = &mut (*raw.cast::<ACE_HEADER>()).AceFlags;
                if mask & (1 << i) != 0 {
                    *flags &= !inherited;
                } else {
                    *flags |= inherited;
                }
            }
        }
        if matches!(mode, Projection::Legacy(_)) {
            return Ok(());
        }
        let mut index = 0u16;
        while index < (*acl).AceCount {
            let mut raw = std::ptr::null_mut();
            GetAce(acl, index.into(), &mut raw).map_err(|_| permissions())?;
            let head = raw.cast::<ACE_HEADER>().read();
            let mut bytes =
                std::slice::from_raw_parts(raw.cast::<u8>(), head.AceSize as usize).to_vec();
            bytes[1] &= !inherited;
            if head.AceFlags & inherited == 0 {
                grants.insert(bytes);
            } else if grants.contains(&bytes) {
                DeleteAce(acl, index.into()).map_err(|_| permissions())?;
                continue;
            }
            index += 1;
        }
    }
    Ok(())
}

fn descriptor(
    handle: &File,
    layout: Option<Projection>,
) -> io::Result<(Descriptor, [u8; 32], bool, bool, u64)> {
    let mut security = PSECURITY_DESCRIPTOR::default();
    let mut owner = PSID::default();
    let mut group = PSID::default();
    let mut acl: *mut ACL = std::ptr::null_mut();
    // All pointers below belong to the descriptor and are consumed before it
    // is dropped. Do not copy a null DACL or enable any system privileges.
    unsafe {
        GetSecurityInfo(
            HANDLE(handle.as_raw_handle()),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | GROUP_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            Some(&mut owner),
            Some(&mut group),
            Some(&mut acl),
            None,
            Some(&mut security),
        )
        .ok()
        .map_err(|_| permissions())?;
        let mut owned = Descriptor {
            ptr: security,
            control: 0,
            acl,
            principals: [0; 32],
        };
        if acl.is_null() || !IsValidAcl(acl).as_bool() || (*acl).AceCount == 0 {
            return Err(permissions());
        }
        let mut revision = 0;
        GetSecurityDescriptorControl(security, &mut owned.control, &mut revision)
            .map_err(|_| permissions())?;
        if let Some(mode) = layout {
            if (owned.control & SE_DACL_PROTECTED.0 != 0) != matches!(mode, Projection::Legacy(_)) {
                return Err(permissions());
            }
            project_grants(acl, mode)?;
            match mode {
                Projection::Protected => {
                    let mut bits = SE_DACL_PROTECTED;
                    if owned.control & SE_DACL_AUTO_INHERITED.0 != 0 {
                        bits |= SE_DACL_AUTO_INHERITED | SE_DACL_AUTO_INHERIT_REQ;
                    }
                    SetSecurityDescriptorControl(owned.ptr, bits, bits)
                        .map_err(|_| permissions())?;
                    owned.control |= SE_DACL_PROTECTED.0;
                }
                Projection::Legacy(_) => {
                    SetSecurityDescriptorControl(
                        owned.ptr,
                        SE_DACL_PROTECTED | SE_DACL_AUTO_INHERITED | SE_DACL_AUTO_INHERIT_REQ,
                        SE_DACL_AUTO_INHERIT_REQ,
                    )
                    .map_err(|_| permissions())?;
                    owned.control &= !(SE_DACL_PROTECTED | SE_DACL_AUTO_INHERITED).0;
                }
            }
        }
        let mut hash = Sha256::new();
        for sid in [owner, group] {
            if sid.is_invalid() || !IsValidSid(sid).as_bool() {
                return Err(permissions());
            }
            hash.update(std::slice::from_raw_parts(
                sid.0.cast::<u8>(),
                GetLengthSid(sid) as usize,
            ));
        }
        owned.principals = hash.clone().finalize().into();
        let mut explicit = false;
        let mut mask = 0u64;
        let mut legacy_grants = owned.control & (SE_DACL_AUTO_INHERITED | SE_DACL_PROTECTED).0 == 0;
        for i in 0..u32::from((*acl).AceCount) {
            let mut ace = std::ptr::null_mut();
            GetAce(acl, i, &mut ace).map_err(|_| permissions())?;
            let head = &*ace.cast::<ACE_HEADER>();
            let bytes = std::slice::from_raw_parts(ace.cast::<u8>(), head.AceSize as usize);
            let inherited = INHERITED_ACE.0 as u8;
            legacy_grants &= head.AceType == 0 && i < 64;
            if head.AceFlags & inherited == 0 {
                explicit = true;
                mask |= 1u64.checked_shl(i).unwrap_or(0);
            }
            // Windows may turn inherited entries into explicit entries on a
            // protected root. Compare all rights, propagation flags and order.
            hash.update([head.AceType, head.AceFlags & !inherited]);
            hash.update(&bytes[2..]);
        }
        let protected = owned.control & SE_DACL_PROTECTED.0 != 0;
        Ok((
            owned,
            hash.finalize().into(),
            protected,
            explicit,
            if legacy_grants { mask } else { 0 },
        ))
    }
}

fn inspect(handle: &File) -> io::Result<(Metadata, Descriptor)> {
    inspect_with(handle, None)
}

fn inspect_with(handle: &File, layout: Option<Projection>) -> io::Result<(Metadata, Descriptor)> {
    let facts = source_snapshot::read(handle)?;
    if facts.attributes & !(BASIC | DIRECTORY | FILE_ATTRIBUTE_NORMAL.0) != 0 {
        return Err(io::Error::other(SPECIAL));
    }
    if facts.attributes & DIRECTORY == 0 && facts.links != 1 {
        return Err(io::Error::other(LINKS));
    }
    let (security, access, protected, explicit, legacy_explicit) = descriptor(handle, layout)?;
    Ok((
        Metadata {
            created: facts.created_100ns,
            modified: facts.modified_100ns,
            attributes: facts.attributes & (BASIC | DIRECTORY),
            access,
            protected,
            explicit,
            legacy_explicit,
        },
        security,
    ))
}

pub fn read(file: &LocatedFile) -> io::Result<Metadata> {
    inspect(&open(file, false)?).map(|(meta, _)| meta)
}

pub fn parent_access(path: &Path) -> io::Result<[u8; 32]> {
    let file = locate(path)?;
    let handle = open(&file, false)?;
    let facts = source_snapshot::read(&handle)?;
    if facts.attributes & DIRECTORY == 0
        || facts.attributes
            & (FILE_ATTRIBUTE_REPARSE_POINT.0
                | FILE_ATTRIBUTE_COMPRESSED.0
                | FILE_ATTRIBUTE_ENCRYPTED.0)
            != 0
    {
        return Err(io::Error::other(SPECIAL));
    }
    Ok(descriptor(&handle, None)?.1)
}

fn projection(handle: &File, mode: RestoreLayout<'_>) -> io::Result<(Metadata, Descriptor)> {
    let RestoreLayout::Legacy(mask, peer) = mode else {
        return inspect_with(handle, Some(Projection::Protected));
    };
    // The other copy is still present. Take the original ordered grants
    // from its protected DACL, never from the journal or the recycle bin.
    let (mut actual, current) = inspect(handle)?;
    let (template, sd) = inspect_with(&open(peer, false)?, Some(Projection::Legacy(mask)))?;
    if actual.protected
        || current.principals != sd.principals
        || grants(&current)? != grants(&sd)?
        || template.legacy_explicit != mask
    {
        return Err(permissions());
    }
    actual.access = template.access;
    actual.explicit = template.explicit;
    actual.legacy_explicit = mask;
    Ok((actual, sd))
}

/// Preview just the Shell's reversible changes in a private descriptor.
pub fn project_restore(file: &LocatedFile, mode: RestoreLayout<'_>) -> io::Result<Metadata> {
    projection(&open(file, false)?, mode).map(|(m, _)| m)
}

/// Apply the projection only if both reads match the verified tree proof.
pub fn restore_layout(
    file: &LocatedFile,
    verified: Metadata,
    expected: Metadata,
    mode: RestoreLayout<'_>,
) -> io::Result<()> {
    let handle = open_with(file, WRITE_DAC.0).map_err(|_| permissions())?;
    if inspect(&handle)?.0 != verified {
        return Err(io::Error::other(CHANGED));
    }
    let (projected, sd) = projection(&handle, mode)?;
    if projected != expected {
        return Err(permissions());
    }
    unsafe {
        SetKernelObjectSecurity(
            HANDLE(handle.as_raw_handle()),
            DACL_SECURITY_INFORMATION,
            sd.ptr,
        )
        .map_err(|_| permissions())?;
    }
    if inspect(&handle)?.0 != expected {
        return Err(permissions());
    }
    Ok(())
}

/// Only repair the creation time here. Access checks use the complete history proof.
pub fn restore_created(file: &LocatedFile, created: u64) -> io::Result<()> {
    let handle = open(file, true)?;
    if source_snapshot::read(&handle)?.created_100ns != created {
        set_basic(
            &handle,
            &FILE_BASIC_INFO {
                CreationTime: created as i64,
                ..Default::default()
            },
        )?;
    }
    Ok(())
}

impl Metadata {
    // Where the new parent has a different ACL, do not grant its additional
    // permissions even briefly. Bind a private copy of the original DACL at
    // creation time. Matching inherited permissions need no change.
    fn protect(self, different_parent: bool) -> bool {
        self.protected || self.explicit || different_parent
    }

    pub fn matches_access(self, actual: Self, different_parent: bool) -> bool {
        self.access == actual.access
            && actual.protected == self.protect(different_parent)
            && (actual.protected || self.explicit == actual.explicit)
    }

    /// Bind the new object before any children or streams are written. NTFS
    /// may drop SE_DACL_AUTO_INHERITED when CreateDirectoryW receives a
    /// protected descriptor. Its children would then get explicit ACEs
    /// even though the original children inherited their access rights.
    pub fn prepare_stage(self, stage: &LocatedFile, different_parent: bool) -> io::Result<()> {
        let (current, flags) = {
            let (meta, sd) = inspect(&open(stage, false)?)?;
            (meta, sd.control)
        };
        if !self.matches_access(current, different_parent) {
            return Err(permissions());
        }
        if self.attributes & DIRECTORY == 0
            || !current.protected
            || flags & SE_DACL_AUTO_INHERITED.0 != 0
        {
            return Ok(());
        }
        // A source ACL may have inherited ACEs even without the automatic
        // inheritance bit. Enable inheritance on the protected stage using
        // its verified DACL only. Do not inherit rights from its new parent
        // or propagate an ACL to an existing tree.
        let handle = open_with(stage, WRITE_DAC.0).map_err(|_| permissions())?;
        let (before, descriptor) = inspect(&handle)?;
        if before != current || before.attributes & DIRECTORY == 0 {
            return Err(io::Error::other(CHANGED));
        }
        let bits = SE_DACL_AUTO_INHERITED | SE_DACL_AUTO_INHERIT_REQ;
        unsafe {
            SetSecurityDescriptorControl(descriptor.ptr, bits, bits).map_err(|_| permissions())?;
            SetKernelObjectSecurity(
                HANDLE(handle.as_raw_handle()),
                DACL_SECURITY_INFORMATION,
                descriptor.ptr,
            )
            .map_err(|_| permissions())?;
        }
        let (after, updated) = inspect(&handle)?;
        if updated.control & SE_DACL_AUTO_INHERITED.0 == 0
            || !self.matches_access(after, different_parent)
        {
            return Err(permissions());
        }
        Ok(())
    }

    pub fn matches_copy(self, actual: Self, different_parent: bool) -> bool {
        self.matches_access(actual, different_parent)
            && self.created == actual.created
            && self.modified == actual.modified
            && self.attributes == actual.attributes
    }

    pub fn create(
        self,
        source: &LocatedFile,
        path: &Path,
        different_parent: bool,
    ) -> io::Result<Option<File>> {
        let (now, security) = inspect(&open(source, false)?)?;
        if now != self {
            return Err(io::Error::other(CHANGED));
        }
        let directory = self.attributes & DIRECTORY != 0;
        if !self.protect(different_parent) {
            return if directory {
                std::fs::create_dir(path).map(|_| None)
            } else {
                staging(path).map(Some)
            };
        }
        let mut name: Vec<u16> = path.as_os_str().encode_wide().collect();
        if name.contains(&0) {
            return Err(io::Error::other(SPECIAL));
        }
        name.push(0);
        // SetSecurityDescriptorControl changes only the in-memory copy.
        unsafe {
            SetSecurityDescriptorControl(security.ptr, SE_DACL_PROTECTED, SE_DACL_PROTECTED)
                .map_err(|_| permissions())?;
            let attrs = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: security.ptr.0,
                ..Default::default()
            };
            if directory {
                CreateDirectoryW(PCWSTR(name.as_ptr()), Some(&attrs)).map_err(win_error)?;
                Ok(None)
            } else {
                let h = CreateFileW(
                    PCWSTR(name.as_ptr()),
                    GENERIC_READ.0 | GENERIC_WRITE.0,
                    FILE_SHARE_READ | FILE_SHARE_DELETE,
                    Some(&attrs),
                    CREATE_NEW,
                    FILE_ATTRIBUTE_NORMAL,
                    None,
                )
                .map_err(win_error)?;
                Ok(Some(File::from_raw_handle(h.0)))
            }
        }
    }

    /// A recent deletion of the same name can cause Windows to reuse its
    /// creation time on rename. Only correct that field on the published ID.
    pub fn published(self, file: &LocatedFile, different_parent: bool) -> io::Result<()> {
        let handle = open(file, true)?;
        let (actual, _) = inspect(&handle)?;
        if !self.matches_copy(
            Self {
                created: self.created,
                ..actual
            },
            different_parent,
        ) {
            return Err(io::Error::other(CHANGED));
        }
        if actual.created != self.created {
            set_basic(
                &handle,
                &FILE_BASIC_INFO {
                    CreationTime: self.created as i64,
                    ..Default::default()
                },
            )?;
            if !self.matches_copy(inspect(&handle)?.0, different_parent) {
                return Err(io::Error::other(CHANGED));
            }
        }
        Ok(())
    }

    pub fn apply(self, stage: &LocatedFile, different_parent: bool) -> io::Result<()> {
        let handle = open(stage, true)?;
        let (current, _) = inspect(&handle)?;
        if !self.matches_access(current, different_parent) {
            return Err(permissions());
        }
        let attrs = self.attributes & BASIC;
        let info = FILE_BASIC_INFO {
            CreationTime: self.created as i64,
            LastWriteTime: self.modified as i64,
            FileAttributes: if attrs == 0 {
                FILE_ATTRIBUTE_NORMAL.0
            } else {
                attrs
            },
            ..Default::default()
        };
        set_basic(&handle, &info)?;
        Ok(())
    }
}

fn set_basic(file: &File, info: &FILE_BASIC_INFO) -> io::Result<()> {
    unsafe {
        SetFileInformationByHandle(
            HANDLE(file.as_raw_handle()),
            FileBasicInfo,
            (info as *const FILE_BASIC_INFO).cast(),
            size_of::<FILE_BASIC_INFO>() as u32,
        )
    }
    .map_err(win_error)
}

/// Called only during rollback for a stage entry with an established identity.
pub fn writable_stage(stage: &LocatedFile) -> io::Result<()> {
    let handle = open(stage, true)?;
    let (meta, _) = inspect(&handle)?;
    if meta.attributes & FILE_ATTRIBUTE_READONLY.0 != 0 {
        let attrs = meta.attributes & BASIC & !FILE_ATTRIBUTE_READONLY.0;
        set_basic(
            &handle,
            &FILE_BASIC_INFO {
                FileAttributes: if attrs == 0 {
                    FILE_ATTRIBUTE_NORMAL.0
                } else {
                    attrs
                },
                ..Default::default()
            },
        )?;
    }
    Ok(())
}

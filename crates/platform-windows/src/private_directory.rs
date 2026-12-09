//! Create an owned directory with a protected current-user + SYSTEM inheritable DACL.
//! Existing directories are never re-permissioned. Used only for opt-in backup artifacts.
use std::{
    ffi::c_void,
    fs, io,
    os::windows::{ffi::OsStrExt, fs::MetadataExt},
    path::Path,
    ptr,
};
#[repr(C)]
struct Attributes {
    length: u32,
    descriptor: *mut c_void,
    inherit: i32,
}
#[link(name = "advapi32")]
unsafe extern "system" {
    fn OpenProcessToken(process: *mut c_void, access: u32, token: *mut *mut c_void) -> i32;
    fn GetTokenInformation(
        token: *mut c_void,
        class: u32,
        buffer: *mut c_void,
        length: u32,
        needed: *mut u32,
    ) -> i32;
    fn ConvertSidToStringSidW(sid: *mut c_void, text: *mut *mut u16) -> i32;
    fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
        text: *const u16,
        revision: u32,
        descriptor: *mut *mut c_void,
        size: *mut u32,
    ) -> i32;
    fn ConvertSecurityDescriptorToStringSecurityDescriptorW(
        descriptor: *const c_void,
        revision: u32,
        information: u32,
        text: *mut *mut u16,
        length: *mut u32,
    ) -> i32;
    fn GetFileSecurityW(
        path: *const u16,
        information: u32,
        descriptor: *mut c_void,
        length: u32,
        needed: *mut u32,
    ) -> i32;
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentProcess() -> *mut c_void;
    fn CloseHandle(handle: *mut c_void) -> i32;
    fn LocalFree(memory: *mut c_void) -> *mut c_void;
    fn CreateDirectoryW(path: *const u16, attributes: *const Attributes) -> i32;
}
struct Local(*mut c_void);
impl Drop for Local {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { LocalFree(self.0) };
        }
    }
}
struct Handle(*mut c_void);
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}
fn wide(path: &Path) -> io::Result<Vec<u16>> {
    let mut value = path.as_os_str().encode_wide().collect::<Vec<_>>();
    if value.contains(&0) {
        return Err(io::Error::other("NUL in private directory path"));
    }
    value.push(0);
    Ok(value)
}
unsafe fn string(pointer: *const u16) -> io::Result<String> {
    if pointer.is_null() {
        return Err(io::Error::other("Missing security descriptor string"));
    }
    let mut length = 0;
    while length < 32768 && unsafe { *pointer.add(length) } != 0 {
        length += 1;
    }
    if length == 32768 {
        return Err(io::Error::other(
            "Security descriptor string exceeds budget",
        ));
    }
    String::from_utf16(unsafe { std::slice::from_raw_parts(pointer, length) })
        .map_err(io::Error::other)
}
pub(crate) fn current_user() -> io::Result<String> {
    let mut token = ptr::null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), 8, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let token = Handle(token);
    let mut needed = 0;
    unsafe { GetTokenInformation(token.0, 1, ptr::null_mut(), 0, &mut needed) };
    if needed == 0 || needed > 65536 {
        return Err(io::Error::other("Token-user size outside budget"));
    }
    let mut buffer = vec![0usize; (needed as usize).div_ceil(std::mem::size_of::<usize>())];
    if unsafe { GetTokenInformation(token.0, 1, buffer.as_mut_ptr().cast(), needed, &mut needed) }
        == 0
    {
        return Err(io::Error::last_os_error());
    }
    // TOKEN_USER starts with SID_AND_ATTRIBUTES, whose first field is the SID pointer.
    let sid = unsafe { *(buffer.as_ptr().cast::<*mut c_void>()) };
    let mut text = ptr::null_mut();
    if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let _text = Local(text.cast());
    unsafe { string(text) }
}
fn expected() -> io::Result<Local> {
    let sddl = format!("D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;{})", current_user()?);
    security_descriptor(&sddl)
}
fn security_descriptor(sddl:&str)->io::Result<Local>{
    let wide = sddl.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
    let mut value = ptr::null_mut();
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            wide.as_ptr(),
            1,
            &mut value,
            ptr::null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(Local(value))
}
fn describe(descriptor:*const c_void)->io::Result<String>{describe_info(descriptor,4)}
fn describe_info(descriptor: *const c_void, information:u32) -> io::Result<String> {
    let mut text = ptr::null_mut();
    if unsafe {
        ConvertSecurityDescriptorToStringSecurityDescriptorW(
            descriptor,
            1,
            information,
            &mut text,
            ptr::null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let _text = Local(text.cast());
    unsafe { string(text) }
}
fn read_acl(path:&Path)->io::Result<String>{read_info(path,4)}
pub(crate) fn matches_security_descriptor(path: &Path, sddl: &str) -> io::Result<bool> {
    let expected = security_descriptor(sddl)?;
    Ok(read_info(path, 5)? == describe_info(expected.0, 5)?)
}
fn read_info(path: &Path, information:u32) -> io::Result<String> {
    let path = wide(path)?;
    let mut needed = 0;
    unsafe { GetFileSecurityW(path.as_ptr(), information, ptr::null_mut(), 0, &mut needed) };
    if needed == 0 || needed > 65536 {
        return Err(io::Error::other("File security size outside budget"));
    }
    let mut buffer = vec![0usize; (needed as usize).div_ceil(std::mem::size_of::<usize>())];
    if unsafe {
        GetFileSecurityW(
            path.as_ptr(),
            information,
            buffer.as_mut_ptr().cast(),
            needed,
            &mut needed,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    describe_info(buffer.as_ptr().cast(),information)
}
/// Read-only owner check. Does not take ownership or change an ACL.
pub fn is_current_owner(path:&Path)->io::Result<bool>{
    let expected=security_descriptor(&format!("O:{}",current_user()?))?;
    Ok(read_info(path,1)?==describe_info(expected.0,1)?)
}
/// Match the exact protected directory descriptor set by ProductPrivateOutput.Create.
pub fn owned_index_output(path:&Path)->io::Result<bool>{
    let lease=crate::directory_lease(path)?;let m=lease.metadata()?;
    if !m.is_dir()||m.file_attributes()&0x400!=0{return Ok(false)}
    let sid=current_user()?;
    let expected=security_descriptor(&format!("O:{sid}D:P(A;OICI;FA;;;{sid})(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)"))?;
    Ok(same_index_descriptor(&read_info(path,5)?, &describe_info(expected.0,5)?))
}
// Only these three identical Allow ACEs on a protected descriptor are commutative. Compare
// against the exact Windows-normalized expected descriptor. Reject duplicates, added DENY/ALLOW,
// callback/conditional ACEs, changed masks, owners, inheritance or protection flags.
fn same_index_descriptor(actual:&str,expected:&str)->bool{
    fn parts(s:&str)->Option<(&str,Vec<&str>)>{
        let (head,body)=s.split_once('(')?;let mut aces:Vec<_>=body.strip_suffix(')')?.split(")(").collect();
        if aces.len()!=3||aces.iter().any(|a|a.contains(['(',')'])){return None}
        aces.sort_unstable();Some((head,aces))
    }
    parts(expected).is_some_and(|want|parts(actual)==Some(want))
}
pub fn verify(path: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_dir() || meta.file_attributes() & 0x400 != 0 {
        return Err(io::Error::other(
            "Private backup directory is not an ordinary directory",
        ));
    }
    let _lease = crate::directory_lease(path)?;
    if read_acl(path)? != describe(expected()?.0)? {
        return Err(io::Error::other(
            "Backup directory permissions changed or cannot be protected; no data copied",
        ));
    }
    Ok(())
}
pub fn create(path: &Path) -> io::Result<()> {
    let descriptor = expected()?;
    let attributes = Attributes {
        length: std::mem::size_of::<Attributes>() as u32,
        descriptor: descriptor.0,
        inherit: 0,
    };
    if unsafe { CreateDirectoryW(wide(path)?.as_ptr(), &attributes) } == 0 {
        return Err(io::Error::last_os_error());
    }
    verify(path)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn migrated_descriptor_equivalence_never_admits_extra_or_less_restrictive_entries(){
        let expected="O:USD:P(A;OICI;FA;;;US)(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)";
        let reorder="O:USD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;US)";
        assert!(same_index_descriptor(reorder,expected));
        for bad in [reorder.replace("D:P","D:"),reorder.replace("O:US","O:BA"),reorder.replace(";;;SY",";;;WD"),reorder.replace(";;;SY",";;;BA"),reorder.replace(";OICI",";OI"),reorder.replace("(A;","(D;"),format!("{reorder}(A;OICI;FA;;;WD)")]{
            assert!(!same_index_descriptor(&bad,expected));
        }
    }
    #[test]
    fn exact_index_output_owner_and_acl_not_just_current_user_read_access() {
        let root=std::env::temp_dir().join(format!("fm-index-output-owner-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir(&root).unwrap();let path=root.join("private-output");let sid=current_user().unwrap();
        let desc=security_descriptor(&format!("O:{sid}D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;{sid})")).unwrap();
        let a=Attributes{length:std::mem::size_of::<Attributes>() as u32,descriptor:desc.0,inherit:0};
        assert_ne!(unsafe{CreateDirectoryW(wide(&path).unwrap().as_ptr(),&a)},0);
        assert!(owned_index_output(&path).unwrap());assert!(is_current_owner(&path).unwrap());
        assert!(!owned_index_output(&root).unwrap());fs::remove_dir(path).unwrap();fs::remove_dir(root).unwrap();
    }
    #[test]
    fn private_directory_acl_is_verified_and_existing_permissions_are_not_changed() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("fm-private-backup-{}-{nonce}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let protected = root.join("private");
        create(&protected).unwrap();
        verify(&protected).unwrap();
        fs::write(protected.join("payload"), b"fixture").unwrap();
        let acl = read_acl(&protected.join("payload")).unwrap();
        assert_eq!(acl.matches("(A;").count(), 2);
        assert!(acl.contains(&current_user().unwrap()));
        assert!(acl.contains(";;;SY)"));
        let before = read_acl(&root).unwrap();
        assert!(create(&root).is_err());
        assert_eq!(before, read_acl(&root).unwrap());
        let resolved = fs::canonicalize(&root).unwrap();
        assert_eq!(
            resolved.parent(),
            Some(fs::canonicalize(std::env::temp_dir()).unwrap().as_path())
        );
        assert!(
            resolved
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("fm-private-backup-")
        );
        fs::remove_dir_all(resolved).unwrap();
    }
}

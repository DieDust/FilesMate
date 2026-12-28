//! Bind a drive letter to one physical hot-plug device before requesting PnP removal.
use std::{mem::size_of, path::{Path, PathBuf}};
use windows::{
    Win32::{
        Devices::{DeviceAndDriverInstallation::*, Properties::*},
        Foundation::{CloseHandle, HANDLE, MAX_PATH},
        Storage::FileSystem::*,
        System::{IO::DeviceIoControl, Ioctl::*, SystemInformation::GetSystemWindowsDirectoryW},
    },
    core::PCWSTR,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    volume: Vec<u16>,
    disk: u32,
    instance: Vec<u16>,
    usb_parent: bool,
}

impl Target {
    pub fn uses_usb_parent(&self) -> bool { self.usb_parent }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rejection {
    PendingClose,
    InUse,
    Unsupported,
    DeviceOrDriver,
    Power,
    Denied,
    Disconnected,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    Changed,
    OwnedBusy(&'static str),
    Windows { code: u32, veto: Option<i32>, reason: Rejection },
}

fn drive_letter(root: &Path) -> Option<u8> {
    let [letter, b':', b'\\' | b'/'] = root.to_str()?.as_bytes() else { return None; };
    letter.is_ascii_alphabetic().then(|| letter.to_ascii_uppercase())
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}

struct Device(HANDLE);
impl Device {
    fn open(path: &[u16]) -> Option<Self> {
        unsafe {
            CreateFileW(PCWSTR(path.as_ptr()), 0, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None, OPEN_EXISTING, FILE_FLAGS_AND_ATTRIBUTES(0), None).ok().map(Self)
        }
    }

    fn info<T: Default>(&self, code: u32) -> Option<T> {
        let mut result = T::default();
        let mut returned = 0;
        unsafe {
            DeviceIoControl(self.0, code, None, 0, Some((&mut result as *mut T).cast()),
                size_of::<T>() as u32, Some(&mut returned), None).ok()?;
        }
        (returned as usize >= size_of::<T>()).then_some(result)
    }
}
impl Drop for Device {
    fn drop(&mut self) { let _ = unsafe { CloseHandle(self.0) }; }
}

fn single_disk(letter: u8) -> Option<u32> {
    let volume = Device::open(&wide(&format!(r"\\.\{}:", char::from(letter))))?;
    let extents: VOLUME_DISK_EXTENTS = volume.info(IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS)?;
    (extents.NumberOfDiskExtents == 1).then_some(extents.Extents[0].DiskNumber)
}

fn storage_hotplug(disk: u32) -> bool {
    Device::open(&wide(&format!(r"\\.\PhysicalDrive{disk}")))
        .and_then(|device| device.info::<STORAGE_HOTPLUG_INFO>(IOCTL_STORAGE_GET_HOTPLUG_INFO))
        .is_some_and(|info| info.DeviceHotplug)
}

fn system_disk() -> Option<u32> {
    let mut directory = [0; 260];
    let length = unsafe { GetSystemWindowsDirectoryW(Some(&mut directory)) };
    if length < 3 || length as usize >= directory.len() || directory[1] != u16::from(b':') {
        return None;
    }
    single_disk(u8::try_from(directory[0]).ok()?)
}

fn device_instance(interface: &[u16]) -> Option<u32> {
    let mut kind = DEVPROPTYPE(0);
    let mut instance = [0u16; 256];
    let mut bytes = size_of::<[u16; 256]>() as u32;
    let status = unsafe {
        CM_Get_Device_Interface_PropertyW(PCWSTR(interface.as_ptr()), &DEVPKEY_Device_InstanceId, &mut kind,
            Some(instance.as_mut_ptr().cast()), &mut bytes, 0)
    };
    if status != CR_SUCCESS || kind != DEVPROP_TYPE_STRING { return None; }
    locate(&instance)
}

fn locate(instance: &[u16]) -> Option<u32> {
    let mut node = 0;
    let status = unsafe { CM_Locate_DevNodeW(&mut node, PCWSTR(instance.as_ptr()), CM_LOCATE_DEVNODE_NORMAL) };
    (status == CR_SUCCESS).then_some(node)
}

fn disk_node(number: u32) -> Option<u32> {
    let mut length = 0;
    let flags = CM_GET_DEVICE_INTERFACE_LIST_PRESENT;
    if unsafe { CM_Get_Device_Interface_List_SizeW(&mut length, &GUID_DEVINTERFACE_DISK, PCWSTR::null(), flags) }
        != CR_SUCCESS || length == 0 || length > 65536
    {
        return None;
    }
    let mut names = vec![0; length as usize];
    if unsafe { CM_Get_Device_Interface_ListW(&GUID_DEVINTERFACE_DISK, PCWSTR::null(), &mut names, flags) }
        != CR_SUCCESS
    {
        return None;
    }
    let mut remaining = names.as_slice();
    while let Some(end) = remaining.iter().position(|&unit| unit == 0).filter(|&end| end > 0) {
        let (interface, next) = remaining.split_at(end + 1);
        remaining = next;
        let Some(device) = Device::open(interface) else { continue; };
        let Some(info) = device.info::<STORAGE_DEVICE_NUMBER>(IOCTL_STORAGE_GET_DEVICE_NUMBER) else { continue; };
        if info.DeviceNumber == number {
            return device_instance(interface);
        }
    }
    None
}

fn device_property(node: u32, property: u32) -> Option<u32> {
    let mut value = 0u32;
    let mut bytes = size_of::<u32>() as u32;
    let status = unsafe {
        CM_Get_DevNode_Registry_PropertyW(node, property, None,
            Some((&mut value as *mut u32).cast()), &mut bytes, 0)
    };
    (status == CR_SUCCESS && bytes as usize == size_of::<u32>()).then_some(value)
}

fn safe_removal_required(node: u32) -> bool {
    let mut property = DEVPROPTYPE(0);
    let mut value = 0u8;
    let mut bytes = 1;
    let status = unsafe {
        CM_Get_DevNode_PropertyW(node, &DEVPKEY_Device_SafeRemovalRequired,
            &mut property, Some(&mut value), &mut bytes, 0)
    };
    status == CR_SUCCESS && property == DEVPROP_TYPE_BOOLEAN && bytes == 1 && value == DEVPROP_TRUE.0
}

fn usb_storage(node: u32) -> bool {
    let mut service = [0u16; 32];
    let mut bytes = size_of::<[u16; 32]>() as u32;
    let status = unsafe {
        CM_Get_DevNode_Registry_PropertyW(node, CM_DRP_SERVICE, None,
            Some(service.as_mut_ptr().cast()), &mut bytes, 0)
    };
    status == CR_SUCCESS && storage_service(&from_wide(&service))
}

fn storage_service(service: &str) -> bool {
    ["USBSTOR", "UASPStor"].into_iter().any(|name| service.eq_ignore_ascii_case(name))
}

fn from_wide(value: &[u16]) -> String {
    String::from_utf16_lossy(&value[..value.iter().position(|&unit| unit == 0).unwrap_or(value.len())])
}

fn parent_of(node: u32) -> Option<u32> {
    let mut parent = 0;
    (unsafe { CM_Get_Parent(&mut parent, node, 0) } == CR_SUCCESS).then_some(parent)
}

fn device_id(node: u32) -> Option<Vec<u16>> {
    let mut id = vec![0; 256];
    (unsafe { CM_Get_Device_IDW(node, &mut id, 0) } == CR_SUCCESS).then_some(id)
}

fn usb_storage_parent(node: u32) -> bool {
    usb_storage(node) && device_id(node).is_some_and(|id| {
        id.get(..4).is_some_and(|prefix| from_wide(prefix).eq_ignore_ascii_case("USB\\"))
    })
}

fn selectable(node: u32, disk_hotplug: bool) -> bool {
    let policy = device_property(node, CM_DRP_REMOVAL_POLICY).map(CM_REMOVAL_POLICY);
    if policy == Some(CM_REMOVAL_POLICY_EXPECT_NO_REMOVAL) { return false; }
    if disk_hotplug || safe_removal_required(node) { return true; }
    let capability = CM_DEVCAP_REMOVABLE.0 | CM_DEVCAP_EJECTSUPPORTED.0;
    matches!(policy, Some(CM_REMOVAL_POLICY_EXPECT_ORDERLY_REMOVAL | CM_REMOVAL_POLICY_EXPECT_SURPRISE_REMOVAL))
        && device_property(node, CM_DRP_CAPABILITIES).is_some_and(|value| value & capability != 0)
}

fn choose_node(
    disk: u32,
    hotplug: bool,
    parents: impl Iterator<Item = u32>,
    storage: impl Fn(u32) -> bool,
    eligible: impl Fn(u32, bool) -> bool,
) -> Option<u32> {
    // The disk PDO can report hotplug / SafeRemovalRequired even though the
    // USB mass-storage function owns removal. Do not promote a disk's own
    // flags to a parent, skip past a storage function, or select a hub.
    if let Some(owner) = parents.take(7).find(|&node| storage(node))
        && eligible(owner, false)
    {
        return Some(owner);
    }
    eligible(disk, hotplug).then_some(disk)
}

fn eject_node(disk: u32, hotplug: bool) -> Option<u32> {
    let parents = std::iter::successors(Some(disk), |&node| parent_of(node)).skip(1);
    choose_node(disk, hotplug, parents, usb_storage_parent, selectable)
}

fn below(node: u32, owner: u32, depth: u32, parent: impl Fn(u32) -> Option<u32>) -> Option<bool> {
    let mut current = node;
    for _ in 0..depth {
        if current == owner { return Some(true); }
        current = parent(current)?;
    }
    Some(current == owner)
}

fn is_below(node: u32, owner: u32) -> Option<bool> {
    let mut depth = 0;
    if unsafe { CM_Get_Depth(&mut depth, node, 0) } != CR_SUCCESS { return None; }
    below(node, owner, depth, parent_of)
}

fn local_disk(root: &Path) -> Option<u8> {
    let letter = drive_letter(root)?;
    let wide_root = wide(&format!("{}:\\", char::from(letter)));
    matches!(unsafe { GetDriveTypeW(PCWSTR(wide_root.as_ptr())) }, 2 | 3).then_some(letter)
}

fn related_roots(
    roots: impl IntoIterator<Item = PathBuf>,
    disk: u32,
    removal_node: u32,
    volume_disk: impl Fn(&Path) -> Option<u32>,
    belongs_to: impl Fn(u32, u32) -> bool,
) -> Vec<PathBuf> {
    roots.into_iter().filter(|root| {
        volume_disk(root).is_some_and(|number| number == disk || belongs_to(number, removal_node))
    }).collect()
}

fn roots_to_pause(target: &Target) -> Option<Vec<PathBuf>> {
    let _quiet = super::capacity::QuietProbe::enter().ok()?;
    let removal_node = locate(&target.instance)?;
    let roots = super::logical_drives().ok()?;
    Some(related_roots(roots, target.disk, removal_node,
        |path| local_disk(path).and_then(single_disk),
        |number, owner| disk_node(number).and_then(|node| is_below(node, owner)) == Some(true),
    ))
}

pub fn detect(root: &Path) -> Option<Target> {
    let _quiet = super::capacity::QuietProbe::enter().ok()?;
    let letter = local_disk(root)?;
    let root = wide(&format!("{}:\\", char::from(letter)));
    let mut volume = vec![0; 64];
    unsafe { GetVolumeNameForVolumeMountPointW(PCWSTR(root.as_ptr()), &mut volume).ok()?; }
    let disk = single_disk(letter)?;
    let system = system_disk()?;
    if disk == system { return None; }
    let disk_devnode = disk_node(disk)?;
    let node = eject_node(disk_devnode, storage_hotplug(disk))?;
    // An ejectable storage ancestor may also own another disk on a multi-LUN
    // enclosure. Refuse an ancestor that also contains the Windows disk.
    let usb_parent = node != disk_devnode;
    if usb_parent && is_below(disk_node(system)?, node)? { return None; }
    Some(Target { volume, disk, instance: device_id(node)?, usb_parent })
}

/// A menu refresh must not open a volume that another thread is ejecting.
pub fn detect_available(root: &Path) -> Option<Target> {
    let _read = fm_contracts::volume_reads().enter(root, false, &fm_contracts::Cancel::default()).ok()?;
    detect(root)
}

pub fn request(
    root: &Path,
    expected: &Target,
    release_cached_readers: impl FnOnce(&[PathBuf]) -> Result<(), String>,
) -> Result<(), Failure> {
    guarded_request(root, expected, release_cached_readers, detect, roots_to_pause,
        |target| {
            let node = locate(&target.instance).ok_or(Failure::Changed)?;
            let mut veto = PNP_VetoTypeUnknown;
            // Providing a buffer suppresses the OS dialog. Its contents may include
            // the full serial number. Never use them as UI or diagnostic text.
            let mut name = [0; MAX_PATH as usize];
            let status = unsafe { CM_Request_Device_EjectW(node, Some(&mut veto), Some(&mut name), 0) };
            windows_result(status, veto)
        })
}

fn guarded_request(
    root: &Path,
    expected: &Target,
    release_cached_readers: impl FnOnce(&[PathBuf]) -> Result<(), String>,
    probe: impl Fn(&Path) -> Option<Target>,
    affected: impl Fn(&Target) -> Option<Vec<PathBuf>>,
    eject: impl FnOnce(&Target) -> Result<(), Failure>,
) -> Result<(), Failure> {
    if probe(root).as_ref() != Some(expected) { return Err(Failure::Changed); }
    let roots = affected(expected).filter(|roots| {
        roots.iter().any(|path| drive_letter(path) == drive_letter(root))
    }).ok_or(Failure::Changed)?;
    let cancel = fm_contracts::Cancel::default();
    let _volumes = fm_contracts::volume_reads().pause(&roots, &cancel)
        .map_err(|_| Failure::OwnedBusy("volumes"))?;
    let _pause = fm_contracts::file_reads().pause(&roots, &cancel)
        .map_err(|_| Failure::OwnedBusy("files"))?;
    release_cached_readers(&roots).map_err(|_| Failure::OwnedBusy("index"))?;
    if affected(expected).as_ref() != Some(&roots) { return Err(Failure::Changed); }
    let current = probe(root).filter(|current| current == expected).ok_or(Failure::Changed)?;
    // A veto ends this request. Never retry against a broader device subtree.
    eject(&current)
}

#[allow(non_upper_case_globals)] // PNP_Veto* constants use Windows SDK spelling.
fn windows_result(status: CONFIGRET, veto: PNP_VETO_TYPE) -> Result<(), Failure> {
    if status == CR_SUCCESS { return Ok(()); }
    let veto = matches!(status, CR_REMOVE_VETOED | CR_QUERY_VETOED).then_some(veto);
    let reason = match veto {
        Some(PNP_VetoPendingClose) => Rejection::PendingClose,
        Some(PNP_VetoWindowsApp | PNP_VetoWindowsService | PNP_VetoOutstandingOpen) => Rejection::InUse,
        Some(PNP_VetoLegacyDevice | PNP_VetoIllegalDeviceRequest | PNP_VetoNonDisableable
            | PNP_VetoLegacyDriver) => Rejection::Unsupported,
        Some(PNP_VetoDevice | PNP_VetoDriver) => Rejection::DeviceOrDriver,
        Some(PNP_VetoInsufficientPower) => Rejection::Power,
        Some(PNP_VetoInsufficientRights) => Rejection::Denied,
        Some(PNP_VetoAlreadyRemoved) => Rejection::Disconnected,
        _ if status == CR_ACCESS_DENIED => Rejection::Denied,
        _ if status == CR_NOT_DISABLEABLE => Rejection::Unsupported,
        _ if matches!(status, CR_NO_SUCH_DEVNODE | CR_DEVICE_NOT_THERE) => Rejection::Disconnected,
        _ => Rejection::Other,
    };
    Err(Failure::Windows { code: status.0, veto: veto.map(|v| v.0), reason })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_local_drive_roots_can_be_eject_targets() {
        for value in ["x:\\", "X:/"] {
            assert_eq!(drive_letter(Path::new(value)), Some(b'X'));
        }
        for value in ["X:", "X:\\folder", r"\\server\share", r"\\.\PhysicalDrive9", "1:\\"] {
            assert_eq!(drive_letter(Path::new(value)), None);
        }
    }

    #[test]
    fn pause_covers_sibling_partitions_and_disks_below_the_same_eject_node() {
        let pause = related_roots(
            ["C:\\", "D:\\", "E:\\", "F:\\", "Q:\\"].into_iter().map(PathBuf::from),
            5,
            920,
            |root| match drive_letter(root) {
                Some(b'C') => Some(0),
                Some(b'D' | b'E') => Some(5),
                Some(b'F') => Some(6),
                _ => None,
            },
            |disk, node| disk == 6 && node == 920,
        );
        assert_eq!(pause, ["D:\\", "E:\\", "F:\\"].map(PathBuf::from));
    }

    #[test]
    fn usb_function_owns_removal_even_when_disk_also_reports_hotplug_or_safe_removal() {
        for service in ["USBSTOR", "usbstor", "UASPStor"] { assert!(storage_service(service)); }
        for service in ["USBHUB3", "USBXHCI", "Disk", "usbccgp", ""] { assert!(!storage_service(service)); }
        // Disk 1 -> removable storage function 2 -> hub 3 -> controller 4.
        for hotplug in [false, true] {
            assert_eq!(choose_node(1, hotplug, 2..=4, |node| node == 2, |_, _| true), Some(2));
        }
        // Neither the hub's capability nor the disk's hotplug flag qualifies a storage parent.
        assert_eq!(choose_node(1, true, 2..=4, |_| false, |n, hot| hot || n == 3), Some(1));
        assert_eq!(choose_node(1, false, 2..=4, |_| false, |n, _| n == 3), None);
        assert_eq!(choose_node(1, true, 2..=4, |n| n == 2, |_, hot| hot), Some(1));
        assert_eq!(choose_node(1, false, 2..=4, |n| n == 2 || n == 4, |n, _| n == 4), None);
        assert_eq!(choose_node(1, false, 2.., |n| n == 9, |n, _| n == 9), None);
    }

    #[test]
    fn do_not_approve_ancestors_of_windows_or_an_incomplete_system_chain() {
        assert_eq!(below(1, 3, 3, |n| Some(n + 1)), Some(true));
        assert_eq!(below(1, 9, 3, |n| Some(n + 1)), Some(false));
        assert_eq!(below(1, 9, 3, |_| None), None);
        let system = disk_node(system_disk().unwrap()).unwrap();
        assert_eq!(is_below(system, system), Some(true));
        assert_eq!(is_below(system, parent_of(system).unwrap()), Some(true));
        assert_eq!(is_below(system, u32::MAX), Some(false));
    }

    #[test]
    fn code_23_distinguishes_all_windows_vetoes_and_never_reports_success() {
        use Rejection::*;
        assert_eq!(CR_REMOVE_VETOED.0, 23);
        for (v, reason) in [Other, Unsupported, PendingClose, InUse, InUse, InUse, DeviceOrDriver,
            DeviceOrDriver, Unsupported, Power, Unsupported, Unsupported, Denied, Disconnected]
            .into_iter().enumerate()
        {
            let veto = v as i32;
            assert_eq!(windows_result(CR_REMOVE_VETOED, PNP_VETO_TYPE(veto)),
                Err(Failure::Windows { code: 23, veto: Some(veto), reason }));
        }
        for (status, reason) in [(CR_ACCESS_DENIED, Denied), (CR_NO_SUCH_DEVNODE, Disconnected),
            (CR_NOT_DISABLEABLE, Unsupported), (CR_FAILURE, Other)] {
            assert_eq!(windows_result(status, PNP_VetoOutstandingOpen),
                Err(Failure::Windows { code: status.0, veto: None, reason }));
        }
        assert_eq!(windows_result(CR_SUCCESS, PNP_VetoTypeUnknown), Ok(()));
    }

    fn simulated_target() -> Target {
        Target { volume: wide("volume-1"), disk: 8, instance: wide("USB\\fixture"), usb_parent: true }
    }

    #[test]
    fn veto_is_final_and_both_read_interlocks_resume_for_all_siblings() {
        let expected = simulated_target();
        let roots = vec![PathBuf::from("W:\\"), PathBuf::from("X:\\")];
        let check = |paused| {
            for root in &roots {
                for reads in [fm_contracts::volume_reads(), fm_contracts::file_reads()] {
                    assert_eq!(reads.enter(root, false, &fm_contracts::Cancel::default()).is_err(), paused);
                }
            }
        };
        let released = std::cell::Cell::new(false);
        let result = guarded_request(&roots[0], &expected,
            |paths| { assert_eq!(paths, roots); check(true); released.set(true); Ok(()) },
            |_| Some(expected.clone()), |_| Some(roots.clone()), |current| {
                assert!(released.get());
                assert_eq!(current, &expected);
                check(true);
                windows_result(CR_REMOVE_VETOED, PNP_VetoNonDisableable)
            });
        assert_eq!(result, Err(Failure::Windows {
            code: 23, veto: Some(10), reason: Rejection::Unsupported,
        }));
        check(false);
    }

    #[test]
    fn drive_swap_new_sibling_or_failed_cache_release_never_reaches_pnp() {
        let expected = simulated_target();
        let root = PathBuf::from("Y:\\");
        for change in 0..5 {
            let released = std::cell::Cell::new(false);
            let result = guarded_request(&root, &expected, |_| {
                if change == 4 { return Err("cache busy".to_string()); }
                released.set(true);
                Ok(())
            }, |_| {
                let mut now = expected.clone();
                if released.get() {
                    match change {
                        0 => now.volume = wide("other volume"),
                        1 => now.instance = wide("other device"),
                        2 => now.disk += 1,
                        _ => {}
                    }
                }
                Some(now)
            }, |_| {
                let mut paths = vec![root.clone()];
                if change == 3 && released.get() { paths.push(PathBuf::from("Z:\\")); }
                Some(paths)
            }, |_| panic!("an unverified device must never reach Windows"));
            assert_eq!(result, Err(if change == 4 { Failure::OwnedBusy("index") } else { Failure::Changed }));
        }
    }

    #[test]
    fn windows_system_volume_is_never_offered_as_an_eject_target() {
        let mut directory = [0; 260];
        let used = unsafe { GetSystemWindowsDirectoryW(Some(&mut directory)) };
        assert!(used >= 3 && (used as usize) < directory.len());
        let root = PathBuf::from(String::from_utf16(&directory[..3]).unwrap());
        assert!(system_disk().is_some(), "system disk must be identified independently of the eject probe");
        assert_eq!(detect(&root), None);
    }
}

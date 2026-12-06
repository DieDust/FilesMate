//! Bind a drive letter to one physical hot-plug device before requesting PnP removal.
use std::{mem::size_of, path::{Path, PathBuf}};
use windows::{
    Win32::{
        Devices::{DeviceAndDriverInstallation::*, Properties::*},
        Foundation::{CloseHandle, HANDLE},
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
}

pub enum Failure {
    Changed,
    OwnedBusy(String),
    Busy(String),
    Refused { code: u32, detail: String },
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

fn removable(node: u32) -> bool {
    let capability = CM_DEVCAP_REMOVABLE.0 | CM_DEVCAP_EJECTSUPPORTED.0;
    device_property(node, CM_DRP_CAPABILITIES).is_some_and(|value| value & capability != 0)
        && matches!(device_property(node, CM_DRP_REMOVAL_POLICY), Some(2 | 3))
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
    status == CR_SUCCESS && ["USBSTOR", "UASPStor"].into_iter().any(|name| from_wide(&service).eq_ignore_ascii_case(name))
}

fn from_wide(value: &[u16]) -> String {
    String::from_utf16_lossy(&value[..value.iter().position(|&unit| unit == 0).unwrap_or(value.len())])
}

fn parent_of(node: u32) -> Option<u32> {
    let mut parent = 0;
    (unsafe { CM_Get_Parent(&mut parent, node, 0) } == CR_SUCCESS).then_some(parent)
}

fn eject_node(disk: u32, hotplug: bool) -> Option<u32> {
    let mut node = disk;
    let mut fallback = None;
    for _ in 0..8 {
        // A USB mass-storage ancestor may own removal. Never select a USB hub or controller.
        if node == disk || usb_storage(node) {
            if safe_removal_required(node) { return Some(node); }
            if fallback.is_none() && (removable(node) || node == disk && hotplug) {
                fallback = Some(node);
            }
        }
        let Some(parent) = parent_of(node) else { break; };
        node = parent;
    }
    fallback
}

fn is_below(node: u32, owner: u32) -> bool {
    std::iter::successors(Some(node), |&current| parent_of(current)).any(|current| current == owner)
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
        |number, owner| disk_node(number).is_some_and(|node| is_below(node, owner)),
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
    if node != disk_devnode && is_below(disk_node(system)?, node) { return None; }
    let mut instance = vec![0; 256];
    if unsafe { CM_Get_Device_IDW(node, &mut instance, 0) } != CR_SUCCESS { return None; }
    Some(Target { volume, disk, instance })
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
    if detect(root).as_ref() != Some(expected) { return Err(Failure::Changed); }
    // Release FilesMate's own watched directories and index readers before asking PnP.
    let roots = roots_to_pause(expected).filter(|roots| {
        roots.iter().any(|path| drive_letter(path) == drive_letter(root))
    }).ok_or(Failure::Changed)?;
    let cancel = fm_contracts::Cancel::default();
    let _volumes = fm_contracts::volume_reads().pause(&roots, &cancel)
        .map_err(Failure::OwnedBusy)?;
    let _pause = fm_contracts::file_reads().pause(&roots, &cancel)
        .map_err(Failure::OwnedBusy)?;
    release_cached_readers(&roots).map_err(Failure::OwnedBusy)?;
    if roots_to_pause(expected).as_ref() != Some(&roots) { return Err(Failure::Changed); }
    let current = detect(root).filter(|current| current == expected).ok_or(Failure::Changed)?;
    let node = locate(&current.instance).ok_or(Failure::Changed)?;
    let mut veto = PNP_VetoTypeUnknown;
    let mut detail = [0; 256];
    let status = unsafe { CM_Request_Device_EjectW(node, Some(&mut veto), Some(&mut detail), 0) };
    if status == CR_SUCCESS { return Ok(()); }
    let detail = from_wide(&detail);
    if status == CR_REMOVE_VETOED && [
        PNP_VetoPendingClose, PNP_VetoWindowsApp, PNP_VetoWindowsService,
        PNP_VetoOutstandingOpen, PNP_VetoDevice, PNP_VetoDriver,
    ].contains(&veto) {
        return Err(Failure::Busy(detail));
    }
    Err(Failure::Refused { code: status.0, detail })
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
    fn windows_system_volume_is_never_offered_as_an_eject_target() {
        let mut directory = [0; 260];
        let used = unsafe { GetSystemWindowsDirectoryW(Some(&mut directory)) };
        assert!(used >= 3 && (used as usize) < directory.len());
        let root = PathBuf::from(String::from_utf16(&directory[..3]).unwrap());
        assert!(system_disk().is_some(), "system disk must be identified independently of the eject probe");
        assert_eq!(detect(&root), None);
    }
}

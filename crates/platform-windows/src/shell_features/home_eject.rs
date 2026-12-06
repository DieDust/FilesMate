//! Bind a drive letter to one physical hot-plug device before requesting PnP removal.
use std::{mem::size_of, path::Path};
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

fn eject_node(mut node: u32) -> Option<Vec<u16>> {
    let disk = node;
    for _ in 0..8 {
        // A USB mass-storage ancestor may own removal. Never select a USB hub or controller.
        if (node == disk || usb_storage(node)) && removable(node) {
            let mut id = vec![0; 256];
            if unsafe { CM_Get_Device_IDW(node, &mut id, 0) } == CR_SUCCESS {
                return Some(id);
            }
            return None;
        }
        let mut parent = 0;
        if unsafe { CM_Get_Parent(&mut parent, node, 0) } != CR_SUCCESS { break; }
        node = parent;
    }
    None
}

pub fn detect(root: &Path) -> Option<Target> {
    let letter = drive_letter(root)?;
    let root = wide(&format!("{}:\\", char::from(letter)));
    if !matches!(unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) }, 2 | 3) { return None; }
    let mut volume = vec![0; 64];
    unsafe { GetVolumeNameForVolumeMountPointW(PCWSTR(root.as_ptr()), &mut volume).ok()?; }
    let disk = single_disk(letter)?;
    if disk == system_disk()? { return None; }
    let instance = eject_node(disk_node(disk)?)?;
    Some(Target { volume, disk, instance })
}

pub fn request(root: &Path, expected: &Target) -> Result<(), Failure> {
    if detect(root).as_ref() != Some(expected) { return Err(Failure::Changed); }
    // Release FilesMate's own watched directories and index readers before asking PnP.
    let _pause = fm_contracts::file_reads().pause(&[root.to_path_buf()], &fm_contracts::Cancel::default())
        .map_err(|_| Failure::Busy(String::new()))?;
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
}

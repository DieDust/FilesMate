//! Share preparation runs on a background MTA; the native session stays on its owner STA.
//! Registered only after the integration adds windows/ApplicationModel_DataTransfer.
use super::super::{Prepared, prepare};
use fm_contracts::{Cancel, SystemRequest};
use std::{
    marker::PhantomData,
    path::PathBuf,
    rc::Rc,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use windows::{
    ApplicationModel::DataTransfer::{
        DataPackage, DataPackageOperation, DataRequestedEventArgs, DataTransferManager,
    },
    Foundation::TypedEventHandler,
    Storage::{IStorageItem, StorageFile, StorageFolder},
    Win32::{
        Foundation::HWND,
        System::{
            Threading::GetCurrentThreadId,
            WinRT::{RO_INIT_MULTITHREADED, RO_INIT_SINGLETHREADED, RoInitialize, RoUninitialize},
        },
        UI::{
            Shell::IDataTransferManagerInterop,
            WindowsAndMessaging::{GetWindowThreadProcessId, IsWindow},
        },
    },
    core::{HSTRING, Interface, factory},
};

struct Winrt;
impl Winrt {
    fn new(ui: bool) -> Result<Self, String> {
        unsafe {
            RoInitialize(if ui {
                RO_INIT_SINGLETHREADED
            } else {
                RO_INIT_MULTITHREADED
            })
        }
        .map_err(|e| e.to_string())?;
        Ok(Self)
    }
}
impl Drop for Winrt {
    fn drop(&mut self) {
        unsafe { RoUninitialize() };
    }
}

pub struct PreparedShare {
    pub request: SystemRequest,
    data: DataPackage,
    cancel: Cancel,
    deadline: Instant,
    _leases: Prepared,
}

/// The explicit text-only choice does not read or write the clipboard.
/// Storage-item errors fail the complete captured selection; no silent subset is shared.
pub fn prepare_share(
    request: SystemRequest,
    roots: &[PathBuf],
    cancel: Cancel,
    paths_only: bool,
) -> Result<PreparedShare, String> {
    if request.files.len() > 64 {
        return Err("Share selection exceeds the 64-item native surface budget".into());
    }
    let _apartment = Winrt::new(false)?;
    let leases = prepare(&request, roots, &cancel)?;
    let deadline = Instant::now() + Duration::from_secs(15);
    let data = DataPackage::new().map_err(|e| e.to_string())?;
    data.SetRequestedOperation(DataPackageOperation::Copy)
        .map_err(|e| e.to_string())?;
    let properties = data.Properties().map_err(|e| e.to_string())?;
    let title = if request.files.len() == 1 {
        request.files[0]
            .path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    } else {
        format!("FilesMate · {} items", request.files.len())
    };
    properties
        .SetTitle(&HSTRING::from(title))
        .map_err(|e| e.to_string())?;
    properties
        .SetApplicationName(&HSTRING::from("FilesMate"))
        .map_err(|e| e.to_string())?;
    if paths_only {
        let mut text = Vec::new();
        for (index, path) in leases.paths.iter().enumerate() {
            if index > 0 {
                text.extend([13, 10]);
            }
            text.extend_from_slice(&path[..path.len() - 1]);
        }
        data.SetText(&HSTRING::from_wide(&text).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
    } else {
        let mut items: Vec<Option<IStorageItem>> = Vec::with_capacity(request.files.len());
        for (index, path) in leases.paths.iter().enumerate() {
            let name = HSTRING::from_wide(&path[..path.len() - 1]).map_err(|e| e.to_string())?;
            let item: IStorageItem = if leases.directories[index] {
                let operation =
                    StorageFolder::GetFolderFromPathAsync(&name).map_err(|e| e.to_string())?;
                wait_ready(
                    || operation.Status().map(|s| s.0),
                    || operation.Cancel(),
                    &cancel,
                    deadline,
                )?;
                operation
                    .GetResults()
                    .and_then(|v| v.cast())
                    .map_err(|e| e.to_string())?
            } else {
                let operation =
                    StorageFile::GetFileFromPathAsync(&name).map_err(|e| e.to_string())?;
                wait_ready(
                    || operation.Status().map(|s| s.0),
                    || operation.Cancel(),
                    &cancel,
                    deadline,
                )?;
                operation
                    .GetResults()
                    .and_then(|v| v.cast())
                    .map_err(|e| e.to_string())?
            };
            items.push(Some(item));
        }
        let items: windows_collections::IIterable<IStorageItem> = items.into();
        data.SetStorageItemsReadOnly(&items)
            .map_err(|e| e.to_string())?;
    }
    if cancel.is_cancelled() {
        return Err("Share preparation cancelled".into());
    }
    Ok(PreparedShare {
        request,
        data,
        cancel,
        deadline: Instant::now() + Duration::from_secs(30),
        _leases: leases,
    })
}
fn wait_ready(
    mut status: impl FnMut() -> windows::core::Result<i32>,
    cancel_operation: impl Fn() -> windows::core::Result<()>,
    cancel: &Cancel,
    deadline: Instant,
) -> Result<(), String> {
    loop {
        if cancel.is_cancelled() || Instant::now() >= deadline {
            let _ = cancel_operation();
            return Err("Share preparation cancelled or timed out".into());
        }
        if status().map_err(|e| e.to_string())? != 0 {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

pub struct ShareSession {
    owner: HWND,
    manager: DataTransferManager,
    interop: IDataTransferManagerInterop,
    token: i64,
    pending: Arc<Mutex<Option<PreparedShare>>>,
    _ui_only: PhantomData<Rc<()>>,
    _apartment: Winrt,
}
impl ShareSession {
    /// Called once per Browser window on its owner UI thread, never inside render().
    pub fn new(owner: isize) -> Result<Self, String> {
        let owner = HWND(owner as *mut _);
        if !unsafe { IsWindow(Some(owner)) }.as_bool()
            || unsafe { GetWindowThreadProcessId(owner, None) } != unsafe { GetCurrentThreadId() }
        {
            return Err("Share session must belong to the current UI window thread".into());
        }
        let apartment = Winrt::new(true)?;
        let interop: IDataTransferManagerInterop =
            factory::<DataTransferManager, IDataTransferManagerInterop>()
                .map_err(|e| e.to_string())?;
        let manager: DataTransferManager =
            unsafe { interop.GetForWindow(owner) }.map_err(|e| e.to_string())?;
        let pending: Arc<Mutex<Option<PreparedShare>>> = Arc::new(Mutex::new(None));
        let captured = pending.clone();
        let token = manager
            .DataRequested(&TypedEventHandler::<
                DataTransferManager,
                DataRequestedEventArgs,
            >::new(move |_, args| {
                let Some(args) = args.as_ref() else {
                    return Ok(());
                };
                let request = args.Request()?;
                let payload = captured.lock().ok().and_then(|mut p| p.take());
                match payload {
                    Some(payload)
                        if !payload.cancel.is_cancelled() && Instant::now() < payload.deadline =>
                    {
                        request.SetData(&payload.data)?;
                        // The verified path leases release after Windows accepts the data package.
                    }
                    _ => {
                        request.FailWithDisplayText(&HSTRING::from(
                            "Captured share request expired; select again.",
                        ))?;
                    }
                }
                Ok(())
            }))
            .map_err(|e| e.to_string())?;
        Ok(Self {
            owner,
            manager,
            interop,
            token,
            pending,
            _ui_only: PhantomData,
            _apartment: apartment,
        })
    }
    /// Integrator verifies the originating session/revision before calling this.
    /// Ok means share UI was submitted, never that a recipient received the file.
    pub fn show(&mut self, payload: PreparedShare) -> Result<(), String> {
        if payload.cancel.is_cancelled() || Instant::now() >= payload.deadline {
            return Err("Captured share request expired".into());
        }
        {
            let mut pending = self.pending.lock().map_err(|_| "Share state unavailable")?;
            if pending.is_some() {
                return Err("A captured share request is still pending".into());
            }
            *pending = Some(payload);
        }
        if let Err(error) = unsafe { self.interop.ShowShareUIForWindow(self.owner) } {
            self.clear_pending();
            return Err(error.to_string());
        }
        Ok(())
    }
    /// Call from the normal UI timer and on cancellation/tab close. Bounded leases
    /// must not remain held when the OS never requests the data package.
    pub fn expire_pending(&mut self) {
        if let Ok(mut pending) = self.pending.lock() {
            if pending
                .as_ref()
                .is_some_and(|p| p.cancel.is_cancelled() || Instant::now() >= p.deadline)
            {
                *pending = None;
            }
        }
    }
    pub fn clear_pending(&mut self) {
        if let Ok(mut p) = self.pending.lock() {
            *p = None;
        }
    }
}
impl Drop for ShareSession {
    fn drop(&mut self) {
        let _ = self.manager.RemoveDataRequested(self.token);
        self.clear_pending();
    }
}

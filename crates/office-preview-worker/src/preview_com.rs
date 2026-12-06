use std::os::windows::ffi::OsStrExt;

use fm_office_preview::Bounds;
use windows::{
    Win32::{
        Foundation::{E_NOTIMPL, HWND, RECT, S_FALSE},
        System::{
            Com::{
                CLSCTX_LOCAL_SERVER, CLSCTX_NO_CODE_DOWNLOAD, CoCreateInstance,
                IBindCtx, IStream, STGM_READ, STGM_SHARE_DENY_NONE,
            },
            Ole::{IObjectWithSite, IOleWindow, IOleWindow_Impl},
        },
        UI::{
            Shell::{
                IInitializeWithItem, IPreviewHandler, IPreviewHandlerFrame,
                IPreviewHandlerFrame_Impl, IShellItem, PREVIEWHANDLERFRAMEINFO,
                PropertiesSystem::{IInitializeWithFile, IInitializeWithStream},
                SHCreateItemFromParsingName, SHCreateStreamOnFileEx,
            },
            WindowsAndMessaging::MSG,
        },
    },
    core::{BOOL, Error, GUID, IUnknown, Interface, PCWSTR, implement},
};

use super::{Fault, Result, snapshot::Snapshot};

#[implement(IPreviewHandlerFrame, IOleWindow)]
struct Site {
    hwnd: HWND,
}

impl IPreviewHandlerFrame_Impl for Site_Impl {
    fn GetWindowContext(&self) -> windows::core::Result<PREVIEWHANDLERFRAMEINFO> {
        Ok(PREVIEWHANDLERFRAMEINFO::default())
    }

    fn TranslateAccelerator(&self, _: *const MSG) -> windows::core::Result<()> {
        Err(Error::from_hresult(S_FALSE))
    }
}

impl IOleWindow_Impl for Site_Impl {
    fn GetWindow(&self) -> windows::core::Result<HWND> {
        Ok(self.hwnd)
    }

    fn ContextSensitiveHelp(&self, _: BOOL) -> windows::core::Result<()> {
        Err(Error::from_hresult(E_NOTIMPL))
    }
}

pub(super) struct Preview {
    handler: IPreviewHandler,
    site: Option<IObjectWithSite>,
    input: Option<Input>,
}

struct Input {
    kind: &'static str,
    _object: Option<IUnknown>,
}

impl Preview {
    pub(super) fn open(
        class: &str,
        hwnd: HWND,
        bounds: Bounds,
        snapshot: &Snapshot,
    ) -> Result<Self> {
        let class = GUID::try_from(class).map_err(|_| Fault::invalid("provider_guid"))?;
        let handler: IPreviewHandler = unsafe {
            CoCreateInstance(
                &class,
                None::<&IUnknown>,
                CLSCTX_LOCAL_SERVER | CLSCTX_NO_CODE_DOWNLOAD,
            )
        }
        .map_err(|error| Fault::com("provider_open", error))?;
        let mut preview = Self {
            handler,
            site: None,
            input: None,
        };
        if let Ok(provider_site) = preview.handler.cast::<IObjectWithSite>() {
            let frame: IPreviewHandlerFrame = Site { hwnd }.into();
            unsafe { provider_site.SetSite(&frame) }
                .map_err(|error| Fault::com("provider_site", error))?;
            preview.site = Some(provider_site);
        }
        preview.input = Some(preview.initialize(snapshot)?);
        unsafe { preview.handler.SetWindow(hwnd, &client_area(bounds)) }
            .map_err(|error| Fault::com("provider_window", error))?;
        unsafe { preview.handler.DoPreview() }
            .map_err(|error| Fault::com("provider_draw", error))?;
        Ok(preview)
    }

    fn initialize(&self, snapshot: &Snapshot) -> Result<Input> {
        let path = snapshot
            .path
            .as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>();
        let path = PCWSTR(path.as_ptr());
        let mut last_error = Fault::invalid("provider_initializer");
        if let Ok(initializer) = self.handler.cast::<IInitializeWithStream>() {
            let result = unsafe {
                SHCreateStreamOnFileEx(
                    path,
                    (STGM_READ | STGM_SHARE_DENY_NONE).0,
                    0,
                    false,
                    None::<&IStream>,
                )
                .and_then(|stream| {
                    initializer.Initialize(&stream, STGM_READ.0)?;
                    Ok(stream)
                })
            };
            match result {
                Ok(stream) => {
                    return Ok(Input {
                        kind: "stream",
                        _object: Some(stream.into()),
                    });
                }
                Err(error) => last_error = Fault::com("provider_stream", error),
            }
        }
        if let Ok(initializer) = self.handler.cast::<IInitializeWithItem>() {
            let result = unsafe {
                SHCreateItemFromParsingName::<_, _, IShellItem>(path, None::<&IBindCtx>).and_then(
                    |item| {
                        initializer.Initialize(&item, STGM_READ.0)?;
                        Ok(item)
                    },
                )
            };
            match result {
                Ok(item) => {
                    return Ok(Input {
                        kind: "item",
                        _object: Some(item.into()),
                    });
                }
                Err(error) => last_error = Fault::com("provider_item", error),
            }
        }
        if let Ok(initializer) = self.handler.cast::<IInitializeWithFile>() {
            unsafe { initializer.Initialize(path, STGM_READ.0) }
                .map_err(|error| Fault::com("provider_file", error))?;
            return Ok(Input {
                kind: "file",
                _object: None,
            });
        }
        Err(last_error)
    }

    pub(super) fn initializer(&self) -> &'static str {
        self.input.as_ref().map_or("", |input| input.kind)
    }

    pub(super) fn resize(&self, bounds: Bounds) -> Result<()> {
        unsafe { self.handler.SetRect(&client_area(bounds)) }
            .map_err(|error| Fault::com("provider_resize", error))
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        unsafe {
            let _ = self.handler.Unload();
            if let Some(site) = &self.site {
                let _ = site.SetSite(None::<&IUnknown>);
            }
        }
    }
}

fn client_area(bounds: Bounds) -> RECT {
    RECT {
        left: 0,
        top: 0,
        right: bounds.width,
        bottom: bounds.height,
    }
}

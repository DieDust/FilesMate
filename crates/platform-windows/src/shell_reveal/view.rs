//! Minimal Shell view for an external reveal. Only the identity, window and
//! selection methods are meaningful. This object has no navigation, execution,
//! automation or write capabilities.
#![allow(non_snake_case, unused_variables)]

use super::{Picks, Pidl};
use std::sync::Arc;
use windows::Win32::{
    Foundation::{
        E_NOINTERFACE, E_NOTIMPL, E_POINTER, HWND, LPARAM, POINT, RECT, SHANDLE_PTR, VARIANT_BOOL,
        VARIANT_FALSE, VARIANT_TRUE,
    },
    System::{
        Com::{
            DISPATCH_FLAGS, DISPPARAMS, EXCEPINFO, IDispatch, IDispatch_Impl, IServiceProvider,
            IServiceProvider_Impl, ITypeInfo,
        },
        Ole::IOleWindow_Impl,
        Variant::VARIANT,
    },
    UI::{
        Controls::LPFNSVADDPROPSHEETPAGE,
        Shell::{
            _SVGIO, Common::ITEMIDLIST, FOLDERSETTINGS, IFolderView, IFolderView_Impl, ILCombine,
            IShellBrowser, IShellView, IShellView_Impl, IWebBrowser_Impl, IWebBrowserApp,
            IWebBrowserApp_Impl, SVSI_ENSUREVISIBLE, SVSI_FOCUSED, SVSI_SELECT,
        },
        WindowsAndMessaging::MSG,
    },
};
use windows::core::{
    BOOL, BSTR, GUID, HRESULT, IUnknown, IUnknownImpl, Interface, PCWSTR, Ref, Result, implement,
};

#[implement(IWebBrowserApp, IServiceProvider, IShellView, IFolderView)]
pub(super) struct FolderView {
    pub hwnd: HWND,
    pub root: Pidl,
    pub picks: Arc<Picks>,
}

impl FolderView_Impl {
    // Both callers ask for a view on this same STA object. Do not pass
    // arbitrary service requests through to the desktop.
    fn view_interface(&self, iid: *const GUID, out: *mut *mut core::ffi::c_void) -> Result<()> {
        if out.is_null() {
            return Err(E_POINTER.into());
        }
        // SAFETY: COM supplies a writable out pointer and a GUID for this call.
        unsafe {
            out.write(std::ptr::null_mut());
            if iid.is_null() {
                return Err(E_POINTER.into());
            }
            if *iid != IShellView::IID
                && *iid != IFolderView::IID
                && *iid != IUnknown::IID
                && *iid != IServiceProvider::IID
            {
                return Err(E_NOINTERFACE.into());
            }
            let identity: IUnknown = self.to_interface();
            identity.query(iid, out).ok()
        }
    }

    fn picked(&self, child: *const ITEMIDLIST, flags: u32) -> Result<()> {
        let relevant = SVSI_SELECT.0 | SVSI_FOCUSED.0 | SVSI_ENSUREVISIBLE.0;
        if child.is_null() || flags & (relevant as u32) == 0 {
            return Ok(());
        }
        // SAFETY: child is borrowed for the call. The combined list belongs
        // to us. Only a filesystem path leaves this apartment.
        let absolute = Pidl(unsafe { ILCombine(Some(self.root.0), Some(child)) });
        if let Some(path) = absolute.path() {
            self.picks.add(path);
        }
        Ok(())
    }
}

impl IWebBrowserApp_Impl for FolderView_Impl {
    fn Quit(&self) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn ClientToWindow(&self, pcx: *mut i32, pcy: *mut i32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn PutProperty(&self, property: &BSTR, vtvalue: &VARIANT) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetProperty(&self, property: &BSTR) -> Result<VARIANT> {
        Err(E_NOTIMPL.into())
    }
    fn Name(&self) -> Result<BSTR> {
        Ok(BSTR::from("FilesMate"))
    }
    fn HWND(&self) -> Result<SHANDLE_PTR> {
        Ok(SHANDLE_PTR(self.hwnd.0 as isize))
    }
    fn FullName(&self) -> Result<BSTR> {
        Err(E_NOTIMPL.into())
    }
    fn Path(&self) -> Result<BSTR> {
        Err(E_NOTIMPL.into())
    }
    fn Visible(&self) -> Result<VARIANT_BOOL> {
        Ok(VARIANT_FALSE)
    }
    fn SetVisible(&self, value: VARIANT_BOOL) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn StatusBar(&self) -> Result<VARIANT_BOOL> {
        Err(E_NOTIMPL.into())
    }
    fn SetStatusBar(&self, value: VARIANT_BOOL) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn StatusText(&self) -> Result<BSTR> {
        Err(E_NOTIMPL.into())
    }
    fn SetStatusText(&self, statustext: &BSTR) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn ToolBar(&self) -> Result<i32> {
        Err(E_NOTIMPL.into())
    }
    fn SetToolBar(&self, value: i32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn MenuBar(&self) -> Result<VARIANT_BOOL> {
        Err(E_NOTIMPL.into())
    }
    fn SetMenuBar(&self, value: VARIANT_BOOL) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn FullScreen(&self) -> Result<VARIANT_BOOL> {
        Err(E_NOTIMPL.into())
    }
    fn SetFullScreen(&self, bfullscreen: VARIANT_BOOL) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
}

impl IWebBrowser_Impl for FolderView_Impl {
    fn GoBack(&self) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GoForward(&self) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GoHome(&self) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GoSearch(&self) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn Navigate(
        &self,
        url: &BSTR,
        flags: *const VARIANT,
        targetframename: *const VARIANT,
        postdata: *const VARIANT,
        headers: *const VARIANT,
    ) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn Refresh(&self) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn Refresh2(&self, level: *const VARIANT) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn Stop(&self) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn Application(&self) -> Result<IDispatch> {
        self.to_interface::<IWebBrowserApp>().cast()
    }
    fn Parent(&self) -> Result<IDispatch> {
        self.to_interface::<IWebBrowserApp>().cast()
    }
    fn Container(&self) -> Result<IDispatch> {
        Err(E_NOTIMPL.into())
    }
    fn Document(&self) -> Result<IDispatch> {
        self.to_interface::<IWebBrowserApp>().cast()
    }
    fn TopLevelContainer(&self) -> Result<VARIANT_BOOL> {
        Ok(VARIANT_TRUE)
    }
    fn Type(&self) -> Result<BSTR> {
        Err(E_NOTIMPL.into())
    }
    fn Left(&self) -> Result<i32> {
        Err(E_NOTIMPL.into())
    }
    fn SetLeft(&self, left: i32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn Top(&self) -> Result<i32> {
        Err(E_NOTIMPL.into())
    }
    fn SetTop(&self, top: i32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn Width(&self) -> Result<i32> {
        Err(E_NOTIMPL.into())
    }
    fn SetWidth(&self, width: i32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn Height(&self) -> Result<i32> {
        Err(E_NOTIMPL.into())
    }
    fn SetHeight(&self, height: i32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn LocationName(&self) -> Result<BSTR> {
        Ok(BSTR::from("FilesMate"))
    }
    fn LocationURL(&self) -> Result<BSTR> {
        Err(E_NOTIMPL.into())
    }
    fn Busy(&self) -> Result<VARIANT_BOOL> {
        Ok(VARIANT_FALSE)
    }
}

impl IShellView_Impl for FolderView_Impl {
    fn TranslateAccelerator(&self, pmsg: *const MSG) -> HRESULT {
        E_NOTIMPL
    }
    fn EnableModeless(&self, fenable: BOOL) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn UIActivate(&self, ustate: u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn Refresh(&self) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn CreateViewWindow(
        &self,
        psvprevious: Ref<'_, IShellView>,
        pfs: *const FOLDERSETTINGS,
        psb: Ref<'_, IShellBrowser>,
        prcview: *const RECT,
    ) -> Result<HWND> {
        Err(E_NOTIMPL.into())
    }
    fn DestroyViewWindow(&self) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetCurrentInfo(&self) -> Result<FOLDERSETTINGS> {
        Err(E_NOTIMPL.into())
    }
    fn AddPropertySheetPages(
        &self,
        dwreserved: u32,
        pfn: LPFNSVADDPROPSHEETPAGE,
        lparam: LPARAM,
    ) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn SaveViewState(&self) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn SelectItem(&self, pidlitem: *const ITEMIDLIST, uflags: u32) -> Result<()> {
        self.picked(pidlitem, uflags)
    }
    fn GetItemObject(
        &self,
        uitem: &_SVGIO,
        riid: *const GUID,
        ppv: *mut *mut core::ffi::c_void,
    ) -> Result<()> {
        self.view_interface(riid, ppv)
    }
}

impl IFolderView_Impl for FolderView_Impl {
    fn GetCurrentViewMode(&self) -> Result<u32> {
        Ok(1)
    }
    fn SetCurrentViewMode(&self, viewmode: u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetFolder(&self, riid: *const GUID, ppv: *mut *mut core::ffi::c_void) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn Item(&self, iitemindex: i32) -> Result<*mut ITEMIDLIST> {
        Err(E_NOTIMPL.into())
    }
    fn ItemCount(&self, uflags: &_SVGIO) -> Result<i32> {
        Err(E_NOTIMPL.into())
    }
    fn Items(
        &self,
        uflags: &_SVGIO,
        riid: *const GUID,
        ppv: *mut *mut core::ffi::c_void,
    ) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetSelectionMarkedItem(&self) -> Result<i32> {
        Err(E_NOTIMPL.into())
    }
    fn GetFocusedItem(&self) -> Result<i32> {
        Err(E_NOTIMPL.into())
    }
    fn GetItemPosition(&self, pidl: *const ITEMIDLIST) -> Result<POINT> {
        Err(E_NOTIMPL.into())
    }
    fn GetSpacing(&self, ppt: *mut POINT) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetDefaultSpacing(&self) -> Result<POINT> {
        Err(E_NOTIMPL.into())
    }
    fn GetAutoArrange(&self) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn SelectItem(&self, iitem: i32, dwflags: u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn SelectAndPositionItems(
        &self,
        cidl: u32,
        apidl: *const *const ITEMIDLIST,
        apt: *const POINT,
        dwflags: u32,
    ) -> Result<()> {
        if cidl == 0 {
            return Ok(());
        }
        if apidl.is_null() {
            return Err(E_POINTER.into());
        }
        if cidl as usize > super::MAX_ITEMS {
            self.picks.reject();
            return Ok(());
        }
        // SAFETY: COM marshals cidl pointers for this method. The count is bounded.
        for &child in unsafe { std::slice::from_raw_parts(apidl, cidl as usize) } {
            self.picked(child, dwflags)?;
        }
        Ok(())
    }
}

impl IDispatch_Impl for FolderView_Impl {
    fn GetTypeInfoCount(&self) -> Result<u32> {
        Ok(0)
    }
    fn GetTypeInfo(&self, itinfo: u32, lcid: u32) -> Result<ITypeInfo> {
        Err(E_NOTIMPL.into())
    }
    fn GetIDsOfNames(
        &self,
        riid: *const GUID,
        rgsznames: *const PCWSTR,
        cnames: u32,
        lcid: u32,
        rgdispid: *mut i32,
    ) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn Invoke(
        &self,
        dispidmember: i32,
        riid: *const GUID,
        lcid: u32,
        wflags: DISPATCH_FLAGS,
        pdispparams: *const DISPPARAMS,
        pvarresult: *mut VARIANT,
        pexcepinfo: *mut EXCEPINFO,
        puargerr: *mut u32,
    ) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
}

impl IServiceProvider_Impl for FolderView_Impl {
    fn QueryService(
        &self,
        guidservice: *const GUID,
        riid: *const GUID,
        ppvobject: *mut *mut core::ffi::c_void,
    ) -> Result<()> {
        self.view_interface(riid, ppvobject)
    }
}

impl IOleWindow_Impl for FolderView_Impl {
    fn GetWindow(&self) -> Result<HWND> {
        Ok(self.hwnd)
    }
    fn ContextSensitiveHelp(&self, fentermode: BOOL) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
}

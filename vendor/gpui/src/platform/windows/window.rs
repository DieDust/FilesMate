// Modified by the FilesMate contributors.

#![deny(unsafe_op_in_unsafe_fn)]

use std::{
    cell::{Cell,RefCell},
    num::NonZeroIsize,
    path::PathBuf,
    rc::{Rc, Weak},
    str::FromStr,
    sync::{Arc, Once},
    time::{Duration, Instant},
};

use ::util::ResultExt;
use anyhow::{Context as _, Result};
use crate::MainThreadRunnable as Runnable;
use futures::channel::oneshot::{self, Receiver};
use raw_window_handle as rwh;
use smallvec::SmallVec;
use windows::{
    Win32::{
        Foundation::*,
        Graphics::{
            Dwm::{DWMNCRP_DISABLED, DWMWA_CLOAK, DWMWA_NCRENDERING_POLICY, DwmFlush, DwmSetWindowAttribute},
            Gdi::*,
        },
        System::{Com::*, LibraryLoader::*, Ole::*, SystemServices::*},
        UI::{Controls::*, HiDpi::*, Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
    },
    core::*,
};

use crate::*;
#[path="drop_policy.rs"] mod drop_policy;
#[path="drop_payload.rs"] mod drop_payload;
#[path="inbound_move.rs"] mod inbound_move;

pub(crate) struct WindowsWindow(pub Rc<WindowsWindowInner>, Arc<VSyncRequests>);

pub struct WindowsWindowState {
    pub origin: Point<Pixels>,
    pub logical_size: Size<Pixels>,
    pub min_size: Option<Size<Pixels>>,
    pub fullscreen_restore_bounds: Bounds<Pixels>,
    pub border_offset: WindowBorderOffset,
    pub appearance: WindowAppearance,
    pub scale_factor: f32,
    pub restore_from_minimized: Option<Box<dyn FnMut(RequestFrameOptions)>>,

    pub callbacks: Callbacks,
    pub input_handler: Option<PlatformInputHandler>,
    pub ime_caret: Option<(i32, i32, i32)>,
    pub(crate) ime_composing: bool,
    ime_topmost_requested: Option<bool>,
    pub pending_surrogate: Option<u16>,
    pub last_reported_modifiers: Option<Modifiers>,
    pub last_reported_capslock: Option<Capslock>,
    pub system_key_handled: bool,
    pub hovered: bool,
    async_external_moves: bool,

    pub renderer: DirectXRenderer,

    pub click_state: ClickState,
    pub current_cursor: Option<HCURSOR>,
    pub nc_button_pressed: Option<u32>,

    pub display: WindowsDisplay,
    fullscreen: Option<StyleAndBounds>,
    initial_placement: Option<WindowOpenStatus>,
    hwnd: HWND,
}

pub(crate) struct WindowsWindowInner {
    hwnd: HWND,
    pub(super) this: Weak<Self>,
    pub(super) content_paint_queued: Cell<bool>,
    startup_cloaked: Cell<bool>,
    drop_target_helper: IDropTargetHelper,
    pub(crate) state: RefCell<WindowsWindowState>,
    pub(crate) system_settings: RefCell<WindowsSystemSettings>,
    pub(crate) handle: AnyWindowHandle,
    pub(crate) hide_title_bar: bool,
    pub(crate) is_popup: bool,
    pub(super) clip_composition_corners: bool,
    pub(crate) is_movable: bool,
    pub(crate) executor: ForegroundExecutor,
    pub(crate) windows_version: WindowsVersion,
    pub(crate) validation_number: usize,
    pub(crate) main_receiver: flume::Receiver<Runnable>,
    pub(crate) platform_window_handle: HWND,
    // Release helpers, renderer, and queued foreground tasks before OLE.
    ole_apartment: Rc<OleApartment>,
}

impl WindowsWindowState {
    fn new(
        hwnd: HWND,
        directx_devices: &DirectXDevices,
        window_params: &CREATESTRUCTW,
        current_cursor: Option<HCURSOR>,
        display: WindowsDisplay,
        min_size: Option<Size<Pixels>>,
        appearance: WindowAppearance,
        disable_direct_composition: bool,
        clip_composition_corners: bool,
    ) -> Result<Self> {
        let scale_factor = {
            let monitor_dpi = unsafe { GetDpiForWindow(hwnd) } as f32;
            monitor_dpi / USER_DEFAULT_SCREEN_DPI as f32
        };
        let origin = logical_point(window_params.x as f32, window_params.y as f32, scale_factor);
        let logical_size = {
            let physical_size = size(
                DevicePixels(window_params.cx),
                DevicePixels(window_params.cy),
            );
            physical_size.to_pixels(scale_factor)
        };
        let fullscreen_restore_bounds = Bounds {
            origin,
            size: logical_size,
        };
        let border_offset = WindowBorderOffset::default();
        let restore_from_minimized = None;
        let renderer = DirectXRenderer::new(hwnd, directx_devices, disable_direct_composition, clip_composition_corners)
            .context("Creating DirectX renderer")?;
        let callbacks = Callbacks::default();
        let input_handler = None;
        let pending_surrogate = None;
        let last_reported_modifiers = None;
        let last_reported_capslock = None;
        let system_key_handled = false;
        let hovered = false;
        let click_state = ClickState::new();
        let nc_button_pressed = None;
        let fullscreen = None;
        let initial_placement = None;

        Ok(Self {
            origin,
            logical_size,
            fullscreen_restore_bounds,
            border_offset,
            appearance,
            scale_factor,
            restore_from_minimized,
            min_size,
            callbacks,
            input_handler,
            ime_caret: None,
            ime_composing: false,
            ime_topmost_requested: None,
            pending_surrogate,
            last_reported_modifiers,
            last_reported_capslock,
            system_key_handled,
            hovered,
            async_external_moves: false,
            renderer,
            click_state,
            current_cursor,
            nc_button_pressed,
            display,
            fullscreen,
            initial_placement,
            hwnd,
        })
    }

    #[inline]
    pub(crate) fn is_fullscreen(&self) -> bool {
        self.fullscreen.is_some()
    }

    pub(crate) fn is_maximized(&self) -> bool {
        !self.is_fullscreen() && unsafe { IsZoomed(self.hwnd) }.as_bool()
    }

    fn bounds(&self) -> Bounds<Pixels> {
        Bounds {
            origin: self.origin,
            size: self.logical_size,
        }
    }

    // Calculate the bounds used for saving and whether the window is maximized.
    fn calculate_window_bounds(&self) -> (Bounds<Pixels>, bool) {
        let placement = unsafe {
            let mut placement = WINDOWPLACEMENT {
                length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
                ..Default::default()
            };
            GetWindowPlacement(self.hwnd, &mut placement)
                .context("failed to get window placement")
                .log_err();
            placement
        };
        (
            calculate_client_rect(
                placement.rcNormalPosition,
                self.border_offset,
                self.scale_factor,
            ),
            placement.showCmd == SW_SHOWMAXIMIZED.0 as u32,
        )
    }

    fn window_bounds(&self) -> WindowBounds {
        let (bounds, maximized) = self.calculate_window_bounds();

        if self.is_fullscreen() {
            WindowBounds::Fullscreen(self.fullscreen_restore_bounds)
        } else if maximized {
            WindowBounds::Maximized(bounds)
        } else {
            WindowBounds::Windowed(bounds)
        }
    }

    /// get the logical size of the app's drawable area.
    ///
    /// Currently, GPUI uses the logical size of the app to handle mouse interactions (such as
    /// whether the mouse collides with other elements of GPUI).
    fn content_size(&self) -> Size<Pixels> {
        self.logical_size
    }
}

impl WindowsWindowInner {
    pub(crate) fn apply_ime_sensitive_topmost(&self) {
        let state = self.state.borrow();
        let Some(requested) = state.ime_topmost_requested else {
            return;
        };
        let composing = state.ime_composing;
        drop(state);

        let hwnd = self.hwnd;
        let topmost = requested && !composing && unsafe { GetForegroundWindow() } == hwnd;
        let was_topmost = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32 & WS_EX_TOPMOST.0 != 0;
        if topmost != was_topmost {
            let order = if topmost { HWND_TOPMOST } else { HWND_NOTOPMOST };
            unsafe {
                SetWindowPos(hwnd, Some(order), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE)
            }
            .log_err();
        }
    }

    pub(crate) fn clear_ime_caret(&self) {
        self.state.borrow_mut().ime_caret = None;
        // A GUI thread shares one caret. Never destroy another window's caret.
        unsafe {
            let mut info = GUITHREADINFO {
                cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
                ..Default::default()
            };
            let thread = GetWindowThreadProcessId(self.hwnd, None);
            if GetGUIThreadInfo(thread, &mut info).is_ok() && info.hwndCaret == self.hwnd {
                DestroyCaret().log_err();
            }
        }
    }

    fn new(context: &mut WindowCreateContext, hwnd: HWND, cs: &CREATESTRUCTW) -> Result<Rc<Self>> {
        let state = RefCell::new(WindowsWindowState::new(
            hwnd,
            &context.directx_devices,
            cs,
            context.current_cursor,
            context.display,
            context.min_size,
            context.appearance,
            context.disable_direct_composition,
            context.clip_composition_corners,
        )?);

        Ok(Rc::new_cyclic(|this| Self {
            hwnd,
            this: this.clone(),
            content_paint_queued: Cell::new(false),
            startup_cloaked: Cell::new(false),
            drop_target_helper: context.drop_target_helper.clone(),
            state,
            handle: context.handle,
            hide_title_bar: context.hide_title_bar,
            is_popup: context.is_popup,
            clip_composition_corners: context.clip_composition_corners,
            is_movable: context.is_movable,
            executor: context.executor.clone(),
            windows_version: context.windows_version,
            validation_number: context.validation_number,
            main_receiver: context.main_receiver.clone(),
            platform_window_handle: context.platform_window_handle,
            system_settings: RefCell::new(WindowsSystemSettings::new(context.display)),
            ole_apartment: context.ole_apartment.clone(),
        }))
    }

    fn toggle_fullscreen(&self) {
        let Some(this) = self.this.upgrade() else {
            log::error!("Unable to toggle fullscreen: window has been dropped");
            return;
        };
        self.executor
            .spawn(async move {
                let mut lock = this.state.borrow_mut();
                let StyleAndBounds {
                    style,
                    x,
                    y,
                    cx,
                    cy,
                } = if let Some(state) = lock.fullscreen.take() {
                    state
                } else {
                    let (window_bounds, _) = lock.calculate_window_bounds();
                    lock.fullscreen_restore_bounds = window_bounds;
                    let style = WINDOW_STYLE(unsafe { get_window_long(this.hwnd, GWL_STYLE) } as _);
                    let mut rc = RECT::default();
                    unsafe { GetWindowRect(this.hwnd, &mut rc) }
                        .context("failed to get window rect")
                        .log_err();
                    let _ = lock.fullscreen.insert(StyleAndBounds {
                        style,
                        x: rc.left,
                        y: rc.top,
                        cx: rc.right - rc.left,
                        cy: rc.bottom - rc.top,
                    });
                    let style = style
                        & !(WS_THICKFRAME
                            | WS_SYSMENU
                            | WS_MAXIMIZEBOX
                            | WS_MINIMIZEBOX
                            | WS_CAPTION);
                    let physical_bounds = lock.display.physical_bounds();
                    StyleAndBounds {
                        style,
                        x: physical_bounds.left().0,
                        y: physical_bounds.top().0,
                        cx: physical_bounds.size.width.0,
                        cy: physical_bounds.size.height.0,
                    }
                };
                drop(lock);
                unsafe { set_window_long(this.hwnd, GWL_STYLE, style.0 as isize) };
                unsafe {
                    SetWindowPos(
                        this.hwnd,
                        None,
                        x,
                        y,
                        cx,
                        cy,
                        SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_NOZORDER,
                    )
                }
                .log_err();
            })
            .detach();
    }

    fn set_window_placement(&self) -> Result<()> {
        let Some(open_status) = self.state.borrow_mut().initial_placement.take() else {
            return Ok(());
        };
        // Native show-without-activation may already have made this window visible.
        // Its current placement (including a user's later move) is authoritative;
        // activating it must not replay the hidden window's old startup coordinates.
        if unsafe { IsWindowVisible(self.hwnd).as_bool() } {
            return Ok(());
        }
        match open_status.state {
            WindowOpenState::Maximized => unsafe {
                SetWindowPlacement(self.hwnd, &open_status.placement)
                    .context("failed to set window placement")?;
                ShowWindowAsync(self.hwnd, SW_MAXIMIZE).ok()?;
            },
            WindowOpenState::Fullscreen => {
                unsafe {
                    SetWindowPlacement(self.hwnd, &open_status.placement)
                        .context("failed to set window placement")?
                };
                self.toggle_fullscreen();
            }
            WindowOpenState::Windowed => unsafe {
                SetWindowPlacement(self.hwnd, &open_status.placement)
                    .context("failed to set window placement")?;
            },
        }
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct Callbacks {
    pub(crate) request_frame: Option<Box<dyn FnMut(RequestFrameOptions)>>,
    pub(crate) input: Option<Box<dyn FnMut(crate::PlatformInput) -> DispatchEventResult>>,
    pub(crate) active_status_change: Option<Box<dyn FnMut(bool)>>,
    pub(crate) hovered_status_change: Option<Box<dyn FnMut(bool)>>,
    pub(crate) resize: Option<Box<dyn FnMut(Size<Pixels>, f32)>>,
    pub(crate) moved: Option<Box<dyn FnMut()>>,
    pub(crate) should_close: Option<Box<dyn FnMut() -> bool>>,
    pub(crate) close: Option<Box<dyn FnOnce()>>,
    pub(crate) hit_test_window_control: Option<Box<dyn FnMut() -> Option<WindowControlArea>>>,
    pub(crate) appearance_changed: Option<Box<dyn FnMut()>>,
}

struct WindowCreateContext {
    inner: Option<Result<Rc<WindowsWindowInner>>>,
    handle: AnyWindowHandle,
    hide_title_bar: bool,
    is_popup: bool,
    display: WindowsDisplay,
    is_movable: bool,
    min_size: Option<Size<Pixels>>,
    executor: ForegroundExecutor,
    current_cursor: Option<HCURSOR>,
    windows_version: WindowsVersion,
    drop_target_helper: IDropTargetHelper,
    validation_number: usize,
    main_receiver: flume::Receiver<Runnable>,
    platform_window_handle: HWND,
    appearance: WindowAppearance,
    disable_direct_composition: bool,
    clip_composition_corners: bool,
    directx_devices: DirectXDevices,
    ole_apartment: Rc<OleApartment>,
}

impl WindowsWindow {
    pub(crate) fn new(
        handle: AnyWindowHandle,
        params: WindowParams,
        creation_info: WindowCreationInfo,
        frame_requests: Arc<VSyncRequests>,
    ) -> Result<Self> {
        // Locals unwind in reverse declaration order, so take the guard first.
        let ole_apartment = creation_info.ole_apartment;
        let WindowCreationInfo {
            icon,
            executor,
            current_cursor,
            windows_version,
            drop_target_helper,
            validation_number,
            main_receiver,
            platform_window_handle,
            disable_direct_composition,
            directx_devices,
            ole_apartment: _,
        } = creation_info;
        // GDI/Qt children need a redirected surface to paint into.
        let disable_direct_composition = disable_direct_composition || params.host_native_children;
        let clip_composition_corners = params.clip_composition_corners && !disable_direct_composition;
        register_window_class(icon);
        let hide_title_bar = params
            .titlebar
            .as_ref()
            .map(|titlebar| titlebar.appears_transparent)
            .unwrap_or(true);
        let window_name = HSTRING::from(
            params
                .titlebar
                .as_ref()
                .and_then(|titlebar| titlebar.title.as_ref())
                .map(|title| title.as_ref())
                .unwrap_or(""),
        );

        let (mut dwexstyle, mut dwstyle) = if params.kind == WindowKind::PopUp {
            (WS_EX_TOOLWINDOW, WS_POPUP)
        } else {
            let mut dwstyle = WS_SYSMENU;

            if params.is_resizable {
                dwstyle |= WS_THICKFRAME | WS_MAXIMIZEBOX;
            }

            if params.is_minimizable {
                dwstyle |= WS_MINIMIZEBOX;
            }

            (WS_EX_APPWINDOW, dwstyle)
        };
        if params.host_native_children { dwstyle |= WS_CLIPCHILDREN; }
        if !disable_direct_composition {
            dwexstyle |= WS_EX_NOREDIRECTIONBITMAP;
        }

        let hinstance = get_module_handle();
        let display = if let Some(display_id) = params.display_id {
            // if we obtain a display_id, then this ID must be valid.
            WindowsDisplay::new(display_id).unwrap()
        } else {
            WindowsDisplay::primary_monitor().unwrap()
        };
        let appearance = system_appearance().unwrap_or_default();
        let mut context = WindowCreateContext {
            inner: None,
            handle,
            hide_title_bar,
            is_popup: params.kind == WindowKind::PopUp,
            display,
            is_movable: params.is_movable,
            min_size: params.window_min_size,
            executor,
            current_cursor,
            windows_version,
            drop_target_helper,
            validation_number,
            main_receiver,
            platform_window_handle,
            appearance,
            disable_direct_composition,
            clip_composition_corners,
            directx_devices,
            ole_apartment,
        };
        let creation_result = unsafe {
            CreateWindowExW(
                dwexstyle,
                WINDOW_CLASS_NAME,
                &window_name,
                dwstyle,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                None,
                None,
                Some(hinstance.into()),
                Some(&context as *const _ as *const _),
            )
        };

        // Failure to create a `WindowsWindowState` can cause window creation to fail,
        // so check the inner result first.
        let this = context.inner.take().unwrap()?;
        let hwnd = creation_result?;
        update_application_icons(hwnd);

        register_drag_drop(&this)?;
        configure_dwm_dark_mode(hwnd, appearance);
        if clip_composition_corners {
            // The composed client is the entire visible frame. The system's
            // square caption strip and shadow would otherwise show through it.
            unsafe {
                DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_NCRENDERING_POLICY,
                    std::ptr::from_ref(&DWMNCRP_DISABLED).cast(),
                    std::mem::size_of_val(&DWMNCRP_DISABLED) as u32,
                ).log_err();
            }
        }
        this.state.borrow_mut().border_offset.update(hwnd)?;
        let placement = retrieve_window_placement(
            hwnd,
            display,
            params.bounds,
            this.state.borrow().scale_factor,
            this.state.borrow().border_offset,
        )?;
        if params.show {
            unsafe { SetWindowPlacement(hwnd, &placement)? };
        } else {
            // Apply geometry while hidden so accessibility can attach before show.
            let mut hidden_placement = placement;
            hidden_placement.showCmd = SW_HIDE.0 as u32;
            unsafe { SetWindowPlacement(hwnd, &hidden_placement)? };
            this.state.borrow_mut().initial_placement = Some(WindowOpenStatus {
                placement,
                state: WindowOpenState::Windowed,
            });
        }

        Ok(Self(this, frame_requests))
    }
}

impl rwh::HasWindowHandle for WindowsWindow {
    fn window_handle(&self) -> std::result::Result<rwh::WindowHandle<'_>, rwh::HandleError> {
        let raw = rwh::Win32WindowHandle::new(unsafe {
            NonZeroIsize::new_unchecked(self.0.hwnd.0 as isize)
        })
        .into();
        Ok(unsafe { rwh::WindowHandle::borrow_raw(raw) })
    }
}

// todo(windows)
impl rwh::HasDisplayHandle for WindowsWindow {
    fn display_handle(&self) -> std::result::Result<rwh::DisplayHandle<'_>, rwh::HandleError> {
        unimplemented!()
    }
}

impl Drop for WindowsWindow {
    fn drop(&mut self) {
        // clone this `Rc` to prevent early release of the pointer
        let this = self.0.clone();
        self.0
            .executor
            .spawn(async move {
                let handle = this.hwnd;
                unsafe {
                    RevokeDragDrop(handle).log_err();
                    DestroyWindow(handle).log_err();
                }
            })
            .detach();
    }
}

impl PlatformWindow for WindowsWindow {
    fn bounds(&self) -> Bounds<Pixels> {
        self.0.state.borrow().bounds()
    }

    fn is_maximized(&self) -> bool {
        self.0.state.borrow().is_maximized()
    }

    fn window_bounds(&self) -> WindowBounds {
        self.0.state.borrow().window_bounds()
    }

    /// get the logical size of the app's drawable area.
    ///
    /// Currently, GPUI uses the logical size of the app to handle mouse interactions (such as
    /// whether the mouse collides with other elements of GPUI).
    fn content_size(&self) -> Size<Pixels> {
        self.0.state.borrow().content_size()
    }

    fn resize(&mut self, size: Size<Pixels>) {
        let hwnd = self.0.hwnd;
        let bounds =
            crate::bounds(self.bounds().origin, size).to_device_pixels(self.scale_factor());
        let rect = calculate_window_rect(bounds, self.0.state.borrow().border_offset);

        self.0
            .executor
            .spawn(async move {
                unsafe {
                    SetWindowPos(
                        hwnd,
                        None,
                        bounds.origin.x.0,
                        bounds.origin.y.0,
                        rect.right - rect.left,
                        rect.bottom - rect.top,
                        SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
                    )
                    .context("unable to set window content size")
                    .log_err();
                }
            })
            .detach();
    }

    fn scale_factor(&self) -> f32 {
        self.0.state.borrow().scale_factor
    }

    fn appearance(&self) -> WindowAppearance {
        self.0.state.borrow().appearance
    }

    fn display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        Some(Rc::new(self.0.state.borrow().display))
    }

    fn mouse_position(&self) -> Point<Pixels> {
        let scale_factor = self.scale_factor();
        let point = unsafe {
            let mut point: POINT = std::mem::zeroed();
            GetCursorPos(&mut point)
                .context("unable to get cursor position")
                .log_err();
            ScreenToClient(self.0.hwnd, &mut point).ok().log_err();
            point
        };
        logical_point(point.x as f32, point.y as f32, scale_factor)
    }

    fn modifiers(&self) -> Modifiers {
        current_modifiers()
    }

    fn capslock(&self) -> Capslock {
        current_capslock()
    }

    fn set_input_handler(&mut self, input_handler: PlatformInputHandler) {
        self.0.state.borrow_mut().input_handler = Some(input_handler);
    }

    fn take_input_handler(&mut self) -> Option<PlatformInputHandler> {
        self.0.state.borrow_mut().input_handler.take()
    }

    fn prompt(
        &self,
        level: PromptLevel,
        msg: &str,
        detail: Option<&str>,
        answers: &[PromptButton],
    ) -> Option<Receiver<usize>> {
        let (done_tx, done_rx) = oneshot::channel();
        let msg = msg.to_string();
        let detail_string = detail.map(|detail| detail.to_string());
        let handle = self.0.hwnd;
        let answers = answers.to_vec();
        self.0
            .executor
            .spawn(async move {
                unsafe {
                    let mut config = TASKDIALOGCONFIG::default();
                    config.cbSize = std::mem::size_of::<TASKDIALOGCONFIG>() as _;
                    config.hwndParent = handle;
                    let title;
                    let main_icon;
                    match level {
                        crate::PromptLevel::Info => {
                            title = windows::core::w!("Info");
                            main_icon = TD_INFORMATION_ICON;
                        }
                        crate::PromptLevel::Warning => {
                            title = windows::core::w!("Warning");
                            main_icon = TD_WARNING_ICON;
                        }
                        crate::PromptLevel::Critical => {
                            title = windows::core::w!("Critical");
                            main_icon = TD_ERROR_ICON;
                        }
                    };
                    config.pszWindowTitle = title;
                    config.Anonymous1.pszMainIcon = main_icon;
                    let instruction = HSTRING::from(msg);
                    config.pszMainInstruction = PCWSTR::from_raw(instruction.as_ptr());
                    let hints_encoded;
                    if let Some(ref hints) = detail_string {
                        hints_encoded = HSTRING::from(hints);
                        config.pszContent = PCWSTR::from_raw(hints_encoded.as_ptr());
                    };
                    let mut button_id_map = Vec::with_capacity(answers.len());
                    let mut buttons = Vec::new();
                    let mut btn_encoded = Vec::new();
                    for (index, btn) in answers.iter().enumerate() {
                        let encoded = HSTRING::from(btn.label().as_ref());
                        let button_id = match btn {
                            PromptButton::Ok(_) => IDOK.0,
                            PromptButton::Cancel(_) => IDCANCEL.0,
                            // the first few low integer values are reserved for known buttons
                            // so for simplicity we just go backwards from -1
                            PromptButton::Other(_) => -(index as i32) - 1,
                        };
                        button_id_map.push(button_id);
                        buttons.push(TASKDIALOG_BUTTON {
                            nButtonID: button_id,
                            pszButtonText: PCWSTR::from_raw(encoded.as_ptr()),
                        });
                        btn_encoded.push(encoded);
                    }
                    config.cButtons = buttons.len() as _;
                    config.pButtons = buttons.as_ptr();

                    config.pfCallback = None;
                    let mut res = std::mem::zeroed();
                    let _ = TaskDialogIndirect(&config, Some(&mut res), None, None)
                        .context("unable to create task dialog")
                        .log_err();

                    if let Some(clicked) =
                        button_id_map.iter().position(|&button_id| button_id == res)
                    {
                        let _ = done_tx.send(clicked);
                    }
                }
            })
            .detach();

        Some(done_rx)
    }

    fn activate(&self) {
        let hwnd = self.0.hwnd;
        let this = self.0.clone();
        self.0
            .executor
            .spawn(async move {
                this.set_window_placement().log_err();

                unsafe {
                    // If the window is minimized, restore it.
                    if IsIconic(hwnd).as_bool() {
                        ShowWindowAsync(hwnd, SW_RESTORE).ok().log_err();
                    }

                    SetActiveWindow(hwnd).log_err();
                    SetFocus(Some(hwnd)).log_err();
                }

                // premium ragebait by windows, this is needed because the window
                // must have received an input event to be able to set itself to foreground
                // so let's just simulate user input as that seems to be the most reliable way
                // some more info: https://gist.github.com/Aetopia/1581b40f00cc0cadc93a0e8ccb65dc8c
                // bonus: this bug also doesn't manifest if you have vs attached to the process
                let inputs = [
                    INPUT {
                        r#type: INPUT_KEYBOARD,
                        Anonymous: INPUT_0 {
                            ki: KEYBDINPUT {
                                wVk: VK_MENU,
                                dwFlags: KEYBD_EVENT_FLAGS(0),
                                ..Default::default()
                            },
                        },
                    },
                    INPUT {
                        r#type: INPUT_KEYBOARD,
                        Anonymous: INPUT_0 {
                            ki: KEYBDINPUT {
                                wVk: VK_MENU,
                                dwFlags: KEYEVENTF_KEYUP,
                                ..Default::default()
                            },
                        },
                    },
                ];
                unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };

                // todo(windows)
                // crate `windows 0.56` reports true as Err
                unsafe { SetForegroundWindow(hwnd).as_bool() };
            })
            .detach();
    }

    fn is_active(&self) -> bool {
        self.0.hwnd == unsafe { GetActiveWindow() }
    }

    fn is_hovered(&self) -> bool {
        self.0.state.borrow().hovered
    }

    fn set_async_external_moves(&mut self, enabled: bool) {
        self.0.state.borrow_mut().async_external_moves=enabled;
    }

    fn set_composition_corner_radius(&self, radius: Pixels) -> bool {
        let mut state = self.0.state.borrow_mut();
        let radius = f32::from(radius) * state.scale_factor;
        state.renderer.set_corner_radius(radius)
    }

    fn set_title(&mut self, title: &str) {
        unsafe { SetWindowTextW(self.0.hwnd, &HSTRING::from(title)) }
            .inspect_err(|e| log::error!("Set title failed: {e}"))
            .ok();
    }

    fn set_background_appearance(&self, background_appearance: WindowBackgroundAppearance) {
        let hwnd = self.0.hwnd;

        match background_appearance {
            WindowBackgroundAppearance::Opaque => {
                // ACCENT_DISABLED
                set_window_composition_attribute(hwnd, None, 0);
            }
            WindowBackgroundAppearance::Transparent => {
                // Use ACCENT_ENABLE_TRANSPARENTGRADIENT for transparent background
                set_window_composition_attribute(hwnd, None, 2);
            }
            WindowBackgroundAppearance::Blurred => {
                // Enable acrylic blur
                // ACCENT_ENABLE_ACRYLICBLURBEHIND
                set_window_composition_attribute(hwnd, Some((0, 0, 0, 0)), 4);
            }
        }
    }

    fn minimize(&self) {
        unsafe { ShowWindowAsync(self.0.hwnd, SW_MINIMIZE).ok().log_err() };
    }

    fn zoom(&self) {
        unsafe {
            if IsWindowVisible(self.0.hwnd).as_bool() {
                let command = if IsZoomed(self.0.hwnd).as_bool() {
                    SW_RESTORE
                } else {
                    SW_MAXIMIZE
                };
                ShowWindowAsync(self.0.hwnd, command).ok().log_err();
            } else if let Some(status) = self.0.state.borrow_mut().initial_placement.as_mut() {
                status.state = WindowOpenState::Maximized;
            }
        }
    }

    fn toggle_fullscreen(&self) {
        if unsafe { IsWindowVisible(self.0.hwnd).as_bool() } {
            self.0.toggle_fullscreen();
        } else if let Some(status) = self.0.state.borrow_mut().initial_placement.as_mut() {
            status.state = WindowOpenState::Fullscreen;
        }
    }

    fn is_fullscreen(&self) -> bool {
        self.0.state.borrow().is_fullscreen()
    }

    fn queue_hover_paint(&self) {
        // RDW_INVALIDATE schedules the ordinary WM_PAINT; never call UpdateWindow,
        // RDW_UPDATENOW, draw, or Present from an input callback. Multiple crossings
        // before paint collapse to the newest hit-test. No timers or extra thread.
        unsafe { let _ = RedrawWindow(Some(self.0.hwnd), None, None, RDW_INVALIDATE); }
    }

    fn queue_content_paint(&self) {
        if self.0.content_paint_queued.replace(true) {
            return;
        }
        // A posted private message gets a turn before synthesized WM_PAINT.
        // Never render synchronously while application effects are flushing.
        let queued = unsafe {
            PostMessageW(
                Some(self.0.hwnd),
                WM_GPUI_CONTENT_READY,
                WPARAM(self.0.validation_number),
                LPARAM(0),
            )
        };
        if queued.is_err() {
            self.0.content_paint_queued.set(false);
            self.queue_hover_paint();
        }
    }

    fn paced_frame_requester(&self) -> Option<Rc<dyn Fn()>> {
        let window = Rc::downgrade(&self.0);
        let requests = Arc::downgrade(&self.1);
        Some(Rc::new(move || {
            if let (Some(window), Some(requests)) = (window.upgrade(), requests.upgrade()) {
                requests.request(window.hwnd.0 as isize);
            }
        }))
    }

    fn on_request_frame(&self, callback: Box<dyn FnMut(RequestFrameOptions)>) {
        self.0.state.borrow_mut().callbacks.request_frame = Some(callback);
    }

    fn on_input(&self, callback: Box<dyn FnMut(PlatformInput) -> DispatchEventResult>) {
        self.0.state.borrow_mut().callbacks.input = Some(callback);
    }

    fn on_active_status_change(&self, callback: Box<dyn FnMut(bool)>) {
        self.0.state.borrow_mut().callbacks.active_status_change = Some(callback);
    }

    fn on_hover_status_change(&self, callback: Box<dyn FnMut(bool)>) {
        self.0.state.borrow_mut().callbacks.hovered_status_change = Some(callback);
    }

    fn on_resize(&self, callback: Box<dyn FnMut(Size<Pixels>, f32)>) {
        self.0.state.borrow_mut().callbacks.resize = Some(callback);
    }

    fn on_moved(&self, callback: Box<dyn FnMut()>) {
        self.0.state.borrow_mut().callbacks.moved = Some(callback);
    }

    fn on_should_close(&self, callback: Box<dyn FnMut() -> bool>) {
        self.0.state.borrow_mut().callbacks.should_close = Some(callback);
    }

    fn on_close(&self, callback: Box<dyn FnOnce()>) {
        self.0.state.borrow_mut().callbacks.close = Some(callback);
    }

    fn on_hit_test_window_control(&self, callback: Box<dyn FnMut() -> Option<WindowControlArea>>) {
        self.0.state.borrow_mut().callbacks.hit_test_window_control = Some(callback);
    }

    fn on_appearance_changed(&self, callback: Box<dyn FnMut()>) {
        self.0.state.borrow_mut().callbacks.appearance_changed = Some(callback);
    }

    fn can_draw_frame(&self) -> bool {
        self.0.state.borrow_mut().renderer.can_draw_frame()
    }

    fn hold_initial_visibility(&self) {
        // A cloaked HWND still participates in layout and DirectComposition.
        // Its native maximize and restore operations stay out of view.
        let cloaked = 1u32;
        let result = unsafe {
            DwmSetWindowAttribute(self.0.hwnd, DWMWA_CLOAK,
                std::ptr::from_ref(&cloaked).cast(), std::mem::size_of_val(&cloaked) as u32)
        };
        self.0.startup_cloaked.set(result.is_ok());
    }

    fn submit_frame(&self, scene: &Scene, scene_changed: bool) -> bool {
        let submitted = self.0.state.borrow_mut().renderer.draw_frame(scene, scene_changed)
            .log_err()
            .unwrap_or(true);
        if submitted && self.0.startup_cloaked.replace(false) {
            // The DirectComposition visual is bound and committed before Present.
            // Reveal it after successful submission without a second compositor wait.
            // Retain the flush for the HWND path used by native child windows.
            let composition = self.0.state.borrow().renderer.uses_direct_composition();
            let cloaked = 0u32;
            unsafe {
                if !composition {
                    DwmFlush().log_err();
                }
                DwmSetWindowAttribute(self.0.hwnd, DWMWA_CLOAK,
                    std::ptr::from_ref(&cloaked).cast(), std::mem::size_of_val(&cloaked) as u32).log_err();
            }
        }
        submitted
    }

    fn draw(&self, scene: &Scene) {
        self.0.state.borrow_mut().renderer.draw(scene).log_err();
    }

    fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        self.0.state.borrow().renderer.sprite_atlas()
    }

    fn get_raw_handle(&self) -> HWND {
        self.0.hwnd
    }

    fn gpu_specs(&self) -> Option<GpuSpecs> {
        self.0.state.borrow().renderer.gpu_specs().log_err()
    }

    fn graphics_rendering_status(&self) -> Option<crate::GraphicsRenderingStatus> {
        self.0.state.borrow().renderer.graphics_rendering_status()
    }

    fn take_graphics_rendering_change(&self) -> bool {
        self.0.state.borrow_mut().renderer.take_graphics_rendering_change()
    }

    fn update_ime_position(&self, bounds: Bounds<Pixels>) {
        // Some Windows IMEs locate custom-drawn text through the system caret.
        // Keep it hidden: GPUI paints the visible caret itself.
        unsafe {
            if GetFocus() != self.0.hwnd {
                return;
            }
            let (scale, previous) = {
                let state = self.0.state.borrow();
                (state.scale_factor, state.ime_caret)
            };
            let position = (
                (bounds.origin.x.0 * scale).round() as i32,
                (bounds.origin.y.0 * scale).round() as i32,
                (bounds.size.height.0 * scale).round().max(1.0) as i32,
            );
            let mut info = GUITHREADINFO {
                cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
                ..Default::default()
            };
            let thread = GetWindowThreadProcessId(self.0.hwnd, None);
            let owned = GetGUIThreadInfo(thread, &mut info).is_ok()
                && info.hwndCaret == self.0.hwnd;
            let recreate = !owned || previous.map(|p| p.2) != Some(position.2);
            if recreate && CreateCaret(self.0.hwnd, None, 1, position.2).log_err().is_none() {
                return;
            }
            if recreate || previous != Some(position) {
                if SetCaretPos(position.0, position.1).log_err().is_some() {
                    self.0.state.borrow_mut().ime_caret = Some(position);
                }
            }
        }
    }

    fn clear_ime_position(&self) {
        self.0.clear_ime_caret();
    }

    fn set_ime_sensitive_topmost(&self, enabled: bool) {
        self.0.state.borrow_mut().ime_topmost_requested = Some(enabled);
        self.0.apply_ime_sensitive_topmost();
    }
}

#[path = "virtual_attachments.rs"]
mod virtual_attachments;

#[implement(IDropTarget)]
struct WindowsDragDropHandler(
    pub Rc<WindowsWindowInner>,
    RefCell<drop_policy::CopyState>,
    RefCell<Option<ExternalPaths>>,
    RefCell<Option<IDataObject>>,
    RefCell<Option<ExternalAttachments>>,
);

impl Drop for WindowsDragDropHandler {
    fn drop(&mut self) {
        // The inner Rc (field 0) drops first. Release the cached COM payload
        // while that Rc still keeps its apartment alive.
        drop(self.3.get_mut().take());
        drop(self.4.get_mut().take());
    }
}

// Read both Enter and Drop payloads under the same bounded contract. Do not
// acknowledge stale Enter paths when the source changes its data before Drop.
fn external_drop_paths(data:&IDataObject)->Option<ExternalPaths> {
    // A successful QueryGetData is not proof that GetData returned that medium.
    // Keep release ownership independent of every validation/error return.
    struct Medium(STGMEDIUM);
    impl Drop for Medium {fn drop(&mut self){unsafe{ReleaseStgMedium(&mut self.0);}}}
    let config=FORMATETC {cfFormat:CF_HDROP.0,ptd:std::ptr::null_mut(),dwAspect:DVASPECT_CONTENT.0,lindex:-1,tymed:TYMED_HGLOBAL.0 as _};
    if unsafe{data.QueryGetData(&config)}!=S_OK{return None;}
    let medium=Medium(unsafe{data.GetData(&config)}.ok()?);
    if medium.0.tymed!=TYMED_HGLOBAL.0 as u32{return None;}
    let handle=unsafe{medium.0.u.hGlobal};
    if handle.is_invalid(){return None;}
    use windows::Win32::System::Memory::{GlobalLock,GlobalUnlock,GlobalSize};
    let bytes=unsafe{GlobalSize(handle)};
    if !drop_payload::valid_medium(medium.0.tymed,bytes){return None;}
    let pointer=unsafe{GlobalLock(handle)};
    if pointer.is_null(){return None;}
    struct Locked(HGLOBAL);impl Drop for Locked{fn drop(&mut self){let _=unsafe{GlobalUnlock(self.0)};}}
    let locked=Locked(handle);
    // Re-read size while pinned: a foreign owner could resize between the cheap
    // precheck and GlobalLock. Never form a slice from the earlier extent.
    let bytes=unsafe{GlobalSize(handle)};
    if !drop_payload::valid_medium(medium.0.tymed,bytes){return None;}
    // Copy while locked, then leave all foreign storage before inspecting contents.
    // Never pass unchecked DROPFILES offsets/strings back into DragQueryFileW.
    let snapshot=unsafe{std::slice::from_raw_parts(pointer as *const u8,bytes)}.to_vec();
    drop(locked);drop(medium);
    drop_payload::paths(&snapshot).map(|paths|ExternalPaths::new(paths.into_iter().collect()))
}

impl WindowsDragDropHandler {
    fn handle_drag_drop(&self,input:PlatformInput)->bool {
        let mut state=self.0.state.borrow_mut();
        if let Some(mut callback)=state.callbacks.input.take(){drop(state);let accepted=!callback(input).propagate;self.0.state.borrow_mut().callbacks.input=Some(callback);accepted}else{false}
    }
    fn logical_position(&self,pt:&POINTL)->Point<Pixels>{
        let mut cursor=POINT{x:pt.x,y:pt.y};let _=unsafe {ScreenToClient(self.0.hwnd,&mut cursor)};
        logical_point(cursor.x as f32,cursor.y as f32,self.0.state.borrow().scale_factor)
    }
    fn publish_transition(&self,keys:u32,position:Point<Pixels>)->u32 {
        let available = self.0.state.borrow().callbacks.input.is_some();
        let (reset, effect, transition) = self.1.borrow_mut().update_for_input(keys, available);
        // Enter deliberately keeps an already active GPUI drag. If a previous
        // Exited or Enter could not run, remove that stale slot before re-entering.
        if reset { self.handle_drag_drop(PlatformInput::FileDrop(FileDropEvent::Exited)); }
        if let Some(paths)=self.2.borrow().as_ref(){if let Some(ticket)=paths.1.as_ref(){ticket.set_requested(effect==2);}}
        match transition {
            drop_policy::Transition::Enter => {
                let paths = self.2.borrow().clone();
                let attachments = self.4.borrow().clone();
                let event = if let Some(paths) = paths {
                    Some(FileDropEvent::Entered { position, paths })
                } else {
                    attachments.map(|attachments| FileDropEvent::AttachmentsEntered { position, attachments })
                };
                if let Some(event) = event { self.handle_drag_drop(PlatformInput::FileDrop(event)); }
            },
            drop_policy::Transition::Pending=>{self.handle_drag_drop(PlatformInput::FileDrop(FileDropEvent::Pending{position}));},
            drop_policy::Transition::Exit=>{self.handle_drag_drop(PlatformInput::FileDrop(FileDropEvent::Exited));},
            drop_policy::Transition::None=>{},
        }effect
    }
}
#[allow(non_snake_case)]
impl IDropTarget_Impl for WindowsDragDropHandler_Impl {
    fn DragEnter(&self,pdataobj:windows::core::Ref<IDataObject>,keys:MODIFIERKEYS_FLAGS,pt:&POINTL,effect:*mut DROPEFFECT)->windows::core::Result<()> {
        let data=pdataobj.ok()?;self.handle_drag_drop(PlatformInput::FileDrop(FileDropEvent::Exited));
        let allowed=unsafe{(*effect).0};
        self.3.borrow_mut().take();
        self.4.borrow_mut().take();
        // When a drag source advertises FileGroupDescriptor (7-Zip, WinRAR,
        // Explorer ZIP, Outlook), avoid calling GetData(CF_HDROP) during hover
        // because delayed-render archive sources extract on GetData(CF_HDROP).
        let prefer_virtual = allowed & 1 != 0 && virtual_attachments::offered_descriptors(data);
        let mut paths = if prefer_virtual { None } else { external_drop_paths(data) };
        if paths.is_none() && allowed & 1 != 0 && (prefer_virtual || virtual_attachments::offered(data)) {
            let source = data.clone();
            *self.3.borrow_mut() = Some(data.clone());
            *self.4.borrow_mut() = Some(ExternalAttachments::new(move |staging| virtual_attachments::materialize(&source, staging)));
        }
        if self.0.state.borrow().async_external_moves && allowed&2!=0 && inbound_move::capable(data) {
            if let Some(paths)=paths.as_mut(){if let Ok(ids)=inbound_move::identities(paths.paths()){
                paths.1=Some(ExternalMove::new(paths.paths().iter().zip(ids).map(|(path,(volume,object))|ExternalFileIdentity{path:path.clone(),volume,object}).collect()));
                *self.3.borrow_mut()=Some(data.clone());
            }}
        }
        let move_ready=paths.as_ref().is_some_and(|p|p.1.is_some());
        *self.1.borrow_mut()=drop_policy::CopyState::with_move(allowed,paths.is_some() || self.4.borrow().is_some(),move_ready);*self.2.borrow_mut()=paths;
        let next=DROPEFFECT(self.publish_transition(keys.0,self.logical_position(pt)));unsafe{*effect=next;self.0.drop_target_helper.DragEnter(self.0.hwnd,data,&POINT{x:pt.x,y:pt.y},next).log_err();}Ok(())
    }
    fn DragOver(&self,keys:MODIFIERKEYS_FLAGS,pt:&POINTL,effect:*mut DROPEFFECT)->windows::core::Result<()> {
        let next=DROPEFFECT(self.publish_transition(keys.0,self.logical_position(pt)));unsafe{*effect=next;self.0.drop_target_helper.DragOver(&POINT{x:pt.x,y:pt.y},next).log_err();}Ok(())
    }
    fn DragLeave(&self)->windows::core::Result<()> {
        *self.1.borrow_mut()=Default::default();self.2.borrow_mut().take();self.3.borrow_mut().take();self.4.borrow_mut().take();unsafe{self.0.drop_target_helper.DragLeave().log_err();}self.handle_drag_drop(PlatformInput::FileDrop(FileDropEvent::Exited));Ok(())
    }
    fn Drop(&self,pdataobj:windows::core::Ref<IDataObject>,keys:MODIFIERKEYS_FLAGS,pt:&POINTL,effect:*mut DROPEFFECT)->windows::core::Result<()> {
        let data=pdataobj.ok()?;let position=self.logical_position(pt);
        // Restore the native payload if the last modifier transition was rejected.
        let delivered = self.publish_transition(keys.0,position);
        // Both masks are single COPY/MOVE effects (or zero). An unavailable
        // callback cannot start an async move or submit an older GPUI payload.
        let queued=self.1.borrow_mut().finish(keys.0) & delivered;let entered=self.2.borrow_mut().take();
        let attachments = self.4.borrow_mut().take();
        let original = self.3.borrow_mut().take();
        if let Some(attachments) = attachments {
            let same_source = original.as_ref().is_some_and(|original| {
                matches!((original.cast::<IUnknown>(), data.cast::<IUnknown>()), (Ok(old), Ok(new)) if old == new)
            });
            let accepted = queued == 1 && same_source
                && self.handle_drag_drop(PlatformInput::FileDrop(FileDropEvent::Submit { position }))
                && attachments.accepted();
            let next = DROPEFFECT(u32::from(accepted));
            if !accepted { self.handle_drag_drop(PlatformInput::FileDrop(FileDropEvent::Exited)); }
            unsafe {
                *effect = next;
                self.0.drop_target_helper.Drop(data, &POINT { x: pt.x, y: pt.y }, next).log_err();
            }
            return Ok(());
        }
        let fresh=external_drop_paths(data);
        let same=entered.as_ref().zip(fresh.as_ref()).is_some_and(|(a,b)|a.paths()==b.paths());
        let ticket=entered.as_ref().and_then(|p|p.move_transfer()).cloned();
        let identities_match=ticket.as_ref().zip(fresh.as_ref()).is_some_and(|(t,p)| {
            inbound_move::identities(p.paths()).is_ok_and(|ids|ids.iter().copied().eq(t.sources().iter().map(|f|(f.volume,f.object))))
        });
        let object_match=original.as_ref().is_some_and(|a|match (a.cast::<IUnknown>(),data.cast::<IUnknown>()) {
            (Ok(a),Ok(b))=>a==b,_=>false,
        });
        let mut receipt=if queued==2 && self.0.state.borrow().async_external_moves && same && object_match && identities_match {inbound_move::MoveReceipt::begin(data).ok()}else{None};
        let allowed=queued!=0 && same && (queued!=2 || receipt.is_some());
        let accepted=allowed&&self.handle_drag_drop(PlatformInput::FileDrop(FileDropEvent::Submit{position}));
        let accepted=accepted && (queued!=2 || ticket.as_ref().is_some_and(|t|t.is_claimed()));
        if queued==2 && accepted {
            let ticket=ticket.expect("claimed native move");
            let mut receipt=OleBound::new(receipt.take().expect("started receipt"),self.0.ole_apartment.clone());
            self.0.executor.spawn(async move {
                let deadline=Instant::now()+Duration::from_secs(120);
                loop {
                    if let Some(success)=ticket.result(){let result=receipt.get_mut().finish(success);ticket.acknowledge(result.is_ok());result.log_err();break;}
                    if Instant::now()>=deadline{ticket.request_cancel();}
                    crate::Timer::after(Duration::from_millis(40)).await;
                }
            }).detach();
        }
        // Target owns the entire MOVE. Never return MOVE as a request for the
        // source to delete its batch, even before the async operation completes.
        let next=DROPEFFECT(if accepted&&queued==1{1}else{0});
        if !accepted{self.handle_drag_drop(PlatformInput::FileDrop(FileDropEvent::Exited));}
        unsafe{*effect=next;self.0.drop_target_helper.Drop(data,&POINT{x:pt.x,y:pt.y},next).log_err();}Ok(())
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ClickState {
    button: MouseButton,
    last_click: Instant,
    last_position: Point<DevicePixels>,
    double_click_spatial_tolerance_width: i32,
    double_click_spatial_tolerance_height: i32,
    double_click_interval: Duration,
    pub(crate) current_count: usize,
}

impl ClickState {
    pub fn new() -> Self {
        let double_click_spatial_tolerance_width = unsafe { GetSystemMetrics(SM_CXDOUBLECLK) };
        let double_click_spatial_tolerance_height = unsafe { GetSystemMetrics(SM_CYDOUBLECLK) };
        let double_click_interval = Duration::from_millis(unsafe { GetDoubleClickTime() } as u64);

        ClickState {
            button: MouseButton::Left,
            last_click: Instant::now(),
            last_position: Point::default(),
            double_click_spatial_tolerance_width,
            double_click_spatial_tolerance_height,
            double_click_interval,
            current_count: 0,
        }
    }

    /// update self and return the needed click count
    pub fn update(&mut self, button: MouseButton, new_position: Point<DevicePixels>) -> usize {
        if self.button == button && self.is_double_click(new_position) {
            self.current_count += 1;
        } else {
            self.current_count = 1;
        }
        self.last_click = Instant::now();
        self.last_position = new_position;
        self.button = button;

        self.current_count
    }

    pub fn system_update(&mut self, wparam: usize) {
        match wparam {
            // SPI_SETDOUBLECLKWIDTH
            29 => {
                self.double_click_spatial_tolerance_width =
                    unsafe { GetSystemMetrics(SM_CXDOUBLECLK) }
            }
            // SPI_SETDOUBLECLKHEIGHT
            30 => {
                self.double_click_spatial_tolerance_height =
                    unsafe { GetSystemMetrics(SM_CYDOUBLECLK) }
            }
            // SPI_SETDOUBLECLICKTIME
            32 => {
                self.double_click_interval =
                    Duration::from_millis(unsafe { GetDoubleClickTime() } as u64)
            }
            _ => {}
        }
    }

    #[inline]
    fn is_double_click(&self, new_position: Point<DevicePixels>) -> bool {
        let diff = self.last_position - new_position;

        self.last_click.elapsed() < self.double_click_interval
            && diff.x.0.abs() <= self.double_click_spatial_tolerance_width
            && diff.y.0.abs() <= self.double_click_spatial_tolerance_height
    }
}

struct StyleAndBounds {
    style: WINDOW_STYLE,
    x: i32,
    y: i32,
    cx: i32,
    cy: i32,
}

#[repr(C)]
struct WINDOWCOMPOSITIONATTRIBDATA {
    attrib: u32,
    pv_data: *mut std::ffi::c_void,
    cb_data: usize,
}

#[repr(C)]
struct AccentPolicy {
    accent_state: u32,
    accent_flags: u32,
    gradient_color: u32,
    animation_id: u32,
}

type Color = (u8, u8, u8, u8);

#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct WindowBorderOffset {
    pub(crate) width_offset: i32,
    pub(crate) height_offset: i32,
}

impl WindowBorderOffset {
    pub(crate) fn update(&mut self, hwnd: HWND) -> anyhow::Result<()> {
        let window_rect = unsafe {
            let mut rect = std::mem::zeroed();
            GetWindowRect(hwnd, &mut rect)?;
            rect
        };
        let client_rect = unsafe {
            let mut rect = std::mem::zeroed();
            GetClientRect(hwnd, &mut rect)?;
            rect
        };
        self.width_offset =
            (window_rect.right - window_rect.left) - (client_rect.right - client_rect.left);
        self.height_offset =
            (window_rect.bottom - window_rect.top) - (client_rect.bottom - client_rect.top);
        Ok(())
    }
}

struct WindowOpenStatus {
    placement: WINDOWPLACEMENT,
    state: WindowOpenState,
}

enum WindowOpenState {
    Maximized,
    Fullscreen,
    Windowed,
}

const WINDOW_CLASS_NAME: PCWSTR = w!("Zed::Window");

pub(super) fn update_application_icons(hwnd: HWND) {
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    for (kind, metric) in [(ICON_SMALL, SM_CXSMICON), (ICON_BIG, SM_CXICON)] {
        let side = unsafe { GetSystemMetricsForDpi(metric, dpi) };
        // Shared resource handles are owned by Windows and must not be destroyed.
        if let Ok(icon) = unsafe { LoadImageW(Some(get_module_handle().into()),
            PCWSTR(1 as _), IMAGE_ICON, side, side, LR_SHARED) } {
            unsafe { SendMessageW(hwnd, WM_SETICON, Some(WPARAM(kind as usize)), Some(LPARAM(icon.0 as isize))); }
        }
    }
}

fn register_window_class(icon_handle: HICON) {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let wc = WNDCLASSW {
            lpfnWndProc: Some(window_procedure),
            hIcon: icon_handle,
            lpszClassName: PCWSTR(WINDOW_CLASS_NAME.as_ptr()),
            style: CS_HREDRAW | CS_VREDRAW,
            hInstance: get_module_handle().into(),
            hbrBackground: unsafe { CreateSolidBrush(COLORREF(0x00000000)) },
            ..Default::default()
        };
        unsafe { RegisterClassW(&wc) };
    });
}

unsafe extern "system" fn window_procedure(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let _ui_interval = crate::ui_interval_probe::Span::new("window_wndproc", hwnd.0 as isize, msg);
    if msg == WM_NCCREATE {
        let window_params = lparam.0 as *const CREATESTRUCTW;
        let window_params = unsafe { &*window_params };
        let window_creation_context = window_params.lpCreateParams as *mut WindowCreateContext;
        let window_creation_context = unsafe { &mut *window_creation_context };
        return match WindowsWindowInner::new(window_creation_context, hwnd, window_params) {
            Ok(window_state) => {
                let weak = Box::new(Rc::downgrade(&window_state));
                unsafe { set_window_long(hwnd, GWLP_USERDATA, Box::into_raw(weak) as isize) };
                window_creation_context.inner = Some(Ok(window_state));
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
            Err(error) => {
                window_creation_context.inner = Some(Err(error));
                LRESULT(0)
            }
        };
    }

    let ptr = unsafe { get_window_long(hwnd, GWLP_USERDATA) } as *mut Weak<WindowsWindowInner>;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let inner = unsafe { &*ptr };
    let result = if let Some(inner) = inner.upgrade() {
        inner.handle_msg(hwnd, msg, wparam, lparam)
    } else {
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    };

    if msg == WM_NCDESTROY {
        unsafe { set_window_long(hwnd, GWLP_USERDATA, 0) };
        unsafe { drop(Box::from_raw(ptr)) };
    }

    result
}

pub(crate) fn window_from_hwnd(hwnd: HWND) -> Option<Rc<WindowsWindowInner>> {
    if hwnd.is_invalid() {
        return None;
    }

    let ptr = unsafe { get_window_long(hwnd, GWLP_USERDATA) } as *mut Weak<WindowsWindowInner>;
    if !ptr.is_null() {
        let inner = unsafe { &*ptr };
        inner.upgrade()
    } else {
        None
    }
}

fn get_module_handle() -> HMODULE {
    unsafe {
        let mut h_module = std::mem::zeroed();
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            windows::core::w!("ZedModule"),
            &mut h_module,
        )
        .expect("Unable to get module handle"); // this should never fail

        h_module
    }
}

fn register_drag_drop(window: &Rc<WindowsWindowInner>) -> Result<()> {
    let window_handle = window.hwnd;
    let handler = WindowsDragDropHandler(window.clone(), RefCell::new(Default::default()),
        RefCell::new(None), RefCell::new(None), RefCell::new(None));
    // The lifetime of `IDropTarget` is handled by Windows, it won't release until
    // we call `RevokeDragDrop`.
    // So, it's safe to drop it here.
    let drag_drop_handler: IDropTarget = handler.into();
    unsafe {
        RegisterDragDrop(window_handle, &drag_drop_handler)
            .context("unable to register drag-drop event")?;
    }
    Ok(())
}

fn calculate_window_rect(bounds: Bounds<DevicePixels>, border_offset: WindowBorderOffset) -> RECT {
    // NOTE:
    // The reason we're not using `AdjustWindowRectEx()` here is
    // that the size reported by this function is incorrect.
    // You can test it, and there are similar discussions online.
    // See: https://stackoverflow.com/questions/12423584/how-to-set-exact-client-size-for-overlapped-window-winapi
    //
    // So we manually calculate these values here.
    let mut rect = RECT {
        left: bounds.left().0,
        top: bounds.top().0,
        right: bounds.right().0,
        bottom: bounds.bottom().0,
    };
    let left_offset = border_offset.width_offset / 2;
    let top_offset = border_offset.height_offset / 2;
    let right_offset = border_offset.width_offset - left_offset;
    let bottom_offset = border_offset.height_offset - top_offset;
    rect.left -= left_offset;
    rect.top -= top_offset;
    rect.right += right_offset;
    rect.bottom += bottom_offset;
    rect
}

fn calculate_client_rect(
    rect: RECT,
    border_offset: WindowBorderOffset,
    scale_factor: f32,
) -> Bounds<Pixels> {
    let left_offset = border_offset.width_offset / 2;
    let top_offset = border_offset.height_offset / 2;
    let right_offset = border_offset.width_offset - left_offset;
    let bottom_offset = border_offset.height_offset - top_offset;
    let left = rect.left + left_offset;
    let top = rect.top + top_offset;
    let right = rect.right - right_offset;
    let bottom = rect.bottom - bottom_offset;
    let physical_size = size(DevicePixels(right - left), DevicePixels(bottom - top));
    Bounds {
        origin: logical_point(left as f32, top as f32, scale_factor),
        size: physical_size.to_pixels(scale_factor),
    }
}

fn retrieve_window_placement(
    hwnd: HWND,
    display: WindowsDisplay,
    initial_bounds: Bounds<Pixels>,
    scale_factor: f32,
    border_offset: WindowBorderOffset,
) -> Result<WINDOWPLACEMENT> {
    let mut placement = WINDOWPLACEMENT {
        length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    unsafe { GetWindowPlacement(hwnd, &mut placement)? };
    // the bounds may be not inside the display
    let bounds = if display.check_given_bounds(initial_bounds) {
        initial_bounds
    } else {
        display.default_bounds()
    };
    let bounds = bounds.to_device_pixels(scale_factor);
    placement.rcNormalPosition = calculate_window_rect(bounds, border_offset);
    Ok(placement)
}

fn set_window_composition_attribute(hwnd: HWND, color: Option<Color>, state: u32) {
    let mut version = unsafe { std::mem::zeroed() };
    let status = unsafe { windows::Wdk::System::SystemServices::RtlGetVersion(&mut version) };
    if !status.is_ok() || version.dwBuildNumber < 17763 {
        return;
    }

    unsafe {
        type SetWindowCompositionAttributeType =
            unsafe extern "system" fn(HWND, *mut WINDOWCOMPOSITIONATTRIBDATA) -> BOOL;
        let module_name = PCSTR::from_raw(c"user32.dll".as_ptr() as *const u8);
        if let Some(user32) = GetModuleHandleA(module_name)
            .context("Unable to get user32.dll handle")
            .log_err()
        {
            let func_name = PCSTR::from_raw(c"SetWindowCompositionAttribute".as_ptr() as *const u8);
            let set_window_composition_attribute: SetWindowCompositionAttributeType =
                std::mem::transmute(GetProcAddress(user32, func_name));
            let mut color = color.unwrap_or_default();
            let is_acrylic = state == 4;
            if is_acrylic && color.3 == 0 {
                color.3 = 1;
            }
            let accent = AccentPolicy {
                accent_state: state,
                accent_flags: if is_acrylic { 0 } else { 2 },
                gradient_color: (color.0 as u32)
                    | ((color.1 as u32) << 8)
                    | ((color.2 as u32) << 16)
                    | ((color.3 as u32) << 24),
                animation_id: 0,
            };
            let mut data = WINDOWCOMPOSITIONATTRIBDATA {
                attrib: 0x13,
                pv_data: &accent as *const _ as *mut _,
                cb_data: std::mem::size_of::<AccentPolicy>(),
            };
            let _ = set_window_composition_attribute(hwnd, &mut data as *mut _ as _);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ClickState;
    use crate::{DevicePixels, MouseButton, point};
    use std::time::Duration;

    #[test]
    fn test_double_click_interval() {
        let mut state = ClickState::new();
        assert_eq!(
            state.update(MouseButton::Left, point(DevicePixels(0), DevicePixels(0))),
            1
        );
        assert_eq!(
            state.update(MouseButton::Right, point(DevicePixels(0), DevicePixels(0))),
            1
        );
        assert_eq!(
            state.update(MouseButton::Left, point(DevicePixels(0), DevicePixels(0))),
            1
        );
        assert_eq!(
            state.update(MouseButton::Left, point(DevicePixels(0), DevicePixels(0))),
            2
        );
        state.last_click -= Duration::from_millis(700);
        assert_eq!(
            state.update(MouseButton::Left, point(DevicePixels(0), DevicePixels(0))),
            1
        );
    }

    #[test]
    fn test_double_click_spatial_tolerance() {
        let mut state = ClickState::new();
        assert_eq!(
            state.update(MouseButton::Left, point(DevicePixels(-3), DevicePixels(0))),
            1
        );
        assert_eq!(
            state.update(MouseButton::Left, point(DevicePixels(0), DevicePixels(3))),
            2
        );
        assert_eq!(
            state.update(MouseButton::Right, point(DevicePixels(3), DevicePixels(2))),
            1
        );
        assert_eq!(
            state.update(MouseButton::Right, point(DevicePixels(10), DevicePixels(0))),
            1
        );
    }
}

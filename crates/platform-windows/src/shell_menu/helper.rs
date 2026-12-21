use super::{
    Event, Mode, Request,
    native::{Apartment, CLOSE, NativeMenu, WAKE},
    protocol::*,
};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    System::Threading::GetCurrentThreadId,
    UI::WindowsAndMessaging::*,
};

const PACKAGED_TIMER: usize = 2;

fn finish_packaged(
    menu: &mut NativeMenu,
    probe: &mut Option<super::packaged::Probe>,
    snapshot: &mut super::Snapshot,
    emit: &mut impl FnMut(&Event) -> Result<(), String>,
) -> Result<(), String> {
    if let Some(probe) = probe.take() {
        let _ = unsafe { KillTimer(Some(menu.hwnd()), PACKAGED_TIMER) };
        menu.populate_packaged(probe);
        menu.append_packaged_snapshot(snapshot)?;
        emit(&Event::Ready(snapshot.clone()))?;
    }
    Ok(())
}

#[derive(Default)]
struct Control {
    closed: Arc<AtomicBool>,
    finished: AtomicBool,
    hwnd: Mutex<isize>,
}

impl Control {
    fn post(&self, message: u32) {
        // Clear the handle under this lock before the STA destroys the window.
        let hwnd = self.hwnd.lock().unwrap();
        if *hwnd != 0 {
            let _ = unsafe { PostMessageW(Some(HWND(*hwnd as *mut _)), message, WPARAM(0), LPARAM(0)) };
        }
    }

    fn close(&self) {
        self.closed.store(true, Ordering::Release);
        self.post(CLOSE);
    }
}

struct AttachedWindow<'a>(&'a Control);

impl Drop for AttachedWindow<'_> {
    fn drop(&mut self) {
        *self.0.hwnd.lock().unwrap() = 0;
    }
}

struct Incoming {
    request: Request,
    control: Arc<Control>,
    commands: mpsc::Receiver<Command>,
}

fn read_inputs(requests: mpsc::SyncSender<Incoming>, apartment_thread: u32) {
    let mut input = std::io::stdin();
    let mut active: Option<(u64, Arc<Control>, mpsc::SyncSender<Command>)> = None;
    let mut owner_mode = None;
    while let Ok(message) = read_frame::<Input>(&mut input, REQUEST_LIMIT) {
        match message {
            Input::Open(request) => {
                if active.as_ref().is_some_and(|(token, control, _)| {
                    request.token == *token || !control.finished.load(Ordering::Acquire)
                }) || owner_mode.is_some_and(|owner| {
                    owner != (request.parent_pid, request.mode) || !request.mode.can_reuse_worker()
                }) {
                    break;
                }
                owner_mode = Some((request.parent_pid, request.mode));
                let token = request.token;
                let control = Arc::new(Control::default());
                let (tx, commands) = mpsc::sync_channel(4);
                if requests.try_send(Incoming { request, control: control.clone(), commands }).is_err() {
                    break;
                }
                let _ = unsafe { PostThreadMessageW(apartment_thread, WAKE, WPARAM(0), LPARAM(0)) };
                active = Some((token, control, tx));
            }
            Input::Command(command) => {
                let Some((token, control, commands)) = &active else { break; };
                if command.token() != *token {
                    break;
                }
                // A dismissal can cross the parent's final Close on the pipe.
                // Only that exact transaction may close again after completion.
                if control.finished.load(Ordering::Acquire) {
                    if matches!(command, Command::Close { .. }) { continue; }
                    break;
                }
                if matches!(command, Command::Close { .. }) {
                    control.close();
                } else if !control.closed.load(Ordering::Acquire) && commands.try_send(command).is_ok() {
                    control.post(WAKE);
                } else {
                    break;
                }
            }
        }
    }
    if let Some((_, control, _)) = active {
        control.close();
    }
    drop(requests);
    let _ = unsafe { PostThreadMessageW(apartment_thread, WAKE, WPARAM(0), LPARAM(0)) };
}

fn pump_message() -> Result<bool, String> {
    let mut message = MSG::default();
    let result = unsafe { GetMessageW(&mut message, None, 0, 0) }.0;
    if result < 0 { return Err("Native menu message loop failed".into()); }
    if result == 0 { return Ok(false); }
    unsafe {
        let _ = TranslateMessage(&message);
        DispatchMessageW(&message);
    }
    Ok(true)
}

fn next_request(input: &mpsc::Receiver<Incoming>) -> Option<Incoming> {
    loop {
        match input.try_recv() {
            Ok(request) => return Some(request),
            Err(mpsc::TryRecvError::Disconnected) => return None,
            Err(mpsc::TryRecvError::Empty) => {
                if !matches!(pump_message(), Ok(true)) { return None; }
            }
        }
    }
}

pub(super) fn run() -> i32 {
    let (requests, input) = mpsc::sync_channel(1);
    // Create the queue before another thread can post to the STA. It keeps pumping
    // COM messages while idle as well as while an interactive menu is active.
    let apartment_thread = unsafe { GetCurrentThreadId() };
    let _ = unsafe { PeekMessageW(&mut MSG::default(), None, 0, 0, PM_NOREMOVE) };
    if std::thread::Builder::new().name("fm-shell-input".into())
        .spawn(move || read_inputs(requests, apartment_thread)).is_err() {
        return 125;
    }
    // Prewarming finishes apartment setup while the helper awaits its first
    // request. Actual Shell binding still requires a live, verified request.
    let apartment = Apartment::new();
    let Some(first) = next_request(&input) else { return 125; };
    let mut next = Some(first);
    let mut output = std::io::stdout();
    let mut emit = |event: &Event| write_frame(event, &mut output, RESPONSE_LIMIT);
    while let Some(Incoming { request, control, commands }) = next.take() {
        let token = request.token;
        let reusable = request.can_reuse_worker();
        let result = (|| {
            request.validate()?;
            apartment.as_ref().map_err(Clone::clone)?;
            serve(request, &control, commands, &mut emit)
        })();
        // A new request can enter only after the previous menu, selection,
        // callbacks and window have been dropped on this apartment.
        control.finished.store(true, Ordering::Release);
        match result {
            Ok(true) => {
                if emit(&Event::Closed { token }).is_err() || !reusable { return 0; }
            }
            Ok(false) => return 0,
            Err(message) => {
                let _ = emit(&Event::Failed { token, message: message.chars().take(2048).collect(),
                    invocation_may_have_started: false });
                return 126;
            }
        }
        next = next_request(&input);
    }
    0
}

fn serve(
    request: Request,
    control: &Control,
    rx: mpsc::Receiver<Command>,
    emit: &mut impl FnMut(&Event) -> Result<(), String>,
) -> Result<bool, String> {
    let token = request.token;
    let closed = &control.closed;
    if closed.load(Ordering::Acquire) {
        return Ok(true);
    }
    let first=super::early::PreviewSender::default();
    let progress=(request.mode==Mode::Interactive && request.target==Target::Items).then(||(token,first.clone()));
    let built=NativeMenu::build_with_progress(request.clone(),closed.clone(),progress);
    let super::early::Preview { headers: early, branches } = first.finish()?;
    let (mut menu, mut probe)=built?;
    *control.hwnd.lock().unwrap() = menu.hwnd().0 as isize;
    let _attached = AttachedWindow(control);
    if closed.load(Ordering::Acquire) {
        return Ok(true);
    }
    let order=if !early.is_empty() {
        menu.promote(probe.as_mut().ok_or("Missing package probe")?,&early)?
    } else {Default::default()};
    if (request.mode == Mode::PopupOnly || !early.is_empty() && probe.as_mut().is_some_and(super::packaged::Probe::ready))
        && let Some(probe) = probe.take() {
        // A native popup needs its package commands before Windows displays it.
        menu.populate_packaged(probe);
    }
    if probe.is_some() && unsafe { SetTimer(Some(menu.hwnd()), PACKAGED_TIMER, 20, None) } == 0
        && let Some(probe) = probe.take()
    {
        menu.populate_packaged(probe);
    }
    let mut snapshot = if request.mode == Mode::PopupOnly {
        menu.popup_snapshot()
    } else {
        let snapshot = menu.snapshot_from(0,MENU_ICON_BYTES,order)?;
        if snapshot.items.len()<early.len() || !early.iter().zip(&snapshot.items)
            .all(|(header,item)|item.matches_package_header(&header.row)) {
            return Err("Extension roots changed".into());
        }
        menu.begin_projection(&snapshot,order)?;
        // Only package-owned static submenus can be announced. Project them
        // first, before any queued user input, then bind every display key to
        // the corresponding live item. Reject the entire transaction on drift.
        for branch in branches {
            let live = menu.expand_projected(branch.root)?;
            if live.truncated || live.items.len() != branch.items.len()
                || !live.items.iter().zip(&branch.items).all(|((id, item), (key, header))| {
                    id == key && item.matches_package_header(header)
                })
            {
                return Err("Extension submenu changed".into());
            }
        }
        snapshot
    };
    if request.mode == Mode::Interactive {
        menu.release_projection_leases();
    }
    if probe.is_some() {
        emit(&Event::ClassicReady(snapshot.clone()))?;
    } else {
        emit(&Event::Ready(snapshot.clone()))?;
    }
    let mut chosen = None;
    let mut host_selected = false;
    loop {
        if closed.load(Ordering::Acquire) {
            break;
        }
        if chosen.is_some() && probe.take().is_some() {
            let _ = unsafe { KillTimer(Some(menu.hwnd()), PACKAGED_TIMER) };
        } else if probe.as_mut().is_some_and(super::packaged::Probe::ready) {
            finish_packaged(&mut menu, &mut probe, &mut snapshot, emit)?;
        }
        while let Ok(command) = rx.try_recv() {
            if closed.load(Ordering::Acquire) {
                break;
            }
            match command {
                _ if host_selected && !matches!(command, Command::Close { .. }) =>
                    return Err("Host selection cannot invoke another command".into()),
                Command::Expand {node,..} => {
                    if request.mode!=Mode::Interactive || chosen.is_some(){return Err("Projected expansion is not admitted".into());}
                    menu.resume_projection()?;
                    match menu.expand_projected(node){
                        Ok(branch)=>emit(&Event::Expanded{token,node,items:branch.items,truncated:branch.truncated})?,
                        Err(message)=>emit(&Event::ExpansionFailed{token,node,message:message.chars().take(2048).collect()})?,
                    }
                }
                Command::ChooseNode {node,..} => {
                    if request.mode!=Mode::Interactive || chosen.is_some(){return Err("Projected choice is not admitted".into());}
                    menu.resume_projection()?;
                    let offset=menu.choose_projected(node)?;chosen=Some(offset);emit(&Event::Selected{token,offset,native_new_folder:false})?;
                }
                Command::Show { x, y, paste_label, .. } => {
                    if request.mode == Mode::Audit {
                        return Err("Audit mode rejects popup commands".into());
                    }
                    if chosen.is_some() {
                        return Err("This menu already has a pending selection".into());
                    }
                    finish_packaged(&mut menu, &mut probe, &mut snapshot, emit)?;
                    menu.resume_projection()?;
                    match menu.popup(x, y, paste_label.as_deref())? {
                        Some(super::native::PopupChoice::Host(action)) => {
                            host_selected = true;
                            emit(&Event::HostSelected { token, action })?;
                        }
                        Some(super::native::PopupChoice::Shell(offset)) => {
                            chosen = Some(offset);
                            let native_new_folder = menu.selected_is_new_folder(offset);
                            emit(&Event::Selected {
                                token,
                                offset,
                                native_new_folder,
                            })?;
                        }
                        None => {
                            closed.store(true, Ordering::Release);
                            break;
                        }
                    }
                }
                Command::Choose {index,x,y,..} => {
                    if request.mode!=Mode::Interactive || chosen.is_some(){return Err("Native entry choice is not admitted".into())}
                    menu.resume_projection()?;
                    let expected=snapshot.items.get(index as usize).ok_or("Unknown snapshot entry")?;
                    match menu.choose(order.position(index),expected,x,y)? {
                        Some(offset)=>{chosen=Some(offset);emit(&Event::Selected{token,offset,native_new_folder:false})?;}
                        None=>{closed.store(true,Ordering::Release);break;}
                    }
                }
                Command::Invoke { offset, .. } => {
                    if request.mode == Mode::Audit || chosen != Some(offset) {
                        return Err(
                            "Invocation requires the exact user-selected native menu item".into(),
                        );
                    }
                    // Parent re-admitted the current binding. Record uncertainty BEFORE
                    // entering third-party code; never automatically retry this request.
                    emit(&Event::InvokeStarted { token })?;
                    let result = menu.invoke(offset);
                    match result {
                        Ok(()) => emit(&Event::Submitted { token })?,
                        Err(message) => emit(&Event::Failed {
                            token,
                            message: message.chars().take(2048).collect(),
                            invocation_may_have_started: true,
                        })?,
                    }
                    return Ok(false);
                }
                Command::Close { .. } => {
                    closed.store(true, Ordering::Release);
                    break;
                }
            }
        }
        if closed.load(Ordering::Acquire) {
            break;
        }
        // IPC wake messages also pump COM/owner-draw traffic on the same STA.
        if !pump_message()? {
            return Err("Shell apartment quit during an active menu".into());
        }
    }
    Ok(true)
}

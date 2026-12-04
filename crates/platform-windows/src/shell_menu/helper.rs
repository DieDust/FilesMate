use super::{
    Event, Mode, Request,
    native::{Apartment, CLOSE, NativeMenu, WAKE},
    protocol::*,
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicIsize, Ordering},
    mpsc,
};
use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    UI::WindowsAndMessaging::*,
};

pub(super) fn run() -> i32 {
    let mut input = std::io::stdin();
    let request: Request = match read_frame(&mut input, REQUEST_LIMIT) {
        Ok(r) => r,
        Err(_) => return 125,
    };
    let mut output = std::io::stdout();
    let token = request.token;
    let mut emit = |event: &Event| write_frame(event, &mut output, RESPONSE_LIMIT);
    let result = serve(request, input, &mut emit);
    if let Err(message) = result {
        let _ = emit(&Event::Failed {
            token,
            message: message.chars().take(2048).collect(),
            invocation_may_have_started: false,
        });
        return 126;
    }
    0
}
fn serve(
    request: Request,
    mut input: std::io::Stdin,
    emit: &mut impl FnMut(&Event) -> Result<(), String>,
) -> Result<(), String> {
    request.validate()?;
    let closed = Arc::new(AtomicBool::new(false));
    let hwnd = Arc::new(AtomicIsize::new(0));
    let (tx, rx) = mpsc::sync_channel(4);
    let control_closed = closed.clone();
    let control_hwnd = hwnd.clone();
    let token = request.token;
    std::thread::Builder::new()
        .name("fm-shell-input".into())
        .spawn(move || {
            loop {
                let command = match read_frame::<Command>(&mut input, REQUEST_LIMIT) {
                    Ok(c) if c.token() == token => c,
                    _ => {
                        control_closed.store(true, Ordering::Release);
                        break;
                    }
                };
                if matches!(command, Command::Close { .. }) {
                    control_closed.store(true, Ordering::Release);
                    break;
                }
                if tx.try_send(command).is_err() {
                    control_closed.store(true, Ordering::Release);
                    break;
                }
                let handle = control_hwnd.load(Ordering::Acquire);
                if handle != 0 {
                    let _ = unsafe {
                        PostMessageW(Some(HWND(handle as *mut _)), WAKE, WPARAM(0), LPARAM(0))
                    };
                }
            }
            let handle = control_hwnd.load(Ordering::Acquire);
            if handle != 0 {
                let _ = unsafe {
                    PostMessageW(Some(HWND(handle as *mut _)), CLOSE, WPARAM(0), LPARAM(0))
                };
            }
        })
        .map_err(|e| e.to_string())?;
    if closed.load(Ordering::Acquire) {
        emit(&Event::Closed { token })?;
        return Ok(());
    }
    let _apartment = Apartment::new()?;
    let mut menu = NativeMenu::build(request.clone(), closed.clone())?;
    hwnd.store(menu.hwnd().0 as isize, Ordering::Release);
    if closed.load(Ordering::Acquire) {
        emit(&Event::Closed { token })?;
        return Ok(());
    }
    let snapshot = if request.mode == Mode::PopupOnly {
        menu.popup_snapshot()
    } else {
        let snapshot = menu.snapshot()?;
        menu.begin_projection(&snapshot)?;
        snapshot
    };
    if request.mode == Mode::Interactive {
        menu.release_projection_leases();
    }
    emit(&Event::Ready(snapshot.clone()))?;
    let mut chosen = None;
    loop {
        if closed.load(Ordering::Acquire) {
            break;
        }
        while let Ok(command) = rx.try_recv() {
            if closed.load(Ordering::Acquire) {
                break;
            }
            match command {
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
                    let offset=menu.choose_projected(node)?;chosen=Some(offset);emit(&Event::Selected{token,offset})?;
                }
                Command::Show { x, y, .. } => {
                    if request.mode == Mode::Audit {
                        return Err("Audit mode rejects popup commands".into());
                    }
                    if chosen.is_some() {
                        return Err("This menu already has a pending selection".into());
                    }
                    menu.resume_projection()?;
                    match menu.popup(x, y)? {
                        Some(offset) => {
                            chosen = Some(offset);
                            emit(&Event::Selected { token, offset })?;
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
                    match menu.choose(index,expected,x,y)? {
                        Some(offset)=>{chosen=Some(offset);emit(&Event::Selected{token,offset})?;}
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
                    return Ok(());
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
        let mut message = MSG::default();
        let result = unsafe { GetMessageW(&mut message, None, 0, 0) }.0;
        if result < 0 {
            return Err("Native menu message loop failed".into());
        }
        if result == 0 {
            break;
        }
        unsafe {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    emit(&Event::Closed { token })?;
    Ok(())
}

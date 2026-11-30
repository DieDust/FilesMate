//! Development feature only. Replays GPUI events in owned sample windows; no OS input injection.
use super::*;
use std::{fs, path::Path};
#[repr(C)]
#[derive(Default, Clone, Copy)]
struct NativePoint {
    x: i32,
    y: i32,
}
#[repr(C)]
#[derive(Default)]
struct NativeRect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}
#[link(name = "user32")]
unsafe extern "system" {
    fn ClientToScreen(hwnd: isize, point: *mut NativePoint) -> i32;
    fn ScreenToClient(hwnd: isize, point: *mut NativePoint) -> i32;
    fn GetWindowRect(hwnd: isize, rect: *mut NativeRect) -> i32;
    fn SetWindowPos(
        hwnd: isize,
        after: isize,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        flags: u32,
    ) -> i32;
    fn GetForegroundWindow() -> isize;
}
fn window(name: &str, cx: &App) -> Result<WindowHandle<Browser>, String> {
    match name {
        "main" => cx.try_global::<PrimaryWindow>().map(|w| w.0),
        "search" => cx.try_global::<IndependentSearchWindow>().map(|w| w.0),
        _ => None,
    }
    .ok_or_else(|| "owned window not available".into())
}
fn native(handle: WindowHandle<Browser>, cx: &App) -> Result<isize, String> {
    let any: AnyWindowHandle = handle.into();
    any.read::<Browser, _, _>(cx, |entity, cx| entity.read(cx).native_handle)
        .map_err(|e| e.to_string())
}
fn node_point(handle: WindowHandle<Browser>, node: u64, cx: &App) -> Result<NativePoint, String> {
    let any: AnyWindowHandle = handle.into();
    any.read::<Browser, _, _>(cx, |entity, cx| {
        let browser = entity.read(cx);
        let frame = browser
            .accessibility_frame
            .as_ref()
            .ok_or("no painted frame")?;
        let f = frame.borrow();
        let (node, _) = f
            .nodes
            .get(&fm_platform_windows::accessibility::NodeId(node))
            .ok_or("painted node unavailable")?;
        let r = node.bounds().ok_or("node bounds unavailable")?;
        Ok(NativePoint {
            x: ((r.x0 + r.x1) / 2.) as i32,
            y: ((r.y0 + r.y1) / 2.) as i32,
        })
    })
    .map_err(|e| e.to_string())?
}
fn event(
    handle: WindowHandle<Browser>,
    point: NativePoint,
    kind: u8,
    shift: bool,
    cx: &mut App,
) -> Result<(), String> {
    let any: AnyWindowHandle = handle.into();
    any.update(cx, |_, window, cx| {
        let position = gpui::point(
            px(point.x as f32 / window.scale_factor()),
            px(point.y as f32 / window.scale_factor()),
        );
        let modifiers = Modifiers {
            shift,
            ..Default::default()
        };
        let input = match kind {
            0 => PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position,
                modifiers,
                click_count: 1,
                first_mouse: false,
            }),
            1 => PlatformInput::MouseMove(MouseMoveEvent {
                position,
                pressed_button: Some(MouseButton::Left),
                modifiers,
            }),
            _ => PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position,
                modifiers,
                click_count: 1,
            }),
        };
        window.dispatch_event(input, cx);
    })
    .map_err(|e| e.to_string())
}
fn run(
    value: &serde_json::Value,
    last: &mut Option<WindowHandle<Browser>>,
    cx: &mut App,
) -> Result<serde_json::Value, String> {
    let action = value["action"].as_str().ok_or("action required")?;
    if action == "navigate" {
        let target = window(
            value["destination"]
                .as_str()
                .ok_or("destination required")?,
            cx,
        )?;
        let path = PathBuf::from(value["path"].as_str().ok_or("private path required")?)
            .canonicalize()
            .map_err(|e| e.to_string())?;
        target
            .update(cx, |browser, _window, cx| -> Result<(), String> {
                let root = browser.root.canonicalize().map_err(|e| e.to_string())?;
                if !path.starts_with(root) {
                    return Err("navigation replay is private samples only".into());
                }
                browser.navigate_at(browser.active, path, cx);
                Ok(())
            })
            .map_err(|e| e.to_string())??;
        return Ok(serde_json::json!({"navigation":"common private-sample navigation command"}));
    }
    if action == "layout" {
        let a = native(window("main", cx)?, cx)?;
        let b = native(window("search", cx)?, cx)?;
        let mut rect = NativeRect::default();
        if unsafe { GetWindowRect(a, &mut rect) } == 0 {
            return Err("own window rect failed".into());
        }
        // Own windows only, no foreground activation or global mouse/keyboard changes.
        if unsafe {
            SetWindowPos(
                a,
                0,
                rect.left,
                rect.top,
                1200,
                rect.bottom - rect.top,
                0x10 | 0x200,
            )
        } == 0
            || unsafe {
                SetWindowPos(
                    b,
                    0,
                    rect.left + 1214,
                    rect.top,
                    1200,
                    rect.bottom - rect.top,
                    0x10 | 0x200,
                )
            } == 0
        {
            return Err("own sample layout failed".into());
        }
        return Ok(
            serde_json::json!({"layout":"two owned windows, 1200 physical pixels, no activation"}),
        );
    }
    if action == "begin" || action == "drag" {
        if last.is_some() {
            return Err("previous replay gesture still active".into());
        }
        let source = window(value["source"].as_str().ok_or("source required")?, cx)?;
        let start = node_point(
            source,
            value["sourceNode"].as_u64().ok_or("source node required")?,
            cx,
        )?;
        event(source, start, 0, false, cx)?;
        event(
            source,
            NativePoint {
                x: start.x + 24,
                y: start.y + 4,
            },
            1,
            false,
            cx,
        )?;
        *last = Some(source);
        if action == "begin" {
            return Ok(serde_json::json!({"began":true}));
        }
    }
    if action == "finish" || action == "drag" {
        let source = last.take().ok_or("replay gesture not active")?; // Clear gesture bookkeeping before dispatch.
        let destination = window(
            value["destination"]
                .as_str()
                .ok_or("destination required")?,
            cx,
        )?;
        let mut target = node_point(
            destination,
            value["targetNode"].as_u64().ok_or("target node required")?,
            cx,
        )?;
        if unsafe { ClientToScreen(native(destination, cx)?, &mut target) } == 0
            || unsafe { ScreenToClient(native(source, cx)?, &mut target) } == 0
        {
            return Err("owned client transform failed".into());
        }
        let shift = value["shift"].as_bool().unwrap_or(false);
        event(source, target, 1, shift, cx)?;
        event(source, target, 2, shift, cx)?;
        if value["repeatRelease"].as_bool().unwrap_or(false) {
            event(source, target, 2, shift, cx)?;
        }
        return Ok(
            serde_json::json!({"released":true,"repeatRelease":value["repeatRelease"],"shift":shift}),
        );
    }
    Err("unsupported sample replay command".into())
}
pub(super) fn start(cx: &mut App) {
    let args = std::env::args().collect::<Vec<_>>();
    let root = value(&args, "--sample-root")
        .map(PathBuf::from)
        .expect("replay requires explicit samples");
    let settings = value(&args, "--settings-dir")
        .map(PathBuf::from)
        .expect("replay requires explicit private settings");
    let root = root.canonicalize().expect("sample root exists");
    assert!(
        root.parent()
            == Some(
                Path::new(r"C:\FilesMate-QA\filesmate-rust-rewrite-20261011\samples")
                    .canonicalize()
                    .unwrap()
                    .as_path()
            )
    );
    assert!(
        root.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("m14-")
    );
    let settings = settings.canonicalize().expect("private settings exist");
    assert!(settings.starts_with(&root) && args.iter().any(|a| a == "--no-legacy-settings"));
    let queue = root.join("replay");
    fs::create_dir(&queue).expect("private replay queue");
    cx.spawn(async move |cx|{
        let mut seq=1u64;let mut last=None;
        loop {
            Timer::after(Duration::from_millis(60)).await;
            let request=queue.join(format!("request-{seq}.json"));
            let Ok(meta)=fs::metadata(&request) else{continue;};
            if meta.len()>16*1024 {break;}
            let Ok(bytes)=fs::read(&request) else{continue;};
            if bytes.len()>16*1024 {break;}
            let result=cx.update(|cx|{
                let before=unsafe{GetForegroundWindow()};
                let result=serde_json::from_slice::<serde_json::Value>(&bytes).map_err(|e|e.to_string()).and_then(|v|run(&v,&mut last,cx));
                serde_json::json!({"sequence":seq,"result":result,"foregroundBefore":before,"foregroundAfter":unsafe{GetForegroundWindow()},"mode":"development feature; GPUI event replay only; no global mouse/key injection, physical hooks or clipboard"})
            });
            let Ok(result)=result else{break;};
            let reply=queue.join(format!("reply-{seq}.json"));
            let temp=queue.join(format!("reply-{seq}.tmp"));
            if fs::write(&temp,serde_json::to_vec(&result).unwrap()).is_err() || fs::rename(temp,reply).is_err(){break;}
            seq+=1;
            if seq>128 {break;}
        }
    }).detach();
}

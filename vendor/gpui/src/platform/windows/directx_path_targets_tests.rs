//! Explicit native GPU regression: hidden owned HWND, no desktop input.
use super::*;
use std::time::Instant;
use windows::{core::{HSTRING, PCWSTR}, Win32::{
    Foundation::{HINSTANCE, LPARAM, LRESULT, WPARAM},
    System::LibraryLoader::GetModuleHandleW,
    UI::WindowsAndMessaging::*,
}};

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}
struct HiddenWindow { hwnd: HWND, class: HSTRING, instance: HINSTANCE }
impl HiddenWindow {
    fn new() -> Self {
        let class = HSTRING::from(format!("FilesMatePathTargetsTest-{}",std::process::id()));
        let instance: HINSTANCE = unsafe { GetModuleHandleW(None).unwrap() }.into();
        let wc = WNDCLASSW { lpfnWndProc:Some(proc),hInstance:instance,lpszClassName:PCWSTR(class.as_ptr()),..Default::default() };
        assert_ne!(unsafe { RegisterClassW(&wc) },0);
        let hwnd=unsafe { CreateWindowExW(WINDOW_EX_STYLE(0),&class,&class,WS_OVERLAPPEDWINDOW,
            -10000,-10000,128,128,None,None,Some(instance),None).unwrap() };
        Self { hwnd,class,instance }
    }
}
impl Drop for HiddenWindow {
    fn drop(&mut self) { unsafe { DestroyWindow(self.hwnd).unwrap();UnregisterClassW(&self.class,Some(self.instance)).unwrap(); } }
}
fn scene(scale:f32, dark:bool, paths:bool, offset:f32) -> Scene {
    let mut scene=Scene::default();
    let bounds=Bounds::new(point(ScaledPixels(0.),ScaledPixels(0.)),size(ScaledPixels(96.*scale),ScaledPixels(80.*scale)));
    scene.insert_primitive(Quad { bounds,content_mask:ContentMask{bounds},
        background:rgb(if dark {0x202020}else{0xf0f0f0}).into(),
        corner_radii:Corners::all(ScaledPixels(7.*scale)),..Default::default() });
    if paths {
        let mut builder=PathBuilder::fill();
        builder.move_to(point(px(16.+offset),px(16.)));
        builder.line_to(point(px(72.+offset),px(16.)));
        builder.line_to(point(px(16.+offset),px(64.)));
        builder.close();
        let mut path=builder.build().unwrap().scale(scale);
        path.content_mask=ContentMask{bounds};path.color=rgb(0xff0000).into();
        scene.insert_primitive(path);
        // A translucent overlapping path exercises combined copy bounds and alpha.
        let mut builder=PathBuilder::fill();
        builder.move_to(point(px(40.),px(30.)));
        builder.line_to(point(px(88.),px(30.)));
        builder.line_to(point(px(88.),px(72.)));
        builder.close();
        let mut path=builder.build().unwrap().scale(scale);
        path.content_mask=ContentMask{bounds:Bounds::new(point(ScaledPixels(0.),ScaledPixels(0.)),size(ScaledPixels(80.*scale),ScaledPixels(80.*scale)))};
        path.color=rgba(0x0055ff80).into();scene.insert_primitive(path);
    }
    scene.finish();scene
}
fn target_ids(r:&DirectXRenderer)->(usize,usize) {
    let p=r.resources.as_ref().unwrap().path_targets.as_ref().unwrap();
    (p.resolved.as_raw() as usize,p.multisampled.as_raw() as usize)
}
fn read_image(r:&DirectXRenderer)->Vec<u8> {
    let source=r.resources.as_ref().unwrap().render_target.as_ref().unwrap();
    let mut desc=D3D11_TEXTURE2D_DESC::default();unsafe{source.GetDesc(&mut desc)};
    desc.Usage=D3D11_USAGE_STAGING;desc.BindFlags=0;desc.CPUAccessFlags=D3D11_CPU_ACCESS_READ.0 as u32;desc.MiscFlags=0;
    let mut staging=None;unsafe{r.devices.device.CreateTexture2D(&desc,None,Some(&mut staging)).unwrap()};let staging=staging.unwrap();
    unsafe{r.devices.device_context.CopyResource(&staging,source)};
    let mut mapped=D3D11_MAPPED_SUBRESOURCE::default();unsafe{r.devices.device_context.Map(&staging,0,D3D11_MAP_READ,0,Some(&mut mapped)).unwrap()};
    let mut data=vec![0;desc.Width as usize*desc.Height as usize*4];
    for y in 0..desc.Height as usize { unsafe{std::ptr::copy_nonoverlapping((mapped.pData as *const u8).add(y*mapped.RowPitch as usize),data.as_mut_ptr().add(y*desc.Width as usize*4),desc.Width as usize*4)}; }
    unsafe{r.devices.device_context.Unmap(&staging,0)};data
}
fn paint_read(r:&mut DirectXRenderer,s:&Scene,edge:u32)->Vec<u8> {
    r.pre_draw().unwrap();r.draw_quads(&s.quads).unwrap();
    r.draw_path_tiles(&s.paths,edge,None).unwrap();
    let image=read_image(r);r.present().unwrap();image
}
fn stats(r:&DirectXRenderer)->serde_json::Value {
    let a=r.devices.adapter.cast::<IDXGIAdapter3>().unwrap();
    let mut local=DXGI_QUERY_VIDEO_MEMORY_INFO::default();let mut nonlocal=DXGI_QUERY_VIDEO_MEMORY_INFO::default();
    unsafe{a.QueryVideoMemoryInfo(0,DXGI_MEMORY_SEGMENT_GROUP_LOCAL,&mut local).unwrap();a.QueryVideoMemoryInfo(0,DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL,&mut nonlocal).unwrap();}
    serde_json::json!({"local_current":local.CurrentUsage,"nonlocal_current":nonlocal.CurrentUsage})
}

#[test]
#[ignore = "Requires Windows D3D11; run explicitly with --ignored --test-threads=1"]
fn lazy_path_targets_native_lifecycle() {
    struct Com;
    impl Drop for Com { fn drop(&mut self){unsafe{windows::Win32::System::Com::CoUninitialize()}} }
    unsafe{windows::Win32::System::Com::CoInitializeEx(None,windows::Win32::System::Com::COINIT_APARTMENTTHREADED).ok().unwrap()};
    let _com=Com;
    let hwnd=HiddenWindow::new();let devices=DirectXDevices::new().unwrap();
    let mut reports=Vec::new();
    for legacy in [false,true] {
        let mut renderer=DirectXRenderer::new(hwnd.hwnd,&devices,legacy,false).unwrap();
        assert!(renderer.resources.as_ref().unwrap().path_targets.is_none());
        for scale in [1.,1.75,2.,1.] {
            renderer.resize(size(DevicePixels((96.*scale) as i32),DevicePixels((80.*scale) as i32))).unwrap();
            let empty=scene(scale,false,false,0.);renderer.draw(&empty).unwrap();
            assert!(renderer.resources.as_ref().unwrap().path_targets.is_none());
            for dark in [false,true] {
                let s=scene(scale,dark,true,0.);let started=Instant::now();renderer.draw(&s).unwrap();let first_ms=started.elapsed().as_secs_f64()*1000.;
                let ids=target_ids(&renderer);let pixels=paint_read(&mut renderer,&s,PATH_TILE_EDGE);
                let width=(96.*scale) as usize;let offset=((24.*scale) as usize*width+(24.*scale) as usize)*4;
                assert!(pixels[offset+2]>230&&pixels[offset]<30&&pixels[offset+1]<30,"filled path missing");
                let mut times=Vec::new();
                for frame in 0..12 {
                    let animated=scene(scale,dark,true,(frame%3) as f32);
                    let start=Instant::now();renderer.draw(&animated).unwrap();times.push(start.elapsed().as_secs_f64()*1000.);
                    assert_eq!(target_ids(&renderer),ids,"per-frame reallocation");
                }
                assert_eq!(paint_read(&mut renderer,&s,PATH_TILE_EDGE),pixels,"animated render failed to return to identical pixels");
                renderer.draw(&empty).unwrap();assert_eq!(target_ids(&renderer),ids,"path-free frame discarded reusable targets");
                let p=renderer.resources.as_ref().unwrap().path_targets.as_ref().unwrap();let mut d=D3D11_TEXTURE2D_DESC::default();unsafe{p.multisampled.GetDesc(&mut d)};
                let (width, height) = ((96.*scale) as u32, (80.*scale) as u32);
                let extent = path_tiles(&s.paths,width,height,PATH_TILE_EDGE).values().next().unwrap().extent();
                assert_eq!((d.Width,d.Height,d.SampleDesc.Count),(extent.0,extent.1,4));
                reports.push(serde_json::json!({"legacy_swap_chain":legacy,"scale":scale,"dark":dark,"first_or_theme_draw_ms":first_ms,"subsequent_submit_present_ms":times,"gpu":stats(&renderer),"pixel_bytes":pixels.len()}));
            }
        }
        // Actual full-size allocation. Compare lazy first use with the same
        // renderer preallocated before the draw timer (an eager control, not
        // a claim that this executable is the old product binary).
        let mut cropped_pixels = None;
        for eager in [false,true] {
            renderer.resize(size(DevicePixels(320),DevicePixels(240))).unwrap();
            renderer.resize(size(DevicePixels(2296),DevicePixels(1376))).unwrap();
            renderer.draw(&scene(1.75,false,false,0.)).unwrap();
            assert!(renderer.resources.as_ref().unwrap().path_targets.is_none());
            let allocated=Instant::now();
            if eager {
                renderer.resources.as_mut().unwrap()
                    .ensure_path_targets(&renderer.devices.device, (2296, 1376)).unwrap();
            }
            let preallocation_ms=allocated.elapsed().as_secs_f64()*1000.;
            let s=scene(1.75,false,true,0.);let first=Instant::now();renderer.draw(&s).unwrap();
            let first_ms=first.elapsed().as_secs_f64()*1000.;let ids=target_ids(&renderer);let mut times=Vec::new();
            for _ in 0..8 {let started=Instant::now();renderer.draw(&s).unwrap();times.push(started.elapsed().as_secs_f64()*1000.);assert_eq!(target_ids(&renderer),ids);}
            let target = renderer.resources.as_ref().unwrap().path_targets.as_ref().unwrap();
            let extent = (target.width, target.height);
            let pixels = paint_read(&mut renderer, &s, PATH_TILE_EDGE);
            if eager {
                assert_eq!(extent, (2296, 1376));
                assert_eq!(cropped_pixels.as_ref().unwrap(), &pixels, "path coverage changed");
            } else {
                assert!(extent.0 <= 192 && extent.1 <= 192, "unexpected target extent {extent:?}");
                cropped_pixels = Some(pixels);
            }
            reports.push(serde_json::json!({"extent":extent,"case":"full_size_first_path","eager_control":eager,"legacy_swap_chain":legacy,"width":2296,"height":1376,"preallocation_ms":preallocation_ms,"first_submit_present_ms":first_ms,"subsequent_submit_present_ms":times,"gpu":stats(&renderer)}));
        }
        renderer.resize(size(DevicePixels(96),DevicePixels(80))).unwrap();
        // Rebuild failure after old resources were released, repeated twice;
        // retry must preserve mode/size and must not double-release COM objects.
        let saved=renderer.hwnd;renderer.hwnd=HWND(std::ptr::null_mut());
        assert!(renderer.handle_device_lost_impl(&devices).is_err());
        assert!(renderer.resources.is_none());
        assert!(renderer.handle_device_lost_impl(&devices).is_err());
        renderer.hwnd=saved;
        let replacement=DirectXDevices::new().unwrap();
        renderer.handle_device_lost_impl(&replacement).unwrap();
        assert_eq!(renderer.disable_direct_composition,legacy);
        assert!(renderer.resources.as_ref().unwrap().path_targets.is_none());
        let s=scene(1.,true,true,0.);renderer.draw(&s).unwrap();assert_eq!(paint_read(&mut renderer,&s,PATH_TILE_EDGE).len(),96*80*4);

        // Paint translucent overlap across both tile seams with the same
        // antialiasing samples, then compare with a single surface.
        renderer.resize(size(DevicePixels(1200),DevicePixels(1000))).unwrap();
        let mut outside_origin = Scene::default();
        let window_bounds = Bounds::new(point(ScaledPixels(0.),ScaledPixels(0.)),size(ScaledPixels(1200.),ScaledPixels(1000.)));
        for (left, top, color) in [(449.,465.,rgba(0xff4000c0)),(500.,480.,rgba(0x0080ff80)),(1000.,700.,rgba(0x00ff00ff))] {
            let mut builder=PathBuilder::fill();
            builder.move_to(point(px(left),px(top)));
            builder.line_to(point(px(left+142.),px(top+30.)));
            builder.line_to(point(px(left+22.),px(top+117.)));
            builder.close();
            let mut path=builder.build().unwrap().scale(1.);
            path.content_mask=ContentMask{bounds:window_bounds};
            path.color=color.into();
            outside_origin.insert_primitive(path);
        }
        outside_origin.finish();
        let tiled=paint_read(&mut renderer,&outside_origin,PATH_TILE_EDGE);
        let targets=renderer.resources.as_ref().unwrap().path_targets.as_ref().unwrap();
        assert!(targets.width<=PATH_TILE_EDGE && targets.height<=PATH_TILE_EDGE);
        let control=paint_read(&mut renderer,&outside_origin,2048);
        assert_eq!(tiled,control,"moving path targets across tile edges altered coverage");
    }
    println!("PATH_TARGET_REPORT {}",serde_json::to_string(&reports).unwrap());
}

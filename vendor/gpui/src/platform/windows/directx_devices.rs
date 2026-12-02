// Modified by the FilesMate contributors.

use anyhow::{Context, Result};
use util::ResultExt;
use windows::Win32::{
    Foundation::HMODULE,
    Graphics::{
        Direct3D::{
            D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL, D3D_FEATURE_LEVEL_10_1,
            D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
        },
        Direct3D11::{
            D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_DEBUG,
            D3D11_FEATURE_D3D10_X_HARDWARE_OPTIONS, D3D11_FEATURE_DATA_D3D10_X_HARDWARE_OPTIONS,
            D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext,
        },
        Dxgi::{
            CreateDXGIFactory2, DXGI_CREATE_FACTORY_DEBUG, DXGI_CREATE_FACTORY_FLAGS,
            DXGI_ADAPTER_DESC1, DXGI_ERROR_NOT_FOUND, IDXGIAdapter1, IDXGIDevice, IDXGIDevice3, IDXGIFactory6,
        },
    },
};
use windows::core::Interface;

#[path = "directx_adapter_policy.rs"]
mod adapter_policy;
use adapter_policy::{Class, Facts, choose, classify, preferred};

pub(crate) fn try_to_recover_from_device_lost<T>(
    mut f: impl FnMut() -> Result<T>,
    on_success: impl FnOnce(T),
    on_error: impl FnOnce(),
) {
    let result = (0..5).find_map(|i| {
        if i > 0 {
            // Add a small delay before retrying
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        f().log_err()
    });

    if let Some(result) = result {
        on_success(result);
    } else {
        on_error();
    }
}

#[derive(Clone)]
pub(crate) struct DirectXDevices {
    pub(crate) adapter: IDXGIAdapter1,
    pub(crate) dxgi_factory: IDXGIFactory6,
    pub(crate) device: ID3D11Device,
    pub(crate) device_context: ID3D11DeviceContext,
    pub(crate) graphics_status: Option<crate::GraphicsRenderingStatus>,
}

impl DirectXDevices {
    pub(crate) fn trim_memory(&self) {
        if let Ok(device) = self.device.cast::<IDXGIDevice3>() {
            unsafe { device.Trim(); }
        }
    }

    pub(crate) fn new() -> Result<Self> {
        let debug_layer_available = check_debug_layer_available();
        let dxgi_factory =
            get_dxgi_factory(debug_layer_available).context("Creating DXGI factory")?;
        let selected = get_selected_device(&dxgi_factory, debug_layer_available)
            .context("Selecting usable Direct3D adapter")?;
        selected.report();
        let SelectedDevice { adapter, device, device_context, graphics_status, .. } = selected;
        Ok(Self {
            adapter,
            dxgi_factory,
            device,
            device_context,
            graphics_status,
        })
    }
}

#[inline]
fn check_debug_layer_available() -> bool {
    #[cfg(debug_assertions)]
    {
        use windows::Win32::Graphics::Dxgi::{DXGIGetDebugInterface1, IDXGIInfoQueue};

        unsafe { DXGIGetDebugInterface1::<IDXGIInfoQueue>(0) }
            .log_err()
            .is_some()
    }
    #[cfg(not(debug_assertions))]
    {
        false
    }
}

#[inline]
fn get_dxgi_factory(debug_layer_available: bool) -> Result<IDXGIFactory6> {
    let factory_flag = if debug_layer_available {
        DXGI_CREATE_FACTORY_DEBUG
    } else {
        #[cfg(debug_assertions)]
        log::warn!(
            "Failed to get DXGI debug interface. DirectX debugging features will be disabled."
        );
        DXGI_CREATE_FACTORY_FLAGS::default()
    };
    unsafe { Ok(CreateDXGIFactory2(factory_flag)?) }
}

struct SelectedDevice {
    index: u32,
    adapter: IDXGIAdapter1,
    device: ID3D11Device,
    device_context: ID3D11DeviceContext,
    feature_level: D3D_FEATURE_LEVEL,
    actual: Option<Facts>,
    hardware_preferred: bool,
    graphics_status: Option<crate::GraphicsRenderingStatus>,
}

fn facts(d: DXGI_ADAPTER_DESC1) -> Facts {
    Facts { vendor: d.VendorId, device: d.DeviceId, flags: d.Flags,
        luid: (d.AdapterLuid.LowPart, d.AdapterLuid.HighPart) }
}

fn safe_adapter_name(description: &[u16]) -> Option<String> {
    let end = description.iter().position(|&u| u == 0).unwrap_or(description.len());
    let name = String::from_utf16_lossy(&description[..end]);
    // Keep this read-only label on one logical line and reject directional overrides.
    let filtered: String = name.chars().filter(|&c| !c.is_control() && !matches!(c,
        '\u{061c}' | '\u{200e}'..='\u{200f}' | '\u{2028}'..='\u{202e}' |
        '\u{2066}'..='\u{2069}' | '\u{fffd}')).collect();
    let mut chars = filtered.trim().chars();
    let mut label: String = chars.by_ref().take(72).collect();
    if chars.next().is_some() {
        label.pop();
        label.push('…');
    }
    (!label.is_empty()).then_some(label)
}

#[cfg(test)]
#[test]
fn rendering_adapter_label_is_display_safe() {
    let raw: Vec<u16> = " \tRTX\u{202e} 5070\r\n\0ignored".encode_utf16().collect();
    assert_eq!(safe_adapter_name(&raw).as_deref(), Some("RTX 5070"));
    assert!(safe_adapter_name(&[0]).is_none());
    let long = vec![u16::from(b'X'); 100];
    assert_eq!(safe_adapter_name(&long).unwrap().chars().count(), 72);
}

fn actual_adapter(device: &ID3D11Device) -> Result<IDXGIAdapter1> {
    let dxgi = device.cast::<IDXGIDevice>()?;
    Ok(unsafe { dxgi.GetAdapter()?.cast()? })
}

impl SelectedDevice {
    fn report(&self) {
        log::info!("Selected Direct3D feature level {:#x}, adapter index {}.",
            self.feature_level.0, self.index);
        // Local opt-in QA receipt, at device selection only; no existing console
        // is opened, and IDs are not published in user-facing Settings.
        if std::env::var_os("FILESMATE_DIAGNOSTIC_GPU_SELECTION").as_deref()
            != Some(std::ffi::OsStr::new("1")) { return; }
        let actual_class = if self.hardware_preferred { "hardware" }
            else if classify(self.actual) == Class::Software { "software" }
            else { "unverified" };
        let actual = self.actual.map(|d| format!(
            r#"{{"vendor":{},"device":{},"flags":{},"luid":[{},{}]}}"#,
            d.vendor, d.device, d.flags, d.luid.0, d.luid.1
        )).unwrap_or_else(|| "null".to_string());
        eprintln!(
            r#"{{"schema":"filesmate_dxgi_selection_v1","pid":{},"adapter_index":{},"feature_level":{},"classification":"{}","fallback":{},"actual_adapter":{}}}"#,
            std::process::id(), self.index, self.feature_level.0, actual_class, !self.hardware_preferred, actual
        );
    }
}

fn get_selected_device(
    dxgi_factory: &IDXGIFactory6,
    debug_layer_available: bool,
) -> Result<SelectedDevice> {
    let mut enumerate_error = None;
    let mut create_error = None;
    let software = if crate::hardware_rendering_enabled() {
        None
    } else {
        let warp=unsafe { dxgi_factory.EnumWarpAdapter::<IDXGIAdapter1>() }
            .context("The requested WARP software renderer is unavailable")?;
        let desc=unsafe { warp.GetDesc1() }.ok().map(facts);
        Some((Class::Software,(0,warp,desc)))
    };
    let adapters = (0..).map_while(|index| {
        let raw = match unsafe { dxgi_factory.EnumAdapters(index) } {
            Ok(raw) => raw,
            Err(error) => {
                if error.code() != DXGI_ERROR_NOT_FOUND {
                    enumerate_error = Some(error);
                }
                return None;
            }
        };
        let adapter = match raw.cast::<IDXGIAdapter1>() {
            Ok(adapter) => adapter,
            Err(error) => {
                log::warn!("DXGI adapter interface unavailable at index {index}: {error}");
                return Some(None);
            }
        };
        let desc = unsafe { adapter.GetDesc1() }.ok().map(facts);
        Some(Some((classify(desc), (index, adapter, desc))))
    }).flatten();
    let candidates=software.into_iter().chain(adapters.take(if crate::hardware_rendering_enabled(){usize::MAX}else{0}));
    let selected = choose(candidates, |(index, requested, requested_desc)| {
        let mut context = None;
        let mut feature_level = D3D_FEATURE_LEVEL::default();
        let made = get_device(&requested, Some(&mut context), Some(&mut feature_level),
                debug_layer_available)
            .and_then(|device| Ok((device, context.context("Direct3D returned no immediate context")?)));
        let (device, device_context) = match made {
            Ok(made) => made,
            Err(error) => {
                log::warn!("Direct3D adapter {index} could not create the required device: {error:#}");
                create_error = Some(error);
                return None;
            }
        };
        let actual_adapter = actual_adapter(&device).ok();
        let actual_desc = actual_adapter.as_ref()
            .and_then(|a| unsafe { a.GetDesc1() }.ok());
        let actual = actual_desc.as_ref().map(|d| facts(*d));
        let hardware_preferred = preferred(requested_desc, actual);
        let graphics_status = actual_desc.as_ref().and_then(|desc| {
            use crate::{GraphicsRenderingKind, GraphicsRenderingStatus};
            let kind = if hardware_preferred {
                GraphicsRenderingKind::Hardware
            } else if classify(actual) == Class::Software {
                GraphicsRenderingKind::Software
            } else {
                return None;
            };
            Some(GraphicsRenderingStatus { kind, adapter_name: safe_adapter_name(&desc.Description) })
        });
        Some((hardware_preferred, SelectedDevice {
            index, adapter: actual_adapter.unwrap_or(requested), device, device_context, feature_level,
            actual, hardware_preferred, graphics_status,
        }))
    });
    selected.ok_or_else(|| {
        create_error.or_else(|| enumerate_error.map(Into::into))
            .unwrap_or_else(|| anyhow::anyhow!("No usable Direct3D adapter"))
    })
}

#[inline]
fn get_device(
    adapter: &IDXGIAdapter1,
    context: Option<*mut Option<ID3D11DeviceContext>>,
    feature_level: Option<*mut D3D_FEATURE_LEVEL>,
    debug_layer_available: bool,
) -> Result<ID3D11Device> {
    let mut device: Option<ID3D11Device> = None;
    let device_flags = if debug_layer_available {
        D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_DEBUG
    } else {
        D3D11_CREATE_DEVICE_BGRA_SUPPORT
    };
    unsafe {
        D3D11CreateDevice(
            adapter,
            D3D_DRIVER_TYPE_UNKNOWN,
            HMODULE::default(),
            device_flags,
            // 4x MSAA is required for Direct3D Feature Level 10.1 or better
            Some(&[
                D3D_FEATURE_LEVEL_11_1,
                D3D_FEATURE_LEVEL_11_0,
                D3D_FEATURE_LEVEL_10_1,
            ]),
            D3D11_SDK_VERSION,
            Some(&mut device),
            feature_level,
            context,
        )?;
    }
    let device = device.context("Direct3D returned no device")?;
    let mut data = D3D11_FEATURE_DATA_D3D10_X_HARDWARE_OPTIONS::default();
    unsafe {
        device
            .CheckFeatureSupport(
                D3D11_FEATURE_D3D10_X_HARDWARE_OPTIONS,
                &mut data as *mut _ as _,
                std::mem::size_of::<D3D11_FEATURE_DATA_D3D10_X_HARDWARE_OPTIONS>() as u32,
            )
            .context("Checking GPU device feature support")?;
    }
    if data
        .ComputeShaders_Plus_RawAndStructuredBuffers_Via_Shader_4_x
        .as_bool()
    {
        Ok(device)
    } else {
        Err(anyhow::anyhow!(
            "Required feature StructuredBuffer is not supported by GPU/driver"
        ))
    }
}

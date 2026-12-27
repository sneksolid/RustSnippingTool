//! D3D11 device and DXGI adapter ownership for UI rendering (Windows 10 22H2+).

use std::fmt;

use windows::Win32::Foundation::{E_INVALIDARG, HMODULE};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL,
    D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_DEBUG, D3D11_CREATE_DEVICE_FLAG,
    D3D11_FORMAT_SUPPORT_DISPLAY, D3D11_FORMAT_SUPPORT_RENDER_TARGET,
    D3D11_FORMAT_SUPPORT_TEXTURE2D, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
    ID3D11DeviceContext,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::{
    DXGI_ADAPTER_DESC1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_ERROR_DEVICE_HUNG,
    DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET, DXGI_ERROR_DRIVER_INTERNAL_ERROR,
    DXGI_ERROR_SDK_COMPONENT_MISSING, IDXGIAdapter, IDXGIAdapter1, IDXGIDevice, IDXGIFactory2,
};
use windows::core::{HRESULT, Interface};

use crate::error::{AppError, Result};
use crate::{log_debug, log_info, log_warn};

const FEATURE_LEVELS_WITH_11_1: [D3D_FEATURE_LEVEL; 4] = [
    D3D_FEATURE_LEVEL_11_1,
    D3D_FEATURE_LEVEL_11_0,
    D3D_FEATURE_LEVEL_10_1,
    D3D_FEATURE_LEVEL_10_0,
];

const FEATURE_LEVELS_NO_11_1: [D3D_FEATURE_LEVEL; 3] = [
    D3D_FEATURE_LEVEL_11_0,
    D3D_FEATURE_LEVEL_10_1,
    D3D_FEATURE_LEVEL_10_0,
];

const REQUIRED_BGRA_SUPPORT: u32 = (D3D11_FORMAT_SUPPORT_TEXTURE2D.0
    | D3D11_FORMAT_SUPPORT_RENDER_TARGET.0
    | D3D11_FORMAT_SUPPORT_DISPLAY.0) as u32;

/// Driver backing the created D3D11 device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriverType {
    Hardware,
    Warp,
}

impl DriverType {
    fn as_d3d(self) -> D3D_DRIVER_TYPE {
        match self {
            Self::Hardware => D3D_DRIVER_TYPE_HARDWARE,
            Self::Warp => D3D_DRIVER_TYPE_WARP,
        }
    }
}

impl fmt::Display for DriverType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Hardware => f.write_str("Hardware"),
            Self::Warp => f.write_str("WARP"),
        }
    }
}

/// Safe metadata snapshot describing the DXGI adapter backing the device.
#[derive(Debug, Clone)]
pub struct AdapterInfo {
    pub description: String,
    pub vendor_id: u32,
    pub device_id: u32,
    pub dedicated_video_memory_bytes: usize,
    pub shared_system_memory_bytes: usize,
    pub software: bool,
    pub luid_low: u32,
    pub luid_high: i32,
}

impl AdapterInfo {
    fn from_desc(desc: &DXGI_ADAPTER_DESC1) -> Self {
        let len = desc
            .Description
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(desc.Description.len());
        let description = String::from_utf16_lossy(&desc.Description[..len])
            .trim()
            .to_owned();

        Self {
            description,
            vendor_id: desc.VendorId,
            device_id: desc.DeviceId,
            dedicated_video_memory_bytes: desc.DedicatedVideoMemory,
            shared_system_memory_bytes: desc.SharedSystemMemory,
            software: desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0,
            luid_low: desc.AdapterLuid.LowPart,
            luid_high: desc.AdapterLuid.HighPart,
        }
    }
}

/// UI-thread-owned D3D11 device, immediate context, and DXGI device.
///
/// Always created with `D3D11_CREATE_DEVICE_BGRA_SUPPORT` and verified against
/// `DXGI_FORMAT_B8G8R8A8_UNORM` format support for Direct2D interop.
pub struct GraphicsDevice {
    context: Option<ID3D11DeviceContext>,
    dxgi_device: Option<IDXGIDevice>,
    dxgi_adapter: Option<IDXGIAdapter>,
    dxgi_factory: Option<IDXGIFactory2>,
    device: Option<ID3D11Device>,
    feature_level: D3D_FEATURE_LEVEL,
    driver_type: DriverType,
    debug_layer: bool,
    adapter_info: AdapterInfo,
}

impl GraphicsDevice {
    /// Creates one candidate device. The caller retries the entire rendering stack with WARP
    /// if any hardware initialization stage fails.
    pub fn create(driver_type: DriverType) -> Result<Self> {
        let want_debug = cfg!(debug_assertions);
        let (device, context, feature_level, driver_type, debug_layer) =
            create_d3d11_device(driver_type, want_debug)?;

        if texture_limit(feature_level).is_none() {
            return Err(AppError::message(
                "D3D11 feature level",
                "unsupported negotiated feature level",
            ));
        }
        verify_bgra_support(&device)?;

        // SAFETY: `device` is a valid, freshly created `ID3D11Device`.
        let dxgi_device: IDXGIDevice = device
            .cast()
            .map_err(|e| AppError::win32("ID3D11Device::cast::<IDXGIDevice>", e))?;

        // SAFETY: `dxgi_device` is a valid `IDXGIDevice`.
        let adapter: IDXGIAdapter = unsafe { dxgi_device.GetAdapter() }
            .map_err(|e| AppError::win32("IDXGIDevice::GetAdapter", e))?;

        let adapter1: IDXGIAdapter1 = adapter
            .cast()
            .map_err(|e| AppError::win32("IDXGIAdapter::cast::<IDXGIAdapter1>", e))?;
        // SAFETY: The adapter is live. Flags distinguish software adapters without
        // relying on vendor names or dedicated VRAM.
        let desc = unsafe { adapter1.GetDesc1() }
            .map_err(|e| AppError::win32("IDXGIAdapter1::GetDesc1", e))?;
        let adapter_info = AdapterInfo::from_desc(&desc);

        // SAFETY: `adapter` was obtained from the DXGI device; its parent is `IDXGIFactory2` on
        // Windows 8+ (hard target is Windows 10 22H2 build 19045).
        let dxgi_factory: IDXGIFactory2 = unsafe { adapter.GetParent() }
            .map_err(|e| AppError::win32("IDXGIAdapter::GetParent::<IDXGIFactory2>", e))?;

        log_info!(
            "D3D11 device initialized: adapter='{}' vendor=0x{:04X} device=0x{:04X} dedicated={}MiB shared={}MiB software={} driver={} feature_level={} debug_layer={} bgra=ok dxgi_factory2=ok",
            adapter_info.description,
            adapter_info.vendor_id,
            adapter_info.device_id,
            adapter_info.dedicated_video_memory_bytes / (1024 * 1024),
            adapter_info.shared_system_memory_bytes / (1024 * 1024),
            adapter_info.software,
            driver_type,
            feature_level_label(feature_level),
            debug_layer,
        );

        Ok(Self {
            context: Some(context),
            dxgi_device: Some(dxgi_device),
            dxgi_adapter: Some(adapter),
            dxgi_factory: Some(dxgi_factory),
            device: Some(device),
            feature_level,
            driver_type,
            debug_layer,
            adapter_info,
        })
    }

    pub fn device(&self) -> Option<&ID3D11Device> {
        self.device.as_ref()
    }

    pub fn context(&self) -> Option<&ID3D11DeviceContext> {
        self.context.as_ref()
    }

    pub fn dxgi_device(&self) -> Option<&IDXGIDevice> {
        self.dxgi_device.as_ref()
    }

    pub fn dxgi_adapter(&self) -> Option<&IDXGIAdapter> {
        self.dxgi_adapter.as_ref()
    }

    pub fn dxgi_factory(&self) -> Option<&IDXGIFactory2> {
        self.dxgi_factory.as_ref()
    }

    pub fn feature_level(&self) -> D3D_FEATURE_LEVEL {
        self.feature_level
    }

    /// D3D11 texture limits depend on the negotiated feature level.
    pub fn maximum_texture_size(&self) -> u32 {
        texture_limit(self.feature_level).expect("validated feature level")
    }

    pub fn feature_level_name(&self) -> &'static str {
        feature_level_label(self.feature_level)
    }

    pub fn driver_type(&self) -> DriverType {
        self.driver_type
    }

    pub fn debug_layer_enabled(&self) -> bool {
        self.debug_layer
    }

    pub fn adapter_info(&self) -> &AdapterInfo {
        &self.adapter_info
    }

    /// Returns `Ok(())` if the device is healthy, or the removal HRESULT if lost.
    pub fn check_device_health(&self) -> Result<()> {
        let Some(device) = self.device.as_ref() else {
            return Err(AppError::message(
                "GraphicsDevice::check_device_health",
                "device already shut down",
            ));
        };

        // SAFETY: `device` is a live `ID3D11Device`.
        unsafe { device.GetDeviceRemovedReason() }
            .map_err(|e| AppError::win32("ID3D11Device::GetDeviceRemovedReason", e))
    }

    /// Returns a concise summary suitable for diagnostics and status display.
    pub fn summary(&self) -> String {
        format!(
            "D3D11 {} {} ({})",
            self.feature_level_name(),
            self.driver_type,
            self.adapter_info.description
        )
    }

    /// Explicitly clears immediate-context state, flushes, and releases COM interfaces in order.
    pub fn shutdown(mut self) {
        self.release_resources();
    }

    fn release_resources(&mut self) {
        if let Some(context) = self.context.take() {
            // SAFETY: Clearing state and flushing before dropping the context releases bound
            // pipeline references cleanly on the owning UI thread.
            unsafe {
                context.ClearState();
                context.Flush();
            }
            drop(context);
            log_debug!("D3D11 immediate context flushed and released");
        }
        if self.dxgi_device.take().is_some() {
            log_debug!("DXGI device interface released");
        }
        if self.dxgi_adapter.take().is_some() {
            log_debug!("DXGI adapter interface released");
        }
        if self.dxgi_factory.take().is_some() {
            log_debug!("DXGI factory2 interface released");
        }
        if self.device.take().is_some() {
            log_debug!("D3D11 device released");
        }
    }
}

impl Drop for GraphicsDevice {
    fn drop(&mut self) {
        self.release_resources();
    }
}

/// Returns `true` for HRESULTs indicating the GPU device was removed or reset.
pub fn is_device_lost_hresult(hr: HRESULT) -> bool {
    matches!(
        hr,
        DXGI_ERROR_DEVICE_REMOVED
            | DXGI_ERROR_DEVICE_RESET
            | DXGI_ERROR_DEVICE_HUNG
            | DXGI_ERROR_DRIVER_INTERNAL_ERROR
    )
}

/// Human-readable name for a Direct3D feature level.
pub fn feature_level_label(level: D3D_FEATURE_LEVEL) -> &'static str {
    match level {
        D3D_FEATURE_LEVEL_11_1 => "11.1",
        D3D_FEATURE_LEVEL_11_0 => "11.0",
        D3D_FEATURE_LEVEL_10_1 => "10.1",
        D3D_FEATURE_LEVEL_10_0 => "10.0",
        _ => "unknown",
    }
}

fn create_d3d11_device(
    driver_type: DriverType,
    try_debug: bool,
) -> Result<(
    ID3D11Device,
    ID3D11DeviceContext,
    D3D_FEATURE_LEVEL,
    DriverType,
    bool,
)> {
    let base_flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT;

    if try_debug {
        let debug_flags = base_flags | D3D11_CREATE_DEVICE_DEBUG;
        match try_create_with_flags(driver_type, debug_flags) {
            Ok((device, context, fl)) => return Ok((device, context, fl, driver_type, true)),
            Err(err) if err.hresult() == Some(DXGI_ERROR_SDK_COMPONENT_MISSING) => {
                log_warn!(
                    "D3D11 debug layer unavailable (DXGI_ERROR_SDK_COMPONENT_MISSING); retrying without debug flag"
                );
            }
            Err(err) => return Err(err),
        }
    }

    let (device, context, fl) = try_create_with_flags(driver_type, base_flags)?;
    Ok((device, context, fl, driver_type, false))
}

fn try_create_with_flags(
    driver_type: DriverType,
    flags: D3D11_CREATE_DEVICE_FLAG,
) -> Result<(ID3D11Device, ID3D11DeviceContext, D3D_FEATURE_LEVEL)> {
    match call_d3d11_create_device(driver_type, flags, &FEATURE_LEVELS_WITH_11_1) {
        Ok(res) => Ok(res),
        Err(err) if err.hresult() == Some(E_INVALIDARG) => {
            log_debug!("D3D11CreateDevice rejected feature level 11.1; retrying from 11.0");
            call_d3d11_create_device(driver_type, flags, &FEATURE_LEVELS_NO_11_1)
        }
        Err(err) => Err(err),
    }
}

fn call_d3d11_create_device(
    driver_type: DriverType,
    flags: D3D11_CREATE_DEVICE_FLAG,
    feature_levels: &[D3D_FEATURE_LEVEL],
) -> Result<(ID3D11Device, ID3D11DeviceContext, D3D_FEATURE_LEVEL)> {
    let mut device: Option<ID3D11Device> = None;
    let mut context: Option<ID3D11DeviceContext> = None;
    let mut created_level = D3D_FEATURE_LEVEL::default();

    // SAFETY: Passing `None` adapter selects the default adapter for `driver_type`; `software`
    // is null for hardware/WARP; output pointers point to valid stack variables.
    unsafe {
        D3D11CreateDevice(
            None,
            driver_type.as_d3d(),
            HMODULE::default(),
            flags,
            Some(feature_levels),
            D3D11_SDK_VERSION,
            Some(&mut device),
            Some(&mut created_level),
            Some(&mut context),
        )
    }
    .map_err(|e| AppError::win32("D3D11CreateDevice", e))?;

    let device = device.ok_or_else(|| {
        AppError::message("D3D11CreateDevice", "succeeded without returning a device")
    })?;
    let context = context.ok_or_else(|| {
        AppError::message(
            "D3D11CreateDevice",
            "succeeded without returning an immediate context",
        )
    })?;

    Ok((device, context, created_level))
}

fn texture_limit(level: D3D_FEATURE_LEVEL) -> Option<u32> {
    match level {
        D3D_FEATURE_LEVEL_10_0 | D3D_FEATURE_LEVEL_10_1 => Some(8192),
        D3D_FEATURE_LEVEL_11_0 | D3D_FEATURE_LEVEL_11_1 => Some(16384),
        _ => None,
    }
}

fn verify_bgra_support(device: &ID3D11Device) -> Result<()> {
    // SAFETY: `device` is a valid `ID3D11Device`.
    let support = unsafe { device.CheckFormatSupport(DXGI_FORMAT_B8G8R8A8_UNORM) }
        .map_err(|e| AppError::win32("CheckFormatSupport(DXGI_FORMAT_B8G8R8A8_UNORM)", e))?;

    if (support & REQUIRED_BGRA_SUPPORT) != REQUIRED_BGRA_SUPPORT {
        return Err(AppError::message(
            "verify_bgra_support",
            format!(
                "device lacks required B8G8R8A8_UNORM support (got 0x{support:08X}, need 0x{REQUIRED_BGRA_SUPPORT:08X})"
            ),
        ));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Dxgi::DXGI_ERROR_UNSUPPORTED;

    #[test]
    fn capability_limits_follow_feature_level_not_adapter_memory() {
        assert_eq!(texture_limit(D3D_FEATURE_LEVEL_10_0), Some(8192));
        assert_eq!(texture_limit(D3D_FEATURE_LEVEL_10_1), Some(8192));
        assert_eq!(texture_limit(D3D_FEATURE_LEVEL_11_0), Some(16384));
        assert_eq!(texture_limit(D3D_FEATURE_LEVEL_11_1), Some(16384));
        assert_eq!(texture_limit(D3D_FEATURE_LEVEL::default()), None);
        let desc = DXGI_ADAPTER_DESC1 {
            DedicatedVideoMemory: 0,
            SharedSystemMemory: 4 * 1024 * 1024 * 1024,
            ..Default::default()
        };
        let integrated = AdapterInfo::from_desc(&desc);
        assert!(!integrated.software);
        assert_eq!(integrated.dedicated_video_memory_bytes, 0);
        let software = AdapterInfo::from_desc(&DXGI_ADAPTER_DESC1 {
            Flags: DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32,
            ..desc
        });
        assert!(software.software);
    }

    #[test]
    fn maps_feature_level_labels() {
        assert_eq!(feature_level_label(D3D_FEATURE_LEVEL_11_1), "11.1");
        assert_eq!(feature_level_label(D3D_FEATURE_LEVEL_11_0), "11.0");
        assert_eq!(feature_level_label(D3D_FEATURE_LEVEL_10_1), "10.1");
        assert_eq!(feature_level_label(D3D_FEATURE_LEVEL_10_0), "10.0");
    }

    #[test]
    fn classifies_device_lost_and_fallback_hresults() {
        assert!(is_device_lost_hresult(DXGI_ERROR_DEVICE_REMOVED));
        assert!(is_device_lost_hresult(DXGI_ERROR_DEVICE_RESET));
        assert!(!is_device_lost_hresult(DXGI_ERROR_UNSUPPORTED));
    }
}

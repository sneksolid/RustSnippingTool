//! Windows 10-compatible Windows Graphics Capture (WGC): capability probe, COM interop,
//! free-threaded D3D11 frame-pool capture, and staging-texture readback into `Bitmap`.

use std::sync::{OnceLock, mpsc};
use std::time::Duration;

use windows::Foundation::Metadata::ApiInformation;
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{
    Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Foundation::{E_INVALIDARG, HMODULE, HWND, POINT};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL,
    D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint,
};
use windows::Win32::System::Com::CoIncrementMTAUsage;
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
use windows::core::{HRESULT, HSTRING, IInspectable, Interface};

use crate::capture::windows_enum::window_visible_bounds;
use crate::capture::{CaptureBackend, CaptureOptions, CaptureOutput};
use crate::error::{AppError, Result};
use crate::image::Bitmap;
use crate::{log_debug, log_warn};

const RPC_E_CHANGED_MODE: HRESULT = HRESULT(0x8001_0106_u32 as i32);
const WGC_FRAME_POOL_BUFFERS: i32 = 2;

/// Default timeout waiting for the first WGC frame to arrive.
pub const DEFAULT_FRAME_TIMEOUT: Duration = Duration::from_secs(3);

/// Runtime WGC capabilities detected on the current OS build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WgcCapabilities {
    /// `GraphicsCaptureSession::IsSupported()` (Windows 10 1903+).
    pub supported: bool,
    /// `IsCursorCaptureEnabled` property available (Windows 10 2004+ / build 19041+).
    pub cursor_capture_enabled_supported: bool,
    /// `IsBorderRequired` property available (Windows 11 / build 20348+; false on Win10 19045).
    pub border_required_supported: bool,
}

impl WgcCapabilities {
    /// Probes WGC support and optional Windows version-gated properties at runtime.
    pub fn probe() -> Result<Self> {
        let supported = GraphicsCaptureSession::IsSupported()
            .map_err(|e| AppError::win32("GraphicsCaptureSession::IsSupported", e))?;

        let class_name = HSTRING::from("Windows.Graphics.Capture.GraphicsCaptureSession");
        let cursor_prop = HSTRING::from("IsCursorCaptureEnabled");
        let border_prop = HSTRING::from("IsBorderRequired");

        let cursor_capture_enabled_supported =
            ApiInformation::IsPropertyPresent(&class_name, &cursor_prop)
                .map_err(|e| AppError::win32("ApiInformation::IsPropertyPresent(cursor)", e))?;
        let border_required_supported =
            ApiInformation::IsPropertyPresent(&class_name, &border_prop)
                .map_err(|e| AppError::win32("ApiInformation::IsPropertyPresent(border)", e))?;

        Ok(Self {
            supported,
            cursor_capture_enabled_supported,
            border_required_supported,
        })
    }
}

/// Keeps the process-wide MTA alive so Windows 10 19045 does not unload `GraphicsCapture.dll`
/// while internal WGC teardown callbacks are still unwinding on thread-pool threads.
static MTA_USAGE_INITIALIZED: OnceLock<Result<()>> = OnceLock::new();

fn ensure_process_mta_alive() -> Result<()> {
    let init = MTA_USAGE_INITIALIZED.get_or_init(|| {
        // SAFETY: `CoIncrementMTAUsage` (Windows 8+) pins the implicit MTA for the process
        // lifetime; intentionally never decremented so `GraphicsCapture.dll` cannot be unloaded
        // prematurely during background WGC thread-pool teardown on Windows 10 19045.
        unsafe { CoIncrementMTAUsage() }
            .map(|_| ())
            .map_err(|e| AppError::win32("CoIncrementMTAUsage", e))
    });
    match init {
        Ok(()) => Ok(()),
        Err(e) => Err(AppError::message("ensure_process_mta_alive", e.to_string())),
    }
}

/// RAII guard initializing WinRT MTA on capture worker threads.
///
/// If the thread is already initialized as STA (e.g., the UI thread), this guard records that it
/// does not own the apartment and leaves it untouched.
pub struct WinRtGuard {
    should_uninitialize: bool,
}

impl WinRtGuard {
    pub fn init_mta() -> Result<Self> {
        ensure_process_mta_alive()?;

        // SAFETY: Balanced with `RoUninitialize` on drop when initialization succeeds.
        match unsafe { RoInitialize(RO_INIT_MULTITHREADED) } {
            Ok(()) => Ok(Self {
                should_uninitialize: true,
            }),
            Err(e) if e.code() == RPC_E_CHANGED_MODE => Ok(Self {
                should_uninitialize: false,
            }),
            Err(e) => Err(AppError::win32("RoInitialize(RO_INIT_MULTITHREADED)", e)),
        }
    }
}

impl Drop for WinRtGuard {
    fn drop(&mut self) {
        if self.should_uninitialize {
            // SAFETY: Paired with successful `RoInitialize` on this same thread.
            unsafe { RoUninitialize() };
        }
    }
}

/// Creates a `GraphicsCaptureItem` for a window using COM interop (Windows 10 1903+).
///
/// Note: `GraphicsCaptureItem::TryCreateFromWindowId` requires build 20348+ and must not be used.
pub fn create_item_for_window(hwnd: HWND) -> Result<GraphicsCaptureItem> {
    let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
        .map_err(|e| AppError::win32("factory::<IGraphicsCaptureItemInterop>", e))?;

    // SAFETY: Caller supplies a valid top-level `HWND`.
    unsafe { interop.CreateForWindow(hwnd) }
        .map_err(|e| AppError::win32("IGraphicsCaptureItemInterop::CreateForWindow", e))
}

/// Creates a `GraphicsCaptureItem` for a monitor using COM interop (Windows 10 1903+).
pub fn create_item_for_monitor(monitor: HMONITOR) -> Result<GraphicsCaptureItem> {
    let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
        .map_err(|e| AppError::win32("factory::<IGraphicsCaptureItemInterop>", e))?;

    // SAFETY: Caller supplies a valid `HMONITOR`.
    unsafe { interop.CreateForMonitor(monitor) }
        .map_err(|e| AppError::win32("IGraphicsCaptureItemInterop::CreateForMonitor", e))
}

/// Returns the primary display monitor handle.
pub fn primary_monitor() -> HMONITOR {
    // SAFETY: `MonitorFromPoint` with `MONITOR_DEFAULTTOPRIMARY` has no preconditions.
    unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) }
}

/// Captures a single monitor frame using WGC and reads it back into a canonical `Bitmap`.
pub fn capture_monitor(monitor: HMONITOR, options: CaptureOptions) -> Result<CaptureOutput> {
    capture_monitor_with_timeout(monitor, options, DEFAULT_FRAME_TIMEOUT)
}

/// Same as `capture_monitor` with an explicit frame arrival timeout.
pub fn capture_monitor_with_timeout(
    monitor: HMONITOR,
    options: CaptureOptions,
    timeout: Duration,
) -> Result<CaptureOutput> {
    let _dpi = crate::platform::display::DpiContext::per_monitor_v2()?;
    let _winrt = WinRtGuard::init_mta()?;
    let caps = WgcCapabilities::probe()?;
    if !caps.supported {
        return Err(AppError::message(
            "wgc::capture_monitor",
            "Windows Graphics Capture is not supported on this system",
        ));
    }

    let (origin_x, origin_y) = monitor_origin(monitor).ok_or_else(|| {
        AppError::message("WGC monitor capture", "monitor is no longer available")
    })?;
    let item = create_item_for_monitor(monitor)?;
    capture_item_once(
        &item,
        (origin_x, origin_y),
        CaptureBackend::WgcMonitor,
        &caps,
        options,
        timeout,
        None,
    )
}

/// Captures a single top-level window frame using WGC and reads it back into a canonical `Bitmap`.
pub fn capture_window(hwnd: HWND, options: CaptureOptions) -> Result<CaptureOutput> {
    capture_window_with_timeout(hwnd, options, DEFAULT_FRAME_TIMEOUT)
}

/// Same as `capture_window` with an explicit frame arrival timeout.
pub fn capture_window_with_timeout(
    hwnd: HWND,
    options: CaptureOptions,
    timeout: Duration,
) -> Result<CaptureOutput> {
    let _dpi = crate::platform::display::DpiContext::per_monitor_v2()?;
    let _winrt = WinRtGuard::init_mta()?;
    let caps = WgcCapabilities::probe()?;
    if !caps.supported {
        return Err(AppError::message(
            "wgc::capture_window",
            "Windows Graphics Capture is not supported on this system",
        ));
    }

    let bounds = window_visible_bounds(hwnd)?;
    let (origin_x, origin_y) = (bounds.x, bounds.y);
    let item = create_item_for_window(hwnd)?;
    capture_item_once(
        &item,
        (origin_x, origin_y),
        CaptureBackend::WgcWindow,
        &caps,
        options,
        timeout,
        None,
    )
}

struct MappedTextureGuard<'a> {
    context: &'a ID3D11DeviceContext,
    texture: &'a ID3D11Texture2D,
}

impl Drop for MappedTextureGuard<'_> {
    fn drop(&mut self) {
        // SAFETY: Balances a successful `ID3D11DeviceContext::Map`.
        unsafe { self.context.Unmap(self.texture, 0) };
    }
}

fn monitor_origin(monitor: HMONITOR) -> Option<(i32, i32)> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `info.cbSize` is initialized and `info` is writable.
    if unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        Some((info.rcMonitor.left, info.rcMonitor.top))
    } else {
        None
    }
}

fn create_capture_d3d11_device(
    forced: Option<D3D_DRIVER_TYPE>,
) -> Result<(ID3D11Device, ID3D11DeviceContext, IDirect3DDevice)> {
    if let Some(driver) = forced {
        return create_capture_device_for(driver);
    }
    match create_capture_device_for(D3D_DRIVER_TYPE_HARDWARE) {
        Ok(device) => Ok(device),
        Err(hardware) => {
            log_warn!("WGC hardware device initialization failed ({hardware}); trying WARP");
            create_capture_device_for(D3D_DRIVER_TYPE_WARP).map_err(|warp| {
                AppError::message(
                    "WGC device initialization",
                    format!("hardware: {hardware}; WARP: {warp}"),
                )
            })
        }
    }
}

fn create_capture_device_for(
    driver: D3D_DRIVER_TYPE,
) -> Result<(ID3D11Device, ID3D11DeviceContext, IDirect3DDevice)> {
    let levels_with_11_1 = [
        D3D_FEATURE_LEVEL_11_1,
        D3D_FEATURE_LEVEL_11_0,
        D3D_FEATURE_LEVEL_10_1,
        D3D_FEATURE_LEVEL_10_0,
    ];
    let levels_no_11_1 = [
        D3D_FEATURE_LEVEL_11_0,
        D3D_FEATURE_LEVEL_10_1,
        D3D_FEATURE_LEVEL_10_0,
    ];
    let (device, context) = match call_d3d11_create(driver, &levels_with_11_1) {
        Ok(pair) => pair,
        Err(err) if err.hresult() == Some(E_INVALIDARG) => {
            call_d3d11_create(driver, &levels_no_11_1)?
        }
        Err(err) => return Err(err),
    };
    let dxgi_device: IDXGIDevice = device
        .cast()
        .map_err(|e| AppError::win32("ID3D11Device::cast::<IDXGIDevice>", e))?;
    // SAFETY: The DXGI device is live and was created with BGRA support.
    let inspectable = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi_device) }
        .map_err(|e| AppError::win32("CreateDirect3D11DeviceFromDXGIDevice", e))?;
    let winrt_device: IDirect3DDevice = inspectable
        .cast()
        .map_err(|e| AppError::win32("cast::<IDirect3DDevice>", e))?;
    Ok((device, context, winrt_device))
}

fn call_d3d11_create(
    driver_type: windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE,
    levels: &[D3D_FEATURE_LEVEL],
) -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    let mut device: Option<ID3D11Device> = None;
    let mut context: Option<ID3D11DeviceContext> = None;
    let mut level = D3D_FEATURE_LEVEL::default();

    // SAFETY: Creates a dedicated one-shot D3D11 device owned by the capture worker thread.
    unsafe {
        D3D11CreateDevice(
            None,
            driver_type,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(levels),
            D3D11_SDK_VERSION,
            Some(&mut device),
            Some(&mut level),
            Some(&mut context),
        )
    }
    .map_err(|e| AppError::win32("D3D11CreateDevice(WGC)", e))?;

    let device =
        device.ok_or_else(|| AppError::message("D3D11CreateDevice(WGC)", "missing device"))?;
    let context = context
        .ok_or_else(|| AppError::message("D3D11CreateDevice(WGC)", "missing immediate context"))?;
    Ok((device, context))
}

fn capture_item_once(
    item: &GraphicsCaptureItem,
    origin: (i32, i32),
    backend: CaptureBackend,
    caps: &WgcCapabilities,
    options: CaptureOptions,
    timeout: Duration,
    forced_driver: Option<D3D_DRIVER_TYPE>,
) -> Result<CaptureOutput> {
    let (origin_x, origin_y) = origin;
    let item_size = item
        .Size()
        .map_err(|e| AppError::win32("GraphicsCaptureItem::Size", e))?;
    if item_size.Width <= 0 || item_size.Height <= 0 {
        return Err(AppError::message(
            "wgc::capture_item_once",
            format!(
                "capture item has empty size {}x{}",
                item_size.Width, item_size.Height
            ),
        ));
    }

    let (d3d_device, d3d_context, winrt_device) = create_capture_d3d11_device(forced_driver)?;

    // Free-threaded pool delivers `FrameArrived` on a thread-pool thread without requiring a
    // DispatcherQueue on the worker.
    let frame_pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
        &winrt_device,
        DirectXPixelFormat::B8G8R8A8UIntNormalized,
        WGC_FRAME_POOL_BUFFERS,
        item_size,
    )
    .map_err(|e| AppError::win32("Direct3D11CaptureFramePool::CreateFreeThreaded", e))?;

    let (tx, rx) = mpsc::sync_channel::<Direct3D11CaptureFrame>(1);
    let handler =
        TypedEventHandler::<Direct3D11CaptureFramePool, IInspectable>::new(move |sender, _| {
            if let Some(pool) = sender.as_ref()
                && let Ok(frame) = pool.TryGetNextFrame()
            {
                let _ = tx.try_send(frame);
            }
            Ok(())
        });

    let token = frame_pool
        .FrameArrived(&handler)
        .map_err(|e| AppError::win32("Direct3D11CaptureFramePool::FrameArrived", e))?;

    let session_result = frame_pool
        .CreateCaptureSession(item)
        .map_err(|e| AppError::win32("Direct3D11CaptureFramePool::CreateCaptureSession", e));
    let session = match session_result {
        Ok(session) => session,
        Err(err) => {
            let _ = frame_pool.RemoveFrameArrived(token);
            let _ = frame_pool.Close();
            return Err(err);
        }
    };

    let mut cursor_applied = false;
    if caps.cursor_capture_enabled_supported {
        if let Err(err) = session.SetIsCursorCaptureEnabled(options.include_cursor) {
            log_warn!("SetIsCursorCaptureEnabled failed ({err}); continuing with system default");
        } else {
            cursor_applied = options.include_cursor;
        }
    }

    // Known Win10 19045 limitation: `IsBorderRequired` requires build 20348+ and is never called
    // without OS support; no undocumented bypass.

    let start_result = session
        .StartCapture()
        .map_err(|e| AppError::win32("GraphicsCaptureSession::StartCapture", e));
    if let Err(err) = start_result {
        let _ = frame_pool.RemoveFrameArrived(token);
        let _ = session.Close();
        let _ = frame_pool.Close();
        return Err(err);
    }

    let frame = match rx.recv_timeout(timeout) {
        Ok(frame) => frame,
        Err(mpsc::RecvTimeoutError::Timeout) => {
            let _ = frame_pool.RemoveFrameArrived(token);
            let _ = session.Close();
            let _ = frame_pool.Close();
            return Err(AppError::message(
                "wgc::capture_item_once",
                format!(
                    "timed out waiting for WGC frame after {}ms",
                    timeout.as_millis()
                ),
            ));
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            let _ = frame_pool.RemoveFrameArrived(token);
            let _ = session.Close();
            let _ = frame_pool.Close();
            return Err(AppError::message(
                "wgc::capture_item_once",
                "WGC frame channel disconnected",
            ));
        }
    };

    let readback_result = read_frame_to_bitmap(&d3d_device, &d3d_context, &frame);

    // Close frame, session, and frame pool immediately after readback.
    let _ = frame.Close();
    let _ = frame_pool.RemoveFrameArrived(token);
    let _ = session.Close();
    let _ = frame_pool.Close();

    let bitmap = readback_result?;
    log_debug!(
        "WGC captured {:?}: {}x{} px origin=({}, {}) stride={} cursor_requested={} cursor_applied={}",
        backend,
        bitmap.width(),
        bitmap.height(),
        origin_x,
        origin_y,
        bitmap.stride(),
        options.include_cursor,
        cursor_applied
    );

    Ok(CaptureOutput {
        bitmap,
        origin_x,
        origin_y,
        backend,
        cursor_composited: cursor_applied,
    })
}

fn read_frame_to_bitmap(
    d3d_device: &ID3D11Device,
    d3d_context: &ID3D11DeviceContext,
    frame: &Direct3D11CaptureFrame,
) -> Result<Bitmap> {
    let surface = frame
        .Surface()
        .map_err(|e| AppError::win32("Direct3D11CaptureFrame::Surface", e))?;
    let content_size = frame
        .ContentSize()
        .map_err(|e| AppError::win32("Direct3D11CaptureFrame::ContentSize", e))?;

    let access: IDirect3DDxgiInterfaceAccess = surface
        .cast()
        .map_err(|e| AppError::win32("surface.cast::<IDirect3DDxgiInterfaceAccess>", e))?;
    // SAFETY: `surface` wraps a D3D11 BGRA8 texture from the capture frame pool.
    let src_texture: ID3D11Texture2D = unsafe { access.GetInterface() }
        .map_err(|e| AppError::win32("IDirect3DDxgiInterfaceAccess::GetInterface", e))?;

    let mut src_desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: `src_texture` is valid and `src_desc` is writable.
    unsafe { src_texture.GetDesc(&mut src_desc) };

    if src_desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM {
        return Err(AppError::message(
            "wgc::read_frame_to_bitmap",
            format!("unexpected WGC surface format {:?}", src_desc.Format),
        ));
    }

    let (copy_w, copy_h) = clamp_content_size(
        src_desc.Width,
        src_desc.Height,
        content_size.Width,
        content_size.Height,
    )?;
    Bitmap::validate_dimensions(copy_w, copy_h)?;

    let staging_desc = D3D11_TEXTURE2D_DESC {
        Width: src_desc.Width,
        Height: src_desc.Height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_STAGING,
        BindFlags: 0,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        MiscFlags: 0,
    };

    let mut staging: Option<ID3D11Texture2D> = None;
    // SAFETY: Valid staging descriptor matching source texture dimensions/format.
    unsafe { d3d_device.CreateTexture2D(&staging_desc, None, Some(&mut staging)) }
        .map_err(|e| AppError::win32("ID3D11Device::CreateTexture2D(staging)", e))?;
    let staging = staging.ok_or_else(|| {
        AppError::message(
            "wgc::read_frame_to_bitmap",
            "CreateTexture2D returned null staging texture",
        )
    })?;

    // SAFETY: Both textures share identical dimensions and format on the same D3D11 device.
    unsafe { d3d_context.CopyResource(&staging, &src_texture) };

    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    // SAFETY: `staging` was created with `D3D11_USAGE_STAGING | D3D11_CPU_ACCESS_READ`.
    unsafe { d3d_context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)) }
        .map_err(|e| AppError::win32("ID3D11DeviceContext::Map", e))?;
    let _unmap_guard = MappedTextureGuard {
        context: d3d_context,
        texture: &staging,
    };

    if mapped.pData.is_null() {
        return Err(AppError::message(
            "wgc::read_frame_to_bitmap",
            "mapped staging texture returned null pointer",
        ));
    }

    let src_pitch = mapped.RowPitch as usize;
    let total_src_bytes = src_pitch
        .checked_mul(src_desc.Height as usize)
        .ok_or_else(|| AppError::message("wgc::read_frame_to_bitmap", "staging pitch overflow"))?;

    // SAFETY: `mapped.pData` stays valid for `total_src_bytes` until `_unmap_guard` drops.
    let src_bytes =
        unsafe { std::slice::from_raw_parts(mapped.pData.cast::<u8>(), total_src_bytes) };
    Bitmap::from_raw_rows(copy_w, copy_h, src_pitch, src_bytes)
}

fn clamp_content_size(
    tex_w: u32,
    tex_h: u32,
    content_w: i32,
    content_h: i32,
) -> Result<(u32, u32)> {
    if tex_w == 0 || tex_h == 0 {
        return Err(AppError::message(
            "wgc::clamp_content_size",
            "WGC texture has zero dimension",
        ));
    }
    let w = if content_w > 0 {
        (content_w as u32).min(tex_w)
    } else {
        tex_w
    };
    let h = if content_h > 0 {
        (content_h as u32).min(tex_h)
    } else {
        tex_h
    };
    Ok((w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires an interactive desktop; probes WGC with a forced WARP device"]
    fn captures_monitor_with_warp() -> Result<()> {
        let _winrt = WinRtGuard::init_mta()?;
        let caps = WgcCapabilities::probe()?;
        if !caps.supported {
            return Err(AppError::message("WGC WARP probe", "WGC is unavailable"));
        }
        let monitor = primary_monitor();
        let origin = monitor_origin(monitor)
            .ok_or_else(|| AppError::message("WGC WARP probe", "monitor unavailable"))?;
        let item = create_item_for_monitor(monitor)?;
        let output = capture_item_once(
            &item,
            origin,
            CaptureBackend::WgcMonitor,
            &caps,
            CaptureOptions {
                include_cursor: false,
            },
            DEFAULT_FRAME_TIMEOUT,
            Some(D3D_DRIVER_TYPE_WARP),
        )?;
        output.bitmap.validate()?;
        println!(
            "WGC WARP capture: {}x{}",
            output.bitmap.width(),
            output.bitmap.height()
        );
        Ok(())
    }

    #[test]
    fn clamps_wgc_content_size_to_texture_bounds() {
        assert_eq!(
            clamp_content_size(2560, 1440, 2560, 1440).unwrap(),
            (2560, 1440)
        );
        assert_eq!(clamp_content_size(1024, 768, 900, 550).unwrap(), (900, 550));
        assert_eq!(clamp_content_size(800, 600, 999, 777).unwrap(), (800, 600));
        assert_eq!(clamp_content_size(800, 600, 0, -1).unwrap(), (800, 600));
        assert!(clamp_content_size(0, 600, 100, 100).is_err());
    }

    #[test]
    fn probes_wgc_capabilities_and_monitor_interop_on_win10() {
        let _winrt = WinRtGuard::init_mta().expect("WinRT init");
        let caps = WgcCapabilities::probe().expect("WGC capability probe");
        assert!(caps.supported, "WGC must be supported on Windows 10 22H2");
        assert!(
            caps.cursor_capture_enabled_supported,
            "IsCursorCaptureEnabled must be present on build 19041+"
        );
        let item = create_item_for_monitor(primary_monitor()).expect("CreateForMonitor interop");
        let size = item.Size().expect("item.Size()");
        println!(
            "WGC probe: supported={} cursor_capture_enabled={} border_required={} primary_monitor={}x{}",
            caps.supported,
            caps.cursor_capture_enabled_supported,
            caps.border_required_supported,
            size.Width,
            size.Height
        );
        assert!(size.Width > 0 && size.Height > 0);
    }

    #[test]
    fn captures_real_primary_monitor_via_wgc_and_staging_readback() {
        let out = capture_monitor(
            primary_monitor(),
            CaptureOptions {
                include_cursor: false,
            },
        )
        .expect("WGC monitor capture");

        assert_eq!(out.backend, CaptureBackend::WgcMonitor);
        assert_eq!(out.bitmap.stride(), out.bitmap.width() as usize * 4);
        assert!(out.bitmap.width() > 0 && out.bitmap.height() > 0);
        out.bitmap.validate().expect("valid canonical bitmap");
        println!(
            "WGC monitor capture: {}x{} px origin=({}, {}) stride={} fully_opaque={}",
            out.bitmap.width(),
            out.bitmap.height(),
            out.origin_x,
            out.origin_y,
            out.bitmap.stride(),
            out.bitmap.is_fully_opaque()
        );
    }
}

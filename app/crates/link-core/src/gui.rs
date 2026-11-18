//! GUI capabilities (Phase 3, DESIGN.md capability levels 4-5):
//! a UI Automation snapshot of the foreground window and a GDI
//! screenshot of the virtual desktop. Both run on the device,
//! gated by the `gui` tier in device.rs exactly like exec; this
//! module only does the platform work.
//!
//! UIA node JSON shape (stable contract, SPEC_PHASE3_GUI.md):
//! `{name, control_type, automation_id, class_name,
//!   rect: [x, y, w, h], enabled, offscreen, children: [...]}`.
//! The walk is capped (default 400 nodes); `truncated` reports
//! whether the cap cut the walk short.
//!
//! Windows code sits behind `#[cfg(windows)]`; every other
//! platform gets the clean error `gui not supported on this
//! platform` so callers can tell "device cannot" apart from a
//! refusal. UIA/GDI calls run inside `tokio::task::spawn_blocking`
//! with COM initialized on that thread (UIA is COM; it must never
//! run on an async worker thread).

pub const DEFAULT_MAX_NODES: u32 = 400;
pub const DEFAULT_MAX_WIDTH: u32 = 1280;
pub const UNSUPPORTED: &str = "gui not supported on this platform";

/// Outcome of a successful UIA snapshot: the tree JSON plus walk
/// statistics (the only parts the audit log may record).
pub struct UiaOutcome {
    pub json: String,
    pub node_count: u32,
    pub truncated: bool,
}

/// Outcome of a successful screenshot: PNG bytes plus the encoded
/// image's dimensions (after downscale).
pub struct ShotOutcome {
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

pub async fn uia_snapshot(max_nodes: Option<u32>) -> Result<UiaOutcome, String> {
    let cap = max_nodes.filter(|n| *n > 0).unwrap_or(DEFAULT_MAX_NODES);
    imp::uia_snapshot(cap).await
}

pub async fn screenshot(max_width: Option<u32>) -> Result<ShotOutcome, String> {
    let max_width = max_width.filter(|n| *n > 0).unwrap_or(DEFAULT_MAX_WIDTH);
    imp::screenshot(max_width).await
}

/// Standard base64 (RFC 4648, padded). Hand-rolled so the link
/// core needs no extra dependency for one codec; the CLI decodes
/// screenshot payloads with the matching decoder.
pub fn base64_encode(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0] as u32,
            *chunk.get(1).unwrap_or(&0) as u32,
            *chunk.get(2).unwrap_or(&0) as u32,
        ];
        let n = (b[0] << 16) | (b[1] << 8) | b[2];
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

pub fn base64_decode(s: &str) -> Result<Vec<u8>, String> {
    fn val(c: u8) -> Result<u32, String> {
        match c {
            b'A'..=b'Z' => Ok((c - b'A') as u32),
            b'a'..=b'z' => Ok((c - b'a' + 26) as u32),
            b'0'..=b'9' => Ok((c - b'0' + 52) as u32),
            b'+' => Ok(62),
            b'/' => Ok(63),
            _ => Err(format!("invalid base64 byte: {c:#x}")),
        }
    }
    let bytes: Vec<u8> = s.bytes().filter(|c| !c.is_ascii_whitespace()).collect();
    if bytes.len() % 4 != 0 {
        return Err("invalid base64 length".into());
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for chunk in bytes.chunks(4) {
        let pad = chunk.iter().filter(|&&c| c == b'=').count();
        let mut n: u32 = 0;
        for (i, &c) in chunk.iter().enumerate() {
            let v = if c == b'=' { 0 } else { val(c)? };
            n |= v << (18 - 6 * i);
        }
        out.push((n >> 16) as u8);
        if pad < 2 {
            out.push((n >> 8) as u8);
        }
        if pad < 1 {
            out.push(n as u8);
        }
    }
    Ok(out)
}

#[cfg(not(windows))]
mod imp {
    use super::{ShotOutcome, UiaOutcome, UNSUPPORTED};

    pub async fn uia_snapshot(_cap: u32) -> Result<UiaOutcome, String> {
        Err(UNSUPPORTED.into())
    }

    pub async fn screenshot(_max_width: u32) -> Result<ShotOutcome, String> {
        Err(UNSUPPORTED.into())
    }
}

#[cfg(windows)]
mod imp {
    use super::{ShotOutcome, UiaOutcome};
    use serde_json::{json, Value};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_MULTITHREADED,
    };
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationTreeWalker,
    };

    /// Recursion guard for pathological trees; hitting it also
    /// marks the snapshot truncated.
    const MAX_DEPTH: u32 = 64;

    pub async fn uia_snapshot(cap: u32) -> Result<UiaOutcome, String> {
        tokio::task::spawn_blocking(move || uia_blocking(cap))
            .await
            .map_err(|e| format!("gui task failed: {e}"))?
    }

    pub async fn screenshot(max_width: u32) -> Result<ShotOutcome, String> {
        tokio::task::spawn_blocking(move || screenshot_blocking(max_width))
            .await
            .map_err(|e| format!("gui task failed: {e}"))?
    }

    fn init_com() {
        // UIA is COM. RPC_E_CHANGED_MODE (already initialized with
        // another model) is not fatal for our read-only use.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
    }

    fn uia_blocking(cap: u32) -> Result<UiaOutcome, String> {
        init_com();
        let result = unsafe { uia_inner(cap) };
        unsafe { CoUninitialize() };
        result
    }

    unsafe fn uia_inner(cap: u32) -> Result<UiaOutcome, String> {
        let automation: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| format!("uia automation unavailable: {e}"))?;
        // Foreground window first; the desktop root is the
        // documented fallback when there is no foreground window
        // (or it vanished between the two calls).
        let root = foreground_element(&automation)
            .or_else(|| automation.GetRootElement().ok())
            .ok_or("uia: no root element available")?;
        let walker = automation
            .RawViewWalker()
            .map_err(|e| format!("uia walker unavailable: {e}"))?;
        let mut state = WalkState {
            count: 0,
            cap,
            truncated: false,
        };
        let tree = walk(&walker, &root, 0, &mut state);
        Ok(UiaOutcome {
            json: tree.to_string(),
            node_count: state.count,
            truncated: state.truncated,
        })
    }

    unsafe fn foreground_element(automation: &IUIAutomation) -> Option<IUIAutomationElement> {
        use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() {
            return None;
        }
        automation.ElementFromHandle(hwnd).ok()
    }

    struct WalkState {
        count: u32,
        cap: u32,
        truncated: bool,
    }

    unsafe fn walk(
        walker: &IUIAutomationTreeWalker,
        el: &IUIAutomationElement,
        depth: u32,
        state: &mut WalkState,
    ) -> Value {
        state.count += 1;
        let rect = el.CurrentBoundingRectangle().unwrap_or_default();
        let mut node = json!({
            "name": el.CurrentName().map(|s| s.to_string()).unwrap_or_default(),
            "control_type": control_type_name(
                el.CurrentControlType().map(|t| t.0).unwrap_or(0)
            ),
            "automation_id": el
                .CurrentAutomationId()
                .map(|s| s.to_string())
                .unwrap_or_default(),
            "class_name": el
                .CurrentClassName()
                .map(|s| s.to_string())
                .unwrap_or_default(),
            "rect": [
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top
            ],
            "enabled": el.CurrentIsEnabled().map(|b| b.as_bool()).unwrap_or(false),
            "offscreen": el
                .CurrentIsOffscreen()
                .map(|b| b.as_bool())
                .unwrap_or(false),
            "children": [],
        });
        let mut children = Vec::new();
        if depth < MAX_DEPTH {
            let mut next = walker.GetFirstChildElement(el).ok();
            while let Some(child) = next {
                if state.count >= state.cap {
                    state.truncated = true;
                    break;
                }
                children.push(walk(walker, &child, depth + 1, state));
                next = walker.GetNextSiblingElement(&child).ok();
            }
        } else if walker.GetFirstChildElement(el).is_ok() {
            state.truncated = true;
        }
        node["children"] = Value::Array(children);
        node
    }

    /// UIA control type ids (Win32 UIA_ControlTypePropertyId
    /// values) to their stable names.
    fn control_type_name(id: i32) -> String {
        match id {
            50000 => "Button".into(),
            50001 => "Calendar".into(),
            50002 => "CheckBox".into(),
            50003 => "ComboBox".into(),
            50004 => "Edit".into(),
            50005 => "Hyperlink".into(),
            50006 => "Image".into(),
            50007 => "ListItem".into(),
            50008 => "List".into(),
            50009 => "Menu".into(),
            50010 => "MenuBar".into(),
            50011 => "MenuItem".into(),
            50012 => "ProgressBar".into(),
            50013 => "RadioButton".into(),
            50014 => "ScrollBar".into(),
            50015 => "Slider".into(),
            50016 => "Spinner".into(),
            50017 => "StatusBar".into(),
            50018 => "Tab".into(),
            50019 => "TabItem".into(),
            50020 => "Text".into(),
            50021 => "ToolBar".into(),
            50022 => "ToolTip".into(),
            50023 => "Tree".into(),
            50024 => "TreeItem".into(),
            50025 => "Custom".into(),
            50026 => "Group".into(),
            50027 => "Thumb".into(),
            50028 => "DataGrid".into(),
            50029 => "DataItem".into(),
            50030 => "Document".into(),
            50031 => "SplitButton".into(),
            50032 => "Window".into(),
            50033 => "Pane".into(),
            50034 => "Header".into(),
            50035 => "HeaderItem".into(),
            50036 => "Table".into(),
            50037 => "TitleBar".into(),
            50038 => "Separator".into(),
            50039 => "SemanticZoom".into(),
            50040 => "AppBar".into(),
            other => format!("Unknown({other})"),
        }
    }

    fn screenshot_blocking(max_width: u32) -> Result<ShotOutcome, String> {
        init_com();
        let result = unsafe { gdi_capture(max_width) };
        unsafe { CoUninitialize() };
        result
    }

    unsafe fn gdi_capture(max_width: u32) -> Result<ShotOutcome, String> {
        use windows::Win32::Graphics::Gdi::{GetDC, ReleaseDC};
        use windows::Win32::UI::WindowsAndMessaging::{
            GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
            SM_YVIRTUALSCREEN,
        };

        let x = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let y = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let w = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let h = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        if w <= 0 || h <= 0 {
            return Err("screenshot: virtual screen size unavailable".into());
        }
        let screen_dc = GetDC(None);
        if screen_dc.0.is_null() {
            return Err("screenshot: GetDC failed".into());
        }
        let shot = gdi_capture_with_dc(screen_dc, x, y, w, h, max_width);
        let _ = ReleaseDC(None, screen_dc);
        shot
    }

    unsafe fn gdi_capture_with_dc(
        screen_dc: windows::Win32::Graphics::Gdi::HDC,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        max_width: u32,
    ) -> Result<ShotOutcome, String> {
        use image::ImageEncoder as _;
        use std::ffi::c_void;
        use windows::Win32::Graphics::Gdi::{
            BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject,
            GetDIBits, SelectObject, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS,
            HGDIOBJ, SRCCOPY,
        };

        let mem_dc = CreateCompatibleDC(Some(screen_dc));
        if mem_dc.0.is_null() {
            return Err("screenshot: CreateCompatibleDC failed".into());
        }
        let bmp = CreateCompatibleBitmap(screen_dc, w, h);
        if bmp.0.is_null() {
            let _ = DeleteDC(mem_dc);
            return Err("screenshot: CreateCompatibleBitmap failed".into());
        }
        let old = SelectObject(mem_dc, HGDIOBJ(bmp.0));
        let blit = BitBlt(mem_dc, 0, 0, w, h, Some(screen_dc), x, y, SRCCOPY);
        let _ = SelectObject(mem_dc, old);
        if blit.is_err() {
            let _ = DeleteObject(HGDIOBJ(bmp.0));
            let _ = DeleteDC(mem_dc);
            return Err("screenshot: BitBlt failed".into());
        }
        let mut bmi = BITMAPINFO::default();
        bmi.bmiHeader = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            // Negative height: top-down row order.
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        };
        let mut buf = vec![0u8; (w as usize) * (h as usize) * 4];
        let lines = GetDIBits(
            mem_dc,
            bmp,
            0,
            h as u32,
            Some(buf.as_mut_ptr() as *mut c_void),
            &mut bmi,
            DIB_RGB_COLORS,
        );
        let _ = DeleteObject(HGDIOBJ(bmp.0));
        let _ = DeleteDC(mem_dc);
        if lines == 0 {
            return Err("screenshot: GetDIBits failed".into());
        }
        // GDI hands back BGRA; the image crate wants RGBA.
        for px in buf.chunks_exact_mut(4) {
            px.swap(0, 2);
        }
        let img = image::RgbaImage::from_raw(w as u32, h as u32, buf)
            .ok_or("screenshot: pixel buffer size mismatch")?;
        let img = if w as u32 > max_width {
            let nh = ((h as u64) * (max_width as u64) / (w as u64)).max(1) as u32;
            image::imageops::resize(
                &img,
                max_width,
                nh,
                image::imageops::FilterType::Triangle,
            )
        } else {
            img
        };
        let mut png: Vec<u8> = Vec::new();
        let encoder = image::codecs::png::PngEncoder::new(&mut png);
        encoder
            .write_image(
                &img,
                img.width(),
                img.height(),
                image::ExtendedColorType::Rgba8,
            )
            .map_err(|e| format!("screenshot: png encode failed: {e}"))?;
        Ok(ShotOutcome {
            png,
            width: img.width(),
            height: img.height(),
        })
    }
}

//! Desktop screen capture (Win32 GDI), frame-diff filtering, Set-of-Mark overlays,
//! and 720p JPEG encoding for Rolling Vision.

use fero_protocol::interaction::InteractionRect;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::{resize, FilterType};
use image::{Rgb, RgbImage};
use serde::{Deserialize, Serialize};

use crate::error::{CoreError, Result};

/// Result of a screen capture + frame-diff check.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CaptureResult {
    pub unchanged: bool,
    pub width: u32,
    pub height: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jpeg_base64: Option<String>,
    pub diff_score: f64,
}

/// Fast normalized L1 sampled pixel difference (`0.0..=1.0`).
/// Returns `1.0` if buffer lengths differ or are empty.
pub fn compute_frame_diff(prev: &[u8], curr: &[u8]) -> f64 {
    if prev.is_empty() || prev.len() != curr.len() {
        return 1.0;
    }

    let step = 16usize;
    let mut sum: u64 = 0;
    let mut count: u64 = 0;

    let mut i = 0usize;
    while i < prev.len() {
        sum += prev[i].abs_diff(curr[i]) as u64;
        count += 1;
        i += step;
    }

    if count == 0 {
        return 1.0;
    }
    (sum as f64 / (count as f64 * 255.0)).clamp(0.0, 1.0)
}

/// Standard RFC 4648 base64 encoder with no external dependency.
pub fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as usize;
        let b1 = if chunk.len() > 1 {
            chunk[1] as usize
        } else {
            0
        };
        let b2 = if chunk.len() > 2 {
            chunk[2] as usize
        } else {
            0
        };
        let n = (b0 << 16) | (b1 << 8) | b2;

        out.push(TABLE[(n >> 18) & 0x3F] as char);
        out.push(TABLE[(n >> 12) & 0x3F] as char);
        if chunk.len() > 1 {
            out.push(TABLE[(n >> 6) & 0x3F] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[n & 0x3F] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// Convert BGRA pixels to RGB, optionally draw 2px Set-of-Mark bounding boxes,
/// resize proportionally if wider than `max_width`, and encode as JPEG.
pub fn encode_jpeg_scaled(
    bgra: &[u8],
    src_w: u32,
    src_h: u32,
    max_width: u32,
    quality: u8,
    som_boxes: &[(String, InteractionRect)],
) -> Result<(u32, u32, Vec<u8>)> {
    if src_w == 0 || src_h == 0 {
        return Err(CoreError::InvalidParams(
            "capture dimensions must be non-zero".into(),
        ));
    }
    let expected_len = (src_w as usize)
        .checked_mul(src_h as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| CoreError::InvalidParams("image dimensions overflow".into()))?;
    if bgra.len() < expected_len {
        return Err(CoreError::InvalidParams(format!(
            "pixel buffer too small: got {}, expected {}",
            bgra.len(),
            expected_len
        )));
    }

    let mut rgb = Vec::with_capacity((src_w as usize) * (src_h as usize) * 3);
    for px in bgra[..expected_len].chunks_exact(4) {
        // Win32 GDI BI_RGB 32-bit is BGRA in little-endian memory order.
        rgb.push(px[2]);
        rgb.push(px[1]);
        rgb.push(px[0]);
    }

    let mut img = RgbImage::from_raw(src_w, src_h, rgb)
        .ok_or_else(|| CoreError::InvalidParams("failed to construct RgbImage".into()))?;

    const SOM_PALETTE: [[u8; 3]; 6] = [
        [59, 130, 246], // #3b82f6
        [6, 182, 212],  // #06b6d4
        [139, 92, 246], // #8b5cf6
        [245, 158, 11], // #f59e0b
        [16, 185, 129], // #10b981
        [236, 72, 153], // #ec4899
    ];

    for (idx, (_id, rect)) in som_boxes.iter().enumerate() {
        let color = Rgb(SOM_PALETTE[idx % SOM_PALETTE.len()]);
        draw_rect_outline(&mut img, rect, color, 2);
    }

    let final_img = if max_width > 0 && src_w > max_width {
        let scale = max_width as f64 / src_w as f64;
        let new_h = ((src_h as f64) * scale).round().max(1.0) as u32;
        resize(&img, max_width, new_h, FilterType::Triangle)
    } else {
        img
    };

    let out_w = final_img.width();
    let out_h = final_img.height();
    let mut jpeg_bytes = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut jpeg_bytes, quality.clamp(35, 95));
    encoder
        .encode_image(&final_img)
        .map_err(|e| CoreError::Hook(format!("JPEG encode failed: {e}")))?;

    Ok((out_w, out_h, jpeg_bytes))
}

fn draw_rect_outline(img: &mut RgbImage, rect: &InteractionRect, color: Rgb<u8>, thickness: u32) {
    let w = img.width() as i32;
    let h = img.height() as i32;
    if w <= 0 || h <= 0 || rect.width <= 0.0 || rect.height <= 0.0 {
        return;
    }

    let x0 = (rect.x.round() as i32).clamp(0, w - 1);
    let y0 = (rect.y.round() as i32).clamp(0, h - 1);
    let x1 = ((rect.x + rect.width).round() as i32).clamp(0, w - 1);
    let y1 = ((rect.y + rect.height).round() as i32).clamp(0, h - 1);
    let t = thickness as i32;

    for offset in 0..t {
        let top = (y0 + offset).clamp(0, h - 1);
        let bot = (y1 - offset).clamp(0, h - 1);
        for x in x0..=x1 {
            img.put_pixel(x as u32, top as u32, color);
            img.put_pixel(x as u32, bot as u32, color);
        }

        let left = (x0 + offset).clamp(0, w - 1);
        let right = (x1 - offset).clamp(0, w - 1);
        for y in y0..=y1 {
            img.put_pixel(left as u32, y as u32, color);
            img.put_pixel(right as u32, y as u32, color);
        }
    }
}

/// Capture the full virtual desktop (or a specific `window_rect`) as raw BGRA pixels.
#[cfg(windows)]
pub fn capture_screen_region(window_rect: Option<InteractionRect>) -> Result<(u32, u32, Vec<u8>)> {
    use windows::Win32::Graphics::Gdi::{
        BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC,
        GetDIBits, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
        HBITMAP, HDC, HGDIOBJ, SRCCOPY,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, SM_CXSCREEN, SM_CXVIRTUALSCREEN, SM_CYSCREEN, SM_CYVIRTUALSCREEN,
        SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    };

    struct ScreenDcGuard(HDC);
    impl Drop for ScreenDcGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                // SAFETY: `self.0` was obtained from `GetDC(None)`.
                unsafe {
                    ReleaseDC(None, self.0);
                }
            }
        }
    }

    struct MemDcGuard(HDC);
    impl Drop for MemDcGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                // SAFETY: `self.0` was created via `CreateCompatibleDC`.
                unsafe {
                    let _ = DeleteDC(self.0);
                }
            }
        }
    }

    struct BitmapGuard(HBITMAP);
    impl Drop for BitmapGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                // SAFETY: `self.0` was created via `CreateCompatibleBitmap` and is no longer selected.
                unsafe {
                    let _ = DeleteObject(HGDIOBJ(self.0 .0));
                }
            }
        }
    }

    let (x, y, w, h) = if let Some(r) = window_rect {
        (
            r.x.round() as i32,
            r.y.round() as i32,
            r.width.round().max(1.0) as i32,
            r.height.round().max(1.0) as i32,
        )
    } else {
        // SAFETY: `GetSystemMetrics` is safe to call with standard metric indices.
        let vx = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
        let vy = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
        let vw = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
        let vh = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
        if vw > 0 && vh > 0 {
            (vx, vy, vw, vh)
        } else {
            let sw = unsafe { GetSystemMetrics(SM_CXSCREEN) }.max(1);
            let sh = unsafe { GetSystemMetrics(SM_CYSCREEN) }.max(1);
            (0, 0, sw, sh)
        }
    };

    // SAFETY: `GetDC(None)` retrieves the virtual screen DC.
    let screen_dc = ScreenDcGuard(unsafe { GetDC(None) });
    if screen_dc.0.is_invalid() {
        return Err(CoreError::Hook("GetDC(None) returned invalid HDC".into()));
    }

    // SAFETY: Creating a memory DC compatible with `screen_dc.0`.
    let mem_dc = MemDcGuard(unsafe { CreateCompatibleDC(Some(screen_dc.0)) });
    if mem_dc.0.is_invalid() {
        return Err(CoreError::Hook("CreateCompatibleDC failed".into()));
    }

    // SAFETY: Creating a compatible bitmap of size `w x h`.
    let bmp = BitmapGuard(unsafe { CreateCompatibleBitmap(screen_dc.0, w, h) });
    if bmp.0.is_invalid() {
        return Err(CoreError::Hook("CreateCompatibleBitmap failed".into()));
    }

    // SAFETY: Selecting `bmp.0` into `mem_dc.0` and saving previous GDI object.
    let prev_obj = unsafe { SelectObject(mem_dc.0, HGDIOBJ(bmp.0 .0)) };
    // SAFETY: Copying pixels from `screen_dc.0` to `mem_dc.0`.
    let blt_res = unsafe { BitBlt(mem_dc.0, 0, 0, w, h, Some(screen_dc.0), x, y, SRCCOPY) };
    // SAFETY: Restoring the original GDI object before `BitmapGuard` deletes `bmp.0`.
    unsafe {
        SelectObject(mem_dc.0, prev_obj);
    }
    blt_res.map_err(|e| CoreError::Hook(format!("BitBlt failed: {e}")))?;

    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h, // negative height -> top-down DIB
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let mut pixels = vec![0u8; (w as usize) * (h as usize) * 4];
    // SAFETY: `pixels` is sized for `w * h * 4` bytes and `bmi` describes a 32-bit top-down DIB.
    let lines = unsafe {
        GetDIBits(
            mem_dc.0,
            bmp.0,
            0,
            h as u32,
            Some(pixels.as_mut_ptr() as *mut core::ffi::c_void),
            &mut bmi,
            DIB_RGB_COLORS,
        )
    };
    if lines == 0 {
        return Err(CoreError::Hook("GetDIBits returned 0 scanlines".into()));
    }

    Ok((w as u32, h as u32, pixels))
}

#[cfg(not(windows))]
pub fn capture_screen_region(_window_rect: Option<InteractionRect>) -> Result<(u32, u32, Vec<u8>)> {
    Err(CoreError::CapabilityNotFound(
        "desktop screen capture is only supported on Windows".into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_diff_detects_identical_and_changed() {
        let a = vec![100u8; 4096];
        let mut b = a.clone();
        assert_eq!(compute_frame_diff(&a, &b), 0.0);

        for px in b.iter_mut().step_by(16) {
            *px = 200;
        }
        let diff = compute_frame_diff(&a, &b);
        assert!(diff > 0.01, "expected diff > 0.01, got {diff}");
        assert_eq!(compute_frame_diff(&a, &b[..100]), 1.0);
    }

    #[test]
    fn encode_jpeg_scaled_produces_valid_jpeg_and_scales() {
        let src_w = 1920u32;
        let src_h = 1080u32;
        let bgra = vec![128u8; (src_w * src_h * 4) as usize];
        let boxes = vec![(
            "e1".to_string(),
            InteractionRect {
                x: 100.0,
                y: 100.0,
                width: 200.0,
                height: 60.0,
            },
        )];

        let (w, h, jpeg) =
            encode_jpeg_scaled(&bgra, src_w, src_h, 1280, 72, &boxes).expect("encode jpeg");
        assert!(w <= 1280);
        assert_eq!(w, 1280);
        assert_eq!(h, 720);
        assert!(jpeg.len() > 2);
        assert_eq!(jpeg[0], 0xFF);
        assert_eq!(jpeg[1], 0xD8);
    }

    #[test]
    fn base64_encoder_matches_rfc4648() {
        assert_eq!(encode_base64(b""), "");
        assert_eq!(encode_base64(b"f"), "Zg==");
        assert_eq!(encode_base64(b"fo"), "Zm8=");
        assert_eq!(encode_base64(b"foo"), "Zm9v");
    }
}

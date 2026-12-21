use anyhow::{anyhow, Result};
use image::RgbaImage;
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
    ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, SRCCOPY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN,
};

use crate::core::window::WindowRect;

pub trait CaptureBackend: Send + Sync {
    fn capture(&self, rect: Option<&WindowRect>) -> Result<RgbaImage>;
}

#[derive(Debug, Default, Clone)]
pub struct Win32GdiCapturer;

impl CaptureBackend for Win32GdiCapturer {
    fn capture(&self, rect: Option<&WindowRect>) -> Result<RgbaImage> {
        unsafe {
            let (left, top, width, height) = match rect {
                Some(r) if r.width > 0 && r.height > 0 => (r.left, r.top, r.width, r.height),
                _ => (
                    0,
                    0,
                    GetSystemMetrics(SM_CXSCREEN).max(1),
                    GetSystemMetrics(SM_CYSCREEN).max(1),
                ),
            };

            let hdc_screen = GetDC(None);
            if hdc_screen.is_invalid() {
                return Err(anyhow!("GetDC(None) 失败"));
            }
            let hdc_mem = CreateCompatibleDC(hdc_screen);
            if hdc_mem.is_invalid() {
                let _ = ReleaseDC(None, hdc_screen);
                return Err(anyhow!("CreateCompatibleDC 失败"));
            }
            let hbm = CreateCompatibleBitmap(hdc_screen, width, height);
            if hbm.is_invalid() {
                let _ = DeleteDC(hdc_mem);
                let _ = ReleaseDC(None, hdc_screen);
                return Err(anyhow!("CreateCompatibleBitmap 失败"));
            }

            let old_obj = SelectObject(hdc_mem, hbm);
            let blt_ok = BitBlt(hdc_mem, 0, 0, width, height, hdc_screen, left, top, SRCCOPY);

            let mut bmi = BITMAPINFO::default();
            bmi.bmiHeader = BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height, // 负高度表示自顶向下像素排列
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            };

            let mut buf = vec![0u8; (width as usize) * (height as usize) * 4];
            let lines = if blt_ok.is_ok() {
                GetDIBits(
                    hdc_mem,
                    hbm,
                    0,
                    height as u32,
                    Some(buf.as_mut_ptr() as *mut _),
                    &mut bmi,
                    DIB_RGB_COLORS,
                )
            } else {
                0
            };

            let _ = SelectObject(hdc_mem, old_obj);
            let _ = DeleteObject(hbm);
            let _ = DeleteDC(hdc_mem);
            let _ = ReleaseDC(None, hdc_screen);

            if blt_ok.is_err() || lines == 0 {
                return Err(anyhow!("桌面 BitBlt/GetDIBits 截图失败"));
            }

            // BGRA -> RGBA
            for px in buf.chunks_exact_mut(4) {
                px.swap(0, 2);
                px[3] = 255;
            }

            RgbaImage::from_raw(width as u32, height as u32, buf)
                .ok_or_else(|| anyhow!("构造 RgbaImage 失败"))
        }
    }
}

pub fn crop_normalized_roi(
    image: &RgbaImage,
    roi: Option<[f64; 4]>,
) -> (RgbaImage, (u32, u32)) {
    let Some([rx1, ry1, rx2, ry2]) = roi else {
        return (image.clone(), (0, 0));
    };
    let w = image.width();
    let h = image.height();
    if w == 0 || h == 0 {
        return (image.clone(), (0, 0));
    }

    let x1 = ((rx1.clamp(0.0, 1.0) * w as f64).round() as u32).min(w - 1);
    let y1 = ((ry1.clamp(0.0, 1.0) * h as f64).round() as u32).min(h - 1);
    let x2 = ((rx2.clamp(0.0, 1.0) * w as f64).round() as u32).clamp(x1 + 1, w);
    let y2 = ((ry2.clamp(0.0, 1.0) * h as f64).round() as u32).clamp(y1 + 1, h);

    let cropped = image::imageops::crop_imm(image, x1, y1, x2 - x1, y2 - y1).to_image();
    (cropped, (x1, y1))
}

//! The only presentation backend. A top-down DIB is also the painter's framebuffer.
use super::paint::{DirtyRect, Painter, TextMask};
use windows::core::{Error, Result};
use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::{
    UpdateLayeredWindowIndirect, ULW_ALPHA, UPDATELAYEREDWINDOWINFO,
};

pub(super) struct Surface {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u32,
    size: SIZE,
}

impl Surface {
    pub fn new((w, h): (usize, usize)) -> Result<Self> {
        let size = SIZE { cx: w as i32, cy: h as i32 };
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size.cx,
                biHeight: -size.cy,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
            let dc = CreateCompatibleDC(None);
            let old = SelectObject(dc, bitmap.into());
            if old.is_invalid() {
                let error = Error::from_win32();
                let _ = DeleteObject(bitmap.into());
                let _ = DeleteDC(dc);
                return Err(error);
            }
            Ok(Self { dc, bitmap, old, bits: bits.cast(), size })
        }
    }

    pub fn resize(&mut self, size: (usize, usize)) -> Result<()> {
        if size != (self.size.cx as usize, self.size.cy as usize) {
            *self = Self::new(size)?;
        }
        Ok(())
    }

    pub fn pixels(&mut self) -> &mut [u32] {
        // The selected 32-bit DIB has exactly width * 4 bytes per scanline.
        let len = self.size.cx as usize * self.size.cy as usize;
        unsafe { std::slice::from_raw_parts_mut(self.bits, len) }
    }

    pub fn present(&self, hwnd: HWND, pos: POINT, dirty: Option<DirtyRect>, alpha: u8) -> Result<()> {
        let origin = POINT::default();
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: alpha,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let damage = dirty.map(|d| RECT {
            left: d.x as i32,
            top: d.y as i32,
            right: (d.x + d.w) as i32,
            bottom: (d.y + d.h) as i32,
        });
        let info = UPDATELAYEREDWINDOWINFO {
            cbSize: size_of::<UPDATELAYEREDWINDOWINFO>() as u32,
            pptDst: &pos,
            psize: &self.size,
            hdcSrc: self.dc,
            pptSrc: &origin,
            pblend: &blend,
            dwFlags: ULW_ALPHA,
            prcDirty: damage.as_ref().map_or(std::ptr::null(), std::ptr::from_ref),
            ..Default::default()
        };
        unsafe { UpdateLayeredWindowIndirect(hwnd, &info).ok() }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

/// Rasterize once per notice/scale change. GDI doesn't write a usable alpha
/// channel, so draw grayscale on black and take one channel as coverage.
pub(super) fn set_text(painter: &mut Painter, text: &str, scale: f32) -> Result<u32> {
    let width = (288. * scale).floor() as usize;
    let h = (28. * scale).round() as usize;
    let mut dib = Surface::new((width, h))?;
    dib.pixels().fill(0);
    let mut desc = LOGFONTW {
        lfHeight: -(14. * scale).round() as i32,
        lfWeight: FW_SEMIBOLD.0 as i32,
        lfQuality: ANTIALIASED_QUALITY,
        lfCharSet: DEFAULT_CHARSET,
        ..Default::default()
    };
    for (dst, src) in desc.lfFaceName.iter_mut().zip("Segoe UI Semibold".encode_utf16()) {
        *dst = src;
    }
    let mut chars: Vec<u16> = text.encode_utf16().collect();
    let mut extent = SIZE::default();
    let w;
    unsafe {
        let font = CreateFontIndirectW(&desc);
        if font.is_invalid() {
            return Err(Error::from_win32());
        }
        let old = SelectObject(dib.dc, font.into());
        let _ = SetTextColor(dib.dc, COLORREF(0xffffff));
        let _ = SetBkColor(dib.dc, COLORREF(0));
        let _ = GetTextExtentPoint32W(dib.dc, &chars, &mut extent);
        w = (extent.cx as usize + 2).min(width);
        let mut rect = RECT { right: w as i32, bottom: h as i32, ..Default::default() };
        DrawTextW(dib.dc, &mut chars, &mut rect, DT_NOPREFIX | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS);
        let _ = GdiFlush();
        SelectObject(dib.dc, old);
        let _ = DeleteObject(font.into());
    }
    let data: Vec<u8> = dib.pixels().chunks_exact(width)
        .flat_map(|row| row[..w].iter().map(|p| *p as u8)).collect();
    painter.set_text(TextMask { w, h, data: &data });
    Ok((w as f32 / scale).ceil() as u32)
}

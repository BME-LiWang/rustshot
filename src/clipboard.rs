use image::{ImageBuffer, RgbaImage};
use windows::Win32::Foundation::{HANDLE, HGLOBAL, HWND};
use windows::Win32::Graphics::Gdi::{BITMAPINFOHEADER, BI_RGB};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};

const CF_DIB: u32 = 8;
const CF_UNICODETEXT: u32 = 13;

/// Copy an RGBA image to the Windows system clipboard as a 32-bit DIB (universally pasted into WeChat, Word, QQ, DingTalk, browsers, etc.).
pub fn copy_image_to_clipboard(img: &RgbaImage) -> Result<(), String> {
    let w = img.width() as i32;
    let h = img.height() as i32;
    if w <= 0 || h <= 0 {
        return Err("Empty image".to_string());
    }
    let header_size = std::mem::size_of::<BITMAPINFOHEADER>();
    let pixel_bytes = (w as usize) * (h as usize) * 4;
    let total_size = header_size + pixel_bytes;

    let header = BITMAPINFOHEADER {
        biSize: header_size as u32,
        biWidth: w,
        biHeight: h, // bottom-up DIB for maximum app compatibility (WeChat, Word, Paint)
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        biSizeImage: pixel_bytes as u32,
        biXPelsPerMeter: 0,
        biYPelsPerMeter: 0,
        biClrUsed: 0,
        biClrImportant: 0,
    };

    unsafe {
        let hmem: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, total_size).map_err(|e| e.to_string())?;
        let ptr = GlobalLock(hmem) as *mut u8;
        if ptr.is_null() {
            return Err("GlobalLock failed".to_string());
        }
        std::ptr::copy_nonoverlapping(
            &header as *const BITMAPINFOHEADER as *const u8,
            ptr,
            header_size,
        );
        let dst = std::slice::from_raw_parts_mut(ptr.add(header_size), pixel_bytes);
        let raw = img.as_raw();
        for y in 0..(h as usize) {
            let src_row = (h as usize - 1 - y) * (w as usize) * 4;
            let dst_row = y * (w as usize) * 4;
            for x in 0..(w as usize) {
                let s = src_row + x * 4;
                let d = dst_row + x * 4;
                dst[d] = raw[s + 2];     // B
                dst[d + 1] = raw[s + 1]; // G
                dst[d + 2] = raw[s];     // R
                dst[d + 3] = raw[s + 3]; // A
            }
        }
        let _ = GlobalUnlock(hmem);

        OpenClipboard(HWND::default()).map_err(|e| format!("OpenClipboard failed: {e}"))?;
        let _ = EmptyClipboard();
        let res = SetClipboardData(CF_DIB, HANDLE(hmem.0));
        let _ = CloseClipboard();
        res.map_err(|e| format!("SetClipboardData(CF_DIB) failed: {e}"))?;
    }
    Ok(())
}

/// Read an image from the Windows clipboard (CF_DIB) if present.
pub fn get_image_from_clipboard() -> Option<RgbaImage> {
    unsafe {
        if IsClipboardFormatAvailable(CF_DIB).is_err() {
            return None;
        }
        if OpenClipboard(HWND::default()).is_err() {
            return None;
        }
        let handle = match GetClipboardData(CF_DIB) {
            Ok(h) => h,
            Err(_) => {
                let _ = CloseClipboard();
                return None;
            }
        };
        let hmem = HGLOBAL(handle.0);
        let ptr = GlobalLock(hmem) as *const u8;
        if ptr.is_null() {
            let _ = CloseClipboard();
            return None;
        }
        let hdr = *(ptr as *const BITMAPINFOHEADER);
        let w = hdr.biWidth.unsigned_abs();
        let h = hdr.biHeight.unsigned_abs();
        let top_down = hdr.biHeight < 0;
        let bpp = hdr.biBitCount;
        let result = if w > 0 && h > 0 && (bpp == 24 || bpp == 32) {
            let bytes_per_px = (bpp / 8) as usize;
            let stride = ((w as usize * bytes_per_px + 3) / 4) * 4;
            let mut offset = hdr.biSize as usize;
            // BI_BITFIELDS (3) includes 3 DWORD masks after BITMAPINFOHEADER
            if hdr.biCompression == 3 && hdr.biSize == 40 {
                offset += 12;
            }
            let src = std::slice::from_raw_parts(ptr.add(offset), stride * h as usize);
            let mut out = vec![255u8; (w as usize) * (h as usize) * 4];
            for y in 0..(h as usize) {
                let src_y = if top_down { y } else { h as usize - 1 - y };
                for x in 0..(w as usize) {
                    let s = src_y * stride + x * bytes_per_px;
                    let d = (y * w as usize + x) * 4;
                    out[d] = src[s + 2];
                    out[d + 1] = src[s + 1];
                    out[d + 2] = src[s];
                    out[d + 3] = if bytes_per_px == 4 && src[s + 3] > 0 {
                        src[s + 3]
                    } else {
                        255
                    };
                }
            }
            ImageBuffer::from_raw(w, h, out)
        } else {
            None
        };
        let _ = GlobalUnlock(hmem);
        let _ = CloseClipboard();
        result
    }
}

/// Copy UTF-8 text to the Windows clipboard as CF_UNICODETEXT.
pub fn copy_text_to_clipboard(text: &str) -> Result<(), String> {
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    wide.push(0);
    let byte_len = wide.len() * 2;
    unsafe {
        let hmem: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, byte_len).map_err(|e| e.to_string())?;
        let ptr = GlobalLock(hmem) as *mut u16;
        if ptr.is_null() {
            return Err("GlobalLock failed".to_string());
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
        let _ = GlobalUnlock(hmem);

        OpenClipboard(HWND::default()).map_err(|e| format!("OpenClipboard failed: {e}"))?;
        let _ = EmptyClipboard();
        let res = SetClipboardData(CF_UNICODETEXT, HANDLE(hmem.0));
        let _ = CloseClipboard();
        res.map_err(|e| format!("SetClipboardData(CF_UNICODETEXT) failed: {e}"))?;
    }
    Ok(())
}

/// Read plain UTF-8 text from the Windows clipboard (CF_UNICODETEXT) if present.
pub fn get_text_from_clipboard() -> Option<String> {
    unsafe {
        if IsClipboardFormatAvailable(CF_UNICODETEXT).is_err() {
            return None;
        }
        if OpenClipboard(HWND::default()).is_err() {
            return None;
        }
        let handle = match GetClipboardData(CF_UNICODETEXT) {
            Ok(h) => h,
            Err(_) => {
                let _ = CloseClipboard();
                return None;
            }
        };
        let hmem = HGLOBAL(handle.0);
        let ptr = GlobalLock(hmem) as *const u16;
        let out = if !ptr.is_null() {
            let mut len = 0usize;
            while *ptr.add(len) != 0 && len < 65536 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(ptr, len);
            Some(String::from_utf16_lossy(slice).replace("\r\n", "\n").replace('\r', "\n"))
        } else {
            None
        };
        let _ = GlobalUnlock(hmem);
        let _ = CloseClipboard();
        out
    }
}

use image::{ImageBuffer, Rgba, RgbaImage};
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
    ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, SRCCOPY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetSystemMetrics, GetWindowLongW, IsIconic, IsWindowVisible, GWL_EXSTYLE,
    SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    WS_EX_TOOLWINDOW,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScreenRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl ScreenRect {
    pub fn right(&self) -> i32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }
    pub fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.right() && py >= self.y && py < self.bottom()
    }
    pub fn normalized(x1: i32, y1: i32, x2: i32, y2: i32) -> Self {
        let lx = x1.min(x2);
        let ty = y1.min(y2);
        let rx = x1.max(x2);
        let by = y1.max(y2);
        Self {
            x: lx,
            y: ty,
            w: (rx - lx).max(0),
            h: (by - ty).max(0),
        }
    }
    pub fn clamped_to(&self, bounds: ScreenRect) -> Self {
        let lx = self.x.max(bounds.x);
        let ty = self.y.max(bounds.y);
        let rx = self.right().min(bounds.right());
        let by = self.bottom().min(bounds.bottom());
        Self {
            x: lx,
            y: ty,
            w: (rx - lx).max(0),
            h: (by - ty).max(0),
        }
    }
}

#[derive(Debug, Clone)]
pub struct CapturedDesktop {
    pub origin_x: i32,
    pub origin_y: i32,
    pub width: u32,
    pub height: u32,
    /// BGRA pixels (native Windows DIB top-down order, fastest for GDI blitting)
    pub bgra: Vec<u8>,
}

impl CapturedDesktop {
    pub fn bounds(&self) -> ScreenRect {
        ScreenRect {
            x: 0,
            y: 0,
            w: self.width as i32,
            h: self.height as i32,
        }
    }

    pub fn pixel_rgb(&self, x: i32, y: i32) -> (u8, u8, u8) {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return (0, 0, 0);
        }
        let idx = ((y as u32 * self.width + x as u32) * 4) as usize;
        (self.bgra[idx + 2], self.bgra[idx + 1], self.bgra[idx])
    }

    pub fn crop_rgba(&self, rect: ScreenRect) -> RgbaImage {
        let r = rect.clamped_to(self.bounds());
        let w = r.w.max(1) as u32;
        let h = r.h.max(1) as u32;
        let mut out = vec![0u8; (w * h * 4) as usize];
        for row in 0..h {
            let src_y = (r.y as u32 + row) as usize;
            let src_off = (src_y * self.width as usize + r.x as usize) * 4;
            let dst_off = (row as usize * w as usize) * 4;
            for col in 0..w as usize {
                let s = src_off + col * 4;
                let d = dst_off + col * 4;
                out[d] = self.bgra[s + 2];     // R
                out[d + 1] = self.bgra[s + 1]; // G
                out[d + 2] = self.bgra[s];     // B
                out[d + 3] = 255;              // A
            }
        }
        ImageBuffer::from_raw(w, h, out).unwrap()
    }
}

/// Capture a specific virtual-screen rectangle via Win32 GDI BitBlt (hardware-accelerated desktop compositor copy).
pub fn capture_region_bgra(x: i32, y: i32, width: i32, height: i32) -> Result<CapturedDesktop, String> {
    if width <= 0 || height <= 0 {
        return Err("Invalid capture dimensions".to_string());
    }
    unsafe {
        let hdc_screen = GetDC(HWND::default());
        if hdc_screen.is_invalid() {
            return Err("GetDC(NULL) failed".to_string());
        }
        let hdc_mem = CreateCompatibleDC(hdc_screen);
        let hbm = CreateCompatibleBitmap(hdc_screen, width, height);
        let old_obj = SelectObject(hdc_mem, hbm);

        let blt_res = BitBlt(hdc_mem, 0, 0, width, height, hdc_screen, x, y, SRCCOPY);
        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height, // top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                biSizeImage: 0,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            },
            bmiColors: [Default::default(); 1],
        };

        let mut bgra = vec![0u8; (width as usize) * (height as usize) * 4];
        let lines = GetDIBits(
            hdc_mem,
            hbm,
            0,
            height as u32,
            Some(bgra.as_mut_ptr() as *mut _),
            &mut bmi,
            DIB_RGB_COLORS,
        );

        SelectObject(hdc_mem, old_obj);
        let _ = DeleteObject(hbm);
        let _ = DeleteDC(hdc_mem);
        ReleaseDC(HWND::default(), hdc_screen);

        if blt_res.is_err() || lines == 0 {
            return Err("BitBlt / GetDIBits failed".to_string());
        }

        // Force opaque alpha channel
        for px in bgra.chunks_exact_mut(4) {
            px[3] = 255;
        }

        Ok(CapturedDesktop {
            origin_x: x,
            origin_y: y,
            width: width as u32,
            height: height as u32,
            bgra,
        })
    }
}

/// Capture the entire multi-monitor virtual desktop.
pub fn capture_virtual_desktop() -> Result<CapturedDesktop, String> {
    unsafe {
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        capture_region_bgra(vx, vy, vw, vh)
    }
}

/// Enumerate visible top-level windows in Z-order (front-to-back), mapped into overlay coordinates relative to (origin_x, origin_y).
#[allow(dead_code)]
pub fn enumerate_window_rects(origin_x: i32, origin_y: i32) -> Vec<ScreenRect> {
    struct EnumState {
        origin_x: i32,
        origin_y: i32,
        rects: Vec<ScreenRect>,
    }

    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let state = &mut *(lparam.0 as *mut EnumState);
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return BOOL(1);
        }
        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if (ex_style & WS_EX_TOOLWINDOW.0) != 0 {
            return BOOL(1);
        }
        // Skip UWP cloaked background windows
        let mut cloaked: u32 = 0;
        let _ = DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut _,
            std::mem::size_of::<u32>() as u32,
        );
        if cloaked != 0 {
            return BOOL(1);
        }

        let mut rect = RECT::default();
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut rect as *mut RECT as *mut _,
            std::mem::size_of::<RECT>() as u32,
        )
        .is_ok()
        {
            let w = rect.right - rect.left;
            let h = rect.bottom - rect.top;
            if w >= 24 && h >= 24 {
                state.rects.push(ScreenRect {
                    x: rect.left - state.origin_x,
                    y: rect.top - state.origin_y,
                    w,
                    h,
                });
            }
        }
        BOOL(1)
    }

    let mut state = EnumState {
        origin_x,
        origin_y,
        rects: Vec::with_capacity(64),
    };
    unsafe {
        let _ = EnumWindows(Some(enum_cb), LPARAM(&mut state as *mut EnumState as isize));
    }
    state.rects
}

pub fn rgba_to_bgra(img: &RgbaImage) -> Vec<u8> {
    let mut out = Vec::with_capacity((img.width() * img.height() * 4) as usize);
    for Rgba([r, g, b, a]) in img.pixels() {
        out.push(*b);
        out.push(*g);
        out.push(*r);
        out.push(*a);
    }
    out
}

pub fn bgra_to_rgba(bgra: &[u8], w: u32, h: u32) -> RgbaImage {
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for px in bgra.chunks_exact(4) {
        rgba.push(px[2]);
        rgba.push(px[1]);
        rgba.push(px[0]);
        rgba.push(px[3]);
    }
    ImageBuffer::from_raw(w, h, rgba).unwrap()
}

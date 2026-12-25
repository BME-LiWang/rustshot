use crate::ai::{self, AiTask};
use crate::beautify;
use crate::capture::{rgba_to_bgra, ScreenRect};
use crate::clipboard;
use crate::config::AppConfig;
use crate::history;
use crate::ocr::{self, OcrWordBox};
use crate::overlay::{self, to_wide};
use crate::qrcode;
use crate::tray;
use image::imageops;
use image::RgbaImage;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleDC, CreateDIBSection, CreateFontW, CreatePen,
    CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect, GetStockObject,
    InvalidateRect, Rectangle, SelectObject, SetBkMode, SetStretchBltMode, SetTextColor,
    StretchDIBits, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS,
    DEFAULT_CHARSET, DIB_RGB_COLORS, DT_CENTER, DT_SINGLELINE, DT_VCENTER, FF_SWISS, FW_SEMIBOLD,
    HALFTONE, NULL_BRUSH, OUT_DEFAULT_PRECIS, PAINTSTRUCT, PS_SOLID, SRCCOPY, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, VK_CONTROL, VK_ESCAPE, VK_MENU,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, GetCursorPos, GetMessageW, GetWindowLongPtrW, GetWindowRect, LoadCursorW,
    PostMessageW, PostQuitMessage, RegisterClassW, SendMessageW, SetCursor,
    SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos, ShowWindow, TrackPopupMenu,
    TranslateMessage, CREATESTRUCTW, CS_DBLCLKS, CS_HREDRAW, CS_VREDRAW, GWL_EXSTYLE,
    GWLP_USERDATA, HTCAPTION, HWND_TOPMOST, IDC_IBEAM, IDC_SIZEALL, LWA_ALPHA, MF_SEPARATOR,
    MF_STRING, MSG, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_HIDE, SW_SHOW,
    TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_CREATE, WM_DESTROY, WM_ERASEBKGND,
    WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_NCLBUTTONDOWN, WM_PAINT, WM_RBUTTONUP, WM_USER, WNDCLASSW, WS_EX_LAYERED, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP, WS_VISIBLE,
};

const WM_PIN_OCR_READY: u32 = WM_USER + 260;

static GHOST_PINS: OnceLock<Mutex<Vec<usize>>> = OnceLock::new();

fn ghost_registry() -> &'static Mutex<Vec<usize>> {
    GHOST_PINS.get_or_init(|| Mutex::new(Vec::new()))
}

/// Restore all click-through (`WS_EX_TRANSPARENT`) pinned windows back to normal interactive mode!
pub fn restore_all_clickthrough_pins() -> usize {
    let hwnds: Vec<usize> = if let Ok(mut g) = ghost_registry().lock() {
        std::mem::take(&mut *g)
    } else {
        Vec::new()
    };
    let mut restored = 0usize;
    for raw in hwnds {
        unsafe {
            let hwnd = HWND(raw as _);
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            if ex != 0 {
                let next_ex = ex & !(WS_EX_TRANSPARENT.0 as isize);
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next_ex);
                let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
                let _ = SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                );
                let _ = InvalidateRect(hwnd, None, false);
                restored += 1;
            }
        }
    }
    restored
}

struct PinState {
    img: RgbaImage,
    bgra: Vec<u8>,
    scale: f32,
    alpha: u8,
    cfg: Arc<AppConfig>,
    // Word-level OCR boxes for direct drag-to-select text copy right on the pin!
    ocr_words: Arc<Mutex<Vec<OcrWordBox>>>,
    text_select_enabled: bool,
    selecting_text: bool,
    sel_start_img: (f32, f32),
    sel_end_img: (f32, f32),
    selected_word_indices: Vec<usize>,
    click_through: bool,
    toast: Option<(String, Instant)>,
}

impl PinState {
    fn update_image(&mut self, new_img: RgbaImage, hwnd: HWND) {
        self.bgra = rgba_to_bgra(&new_img);
        self.img = new_img;
        self.selected_word_indices.clear();
        self.selecting_text = false;
        self.spawn_ocr_refresh(hwnd);
        self.apply_window_size(hwnd);
    }

    fn spawn_ocr_refresh(&self, hwnd: HWND) {
        let img_c = self.img.clone();
        let lang = self.cfg.ocr_language.clone();
        let words_arc = self.ocr_words.clone();
        let hwnd_raw = hwnd.0 as usize;
        std::thread::spawn(move || {
            if let Ok(words) = ocr::recognize_words_offline(&img_c, &lang) {
                if let Ok(mut g) = words_arc.lock() {
                    *g = words;
                }
                unsafe {
                    let _ = PostMessageW(HWND(hwnd_raw as _), WM_PIN_OCR_READY, WPARAM(0), LPARAM(0));
                }
            }
        });
    }

    fn apply_window_size(&self, hwnd: HWND) {
        let w = ((self.img.width() as f32) * self.scale).round().max(32.0) as i32;
        let h = ((self.img.height() as f32) * self.scale).round().max(32.0) as i32;
        unsafe {
            let _ = SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, w, h, SWP_NOMOVE | SWP_NOACTIVATE);
            let _ = InvalidateRect(hwnd, None, false);
        }
    }

    fn client_to_img(&self, px: i32, py: i32) -> (f32, f32) {
        (px as f32 / self.scale.max(0.05), py as f32 / self.scale.max(0.05))
    }

    fn hit_ocr_word(&self, ix: f32, iy: f32) -> Option<usize> {
        let words = self.ocr_words.lock().ok()?;
        let pad = 3.0;
        words.iter().position(|w| {
            ix >= w.x - pad && ix <= w.x + w.w + pad && iy >= w.y - pad && iy <= w.y + w.h + pad
        })
    }

    fn update_selected_words(&mut self) {
        self.selected_word_indices.clear();
        let Ok(words) = self.ocr_words.lock() else { return };
        let x0 = self.sel_start_img.0.min(self.sel_end_img.0);
        let x1 = self.sel_start_img.0.max(self.sel_end_img.0);
        let y0 = self.sel_start_img.1.min(self.sel_end_img.1);
        let y1 = self.sel_start_img.1.max(self.sel_end_img.1);
        for (i, w) in words.iter().enumerate() {
            let overlaps = w.x + w.w >= x0 && w.x <= x1 && w.y + w.h >= y0 && w.y <= y1;
            if overlaps {
                self.selected_word_indices.push(i);
            }
        }
    }

    fn copy_selected_text(&mut self) -> bool {
        if self.selected_word_indices.is_empty() {
            return false;
        }
        let text = if let Ok(words) = self.ocr_words.lock() {
            let refs: Vec<&OcrWordBox> = self
                .selected_word_indices
                .iter()
                .filter_map(|&i| words.get(i))
                .collect();
            ocr::join_selected_ocr_words(&refs)
        } else {
            String::new()
        };
        if !text.trim().is_empty() {
            let _ = clipboard::copy_text_to_clipboard(&text);
            self.toast = Some(("✓ 已复制选中文字".to_string(), Instant::now()));
            true
        } else {
            false
        }
    }

    fn enable_click_through(&mut self, hwnd: HWND) {
        self.click_through = true;
        self.selected_word_indices.clear();
        self.selecting_text = false;
        unsafe {
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex | (WS_EX_TRANSPARENT.0 as isize));
            let ghost_alpha = ((self.alpha as u32 * 65) / 100).max(95) as u8;
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), ghost_alpha, LWA_ALPHA);
            let _ = SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
        if let Ok(mut g) = ghost_registry().lock() {
            let raw = hwnd.0 as usize;
            if !g.contains(&raw) {
                g.push(raw);
            }
        }
    }

    fn run_secondary_edit(&mut self, hwnd: HWND) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetWindowRect(hwnd, &mut rc);
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
        let target = ScreenRect {
            x: rc.left,
            y: rc.top,
            w: (rc.right - rc.left).max(32),
            h: (rc.bottom - rc.top).max(32),
        };
        let edited = overlay::run_image_edit_overlay(self.img.clone(), target, &self.cfg);
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
        if let Some(new_img) = edited {
            history::record_history(&new_img, "贴图标注");
            self.update_image(new_img, hwnd);
            self.toast = Some(("✓ 已更新二次标注".to_string(), Instant::now()));
        }
        unsafe {
            let _ = InvalidateRect(hwnd, None, false);
        }
    }
}

/// Spawn an independent floating always-on-top pin window on its own UI thread.
pub fn spawn_pin_window(img: RgbaImage, rect: ScreenRect, cfg: Arc<AppConfig>) {
    std::thread::spawn(move || {
        run_pin_window(img, rect, cfg);
    });
}

fn run_pin_window(img: RgbaImage, rect: ScreenRect, cfg: Arc<AppConfig>) {
    let w = img.width().max(32) as i32;
    let h = img.height().max(32) as i32;
    let bgra = rgba_to_bgra(&img);
    let init_alpha = ((cfg.pin.default_opacity.clamp(40, 100) as u32 * 255) / 100) as u8;
    let state = Box::new(PinState {
        img,
        bgra,
        scale: 1.0,
        alpha: init_alpha,
        cfg,
        ocr_words: Arc::new(Mutex::new(Vec::new())),
        text_select_enabled: true,
        selecting_text: false,
        sel_start_img: (0.0, 0.0),
        sel_end_img: (0.0, 0.0),
        selected_word_indices: Vec::new(),
        click_through: false,
        toast: None,
    });
    let raw_ptr = Box::into_raw(state);
    let class_name = to_wide("RustShotPinClass");

    unsafe extern "system" fn pin_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_CREATE {
            let cs = &*(lparam.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
            return LRESULT(0);
        }
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut PinState;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let st = &mut *ptr;

        match msg {
            WM_ERASEBKGND => LRESULT(1),
            WM_PIN_OCR_READY => {
                let _ = InvalidateRect(hwnd, None, false);
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let px = (lparam.0 & 0xFFFF) as i16 as i32;
                let py = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                let (ix, iy) = st.client_to_img(px, py);
                if st.selecting_text {
                    st.sel_end_img = (ix, iy);
                    st.update_selected_words();
                    let _ = SetCursor(LoadCursorW(None, IDC_IBEAM).unwrap_or_default());
                    let _ = InvalidateRect(hwnd, None, false);
                } else if st.text_select_enabled
                    && (GetKeyState(VK_MENU.0 as i32) as u16 & 0x8000) == 0
                    && st.hit_ocr_word(ix, iy).is_some()
                {
                    let _ = SetCursor(LoadCursorW(None, IDC_IBEAM).unwrap_or_default());
                } else {
                    let _ = SetCursor(LoadCursorW(None, IDC_SIZEALL).unwrap_or_default());
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                let px = (lparam.0 & 0xFFFF) as i16 as i32;
                let py = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                let alt_held = (GetKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0;
                let (ix, iy) = st.client_to_img(px, py);

                // PixPin-grade magic: pressing directly on text starts live word selection!
                // Pressing on empty space (or Alt+Drag anywhere) moves the pin smoothly.
                if st.text_select_enabled && !alt_held && st.hit_ocr_word(ix, iy).is_some() {
                    st.selecting_text = true;
                    st.sel_start_img = (ix, iy);
                    st.sel_end_img = (ix, iy);
                    st.update_selected_words();
                    SetCapture(hwnd);
                    let _ = InvalidateRect(hwnd, None, false);
                    return LRESULT(0);
                }

                if !st.selected_word_indices.is_empty() {
                    st.selected_word_indices.clear();
                    let _ = InvalidateRect(hwnd, None, false);
                }
                let _ = ReleaseCapture();
                SendMessageW(hwnd, WM_NCLBUTTONDOWN, WPARAM(HTCAPTION as usize), LPARAM(0));
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                if st.selecting_text {
                    st.selecting_text = false;
                    let _ = ReleaseCapture();
                    // Automatically copy selected text right on drag release for effortless 1-step UX!
                    let _ = st.copy_selected_text();
                    let _ = InvalidateRect(hwnd, None, false);
                }
                LRESULT(0)
            }
            WM_LBUTTONDBLCLK => {
                if st.cfg.pin.double_click_close {
                    let _ = DestroyWindow(hwnd);
                }
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                let delta = ((wparam.0 >> 16) as i16) as i32;
                let ctrl = (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
                if ctrl {
                    let step = if delta > 0 { 20i32 } else { -20i32 };
                    st.alpha = (st.alpha as i32 + step).clamp(60, 255) as u8;
                    let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), st.alpha, LWA_ALPHA);
                } else {
                    let pct = st.cfg.pin.wheel_zoom_step.clamp(5, 25) as f32 / 100.0;
                    let factor = if delta > 0 { 1.0 + pct } else { 1.0 / (1.0 + pct) };
                    st.scale = (st.scale * factor).clamp(0.15, 5.0);
                    st.apply_window_size(hwnd);
                }
                LRESULT(0)
            }
            WM_KEYDOWN => {
                let vk = wparam.0 as u16;
                let ctrl = (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
                if ctrl && vk == b'C' as u16 {
                    if !st.copy_selected_text() {
                        let _ = clipboard::copy_image_to_clipboard(&st.img);
                        st.toast = Some(("✓ 已复制贴图图片".to_string(), Instant::now()));
                    }
                    let _ = InvalidateRect(hwnd, None, false);
                    return LRESULT(0);
                }
                if ctrl && vk == b'T' as u16 {
                    st.enable_click_through(hwnd);
                    return LRESULT(0);
                }
                match vk {
                    x if x == VK_ESCAPE.0 => {
                        if !st.selected_word_indices.is_empty() {
                            st.selected_word_indices.clear();
                            let _ = InvalidateRect(hwnd, None, false);
                        } else {
                            let _ = DestroyWindow(hwnd);
                        }
                    }
                    x if x == b'C' as u16 => {
                        if !st.copy_selected_text() {
                            let _ = clipboard::copy_image_to_clipboard(&st.img);
                            st.toast = Some(("✓ 已复制图片".to_string(), Instant::now()));
                        }
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    x if x == b'E' as u16 => {
                        st.run_secondary_edit(hwnd);
                    }
                    x if x == b'B' as u16 => {
                        beautify::spawn_beautify_window(st.img.clone(), st.cfg.clone());
                    }
                    x if x == b'T' as u16 => {
                        st.text_select_enabled = !st.text_select_enabled;
                        st.selected_word_indices.clear();
                        st.toast = Some((
                            if st.text_select_enabled {
                                "已开启贴图划词取字".to_string()
                            } else {
                                "已关闭划词（任意拖拽移动）".to_string()
                            },
                            Instant::now(),
                        ));
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    x if x == b'S' as u16 => {
                        let _ = save_image_with_dialog(&st.img, &st.cfg);
                    }
                    x if x == b'R' as u16 => {
                        let rotated = imageops::rotate90(&st.img);
                        st.update_image(rotated, hwnd);
                    }
                    x if x == b'H' as u16 => {
                        let flipped = imageops::flip_horizontal(&st.img);
                        st.update_image(flipped, hwnd);
                    }
                    x if x == b'V' as u16 => {
                        let flipped = imageops::flip_vertical(&st.img);
                        st.update_image(flipped, hwnd);
                    }
                    x if x == b'O' as u16 => {
                        let copy = st.img.clone();
                        let cfg = st.cfg.clone();
                        std::thread::spawn(move || ocr::run_ocr_and_show(copy, &cfg));
                    }
                    x if x == b'Q' as u16 => {
                        let copy = st.img.clone();
                        std::thread::spawn(move || qrcode::run_qr_and_show(&copy));
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                show_pin_context_menu(hwnd, st);
                LRESULT(0)
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                let mut rc = RECT::default();
                let _ = GetWindowRect(hwnd, &mut rc);
                let dw = (rc.right - rc.left).max(1);
                let dh = (rc.bottom - rc.top).max(1);

                // Double-buffer paint so text selection highlights never flicker!
                let mem_dc = CreateCompatibleDC(hdc);
                let out_bmi = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: dw,
                        biHeight: -dh,
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB.0,
                        ..Default::default()
                    },
                    bmiColors: [Default::default(); 1],
                };
                let mut bits_ptr: *mut std::ffi::c_void = std::ptr::null_mut();
                if let Ok(hbm) = CreateDIBSection(hdc, &out_bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0) {
                    let old_bm = SelectObject(mem_dc, hbm);

                    let src_bmi = BITMAPINFO {
                        bmiHeader: BITMAPINFOHEADER {
                            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                            biWidth: st.img.width() as i32,
                            biHeight: -(st.img.height() as i32),
                            biPlanes: 1,
                            biBitCount: 32,
                            biCompression: BI_RGB.0,
                            ..Default::default()
                        },
                        bmiColors: [Default::default(); 1],
                    };
                    SetStretchBltMode(mem_dc, HALFTONE);
                    StretchDIBits(
                        mem_dc,
                        0,
                        0,
                        dw,
                        dh,
                        0,
                        0,
                        st.img.width() as i32,
                        st.img.height() as i32,
                        Some(st.bgra.as_ptr() as *const _),
                        &src_bmi,
                        DIB_RGB_COLORS,
                        SRCCOPY,
                    );

                    // Alpha-blend translucent sky-blue selection highlight directly over highlighted OCR words!
                    if !st.selected_word_indices.is_empty() && !bits_ptr.is_null() && dw > 0 && dh > 0 {
                        let dst = std::slice::from_raw_parts_mut(
                            bits_ptr as *mut u8,
                            (dw * dh * 4) as usize,
                        );
                        if let Ok(words) = st.ocr_words.lock() {
                            for &wi in &st.selected_word_indices {
                                if let Some(w) = words.get(wi) {
                                    let (x0, y0, x1, y1) = map_ocr_word_to_client_rect(
                                        w.x,
                                        w.y,
                                        w.w,
                                        w.h,
                                        st.img.width(),
                                        st.img.height(),
                                        dw,
                                        dh,
                                    );
                                    for yy in y0..y1 {
                                        let row_off = (yy * dw * 4) as usize;
                                        for xx in x0..x1 {
                                            let i = row_off + (xx * 4) as usize;
                                            // Blend #38BDF8 @ 38% (BGRA = 248, 189, 56)
                                            dst[i] = ((dst[i] as u32 * 158 + 248 * 97) / 255) as u8;
                                            dst[i + 1] = ((dst[i + 1] as u32 * 158 + 189 * 97) / 255) as u8;
                                            dst[i + 2] = ((dst[i + 2] as u32 * 158 + 56 * 97) / 255) as u8;
                                        }
                                    }
                                }
                            }
                        }
                    }

                    // Toast pill at top-center (auto-expires after 2s)
                    if let Some((ref msg, ts)) = st.toast {
                        if ts.elapsed().as_millis() < 2000 {
                            let tw = ((msg.chars().count() as i32) * 14 + 28).min(dw - 16).max(80);
                            let th = 26;
                            let tx = (dw - tw) / 2;
                            let ty = 8;
                            let pill_rc = RECT { left: tx, top: ty, right: tx + tw, bottom: ty + th };
                            let br = CreateSolidBrush(COLORREF(0x00241C18));
                            let _ = FillRect(mem_dc, &pill_rc, br);
                            let _ = DeleteObject(br);
                            let face = to_wide("Microsoft YaHei UI");
                            let hf = CreateFontW(
                                -13,
                                0,
                                0,
                                0,
                                FW_SEMIBOLD.0 as i32,
                                0,
                                0,
                                0,
                                DEFAULT_CHARSET.0 as u32,
                                OUT_DEFAULT_PRECIS.0 as u32,
                                CLIP_DEFAULT_PRECIS.0 as u32,
                                CLEARTYPE_QUALITY.0 as u32,
                                FF_SWISS.0 as u32,
                                PCWSTR(face.as_ptr()),
                            );
                            let of = SelectObject(mem_dc, hf);
                            SetBkMode(mem_dc, TRANSPARENT);
                            SetTextColor(mem_dc, COLORREF(0x0099D334)); // Emerald
                            let mut wide: Vec<u16> = msg.encode_utf16().collect();
                            let mut tr = pill_rc;
                            DrawTextW(mem_dc, &mut wide, &mut tr, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                            SelectObject(mem_dc, of);
                            let _ = DeleteObject(hf);
                        } else {
                            st.toast = None;
                        }
                    }

                    // Hairline accent border
                    if st.cfg.pin.show_shadow {
                        let pen = CreatePen(PS_SOLID, 1, COLORREF(0x001673F9)); // Rust Forge Amber
                        let op = SelectObject(mem_dc, pen);
                        let ob = SelectObject(mem_dc, GetStockObject(NULL_BRUSH));
                        let _ = Rectangle(mem_dc, 0, 0, dw, dh);
                        SelectObject(mem_dc, ob);
                        SelectObject(mem_dc, op);
                        let _ = DeleteObject(pen);
                    }

                    let _ = BitBlt(hdc, 0, 0, dw, dh, mem_dc, 0, 0, SRCCOPY);
                    SelectObject(mem_dc, old_bm);
                    let _ = DeleteObject(hbm);
                }
                let _ = DeleteDC(mem_dc);

                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_DESTROY => {
                if let Ok(mut g) = ghost_registry().lock() {
                    g.retain(|&h| h != hwnd.0 as usize);
                }
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
            lpfnWndProc: Some(pin_proc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_SIZEALL).unwrap_or_default(),
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
            PCWSTR(class_name.as_ptr()),
            PCWSTR(to_wide("RustShot Pin").as_ptr()),
            WS_POPUP | WS_VISIBLE,
            rect.x,
            rect.y,
            w,
            h,
            None,
            None,
            hinst,
            Some(raw_ptr as *const _),
        );

        if let Ok(hwnd) = hwnd {
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), (*raw_ptr).alpha, LWA_ALPHA);
            (*raw_ptr).spawn_ocr_refresh(hwnd);
            let _ = ShowWindow(hwnd, SW_SHOW);
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        let _ = Box::from_raw(raw_ptr);
    }
}

unsafe fn show_pin_context_menu(hwnd: HWND, st: &mut PinState) {
    let Ok(menu) = CreatePopupMenu() else { return };
    let add = |id: usize, text: &str| {
        let w = to_wide(text);
        let _ = AppendMenuW(menu, MF_STRING, id, PCWSTR(w.as_ptr()));
    };
    if !st.selected_word_indices.is_empty() {
        add(15, "复制已划选文字 (Ctrl+C)");
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    }
    add(1, "复制图片 (C)");
    add(2, "另存为图片 (S)");
    add(11, "二次标注 / 编辑 (E)");
    add(12, "一键美化套壳导出 (B)");
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    add(
        13,
        if st.text_select_enabled {
            "✓ 贴图划词复制（点击关闭）(T)"
        } else {
            "开启贴图划词复制 (T)"
        },
    );
    add(14, "开启鼠标穿透模式 (Ctrl+T)");
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    add(3, "离线 OCR 全部识字 (O)");
    add(4, "识别二维码 (Q)");
    add(5, "AI 截图翻译");
    add(6, "AI 公式转 LaTeX");
    add(7, "AI 表格转 CSV/Markdown");
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    add(8, "顺时针旋转 90° (R)");
    add(9, "水平翻转 (H)");
    add(10, "重置 100% 大小与透明度");
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    add(99, "关闭贴图 (Esc / 双击)");

    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let cmd = TrackPopupMenu(
        menu,
        TPM_LEFTALIGN | TPM_RIGHTBUTTON | TPM_RETURNCMD,
        pt.x,
        pt.y,
        0,
        hwnd,
        None,
    )
    .0 as usize;
    let _ = DestroyMenu(menu);

    match cmd {
        15 => {
            let _ = st.copy_selected_text();
            let _ = InvalidateRect(hwnd, None, false);
        }
        1 => {
            let _ = clipboard::copy_image_to_clipboard(&st.img);
            st.toast = Some(("✓ 已复制图片".to_string(), Instant::now()));
            let _ = InvalidateRect(hwnd, None, false);
        }
        2 => {
            if let Ok(Some(path)) = save_image_with_dialog(&st.img, &st.cfg) {
                tray::show_text_popup("已保存贴图", &format!("保存路径：\r\n{}", path));
            }
        }
        11 => st.run_secondary_edit(hwnd),
        12 => beautify::spawn_beautify_window(st.img.clone(), st.cfg.clone()),
        13 => {
            st.text_select_enabled = !st.text_select_enabled;
            st.selected_word_indices.clear();
            let _ = InvalidateRect(hwnd, None, false);
        }
        14 => st.enable_click_through(hwnd),
        3 => {
            let copy = st.img.clone();
            let cfg = st.cfg.clone();
            std::thread::spawn(move || ocr::run_ocr_and_show(copy, &cfg));
        }
        4 => {
            let copy = st.img.clone();
            std::thread::spawn(move || qrcode::run_qr_and_show(&copy));
        }
        5 => {
            let copy = st.img.clone();
            let cfg = st.cfg.clone();
            std::thread::spawn(move || ai::run_ai_and_show(copy, AiTask::Translate, &cfg));
        }
        6 => {
            let copy = st.img.clone();
            let cfg = st.cfg.clone();
            std::thread::spawn(move || ai::run_ai_and_show(copy, AiTask::FormulaLatex, &cfg));
        }
        7 => {
            let copy = st.img.clone();
            let cfg = st.cfg.clone();
            std::thread::spawn(move || ai::run_ai_and_show(copy, AiTask::TableCsv, &cfg));
        }
        8 => {
            let rot = imageops::rotate90(&st.img);
            st.update_image(rot, hwnd);
        }
        9 => {
            let flip = imageops::flip_horizontal(&st.img);
            st.update_image(flip, hwnd);
        }
        10 => {
            st.scale = 1.0;
            st.alpha = 255;
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
            st.apply_window_size(hwnd);
        }
        99 => {
            let _ = DestroyWindow(hwnd);
        }
        _ => {}
    }
}

/// Open a native Windows "Save As" file dialog allowing the user to pick folder, filename, and format (PNG/JPG/BMP).
pub fn save_image_with_dialog(img: &RgbaImage, cfg: &AppConfig) -> Result<Option<String>, String> {
    use windows::core::PWSTR;
    use windows::Win32::UI::Controls::Dialogs::{
        GetSaveFileNameW, OFN_EXPLORER, OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST,
        OPENFILENAMEW,
    };

    let _ = std::fs::create_dir_all(&cfg.save_dir);
    let ts = chrono::Local::now().format("%Y%m%d_%H%M%S");
    let default_name = format!("RustShot_{}.png", ts);

    let mut file_buf = vec![0u16; 1024];
    let name_u16: Vec<u16> = default_name.encode_utf16().collect();
    file_buf[..name_u16.len()].copy_from_slice(&name_u16);

    let filter_u16: Vec<u16> = "PNG 图片 (*.png)\0*.png\0JPEG 图片 (*.jpg)\0*.jpg;*.jpeg\0BMP 位图 (*.bmp)\0*.bmp\0所有文件 (*.*)\0*.*\0\0"
        .encode_utf16()
        .collect();
    let init_dir_u16 = to_wide(&cfg.save_dir);
    let title_u16 = to_wide("保存截图 — RustShot");
    let def_ext_u16 = to_wide("png");

    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        lpstrFilter: PCWSTR(filter_u16.as_ptr()),
        nFilterIndex: 1,
        lpstrFile: PWSTR(file_buf.as_mut_ptr()),
        nMaxFile: file_buf.len() as u32,
        lpstrInitialDir: PCWSTR(init_dir_u16.as_ptr()),
        lpstrTitle: PCWSTR(title_u16.as_ptr()),
        Flags: OFN_EXPLORER | OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        lpstrDefExt: PCWSTR(def_ext_u16.as_ptr()),
        ..Default::default()
    };

    let accepted = unsafe { GetSaveFileNameW(&mut ofn).as_bool() };
    if !accepted {
        return Ok(None);
    }

    let end = file_buf.iter().position(|&c| c == 0).unwrap_or(file_buf.len());
    let chosen = String::from_utf16_lossy(&file_buf[..end]);
    if chosen.trim().is_empty() {
        return Ok(None);
    }

    let path = std::path::Path::new(&chosen);
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("png")
        .to_ascii_lowercase();
    if ext == "jpg" || ext == "jpeg" {
        let rgb = image::DynamicImage::ImageRgba8(img.clone()).to_rgb8();
        rgb.save(path).map_err(|e| e.to_string())?;
    } else {
        img.save(path).map_err(|e| e.to_string())?;
    }
    Ok(Some(chosen))
}

#[allow(dead_code)]
pub fn save_image_auto(img: &RgbaImage, cfg: &AppConfig) -> Result<String, String> {
    let dir = std::path::Path::new(&cfg.save_dir);
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let ts = chrono::Local::now().format("%Y%m%d_%H%M%S");
    let ext = match cfg.image_format.to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" => "jpg",
        "bmp" => "bmp",
        _ => "png",
    };
    let path = dir.join(format!("RustShot_{}.{}", ts, ext));
    if ext == "jpg" {
        let rgb = image::DynamicImage::ImageRgba8(img.clone()).to_rgb8();
        rgb.save(&path).map_err(|e| e.to_string())?;
    } else {
        img.save(&path).map_err(|e| e.to_string())?;
    }
    Ok(path.to_string_lossy().into_owned())
}

/// Map an OCR word bounding box (in original image pixels) to clamped pin client coordinates
/// using the exact rendered client dimensions (`dw × dh`) so highlights stay 1:1 aligned at any zoom.
pub(crate) fn map_ocr_word_to_client_rect(
    wx: f32,
    wy: f32,
    ww: f32,
    wh: f32,
    img_w: u32,
    img_h: u32,
    dw: i32,
    dh: i32,
) -> (i32, i32, i32, i32) {
    if dw <= 0 || dh <= 0 {
        return (0, 0, 0, 0);
    }
    let sx = dw as f32 / img_w.max(1) as f32;
    let sy = dh as f32 / img_h.max(1) as f32;
    let x0 = ((wx * sx).floor() as i32 - 2).max(0).min(dw - 1);
    let y0 = ((wy * sy).floor() as i32 - 1).max(0).min(dh - 1);
    let x1 = (((wx + ww) * sx).ceil() as i32 + 2).max(x0).min(dw);
    let y1 = (((wy + wh) * sy).ceil() as i32 + 1).max(y0).min(dh);
    (x0, y0, x1, y1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pin_ocr_word_mapping_across_zooms_and_tiny_clamps() {
        // 1.0x zoom
        let (x0, y0, x1, y1) = map_ocr_word_to_client_rect(100.0, 40.0, 80.0, 20.0, 400, 200, 400, 200);
        assert_eq!((x0, y0, x1, y1), (98, 39, 182, 61));

        // 1.75x zoom
        let (x0, y0, x1, y1) = map_ocr_word_to_client_rect(100.0, 40.0, 80.0, 20.0, 400, 200, 700, 350);
        assert_eq!((x0, y0, x1, y1), (173, 69, 317, 106));

        // Tiny clamped pin window (32x32 min size) — must never panic or exceed bounds
        let (x0, y0, x1, y1) = map_ocr_word_to_client_rect(10.0, 5.0, 30.0, 15.0, 20, 10, 32, 32);
        assert!(x0 >= 0 && x1 <= 32 && x0 <= x1);
        assert!(y0 >= 0 && y1 <= 32 && y0 <= y1);
    }
}

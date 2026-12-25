use crate::capture::{rgba_to_bgra, ScreenRect};
use crate::clipboard;
use crate::config::AppConfig;
use crate::history;
use crate::overlay::to_wide;
use crate::pin;
use image::{ImageBuffer, Rgba, RgbaImage};
use std::sync::Arc;
use tiny_skia::{
    Color, FillRule, GradientStop, LinearGradient, Paint, PathBuilder, Pixmap, Point, SpreadMode,
    Transform,
};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{BOOL, COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint, FillRect,
    InvalidateRect, SelectObject, SetBkMode, SetStretchBltMode, SetTextColor, StretchDIBits,
    ANTIALIASED_QUALITY, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CLIP_DEFAULT_PRECIS,
    DEFAULT_CHARSET, DIB_RGB_COLORS, DT_CENTER, DT_SINGLELINE, DT_VCENTER, FF_SWISS, FW_SEMIBOLD,
    HALFTONE, OUT_DEFAULT_PRECIS, PAINTSTRUCT, SRCCOPY, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW,
    GetSystemMetrics, GetWindowLongPtrW, LoadCursorW, MoveWindow, PostQuitMessage, RegisterClassW,
    SendMessageW, SetForegroundWindow, SetWindowLongPtrW, ShowWindow, TranslateMessage,
    CREATESTRUCTW, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, HMENU, ICON_BIG, ICON_SMALL, IDC_ARROW,
    MSG, SM_CXSCREEN, SM_CYSCREEN, SW_SHOW, WM_COMMAND, WM_CREATE, WM_DESTROY, WM_ERASEBKGND,
    WM_KEYDOWN, WM_PAINT, WM_SETFONT, WM_SETICON, WM_SIZE, WNDCLASSW, WS_CAPTION, WS_CHILD,
    WS_EX_TOPMOST, WS_OVERLAPPEDWINDOW, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
};

#[derive(Debug, Clone, Copy)]
pub struct BeautifyOptions {
    pub preset_idx: usize,
    pub padding: u32,
    pub radius: u32,
    pub window_dots: bool,
    pub shadow_strength: u8, // 0..=100
}

impl Default for BeautifyOptions {
    fn default() -> Self {
        Self {
            preset_idx: 0,
            padding: 56,
            radius: 16,
            window_dots: true,
            shadow_strength: 75,
        }
    }
}

pub struct GradientPreset {
    pub name: &'static str,
    pub c0: [u8; 3],
    pub c1: [u8; 3],
    pub c2: [u8; 3],
}

pub const PRESETS: &[GradientPreset] = &[
    GradientPreset { name: "锻造琥珀", c0: [251, 146, 60], c1: [234, 88, 12], c2: [190, 24, 93] },
    GradientPreset { name: "深海流光", c0: [6, 182, 212], c1: [37, 99, 235], c2: [49, 46, 129] },
    GradientPreset { name: "极光紫雾", c0: [139, 92, 246], c1: [192, 38, 211], c2: [244, 63, 94] },
    GradientPreset { name: "翡翠薄雾", c0: [16, 185, 129], c1: [14, 165, 233], c2: [30, 64, 175] },
    GradientPreset { name: "曜石暗影", c0: [39, 46, 63], c1: [20, 24, 34], c2: [11, 13, 19] },
    GradientPreset { name: "宣纸极简", c0: [249, 248, 245], c1: [238, 236, 230], c2: [226, 224, 218] },
];

/// Render a CleanShot X / Xnip-grade beautified presentation frame around `src`:
/// diagonal multi-stop studio gradient + multi-layer soft drop shadow + optional macOS title bar
/// + anti-aliased rounded corners.
pub fn render_beautified(src: &RgbaImage, opts: BeautifyOptions) -> RgbaImage {
    let preset = &PRESETS[opts.preset_idx % PRESETS.len()];
    let sw = src.width().max(1);
    let sh = src.height().max(1);
    let bar_h = if opts.window_dots { 32u32 } else { 0u32 };
    let card_w = sw;
    let card_h = sh + bar_h;
    let pad = opts.padding.clamp(16, 160);
    let out_w = card_w + pad * 2;
    let out_h = card_h + pad * 2;

    let Some(mut pm) = Pixmap::new(out_w, out_h) else {
        return src.clone();
    };

    // 1. Diagonal 3-stop Studio Gradient Background
    let stops = vec![
        GradientStop::new(0.0, Color::from_rgba8(preset.c0[0], preset.c0[1], preset.c0[2], 255)),
        GradientStop::new(0.52, Color::from_rgba8(preset.c1[0], preset.c1[1], preset.c1[2], 255)),
        GradientStop::new(1.0, Color::from_rgba8(preset.c2[0], preset.c2[1], preset.c2[2], 255)),
    ];
    if let Some(shader) = LinearGradient::new(
        Point::from_xy(0.0, 0.0),
        Point::from_xy(out_w as f32, out_h as f32),
        stops,
        SpreadMode::Pad,
        Transform::identity(),
    ) {
        let mut paint = Paint::default();
        paint.shader = shader;
        if let Some(rect) = tiny_skia::Rect::from_xywh(0.0, 0.0, out_w as f32, out_h as f32) {
            pm.fill_rect(rect, &paint, Transform::identity(), None);
        }
    }

    let rad = (opts.radius as f32).min(card_w as f32 * 0.25).min(card_h as f32 * 0.25);

    // 2. Multi-layer soft realistic drop shadow
    if opts.shadow_strength > 0 {
        let base_a = opts.shadow_strength as f32 / 100.0;
        let layers = [
            (22.0f32, 16.0f32, 18.0f32),
            (15.0, 11.0, 26.0),
            (9.0, 7.0, 36.0),
            (4.0, 3.0, 48.0),
        ];
        for (spread, dy, alpha) in layers {
            let a = (alpha * base_a).round().clamp(1.0, 120.0) as u8;
            if let Some(path) = rrect_path(
                pad as f32 - spread * 0.45,
                pad as f32 + dy - spread * 0.35,
                card_w as f32 + spread * 0.9,
                card_h as f32 + spread * 0.85,
                rad + spread * 0.45,
            ) {
                let mut paint = Paint::default();
                paint.anti_alias = true;
                paint.set_color(Color::from_rgba8(6, 10, 20, a));
                pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
            }
        }
    }

    // 3. Build rounded card mask + optional top macOS titlebar strip
    let mut card_rgba: RgbaImage = ImageBuffer::new(card_w, card_h);
    if bar_h > 0 {
        // Detect if screenshot top row is dark or light so the window header blends seamlessly!
        let top_luma = sample_top_luma(src);
        let bar_bg = if top_luma < 110.0 {
            Rgba([30, 34, 44, 255])
        } else {
            Rgba([244, 245, 248, 255])
        };
        let sep_bg = if top_luma < 110.0 {
            Rgba([46, 52, 66, 255])
        } else {
            Rgba([224, 227, 232, 255])
        };
        for y in 0..bar_h {
            let col = if y + 1 == bar_h { sep_bg } else { bar_bg };
            for x in 0..card_w {
                card_rgba.put_pixel(x, y, col);
            }
        }
        // Copy screenshot below bar
        for y in 0..sh {
            for x in 0..sw {
                card_rgba.put_pixel(x, y + bar_h, *src.get_pixel(x, y));
            }
        }
        // Draw crisp anti-aliased macOS traffic-light dots onto bar via tiny-skia
        if let Some(mut bar_pm) = Pixmap::new(card_w, bar_h) {
            let dot_cols = [
                [255, 95, 86, 255],
                [255, 189, 46, 255],
                [39, 201, 63, 255],
            ];
            for (i, dc) in dot_cols.iter().enumerate() {
                if let Some(c) = PathBuilder::from_circle(18.0 + i as f32 * 20.0, bar_h as f32 * 0.5, 5.8) {
                    let mut p = Paint::default();
                    p.anti_alias = true;
                    p.set_color(Color::from_rgba8(dc[0], dc[1], dc[2], dc[3]));
                    bar_pm.fill_path(&c, &p, FillRule::Winding, Transform::identity(), None);
                }
            }
            let braw = bar_pm.data();
            for y in 0..bar_h {
                for x in 0..card_w {
                    let idx = ((y * card_w + x) * 4) as usize;
                    let a = braw[idx + 3] as u32;
                    if a > 0 {
                        let dst = card_rgba.get_pixel_mut(x, y);
                        let inv = 255 - a;
                        dst[0] = (braw[idx] as u32 + (dst[0] as u32 * inv) / 255).min(255) as u8;
                        dst[1] = (braw[idx + 1] as u32 + (dst[1] as u32 * inv) / 255).min(255) as u8;
                        dst[2] = (braw[idx + 2] as u32 + (dst[2] as u32 * inv) / 255).min(255) as u8;
                    }
                }
            }
        }
    } else {
        card_rgba.copy_from_slice(src.as_raw());
    }

    // 4. Render anti-aliased rounded-rect alpha mask for the card
    let mut mask_pm = Pixmap::new(card_w, card_h).unwrap();
    if let Some(path) = rrect_path(0.0, 0.0, card_w as f32, card_h as f32, rad) {
        let mut p = Paint::default();
        p.anti_alias = true;
        p.set_color(Color::from_rgba8(255, 255, 255, 255));
        mask_pm.fill_path(&path, &p, FillRule::Winding, Transform::identity(), None);
    }

    // 5. Composite rounded card onto gradient + shadow background
    let mut out = ImageBuffer::from_fn(out_w, out_h, |x, y| {
        let raw = pm.data();
        let i = ((y * out_w + x) * 4) as usize;
        Rgba([raw[i], raw[i + 1], raw[i + 2], 255])
    });

    let mraw = mask_pm.data();
    let craw = card_rgba.as_raw();
    for y in 0..card_h {
        for x in 0..card_w {
            let ci = ((y * card_w + x) * 4) as usize;
            let ma = mraw[ci + 3] as u32;
            if ma == 0 {
                continue;
            }
            let dst = out.get_pixel_mut(pad + x, pad + y);
            if ma == 255 {
                dst[0] = craw[ci];
                dst[1] = craw[ci + 1];
                dst[2] = craw[ci + 2];
                dst[3] = 255;
            } else {
                let inv = 255 - ma;
                dst[0] = ((craw[ci] as u32 * ma + dst[0] as u32 * inv) / 255) as u8;
                dst[1] = ((craw[ci + 1] as u32 * ma + dst[1] as u32 * inv) / 255) as u8;
                dst[2] = ((craw[ci + 2] as u32 * ma + dst[2] as u32 * inv) / 255) as u8;
                dst[3] = 255;
            }
        }
    }

    // Crisp subtle inner highlight border on card
    if let Some(mut rim_pm) = Pixmap::new(out_w, out_h) {
        if let Some(path) = rrect_path(
            pad as f32 + 0.5,
            pad as f32 + 0.5,
            card_w as f32 - 1.0,
            card_h as f32 - 1.0,
            rad,
        ) {
            let mut p = Paint::default();
            p.anti_alias = true;
            p.set_color(Color::from_rgba8(255, 255, 255, 58));
            let mut st = tiny_skia::Stroke::default();
            st.width = 1.0;
            rim_pm.stroke_path(&path, &p, &st, Transform::identity(), None);
        }
        let rraw = rim_pm.data();
        for y in 0..out_h {
            for x in 0..out_w {
                let idx = ((y * out_w + x) * 4) as usize;
                let a = rraw[idx + 3] as u32;
                if a > 0 {
                    let dst = out.get_pixel_mut(x, y);
                    let inv = 255 - a;
                    dst[0] = (rraw[idx] as u32 + (dst[0] as u32 * inv) / 255).min(255) as u8;
                    dst[1] = (rraw[idx + 1] as u32 + (dst[1] as u32 * inv) / 255).min(255) as u8;
                    dst[2] = (rraw[idx + 2] as u32 + (dst[2] as u32 * inv) / 255).min(255) as u8;
                }
            }
        }
    }

    out
}

fn sample_top_luma(img: &RgbaImage) -> f32 {
    let w = img.width().max(1);
    let step = (w / 24).max(1);
    let mut sum = 0.0f32;
    let mut n = 0usize;
    let mut x = 0;
    while x < w {
        let p = img.get_pixel(x, 0);
        sum += 0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32;
        n += 1;
        x += step;
    }
    if n == 0 { 240.0 } else { sum / n as f32 }
}

fn rrect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let r = r.min(w * 0.5).min(h * 0.5).max(0.0);
    let k = 0.5522848 * r;
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    if r > 0.0 {
        pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    }
    pb.line_to(x + w, y + h - r);
    if r > 0.0 {
        pb.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
    }
    pb.line_to(x + r, y + h);
    if r > 0.0 {
        pb.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
    }
    pb.line_to(x, y + r);
    if r > 0.0 {
        pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    }
    pb.close();
    pb.finish()
}

/// Open an interactive HiDPI Beautify Studio preview window for any screenshot.
pub fn spawn_beautify_window(src: RgbaImage, cfg: Arc<AppConfig>) {
    std::thread::spawn(move || {
        run_beautify_window(src, cfg);
    });
}

fn run_beautify_window(src: RgbaImage, cfg: Arc<AppConfig>) {
    struct BeautifyState {
        src: RgbaImage,
        opts: BeautifyOptions,
        rendered: RgbaImage,
        bgra: Vec<u8>,
        cfg: Arc<AppConfig>,
        scale: f32,
        dark: bool,
        status_note: String,
        btns: Vec<(usize, HWND)>,
    }

    let opts = BeautifyOptions::default();
    let rendered = render_beautified(&src, opts);
    let bgra = rgba_to_bgra(&rendered);
    let dark = cfg.general.dark_theme;

    let st = Box::into_raw(Box::new(BeautifyState {
        src,
        opts,
        rendered,
        bgra,
        cfg,
        scale: 1.0,
        dark,
        status_note: "点选下方风格与圆角边距，实时预览美化套壳效果".to_string(),
        btns: Vec::new(),
    }));

    impl BeautifyState {
        fn refresh(&mut self, hwnd: HWND) {
            self.rendered = render_beautified(&self.src, self.opts);
            self.bgra = rgba_to_bgra(&self.rendered);
            unsafe {
                let _ = InvalidateRect(hwnd, None, false);
            }
        }
    }

    unsafe fn layout_btns(hwnd: HWND, bs: &BeautifyState) {
        let mut rc = RECT::default();
        let _ = GetClientRect(hwnd, &mut rc);
        let cw = (rc.right - rc.left).max(480);
        let ch = (rc.bottom - rc.top).max(380);
        let s = bs.scale.max(1.0);
        let pad = (16.0 * s).round() as i32;
        let bh = (32.0 * s).round() as i32;
        let gap = (8.0 * s).round() as i32;

        // Row 1 (presets): 6 gradient preset buttons
        let y1 = ch - pad * 2 - bh * 2 - gap;
        let pw = ((cw - pad * 2 - gap * 5) / 6).max((64.0 * s).round() as i32);
        // Row 2 (toggles + actions)
        let y2 = ch - pad - bh;

        let mut x2_left = pad;
        let mut x2_right = cw - pad;

        for &(id, b) in &bs.btns {
            if (10..16).contains(&id) {
                let i = (id - 10) as i32;
                let _ = MoveWindow(b, pad + i * (pw + gap), y1, pw, bh, true);
            } else if matches!(id, 20 | 21 | 22) {
                let w = (98.0 * s).round() as i32;
                let _ = MoveWindow(b, x2_left, y2, w, bh, true);
                x2_left += w + gap;
            } else if matches!(id, 32 | 31 | 30) {
                let w = if id == 30 { (112.0 * s).round() as i32 } else { (86.0 * s).round() as i32 };
                x2_right -= w;
                let _ = MoveWindow(b, x2_right, y2, w, bh, true);
                x2_right -= gap;
            }
        }
    }

    unsafe extern "system" fn beautify_proc(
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
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut BeautifyState;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let bs = &mut *ptr;

        match msg {
            WM_ERASEBKGND => LRESULT(1),
            WM_SIZE => {
                layout_btns(hwnd, bs);
                let _ = InvalidateRect(hwnd, None, false);
                LRESULT(0)
            }
            WM_KEYDOWN => {
                if wparam.0 as u16 == VK_ESCAPE.0 {
                    let _ = DestroyWindow(hwnd);
                    return LRESULT(0);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_COMMAND => {
                let id = (wparam.0 & 0xFFFF) as usize;
                match id {
                    10..=15 => {
                        bs.opts.preset_idx = id - 10;
                        bs.status_note = format!("已切换背景：{}", PRESETS[bs.opts.preset_idx].name);
                        bs.refresh(hwnd);
                    }
                    20 => {
                        bs.opts.window_dots = !bs.opts.window_dots;
                        bs.status_note = if bs.opts.window_dots {
                            "已开启窗口顶部红黄绿标题栏"
                        } else {
                            "已关闭窗口顶部标题栏"
                        }
                        .to_string();
                        bs.refresh(hwnd);
                    }
                    21 => {
                        bs.opts.radius = match bs.opts.radius {
                            0 => 12,
                            12 => 20,
                            _ => 0,
                        };
                        bs.status_note = format!("圆角半径：{} px", bs.opts.radius);
                        bs.refresh(hwnd);
                    }
                    22 => {
                        bs.opts.padding = match bs.opts.padding {
                            32 => 56,
                            56 => 88,
                            _ => 32,
                        };
                        bs.status_note = format!("外边距：{} px", bs.opts.padding);
                        bs.refresh(hwnd);
                    }
                    30 => {
                        let _ = clipboard::copy_image_to_clipboard(&bs.rendered);
                        history::record_history(&bs.rendered, "美化");
                        bs.status_note = "✓ 已复制美化图到剪贴板并存入历史".to_string();
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    31 => {
                        if let Ok(Some(path)) = pin::save_image_with_dialog(&bs.rendered, &bs.cfg) {
                            let _ = clipboard::copy_image_to_clipboard(&bs.rendered);
                            history::record_history(&bs.rendered, "美化");
                            bs.status_note = format!("✓ 已保存：{}", path);
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    }
                    32 => {
                        let rect = ScreenRect {
                            x: 160,
                            y: 120,
                            w: bs.rendered.width() as i32,
                            h: bs.rendered.height() as i32,
                        };
                        history::record_history(&bs.rendered, "美化");
                        pin::spawn_pin_window(bs.rendered.clone(), rect, bs.cfg.clone());
                        let _ = DestroyWindow(hwnd);
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                let cw = rc.right;
                let ch = rc.bottom;
                let s = bs.scale.max(1.0);
                let pad = (16.0 * s).round() as i32;
                let bh = (32.0 * s).round() as i32;
                let gap = (8.0 * s).round() as i32;
                let top_h = (36.0 * s).round() as i32;
                let bot_h = pad * 2 + bh * 2 + gap + (8.0 * s).round() as i32;

                let bg = CreateSolidBrush(if bs.dark { COLORREF(0x0017110F) } else { COLORREF(0x00F4F7F8) });
                let _ = FillRect(hdc, &rc, bg);
                let _ = DeleteObject(bg);

                // Status header
                let face = to_wide("Microsoft YaHei UI");
                let hf = CreateFontW(
                    -(13.5 * s).round() as i32,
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
                    ANTIALIASED_QUALITY.0 as u32,
                    FF_SWISS.0 as u32,
                    PCWSTR(face.as_ptr()),
                );
                let old_f = SelectObject(hdc, hf);
                SetBkMode(hdc, TRANSPARENT);
                SetTextColor(hdc, if bs.dark { COLORREF(0x00D6C4BA) } else { COLORREF(0x00524A48) });
                let mut trc = RECT { left: pad, top: (6.0 * s).round() as i32, right: cw - pad, bottom: top_h };
                let mut wtxt: Vec<u16> = format!(
                    "{}   ({} × {} px)",
                    bs.status_note,
                    bs.rendered.width(),
                    bs.rendered.height()
                )
                .encode_utf16()
                .collect();
                DrawTextW(hdc, &mut wtxt, &mut trc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                SelectObject(hdc, old_f);
                let _ = DeleteObject(hf);

                // Preview stage
                let pw = (cw - pad * 2).max(40);
                let ph = (ch - top_h - bot_h).max(40);
                let iw = bs.rendered.width() as f32;
                let ih = bs.rendered.height() as f32;
                let sc = (pw as f32 / iw).min(ph as f32 / ih).min(1.0);
                let dw = (iw * sc).round().max(1.0) as i32;
                let dh = (ih * sc).round().max(1.0) as i32;
                let dx = pad + (pw - dw) / 2;
                let dy = top_h + (ph - dh) / 2;

                let bmi = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: bs.rendered.width() as i32,
                        biHeight: -(bs.rendered.height() as i32),
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB.0,
                        ..Default::default()
                    },
                    bmiColors: [Default::default(); 1],
                };
                SetStretchBltMode(hdc, HALFTONE);
                StretchDIBits(
                    hdc,
                    dx,
                    dy,
                    dw,
                    dh,
                    0,
                    0,
                    bs.rendered.width() as i32,
                    bs.rendered.height() as i32,
                    Some(bs.bgra.as_ptr() as *const _),
                    &bmi,
                    DIB_RGB_COLORS,
                    SRCCOPY,
                );

                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    unsafe {
        let cls = to_wide("RustShotBeautifyStudioClass");
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(beautify_proc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: PCWSTR(cls.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        let sx = GetSystemMetrics(SM_CXSCREEN).max(1024);
        let sy = GetSystemMetrics(SM_CYSCREEN).max(700);
        let est_s: f32 = if sx >= 2400 { 1.5 } else { 1.0 };
        let ww = ((820.0 * est_s).round() as i32).min((sx as f32 * 0.88) as i32);
        let wh = ((620.0 * est_s).round() as i32).min((sy as f32 * 0.88) as i32);

        if let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOPMOST,
            PCWSTR(cls.as_ptr()),
            PCWSTR(to_wide("美化套壳导出 · RustShot Studio").as_ptr()),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE | WS_CAPTION | WS_SYSMENU,
            ((sx - ww) / 2).max(20),
            ((sy - wh) / 2).max(20),
            ww,
            wh,
            None,
            None,
            hinst,
            Some(st as *const _),
        ) {
            let dpi = GetDpiForWindow(hwnd);
            let scale = if dpi >= 96 { dpi as f32 / 96.0 } else { 1.0 };
            (*st).scale = scale;

            let dm: BOOL = if dark { BOOL(1) } else { BOOL(0) };
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                &dm as *const _ as *const _,
                std::mem::size_of::<BOOL>() as u32,
            );
            if let Some(icon) = crate::settings_ui::create_app_hicon() {
                SendMessageW(hwnd, WM_SETICON, WPARAM(ICON_BIG as usize), LPARAM(icon.0 as isize));
                SendMessageW(hwnd, WM_SETICON, WPARAM(ICON_SMALL as usize), LPARAM(icon.0 as isize));
            }

            let face = to_wide("Microsoft YaHei UI");
            let font = CreateFontW(
                -(13.0 * scale).round() as i32,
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
                ANTIALIASED_QUALITY.0 as u32,
                FF_SWISS.0 as u32,
                PCWSTR(face.as_ptr()),
            );

            let make_btn = |id: usize, text: &str| {
                if let Ok(b) = CreateWindowExW(
                    Default::default(),
                    PCWSTR(to_wide("BUTTON").as_ptr()),
                    PCWSTR(to_wide(text).as_ptr()),
                    WS_CHILD | WS_VISIBLE | WS_TABSTOP,
                    0,
                    0,
                    80,
                    30,
                    hwnd,
                    HMENU(id as _),
                    hinst,
                    None,
                ) {
                    SendMessageW(b, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));
                    (*st).btns.push((id, b));
                }
            };

            for (i, p) in PRESETS.iter().enumerate() {
                make_btn(10 + i, p.name);
            }
            make_btn(20, "标题栏圆点");
            make_btn(21, "切换圆角");
            make_btn(22, "切换边距");
            make_btn(32, "置顶贴图");
            make_btn(31, "另存为...");
            make_btn(30, "复制美化图");

            layout_btns(hwnd, &*st);
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                if msg.message == WM_KEYDOWN && msg.wParam.0 as u16 == VK_ESCAPE.0 {
                    let _ = DestroyWindow(hwnd);
                    continue;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let _ = DeleteObject(font);
        }
        let _ = Box::from_raw(st);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_beautify_renders_larger_framed_image() {
        let src = RgbaImage::from_pixel(200, 120, Rgba([24, 28, 38, 255]));
        let opts = BeautifyOptions::default();
        let out = render_beautified(&src, opts);
        assert_eq!(out.width(), 200 + opts.padding * 2);
        assert_eq!(out.height(), 120 + 32 + opts.padding * 2);
        if let Ok(dir) = std::env::var("RUSTSHOT_DUMP_UI_DIR") {
            let _ = std::fs::create_dir_all(&dir);
            let _ = out.save(format!("{}/beautify_preview.png", dir));
        }
    }
}

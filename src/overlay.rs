use crate::ai::AiTask;
use crate::annotate::{
    list_available_text_fonts, measure_caret_pos_rich, measure_gdi_text_rich, render_annotations,
    Annotation, AnnotationStack, ToolKind, PALETTE,
};
use crate::capture::{CapturedDesktop, ScreenRect};
use crate::clipboard;
use crate::config::AppConfig;
use crate::uia::{self, TopWindowInfo};
use crate::ui_render::{
    compute_toolbar_layout, render_ui_chrome_onto_bgra, InlineTextChrome, TextStyleUi,
    ToolbarLayout, UiAction,
};
use image::RgbaImage;
use std::sync::{Arc, Mutex};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject,
    DrawTextW, EndPaint, ExcludeClipRect, GetMonitorInfoW, InvalidateRect, MonitorFromPoint,
    SelectClipRgn, SelectObject, SetBkMode, SetTextColor, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DIB_RGB_COLORS, DT_CENTER,
    DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, FF_DONTCARE, FW_NORMAL,
    FW_SEMIBOLD, MONITORINFO, MONITOR_DEFAULTTONEAREST, OUT_DEFAULT_PRECIS, PAINTSTRUCT, SRCCOPY,
    TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Accessibility::{
    SKF_CONFIRMHOTKEY, SKF_HOTKEYACTIVE, SKF_STICKYKEYSON, STICKYKEYS,
};
use windows::Win32::UI::Controls::Dialogs::{ChooseColorW, CC_FULLOPEN, CC_RGBINIT, CHOOSECOLORW};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::Ime::{
    ImmAssociateContext, ImmGetContext, ImmReleaseContext, ImmSetCompositionWindow, CFS_POINT,
    COMPOSITIONFORM, HIMC,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, VK_BACK, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END,
    VK_ESCAPE, VK_HOME, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    GetWindowLongPtrW, KillTimer, LoadCursorW, PostQuitMessage, RegisterClassW, SetCursor,
    SetForegroundWindow, SetTimer, SetWindowLongPtrW, ShowWindow, SystemParametersInfoW,
    TranslateMessage, CREATESTRUCTW, CS_DBLCLKS, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, IDC_ARROW,
    IDC_CROSS, IDC_IBEAM, IDC_SIZEALL, IDC_SIZENS, IDC_SIZENWSE, IDC_SIZEWE, MSG,
    SPI_GETSTICKYKEYS, SPI_SETSTICKYKEYS, SW_SHOW, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, WM_CHAR,
    WM_CREATE, WM_DESTROY, WM_ERASEBKGND, WM_IME_STARTCOMPOSITION, WM_KEYDOWN, WM_LBUTTONDBLCLK,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_RBUTTONUP, WM_TIMER,
    WNDCLASSW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};

const CARET_TIMER_ID: usize = 77;

#[derive(Debug)]
pub enum OverlayOutcome {
    Copy(RgbaImage),
    Save(RgbaImage),
    Pin(RgbaImage, ScreenRect),
    Ocr(RgbaImage),
    Qr(RgbaImage),
    Ai(RgbaImage, ScreenRect, AiTask),
    Beautify(RgbaImage),
    ScrollCapture(ScreenRect),
    GifRecord(ScreenRect),
    ColorCopied(String),
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DragMode {
    None,
    Selecting,
    MovingSelection,
    Resizing(u8),
    Drawing,
    MovingInlineText,
    MovingAnnotation(usize),
    EditingAnnotationHandle(usize, usize),
    MovingToolbar,
}

#[derive(Debug, Clone)]
struct InlineTextEdit {
    x: f32,
    y: f32,
    text: String,
    caret: usize, // character index
    caret_visible: bool,
    color: [u8; 4],
    font_size: f32,
    font_family: String,
    bold: bool,
    italic: bool,
    outline: bool,
    bg_fill: bool,
    /// Pending UTF-16 high surrogate for emoji/supplementary plane chars
    pending_surrogate: Option<u16>,
}

impl InlineTextEdit {
    #[allow(clippy::too_many_arguments)]
    fn new(
        x: f32,
        y: f32,
        color: [u8; 4],
        font_size: f32,
        font_family: String,
        bold: bool,
        italic: bool,
        outline: bool,
        bg_fill: bool,
    ) -> Self {
        Self {
            x,
            y,
            text: String::new(),
            caret: 0,
            caret_visible: true,
            color,
            font_size,
            font_family,
            bold,
            italic,
            outline,
            bg_fill,
            pending_surrogate: None,
        }
    }

    fn box_rect(&self) -> ScreenRect {
        let (tw, th) = measure_gdi_text_rich(
            &self.text,
            self.font_size,
            &self.font_family,
            self.bold,
            self.italic,
        );
        let min_w = if self.text.is_empty() { 150 } else { 40 };
        ScreenRect {
            x: self.x.round() as i32 - 8,
            y: self.y.round() as i32 - 5,
            w: (tw + 18).max(min_w),
            h: th + 10,
        }
    }

    fn caret_screen_pos(&self) -> (i32, i32, i32) {
        let (cx, cy, ch) = measure_caret_pos_rich(
            &self.text,
            self.caret,
            self.font_size,
            &self.font_family,
            self.bold,
            self.italic,
        );
        (self.x.round() as i32 + cx, self.y.round() as i32 + cy, ch)
    }

    fn chrome(&self) -> InlineTextChrome {
        let (cx, cy, ch) = self.caret_screen_pos();
        InlineTextChrome {
            box_rect: self.box_rect(),
            caret_x: cx,
            caret_y: cy,
            caret_h: ch,
            caret_visible: self.caret_visible,
            is_empty: self.text.is_empty(),
            color: self.color,
        }
    }

    fn to_annotation(&self) -> Annotation {
        Annotation::Text {
            x: self.x,
            y: self.y,
            text: self.text.clone(),
            color: self.color,
            font_size: self.font_size,
            font_family: self.font_family.clone(),
            bold: self.bold,
            italic: self.italic,
            outline: self.outline,
            bg_fill: self.bg_fill,
        }
    }

    fn insert_str(&mut self, s: &str) {
        let byte_idx = char_to_byte_idx(&self.text, self.caret);
        self.text.insert_str(byte_idx, s);
        self.caret += s.chars().count();
        self.caret_visible = true;
    }

    fn insert_char(&mut self, c: char) {
        let byte_idx = char_to_byte_idx(&self.text, self.caret);
        self.text.insert(byte_idx, c);
        self.caret += 1;
        self.caret_visible = true;
    }

    fn backspace(&mut self) {
        if self.caret > 0 {
            let start = char_to_byte_idx(&self.text, self.caret - 1);
            let end = char_to_byte_idx(&self.text, self.caret);
            self.text.replace_range(start..end, "");
            self.caret -= 1;
            self.caret_visible = true;
        }
    }

    fn delete_forward(&mut self) {
        let total = self.text.chars().count();
        if self.caret < total {
            let start = char_to_byte_idx(&self.text, self.caret);
            let end = char_to_byte_idx(&self.text, self.caret + 1);
            self.text.replace_range(start..end, "");
            self.caret_visible = true;
        }
    }
}

fn char_to_byte_idx(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(b, _)| b)
        .unwrap_or(s.len())
}

struct OverlayState {
    desktop: CapturedDesktop,
    dimmed_bgra: Vec<u8>,
    window_rects: Vec<ScreenRect>,
    element_rects: Arc<Mutex<Vec<ScreenRect>>>,
    hover_depth: usize,
    color_fmt_rgb: bool,
    saved_himc: HIMC,
    ime_enabled: bool,
    selection: Option<ScreenRect>,
    hover_win: Option<ScreenRect>,
    cursor: (i32, i32),
    drag_mode: DragMode,
    drag_start: (i32, i32),
    drag_last: (i32, i32),
    drag_orig_sel: Option<ScreenRect>,

    active_tool: ToolKind,
    color_idx: usize,
    custom_color: Option<[u8; 4]>,
    width_idx: usize,
    font_size: f32,
    font_family: String,
    text_bold: bool,
    text_italic: bool,
    text_outline: bool,
    text_bg: bool,
    show_font_dropdown: bool,
    show_size_dropdown: bool,
    font_dropdown_scroll: usize,

    stack: AnnotationStack,
    selected_ann: Option<usize>,
    inline_text: Option<InlineTextEdit>,
    live_points: Vec<(f32, f32)>,
    live_end: (f32, f32),

    toolbar: Option<ToolbarLayout>,
    hover_btn: Option<usize>,
    show_ai_menu: bool,
    dpi_scale: f32,
    accent_rgb: [u8; 3],
    show_size_badge: bool,
    show_shortcut_hud: bool,
    toolbar_custom_pos: Option<(i32, i32)>,
    toolbar_drag_offset: (i32, i32),

    outcome: Option<OverlayOutcome>,
}

const STROKE_WIDTHS: [f32; 3] = [2.5, 4.5, 8.0];

impl OverlayState {
    fn new(
        desktop: CapturedDesktop,
        window_rects: Vec<ScreenRect>,
        element_rects: Arc<Mutex<Vec<ScreenRect>>>,
        cfg: &AppConfig,
    ) -> Self {
        let keep = ((100u32.saturating_sub(cfg.appearance.mask_opacity as u32)) * 256) / 100;
        let mut dimmed_bgra = desktop.bgra.clone();
        for px in dimmed_bgra.chunks_exact_mut(4) {
            px[0] = ((px[0] as u32 * keep) >> 8) as u8;
            px[1] = ((px[1] as u32 * keep) >> 8) as u8;
            px[2] = ((px[2] as u32 * keep) >> 8) as u8;
            px[3] = 255;
        }
        let width_idx = if cfg.annotate.default_stroke_width <= 2 {
            0
        } else if cfg.annotate.default_stroke_width <= 5 {
            1
        } else {
            2
        };
        let accent_rgb = parse_hex_color(&cfg.appearance.selection_border_color);
        Self {
            desktop,
            dimmed_bgra,
            window_rects,
            element_rects,
            hover_depth: 0,
            color_fmt_rgb: cfg.appearance.magnifier_default_rgb,
            saved_himc: HIMC::default(),
            ime_enabled: false,
            selection: None,
            hover_win: None,
            cursor: (0, 0),
            drag_mode: DragMode::None,
            drag_start: (0, 0),
            drag_last: (0, 0),
            drag_orig_sel: None,
            active_tool: ToolKind::Select,
            color_idx: 0,
            custom_color: None,
            width_idx,
            font_size: cfg.annotate.default_font_size.clamp(12, 72) as f32,
            font_family: cfg.annotate.default_font_family.clone(),
            text_bold: cfg.annotate.text_bold_default,
            text_italic: cfg.annotate.text_italic_default,
            text_outline: cfg.annotate.text_outline_default,
            text_bg: cfg.annotate.text_bg_default,
            show_font_dropdown: false,
            show_size_dropdown: false,
            font_dropdown_scroll: 0,
            stack: AnnotationStack::new(),
            selected_ann: None,
            inline_text: None,
            live_points: Vec::new(),
            live_end: (0.0, 0.0),
            toolbar: None,
            hover_btn: None,
            show_ai_menu: false,
            dpi_scale: 1.0,
            accent_rgb,
            show_size_badge: cfg.appearance.show_size_badge,
            show_shortcut_hud: cfg.appearance.show_shortcut_hud,
            toolbar_custom_pos: None,
            toolbar_drag_offset: (0, 0),
            outcome: None,
        }
    }

    fn current_color(&self) -> [u8; 4] {
        self.custom_color.unwrap_or(PALETTE[self.color_idx])
    }

    fn current_width(&self) -> f32 {
        STROKE_WIDTHS[self.width_idx]
    }

    fn effective_selection(&self) -> Option<ScreenRect> {
        self.selection.or(self.hover_win)
    }

    fn set_ime_enabled(&mut self, hwnd: HWND, enable: bool) {
        if self.ime_enabled == enable {
            return;
        }
        unsafe {
            if enable {
                let _ = ImmAssociateContext(hwnd, self.saved_himc);
            } else {
                let _ = ImmAssociateContext(hwnd, HIMC::default());
            }
        }
        self.ime_enabled = enable;
    }

    fn commit_inline_text(&mut self, hwnd: HWND) {
        if let Some(edit) = self.inline_text.take() {
            if !edit.text.trim().is_empty() {
                self.stack.push(edit.to_annotation());
            }
        }
        self.set_ime_enabled(hwnd, false);
    }

    fn rebuild_toolbar(&mut self) {
        if let Some(sel) = self.selection {
            if self.drag_mode != DragMode::Selecting && sel.w >= 8 && sel.h >= 8 {
                let text_style = TextStyleUi {
                    font_size: self.font_size,
                    font_family: self.font_family.clone(),
                    bold: self.text_bold,
                    italic: self.text_italic,
                    outline: self.text_outline,
                    bg_fill: self.text_bg,
                    active_color: self.current_color(),
                    show_font_dropdown: self.show_font_dropdown,
                    show_size_dropdown: self.show_size_dropdown,
                    font_scroll: self.font_dropdown_scroll,
                };
                let mon_bounds = monitor_bounds_for_selection(
                    sel,
                    self.desktop.origin_x,
                    self.desktop.origin_y,
                    self.desktop.width as i32,
                    self.desktop.height as i32,
                );
                self.toolbar = Some(compute_toolbar_layout(
                    sel,
                    mon_bounds,
                    self.active_tool,
                    self.color_idx,
                    self.width_idx,
                    &text_style,
                    self.show_ai_menu,
                    self.dpi_scale,
                    self.toolbar_custom_pos,
                ));
                return;
            }
        }
        self.toolbar = None;
        self.hover_btn = None;
    }

    fn hit_toolbar_button(&self, px: i32, py: i32) -> Option<usize> {
        let t = self.toolbar.as_ref()?;
        // Prioritize floating dropdown items (row == 2) over underlying toolbar buttons
        if let Some(idx) = t
            .buttons
            .iter()
            .enumerate()
            .find(|(_, b)| b.row == 2 && b.rect.contains(px, py))
            .map(|(i, _)| i)
        {
            return Some(idx);
        }
        t.buttons
            .iter()
            .enumerate()
            .find(|(_, b)| b.row != 2 && b.rect.contains(px, py))
            .map(|(i, _)| i)
    }

    fn finalize_image(&mut self, hwnd: HWND) -> Option<(RgbaImage, ScreenRect)> {
        self.commit_inline_text(hwnd);
        let sel = self.selection?;
        if sel.w < 2 || sel.h < 2 {
            return None;
        }
        let base = self.desktop.crop_rgba(sel);
        let rendered = render_annotations(&base, &self.stack.items, sel.x as f32, sel.y as f32);
        let abs_rect = ScreenRect {
            x: sel.x + self.desktop.origin_x,
            y: sel.y + self.desktop.origin_y,
            w: sel.w,
            h: sel.h,
        };
        Some((rendered, abs_rect))
    }

    fn build_live_annotation(&self) -> Option<Annotation> {
        if self.drag_mode != DragMode::Drawing {
            return None;
        }
        let (x0, y0) = (self.drag_start.0 as f32, self.drag_start.1 as f32);
        let (mut x1, mut y1) = self.live_end;
        let shift = unsafe { (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0 };
        if shift {
            match self.active_tool {
                ToolKind::Rect | ToolKind::Ellipse => {
                    let side = (x1 - x0).abs().max((y1 - y0).abs());
                    x1 = x0 + side * (x1 - x0).signum();
                    y1 = y0 + side * (y1 - y0).signum();
                }
                ToolKind::Arrow => {
                    let dx = x1 - x0;
                    let dy = y1 - y0;
                    let len = dx.hypot(dy);
                    let ang = (dy.atan2(dx) / (std::f32::consts::FRAC_PI_4)).round()
                        * std::f32::consts::FRAC_PI_4;
                    x1 = x0 + len * ang.cos();
                    y1 = y0 + len * ang.sin();
                }
                _ => {}
            }
        }
        let color = self.current_color();
        let width = self.current_width();
        match self.active_tool {
            ToolKind::Rect => Some(Annotation::Rect { x0, y0, x1, y1, color, width }),
            ToolKind::Ellipse => Some(Annotation::Ellipse { x0, y0, x1, y1, color, width }),
            ToolKind::Arrow => Some(Annotation::Arrow { x0, y0, x1, y1, color, width }),
            ToolKind::Pen => Some(Annotation::Pen {
                points: self.live_points.clone(),
                color,
                width,
            }),
            ToolKind::Highlighter => Some(Annotation::Highlighter {
                points: self.live_points.clone(),
                color,
                width,
            }),
            ToolKind::Mosaic => Some(Annotation::Mosaic {
                x0,
                y0,
                x1,
                y1,
                block_size: (width * 2.5) as u32 + 4,
            }),
            ToolKind::Blur => Some(Annotation::Blur {
                x0,
                y0,
                x1,
                y1,
                radius: (width * 2.0) as u32 + 4,
            }),
            ToolKind::SmartErase => Some(Annotation::SmartErase {
                points: self.live_points.clone(),
                radius: (width * 3.0).max(10.0),
            }),
            _ => None,
        }
    }

    fn hit_handle(&self, px: i32, py: i32) -> Option<u8> {
        let sel = self.selection?;
        let mx = sel.x + sel.w / 2;
        let my = sel.y + sel.h / 2;
        let pts = [
            (sel.x, sel.y),
            (mx, sel.y),
            (sel.right(), sel.y),
            (sel.right(), my),
            (sel.right(), sel.bottom()),
            (mx, sel.bottom()),
            (sel.x, sel.bottom()),
            (sel.x, my),
        ];
        for (i, (hx, hy)) in pts.iter().enumerate() {
            if (px - hx).abs() <= 7 && (py - hy).abs() <= 7 {
                return Some(i as u8);
            }
        }
        None
    }

    fn hit_existing_annotation(&self, px: i32, py: i32) -> Option<usize> {
        for i in (0..self.stack.items.len()).rev() {
            if self.stack.items[i].hit_test(px, py) {
                return Some(i);
            }
        }
        None
    }

    fn update_hover_window(&mut self, px: i32, py: i32) {
        if self.selection.is_some() {
            return;
        }
        let bounds = self.desktop.bounds();
        let picked = if let Ok(elems) = self.element_rects.lock() {
            uia::pick_smart_hover_rect(&elems, &self.window_rects, px, py, self.hover_depth)
        } else {
            self.window_rects.iter().copied().find(|r| r.contains(px, py))
        };
        self.hover_win = picked.map(|r| r.clamped_to(bounds));
    }

    fn sync_ime_window(&self, hwnd: HWND) {
        if let Some(ref edit) = self.inline_text {
            let (cx, cy, ch) = edit.caret_screen_pos();
            unsafe {
                let himc = ImmGetContext(hwnd);
                if !himc.is_invalid() {
                    let cf = COMPOSITIONFORM {
                        dwStyle: CFS_POINT,
                        ptCurrentPos: POINT { x: cx, y: cy + ch },
                        rcArea: RECT::default(),
                    };
                    let _ = ImmSetCompositionWindow(himc, &cf);
                    let _ = ImmReleaseContext(hwnd, himc);
                }
            }
        }
    }
}

/// `direct_mode`: 0 = normal capture, 1 = quick OCR, 2 = quick GIF, 3 = quick Scroll, 4 = quick QR
pub fn run_capture_overlay(
    desktop: CapturedDesktop,
    top_windows: Vec<TopWindowInfo>,
    cfg: &AppConfig,
    direct_mode: u8,
) -> OverlayOutcome {
    run_capture_overlay_with_initial_sel(desktop, top_windows, cfg, direct_mode, None)
}

/// Temporarily suppresses Windows' "5x Shift = Sticky Keys" popup while the capture overlay
/// is active (Microsoft's recommended Win32 pattern for apps that frequently use `Shift`).
/// If Sticky Keys is already enabled (`SKF_STICKYKEYSON`), leaves system accessibility untouched.
/// Always restores the exact original `STICKYKEYS` flags on `Drop` without writing the registry.
struct StickyKeysGuard {
    saved: Option<STICKYKEYS>,
}

impl StickyKeysGuard {
    fn acquire() -> Self {
        let mut sk = STICKYKEYS {
            cbSize: std::mem::size_of::<STICKYKEYS>() as u32,
            ..Default::default()
        };
        let ok = unsafe {
            SystemParametersInfoW(
                SPI_GETSTICKYKEYS,
                sk.cbSize,
                Some((&mut sk as *mut STICKYKEYS).cast()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
            .is_ok()
        };
        if !ok {
            return Self { saved: None };
        }
        let already_on = (sk.dwFlags & SKF_STICKYKEYSON).0 != 0;
        let hotkey_flags = SKF_HOTKEYACTIVE | SKF_CONFIRMHOTKEY;
        if already_on || (sk.dwFlags & hotkey_flags).0 == 0 {
            return Self { saved: None };
        }
        let mut suppressed = sk;
        suppressed.dwFlags &= !hotkey_flags;
        let applied = unsafe {
            SystemParametersInfoW(
                SPI_SETSTICKYKEYS,
                suppressed.cbSize,
                Some((&mut suppressed as *mut STICKYKEYS).cast()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
            .is_ok()
        };
        Self {
            saved: if applied { Some(sk) } else { None },
        }
    }
}

impl Drop for StickyKeysGuard {
    fn drop(&mut self) {
        if let Some(mut orig) = self.saved.take() {
            unsafe {
                let _ = SystemParametersInfoW(
                    SPI_SETSTICKYKEYS,
                    orig.cbSize,
                    Some((&mut orig as *mut STICKYKEYS).cast()),
                    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
                );
            }
        }
    }
}

fn run_capture_overlay_with_initial_sel(
    desktop: CapturedDesktop,
    top_windows: Vec<TopWindowInfo>,
    cfg: &AppConfig,
    direct_mode: u8,
    initial_sel: Option<ScreenRect>,
) -> OverlayOutcome {
    let _sticky_guard = StickyKeysGuard::acquire();
    let ox = desktop.origin_x;
    let oy = desktop.origin_y;
    let w = desktop.width as i32;
    let h = desktop.height as i32;
    let desk_bounds = desktop.bounds();
    let window_rects: Vec<ScreenRect> = top_windows.iter().map(|tw| tw.rect).collect();
    let element_rects = Arc::new(Mutex::new(Vec::<ScreenRect>::new()));

    struct Wrapper {
        state: OverlayState,
        direct_mode: u8,
    }
    let mut init_state = OverlayState::new(desktop, window_rects, element_rects.clone(), cfg);
    if let Some(sel) = initial_sel {
        init_state.selection = Some(sel);
        init_state.active_tool = ToolKind::Rect;
    }
    let raw_ptr = Box::into_raw(Box::new(Wrapper {
        state: init_state,
        direct_mode,
    }));

    let class_name = to_wide("RustShotOverlayClass");

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_CREATE {
            let cs = &*(lparam.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
            let wrap = &mut *(cs.lpCreateParams as *mut Wrapper);
            // Detach IME while outside inline text editing so single-key shortcuts (l/s/p/o/c/1-9)
            // work 100% case-insensitively even when Chinese Pinyin IME is active!
            wrap.state.saved_himc = ImmAssociateContext(hwnd, HIMC::default());
            wrap.state.ime_enabled = false;
            let dpi = GetDpiForWindow(hwnd);
            wrap.state.dpi_scale = if dpi >= 96 { (dpi as f32 / 96.0).clamp(1.0, 2.5) } else { 1.0 };
            if wrap.state.selection.is_some() {
                wrap.state.rebuild_toolbar();
            }
            SetTimer(hwnd, CARET_TIMER_ID, 530, None);
            return LRESULT(0);
        }

        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Wrapper;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let wrap = &mut *ptr;
        let st = &mut wrap.state;

        match msg {
            WM_ERASEBKGND => LRESULT(1),
            WM_TIMER => {
                if wparam.0 == CARET_TIMER_ID {
                    if let Some(ref mut edit) = st.inline_text {
                        edit.caret_visible = !edit.caret_visible;
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
                LRESULT(0)
            }
            WM_IME_STARTCOMPOSITION => {
                st.sync_ime_window(hwnd);
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_CHAR => {
                if let Some(ref mut edit) = st.inline_text {
                    let code = wparam.0 as u16;
                    if (0xD800..=0xDBFF).contains(&code) {
                        edit.pending_surrogate = Some(code);
                    } else if (0xDC00..=0xDFFF).contains(&code) {
                        if let Some(hi) = edit.pending_surrogate.take() {
                            if let Some(ch) = std::char::decode_utf16([hi, code]).next().and_then(|r| r.ok()) {
                                edit.insert_char(ch);
                            }
                        }
                    } else {
                        edit.pending_surrogate = None;
                        // Ignore control chars (handled in WM_KEYDOWN), allow printable Unicode (incl. Chinese IME output!)
                        if code >= 0x20 {
                            if let Some(ch) = char::from_u32(code as u32) {
                                edit.insert_char(ch);
                                st.sync_ime_window(hwnd);
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                        }
                    }
                }
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                let delta = ((wparam.0 >> 16) as i16) as i32;
                let up = delta > 0;
                if st.show_font_dropdown {
                    let total = list_available_text_fonts().len();
                    let max_off = total.saturating_sub(10);
                    if up {
                        st.font_dropdown_scroll = st.font_dropdown_scroll.saturating_sub(2);
                    } else {
                        st.font_dropdown_scroll = (st.font_dropdown_scroll + 2).min(max_off);
                    }
                    st.rebuild_toolbar();
                    let _ = InvalidateRect(hwnd, None, false);
                } else if let Some(ref mut edit) = st.inline_text {
                    let step = if up { 2.0 } else { -2.0 };
                    edit.font_size = (edit.font_size + step).clamp(12.0, 72.0);
                    st.font_size = edit.font_size;
                    st.rebuild_toolbar();
                    st.sync_ime_window(hwnd);
                    let _ = InvalidateRect(hwnd, None, false);
                } else if st.selection.is_none() {
                    // Hovering before selection: scroll wheel cycles UIA parent/child element hierarchy!
                    if up {
                        st.hover_depth = (st.hover_depth + 1).min(12);
                    } else {
                        st.hover_depth = st.hover_depth.saturating_sub(1);
                    }
                    st.update_hover_window(st.cursor.0, st.cursor.1);
                    let _ = InvalidateRect(hwnd, None, false);
                } else if st.active_tool == ToolKind::Text {
                    let step = if up { 2.0 } else { -2.0 };
                    st.font_size = (st.font_size + step).clamp(12.0, 72.0);
                    st.rebuild_toolbar();
                    let _ = InvalidateRect(hwnd, None, false);
                } else if let Some(aidx) = st.selected_ann {
                    if let Some(ann) = st.stack.items.get_mut(aidx) {
                        if ann.adjust_size(if up { 1.0 } else { -1.0 }) {
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    }
                } else if st.active_tool != ToolKind::Select {
                    if up && st.width_idx < 2 {
                        st.width_idx += 1;
                    } else if !up && st.width_idx > 0 {
                        st.width_idx -= 1;
                    }
                    st.rebuild_toolbar();
                    let _ = InvalidateRect(hwnd, None, false);
                }
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let px = (lparam.0 & 0xFFFF) as i16 as i32;
                let py = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                st.cursor = (px, py);

                match st.drag_mode {
                    DragMode::None => {
                        st.update_hover_window(px, py);
                        st.hover_btn = st.hit_toolbar_button(px, py);
                        if st.hover_btn.is_some() {
                            let _ = SetCursor(LoadCursorW(None, IDC_ARROW).unwrap_or_default());
                        } else if st
                            .toolbar
                            .as_ref()
                            .and_then(|t| t.dropdown_panel)
                            .map(|d| d.contains(px, py))
                            .unwrap_or(false)
                        {
                            let _ = SetCursor(LoadCursorW(None, IDC_ARROW).unwrap_or_default());
                        } else if st
                            .toolbar
                            .as_ref()
                            .map(|t| t.main_panel.contains(px, py))
                            .unwrap_or(false)
                        {
                            let _ = SetCursor(LoadCursorW(None, IDC_SIZEALL).unwrap_or_default());
                        } else if let Some(ref edit) = st.inline_text {
                            let br = edit.box_rect();
                            if is_near_border(br, px, py) {
                                let _ = SetCursor(LoadCursorW(None, IDC_SIZEALL).unwrap_or_default());
                            } else if br.contains(px, py) {
                                let _ = SetCursor(LoadCursorW(None, IDC_IBEAM).unwrap_or_default());
                            } else {
                                let _ = SetCursor(LoadCursorW(None, IDC_IBEAM).unwrap_or_default());
                            }
                        } else if st
                            .selected_ann
                            .and_then(|idx| st.stack.items.get(idx))
                            .and_then(|ann| ann.hit_control_handle(px, py, 10.0 * st.dpi_scale))
                            .is_some()
                        {
                            let _ = SetCursor(LoadCursorW(None, IDC_SIZENWSE).unwrap_or_default());
                        } else if let Some(hid) = st.hit_handle(px, py) {
                            let cur = match hid {
                                0 | 4 | 2 | 6 => IDC_SIZENWSE,
                                1 | 5 => IDC_SIZENS,
                                _ => IDC_SIZEWE,
                            };
                            let _ = SetCursor(LoadCursorW(None, cur).unwrap_or_default());
                        } else if st.active_tool == ToolKind::Text {
                            let _ = SetCursor(LoadCursorW(None, IDC_IBEAM).unwrap_or_default());
                        } else if st.active_tool == ToolKind::Select
                            && st.selection.map(|s| s.contains(px, py)).unwrap_or(false)
                        {
                            let _ = SetCursor(LoadCursorW(None, IDC_SIZEALL).unwrap_or_default());
                        } else {
                            let _ = SetCursor(LoadCursorW(None, IDC_CROSS).unwrap_or_default());
                        }
                    }
                    DragMode::Selecting => {
                        st.selection = Some(ScreenRect::normalized(
                            st.drag_start.0,
                            st.drag_start.1,
                            px,
                            py,
                        ));
                    }
                    DragMode::MovingSelection => {
                        if let Some(orig) = st.drag_orig_sel {
                            let dx = px - st.drag_start.0;
                            let dy = py - st.drag_start.1;
                            let dw = st.desktop.width as i32;
                            let dh = st.desktop.height as i32;
                            st.selection = Some(ScreenRect {
                                x: (orig.x + dx).clamp(0, (dw - orig.w).max(0)),
                                y: (orig.y + dy).clamp(0, (dh - orig.h).max(0)),
                                w: orig.w,
                                h: orig.h,
                            });
                            st.rebuild_toolbar();
                        }
                    }
                    DragMode::Resizing(hid) => {
                        if let Some(orig) = st.drag_orig_sel {
                            let mut lx = orig.x;
                            let mut ty = orig.y;
                            let mut rx = orig.right();
                            let mut by = orig.bottom();
                            match hid {
                                0 => { lx = px; ty = py; }
                                1 => { ty = py; }
                                2 => { rx = px; ty = py; }
                                3 => { rx = px; }
                                4 => { rx = px; by = py; }
                                5 => { by = py; }
                                6 => { lx = px; by = py; }
                                7 => { lx = px; }
                                _ => {}
                            }
                            st.selection = Some(ScreenRect::normalized(lx, ty, rx, by));
                            st.rebuild_toolbar();
                        }
                    }
                    DragMode::MovingInlineText => {
                        let dx = (px - st.drag_last.0) as f32;
                        let dy = (py - st.drag_last.1) as f32;
                        st.drag_last = (px, py);
                        if let Some(ref mut edit) = st.inline_text {
                            edit.x += dx;
                            edit.y += dy;
                        }
                        st.sync_ime_window(hwnd);
                    }
                    DragMode::MovingAnnotation(idx) => {
                        let dx = (px - st.drag_last.0) as f32;
                        let dy = (py - st.drag_last.1) as f32;
                        st.drag_last = (px, py);
                        if let Some(ann) = st.stack.items.get_mut(idx) {
                            ann.translate(dx, dy);
                        }
                    }
                    DragMode::EditingAnnotationHandle(idx, hidx) => {
                        let shift = (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0;
                        if let Some(ann) = st.stack.items.get_mut(idx) {
                            ann.drag_control_handle(hidx, px as f32, py as f32, shift);
                        }
                    }
                    DragMode::MovingToolbar => {
                        let nx = px - st.toolbar_drag_offset.0;
                        let ny = py - st.toolbar_drag_offset.1;
                        st.toolbar_custom_pos = Some((nx, ny));
                        st.rebuild_toolbar();
                    }
                    DragMode::Drawing => {
                        st.live_end = (px as f32, py as f32);
                        if matches!(
                            st.active_tool,
                            ToolKind::Pen | ToolKind::Highlighter | ToolKind::SmartErase
                        ) {
                            st.live_points.push((px as f32, py as f32));
                        }
                    }
                }
                let _ = InvalidateRect(hwnd, None, false);
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                let px = (lparam.0 & 0xFFFF) as i16 as i32;
                let py = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                st.cursor = (px, py);

                // 1. Toolbar / dropdown button click (keep inline text active for style changes!)
                if let Some(idx) = st.hit_toolbar_button(px, py) {
                    if let Some(action) = st.toolbar.as_ref().and_then(|t| t.buttons.get(idx)).map(|b| b.action) {
                        handle_ui_action(hwnd, st, action);
                        let _ = InvalidateRect(hwnd, None, false);
                        return LRESULT(0);
                    }
                }

                // If a floating font/size dropdown is open, clicking its padding swallows the click; clicking outside closes it cleanly
                if st.show_font_dropdown || st.show_size_dropdown {
                    let in_dd = st
                        .toolbar
                        .as_ref()
                        .and_then(|t| t.dropdown_panel)
                        .map(|d| d.contains(px, py))
                        .unwrap_or(false);
                    if !in_dd {
                        st.show_font_dropdown = false;
                        st.show_size_dropdown = false;
                        st.rebuild_toolbar();
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    return LRESULT(0);
                }

                // 1.5 Drag toolbar freely by its left grip handle or any non-button area of the main bar!
                if let Some(mp) = st.toolbar.as_ref().map(|t| t.main_panel) {
                    if mp.contains(px, py) {
                        st.drag_mode = DragMode::MovingToolbar;
                        st.toolbar_drag_offset = (px - mp.x, py - mp.y);
                        SetCapture(hwnd);
                        return LRESULT(0);
                    }
                }

                if st.show_ai_menu {
                    st.show_ai_menu = false;
                    st.rebuild_toolbar();
                }

                // 2. If an inline text box is currently active:
                //    - Clicking on/near its box starts dragging it smoothly anywhere on canvas!
                //    - Clicking outside commits it (and if Text tool is still active inside selection, opens a fresh text box at the clicked spot!)
                if let Some(ref edit) = st.inline_text {
                    let br = edit.box_rect();
                    if br.contains(px, py) || is_near_border(br, px, py) {
                        st.drag_mode = DragMode::MovingInlineText;
                        st.drag_start = (px, py);
                        st.drag_last = (px, py);
                        SetCapture(hwnd);
                        return LRESULT(0);
                    } else {
                        st.commit_inline_text(hwnd);
                        // If user clicked a new spot inside selection while in Text mode, open a new inline box right there!
                        if st.active_tool == ToolKind::Text {
                            if let Some(sel) = st.selection {
                                if sel.contains(px, py) {
                                    // Check if they clicked an existing Text annotation to re-edit it!
                                    if !try_reopen_existing_text(hwnd, st, px, py) {
                                        let col = st.current_color();
                                        st.inline_text = Some(InlineTextEdit::new(
                                            px as f32,
                                            py as f32,
                                            col,
                                            st.font_size,
                                            st.font_family.clone(),
                                            st.text_bold,
                                            st.text_italic,
                                            st.text_outline,
                                            st.text_bg,
                                        ));
                                        st.set_ime_enabled(hwnd, true);
                                        st.sync_ime_window(hwnd);
                                    }
                                    let _ = InvalidateRect(hwnd, None, false);
                                    return LRESULT(0);
                                }
                            }
                        }
                        let _ = InvalidateRect(hwnd, None, false);
                        return LRESULT(0);
                    }
                }

                // 3. Selected annotation endpoint/corner handle drag (works in any non-text mode!)
                if let Some(aidx) = st.selected_ann {
                    if let Some(hidx) = st
                        .stack
                        .items
                        .get(aidx)
                        .and_then(|ann| ann.hit_control_handle(px, py, 11.0 * st.dpi_scale))
                    {
                        st.drag_mode = DragMode::EditingAnnotationHandle(aidx, hidx);
                        st.drag_start = (px, py);
                        st.drag_last = (px, py);
                        SetCapture(hwnd);
                        let _ = InvalidateRect(hwnd, None, false);
                        return LRESULT(0);
                    }
                }

                // 3.5 Selection handle / existing annotation / new annotation / move selection
                if let Some(sel) = st.selection {
                    if let Some(hid) = st.hit_handle(px, py) {
                        st.selected_ann = None;
                        st.drag_mode = DragMode::Resizing(hid);
                        st.drag_start = (px, py);
                        st.drag_orig_sel = Some(sel);
                        SetCapture(hwnd);
                        return LRESULT(0);
                    }

                    if sel.contains(px, py) {
                        if st.active_tool == ToolKind::Text {
                            // Clicking an existing text annotation re-opens it for live editing!
                            if !try_reopen_existing_text(hwnd, st, px, py) {
                                let col = st.current_color();
                                st.inline_text = Some(InlineTextEdit::new(
                                    px as f32,
                                    py as f32,
                                    col,
                                    st.font_size,
                                    st.font_family.clone(),
                                    st.text_bold,
                                    st.text_italic,
                                    st.text_outline,
                                    st.text_bg,
                                ));
                                st.set_ime_enabled(hwnd, true);
                                st.sync_ime_window(hwnd);
                            }
                            let _ = InvalidateRect(hwnd, None, false);
                            return LRESULT(0);
                        }

                        if st.active_tool == ToolKind::Select {
                            // Allow selecting & dragging any existing annotation directly!
                            if let Some(aidx) = st.hit_existing_annotation(px, py) {
                                st.selected_ann = Some(aidx);
                                st.drag_mode = DragMode::MovingAnnotation(aidx);
                                st.drag_start = (px, py);
                                st.drag_last = (px, py);
                                SetCapture(hwnd);
                                let _ = InvalidateRect(hwnd, None, false);
                                return LRESULT(0);
                            }
                            st.selected_ann = None;
                            st.drag_mode = DragMode::MovingSelection;
                            st.drag_start = (px, py);
                            st.drag_orig_sel = Some(sel);
                            SetCapture(hwnd);
                            return LRESULT(0);
                        }

                        if st.active_tool == ToolKind::StepBadge {
                            let num = st.stack.next_step_number;
                            let col = st.current_color();
                            let rad = 11.0 + st.width_idx as f32 * 3.0;
                            st.stack.push(Annotation::StepBadge {
                                cx: px as f32,
                                cy: py as f32,
                                number: num,
                                color: col,
                                radius: rad,
                            });
                            let _ = InvalidateRect(hwnd, None, false);
                            return LRESULT(0);
                        }

                        st.selected_ann = None;
                        st.drag_mode = DragMode::Drawing;
                        st.drag_start = (px, py);
                        st.live_end = (px as f32, py as f32);
                        st.live_points = vec![(px as f32, py as f32)];
                        SetCapture(hwnd);
                        return LRESULT(0);
                    }
                }

                // 4. Start new selection drag outside existing selection
                st.selection = None;
                st.selected_ann = None;
                st.stack = AnnotationStack::new();
                st.active_tool = ToolKind::Select;
                st.toolbar = None;
                st.toolbar_custom_pos = None;
                st.drag_mode = DragMode::Selecting;
                st.drag_start = (px, py);
                SetCapture(hwnd);
                let _ = InvalidateRect(hwnd, None, false);
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let px = (lparam.0 & 0xFFFF) as i16 as i32;
                let py = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                let _ = ReleaseCapture();

                match st.drag_mode {
                    DragMode::Selecting => {
                        let dist = (px - st.drag_start.0).abs().max((py - st.drag_start.1).abs());
                        if dist < 5 {
                            if let Some(hw) = st.hover_win {
                                st.selection = Some(hw);
                            }
                        } else {
                            st.selection = Some(ScreenRect::normalized(
                                st.drag_start.0,
                                st.drag_start.1,
                                px,
                                py,
                            ));
                        }
                        st.drag_mode = DragMode::None;

                        if wrap.direct_mode == 1 {
                            if let Some((img, _)) = st.finalize_image(hwnd) {
                                st.outcome = Some(OverlayOutcome::Ocr(img));
                                let _ = DestroyWindow(hwnd);
                                return LRESULT(0);
                            }
                        } else if wrap.direct_mode == 2 {
                            if let Some((_, abs_rect)) = st.finalize_image(hwnd) {
                                st.outcome = Some(OverlayOutcome::GifRecord(abs_rect));
                                let _ = DestroyWindow(hwnd);
                                return LRESULT(0);
                            }
                        } else if wrap.direct_mode == 3 {
                            if let Some((_, abs_rect)) = st.finalize_image(hwnd) {
                                st.outcome = Some(OverlayOutcome::ScrollCapture(abs_rect));
                                let _ = DestroyWindow(hwnd);
                                return LRESULT(0);
                            }
                        } else if wrap.direct_mode == 4 {
                            if let Some((img, _)) = st.finalize_image(hwnd) {
                                st.outcome = Some(OverlayOutcome::Qr(img));
                                let _ = DestroyWindow(hwnd);
                                return LRESULT(0);
                            }
                        }
                        st.rebuild_toolbar();
                    }
                    DragMode::Drawing => {
                        st.live_end = (px as f32, py as f32);
                        let moved = (px - st.drag_start.0).abs().max((py - st.drag_start.1).abs());
                        if let Some(ann) = st.build_live_annotation() {
                            let has_handles = !ann.control_handles().is_empty();
                            if !has_handles || moved >= 4 {
                                st.stack.push(ann);
                                if has_handles {
                                    st.selected_ann = Some(st.stack.items.len() - 1);
                                }
                            }
                        }
                        st.live_points.clear();
                        st.drag_mode = DragMode::None;
                    }
                    DragMode::MovingSelection
                    | DragMode::Resizing(_)
                    | DragMode::MovingInlineText
                    | DragMode::MovingAnnotation(_)
                    | DragMode::EditingAnnotationHandle(_, _)
                    | DragMode::MovingToolbar => {
                        st.drag_mode = DragMode::None;
                        st.rebuild_toolbar();
                    }
                    DragMode::None => {}
                }
                let _ = InvalidateRect(hwnd, None, false);
                LRESULT(0)
            }
            WM_LBUTTONDBLCLK => {
                let px = (lparam.0 & 0xFFFF) as i16 as i32;
                let py = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                // Double-clicking an existing Text annotation re-opens it in inline editor even from Select mode!
                if st.inline_text.is_none() && try_reopen_existing_text(hwnd, st, px, py) {
                    st.active_tool = ToolKind::Text;
                    st.rebuild_toolbar();
                    let _ = InvalidateRect(hwnd, None, false);
                    return LRESULT(0);
                }
                if st.inline_text.is_none()
                    && st.active_tool == ToolKind::Select
                    && st.selection.map(|s| s.contains(px, py)).unwrap_or(false)
                {
                    if let Some((img, _)) = st.finalize_image(hwnd) {
                        st.outcome = Some(OverlayOutcome::Copy(img));
                        let _ = DestroyWindow(hwnd);
                    }
                }
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                if st.inline_text.is_some() {
                    st.commit_inline_text(hwnd);
                    let _ = InvalidateRect(hwnd, None, false);
                } else if st.selection.is_some() {
                    st.selection = None;
                    st.selected_ann = None;
                    st.hover_depth = 0;
                    st.stack = AnnotationStack::new();
                    st.active_tool = ToolKind::Select;
                    st.toolbar = None;
                    st.show_ai_menu = false;
                    let _ = InvalidateRect(hwnd, None, false);
                } else {
                    st.outcome = Some(OverlayOutcome::Cancelled);
                    let _ = DestroyWindow(hwnd);
                }
                LRESULT(0)
            }
            WM_KEYDOWN => {
                let vk = wparam.0 as u16;
                let ctrl = (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
                let shift = (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0;

                // --- Mode A: Inline WYSIWYG Text Editing Keyboard Handling (matches PixPin!) ---
                if st.inline_text.is_some() {
                    if vk == VK_ESCAPE.0 && (st.show_font_dropdown || st.show_size_dropdown) {
                        st.show_font_dropdown = false;
                        st.show_size_dropdown = false;
                        st.rebuild_toolbar();
                        let _ = InvalidateRect(hwnd, None, false);
                        return LRESULT(0);
                    }
                    if vk == VK_ESCAPE.0 || (ctrl && vk == VK_RETURN.0) {
                        st.commit_inline_text(hwnd);
                        let _ = InvalidateRect(hwnd, None, false);
                        return LRESULT(0);
                    }
                    if let Some(ref mut edit) = st.inline_text {
                        match vk {
                            x if x == VK_RETURN.0 => edit.insert_char('\n'),
                            x if x == VK_BACK.0 => edit.backspace(),
                            x if x == VK_DELETE.0 => edit.delete_forward(),
                            x if x == VK_LEFT.0 => {
                                if edit.caret > 0 {
                                    edit.caret -= 1;
                                    edit.caret_visible = true;
                                }
                            }
                            x if x == VK_RIGHT.0 => {
                                let max_c = edit.text.chars().count();
                                if edit.caret < max_c {
                                    edit.caret += 1;
                                    edit.caret_visible = true;
                                }
                            }
                            x if x == VK_HOME.0 => {
                                edit.caret = 0;
                                edit.caret_visible = true;
                            }
                            x if x == VK_END.0 => {
                                edit.caret = edit.text.chars().count();
                                edit.caret_visible = true;
                            }
                            x if ctrl && x == b'V' as u16 => {
                                if let Some(clip) = clipboard::get_text_from_clipboard() {
                                    edit.insert_str(&clip);
                                }
                            }
                            _ => {}
                        }
                    }
                    st.sync_ime_window(hwnd);
                    let _ = InvalidateRect(hwnd, None, false);
                    return LRESULT(0);
                }

                // --- Mode B: Normal Overlay Keyboard Shortcuts ---
                if vk == VK_ESCAPE.0 {
                    if st.show_font_dropdown || st.show_size_dropdown {
                        st.show_font_dropdown = false;
                        st.show_size_dropdown = false;
                        st.rebuild_toolbar();
                        let _ = InvalidateRect(hwnd, None, false);
                    } else if st.selected_ann.is_some() {
                        st.selected_ann = None;
                        let _ = InvalidateRect(hwnd, None, false);
                    } else {
                        st.outcome = Some(OverlayOutcome::Cancelled);
                        let _ = DestroyWindow(hwnd);
                    }
                } else if vk == VK_RETURN.0 {
                    if let Some((img, _)) = st.finalize_image(hwnd) {
                        st.outcome = Some(OverlayOutcome::Copy(img));
                        let _ = DestroyWindow(hwnd);
                    }
                } else if (vk == VK_SHIFT.0 || vk == VK_TAB.0)
                    && st.selection.is_none()
                    && (lparam.0 & (1 << 30)) == 0
                {
                    // Shift (or Tab) toggles RGB <-> HEX in magnifier (ignore key auto-repeat)
                    st.color_fmt_rgb = !st.color_fmt_rgb;
                    let _ = InvalidateRect(hwnd, None, false);
                } else if vk == VK_DELETE.0 {
                    if let Some(idx) = st.selected_ann.take() {
                        st.stack.remove_at(idx);
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                } else if ctrl && vk == b'Z' as u16 {
                    if st.stack.undo() {
                        st.selected_ann = None;
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                } else if ctrl && vk == b'Y' as u16 {
                    if st.stack.redo() {
                        st.selected_ann = None;
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                } else if vk == b'H' as u16 && !ctrl {
                    // Toggle bottom-left shortcut HUD on the fly!
                    st.show_shortcut_hud = !st.show_shortcut_hud;
                    let _ = InvalidateRect(hwnd, None, false);
                } else if vk == b'C' as u16 && st.selection.is_none() {
                    let (r, g, b) = st.desktop.pixel_rgb(st.cursor.0, st.cursor.1);
                    let code = if st.color_fmt_rgb {
                        format!("rgb({}, {}, {})", r, g, b)
                    } else {
                        format!("#{:02X}{:02X}{:02X}", r, g, b)
                    };
                    st.outcome = Some(OverlayOutcome::ColorCopied(code));
                    let _ = DestroyWindow(hwnd);
                } else if vk == b'L' as u16 && st.selection.is_none() {
                    // Allow pressing l/L directly on a hovered smart UIA region to start Long Scroll Capture immediately!
                    if let Some(hw) = st.hover_win {
                        st.selection = Some(hw);
                        handle_ui_action(hwnd, st, UiAction::Scroll);
                    }
                } else if matches!(vk, x if x == VK_LEFT.0 || x == VK_RIGHT.0 || x == VK_UP.0 || x == VK_DOWN.0) {
                    // Snipaste-style 1px selection nudge (Arrow = move, Ctrl+Arrow = expand, Shift+Arrow = shrink)
                    if let Some(mut sel) = st.selection {
                        let dw = st.desktop.width as i32;
                        let dh = st.desktop.height as i32;
                        if ctrl {
                            match vk {
                                x if x == VK_LEFT.0 => { sel.x = (sel.x - 1).max(0); sel.w += 1; }
                                x if x == VK_RIGHT.0 => { sel.w = (sel.w + 1).min(dw - sel.x); }
                                x if x == VK_UP.0 => { sel.y = (sel.y - 1).max(0); sel.h += 1; }
                                x if x == VK_DOWN.0 => { sel.h = (sel.h + 1).min(dh - sel.y); }
                                _ => {}
                            }
                        } else if shift {
                            match vk {
                                x if x == VK_LEFT.0 && sel.w > 8 => { sel.w -= 1; }
                                x if x == VK_RIGHT.0 && sel.w > 8 => { sel.x += 1; sel.w -= 1; }
                                x if x == VK_UP.0 && sel.h > 8 => { sel.h -= 1; }
                                x if x == VK_DOWN.0 && sel.h > 8 => { sel.y += 1; sel.h -= 1; }
                                _ => {}
                            }
                        } else {
                            match vk {
                                x if x == VK_LEFT.0 => sel.x = (sel.x - 1).max(0),
                                x if x == VK_RIGHT.0 => sel.x = (sel.x + 1).min((dw - sel.w).max(0)),
                                x if x == VK_UP.0 => sel.y = (sel.y - 1).max(0),
                                x if x == VK_DOWN.0 => sel.y = (sel.y + 1).min((dh - sel.h).max(0)),
                                _ => {}
                            }
                        }
                        st.selection = Some(sel);
                        st.rebuild_toolbar();
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                } else if st.selection.is_some() {
                    match vk {
                        x if x == b'1' as u16 => handle_ui_action(hwnd, st, UiAction::Tool(ToolKind::Rect)),
                        x if x == b'2' as u16 => handle_ui_action(hwnd, st, UiAction::Tool(ToolKind::Ellipse)),
                        x if x == b'3' as u16 => handle_ui_action(hwnd, st, UiAction::Tool(ToolKind::Arrow)),
                        x if x == b'4' as u16 => handle_ui_action(hwnd, st, UiAction::Tool(ToolKind::Pen)),
                        x if x == b'5' as u16 => handle_ui_action(hwnd, st, UiAction::Tool(ToolKind::Highlighter)),
                        x if x == b'6' as u16 => handle_ui_action(hwnd, st, UiAction::Tool(ToolKind::Mosaic)),
                        x if x == b'7' as u16 => handle_ui_action(hwnd, st, UiAction::Tool(ToolKind::Blur)),
                        x if x == b'8' as u16 => handle_ui_action(hwnd, st, UiAction::Tool(ToolKind::SmartErase)),
                        x if x == b'9' as u16 => handle_ui_action(hwnd, st, UiAction::Tool(ToolKind::StepBadge)),
                        x if x == b'T' as u16 => handle_ui_action(hwnd, st, UiAction::Tool(ToolKind::Text)),
                        x if x == b'P' as u16 => handle_ui_action(hwnd, st, UiAction::Pin),
                        x if x == b'S' as u16 => handle_ui_action(hwnd, st, UiAction::Save),
                        x if x == b'O' as u16 => handle_ui_action(hwnd, st, UiAction::Ocr),
                        x if x == b'Q' as u16 => handle_ui_action(hwnd, st, UiAction::Qr),
                        x if x == b'L' as u16 => handle_ui_action(hwnd, st, UiAction::Scroll),
                        x if x == b'G' as u16 => handle_ui_action(hwnd, st, UiAction::Gif),
                        x if x == b'A' as u16 => handle_ui_action(hwnd, st, UiAction::AiMenu),
                        x if x == b'B' as u16 => handle_ui_action(hwnd, st, UiAction::Beautify),
                        _ => {}
                    }
                    let _ = InvalidateRect(hwnd, None, false);
                }
                LRESULT(0)
            }
            WM_PAINT => {
                paint_overlay(hwnd, st);
                LRESULT(0)
            }
            WM_DESTROY => {
                let _ = KillTimer(hwnd, CARET_TIMER_ID);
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
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_CROSS).unwrap_or_default(),
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            PCWSTR(class_name.as_ptr()),
            PCWSTR(to_wide("RustShot").as_ptr()),
            WS_POPUP | WS_VISIBLE,
            ox,
            oy,
            w,
            h,
            None,
            None,
            hinst,
            Some(raw_ptr as *const _),
        )
        .expect("CreateWindowExW overlay failed");

        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);

        // Kick off background Windows UI Automation element collection for PixPin-like sub-element snapping!
        if cfg.capture.enable_uia_snap {
            uia::spawn_uia_element_collector(
                top_windows,
                ox,
                oy,
                desk_bounds,
                element_rects,
                hwnd.0 as usize,
            );
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let finished = Box::from_raw(raw_ptr);
        finished.state.outcome.unwrap_or(OverlayOutcome::Cancelled)
    }
}

fn is_near_border(r: ScreenRect, px: i32, py: i32) -> bool {
    let outer = px >= r.x - 8 && px <= r.right() + 8 && py >= r.y - 8 && py <= r.bottom() + 8;
    let inner = px > r.x + 6 && px < r.right() - 6 && py > r.y + 6 && py < r.bottom() - 6;
    outer && !inner
}

/// If the user clicked an existing `Annotation::Text`, pop it back into live `inline_text` for seamless secondary editing!
fn try_reopen_existing_text(hwnd: HWND, st: &mut OverlayState, px: i32, py: i32) -> bool {
    for i in (0..st.stack.items.len()).rev() {
        if matches!(st.stack.items[i], Annotation::Text { .. }) && st.stack.items[i].hit_test(px, py)
        {
            if let Annotation::Text {
                x,
                y,
                text,
                color,
                font_size,
                font_family,
                bold,
                italic,
                outline,
                bg_fill,
            } = st.stack.items.remove(i)
            {
                let caret = text.chars().count();
                st.font_size = font_size;
                st.font_family = font_family.clone();
                st.text_bold = bold;
                st.text_italic = italic;
                st.text_outline = outline;
                st.text_bg = bg_fill;
                if let Some(cidx) = PALETTE.iter().position(|c| *c == color) {
                    st.color_idx = cidx;
                    st.custom_color = None;
                } else {
                    st.custom_color = Some(color);
                }
                st.inline_text = Some(InlineTextEdit {
                    x,
                    y,
                    text,
                    caret,
                    caret_visible: true,
                    color,
                    font_size,
                    font_family,
                    bold,
                    italic,
                    outline,
                    bg_fill,
                    pending_surrogate: None,
                });
                st.rebuild_toolbar();
                st.set_ime_enabled(hwnd, true);
                st.sync_ime_window(hwnd);
                return true;
            }
        }
    }
    false
}

unsafe fn handle_ui_action(hwnd: HWND, st: &mut OverlayState, action: UiAction) {
    // Style actions apply live to the active inline text box or selected annotation without dismissing it!
    match action {
        UiAction::Color(idx) => {
            st.color_idx = idx;
            st.custom_color = None;
            let col = st.current_color();
            if let Some(ref mut edit) = st.inline_text {
                edit.color = col;
            }
            if let Some(aidx) = st.selected_ann {
                if let Some(ann) = st.stack.items.get_mut(aidx) {
                    ann.set_color(col);
                }
            }
            st.rebuild_toolbar();
            return;
        }
        UiAction::PickCustomColor => {
            st.show_font_dropdown = false;
            st.show_size_dropdown = false;
            let cur = st.current_color();
            let mut cust_colors = [COLORREF(0x00FFFFFF); 16];
            let init_cref = COLORREF(
                (cur[0] as u32) | ((cur[1] as u32) << 8) | ((cur[2] as u32) << 16),
            );
            let mut cc = CHOOSECOLORW {
                lStructSize: std::mem::size_of::<CHOOSECOLORW>() as u32,
                hwndOwner: hwnd,
                rgbResult: init_cref,
                lpCustColors: cust_colors.as_mut_ptr(),
                Flags: CC_FULLOPEN | CC_RGBINIT,
                ..Default::default()
            };
            if ChooseColorW(&mut cc).as_bool() {
                let v = cc.rgbResult.0;
                let col = [(v & 0xFF) as u8, ((v >> 8) & 0xFF) as u8, ((v >> 16) & 0xFF) as u8, 255];
                st.custom_color = Some(col);
                if let Some(ref mut edit) = st.inline_text {
                    edit.color = col;
                }
                if let Some(aidx) = st.selected_ann {
                    if let Some(ann) = st.stack.items.get_mut(aidx) {
                        ann.set_color(col);
                    }
                }
            }
            let _ = SetForegroundWindow(hwnd);
            st.rebuild_toolbar();
            return;
        }
        UiAction::ToggleTextBold => {
            st.text_bold = !st.text_bold;
            if let Some(ref mut edit) = st.inline_text {
                edit.bold = st.text_bold;
            }
            st.rebuild_toolbar();
            st.sync_ime_window(hwnd);
            return;
        }
        UiAction::ToggleTextItalic => {
            st.text_italic = !st.text_italic;
            if let Some(ref mut edit) = st.inline_text {
                edit.italic = st.text_italic;
            }
            st.rebuild_toolbar();
            st.sync_ime_window(hwnd);
            return;
        }
        UiAction::ToggleTextOutline => {
            st.text_outline = !st.text_outline;
            if let Some(ref mut edit) = st.inline_text {
                edit.outline = st.text_outline;
            }
            st.rebuild_toolbar();
            return;
        }
        UiAction::ToggleTextBg => {
            st.text_bg = !st.text_bg;
            if let Some(ref mut edit) = st.inline_text {
                edit.bg_fill = st.text_bg;
            }
            st.rebuild_toolbar();
            return;
        }
        UiAction::ToggleFontDropdown => {
            st.show_font_dropdown = !st.show_font_dropdown;
            st.show_size_dropdown = false;
            st.rebuild_toolbar();
            return;
        }
        UiAction::SelectFont(fidx) => {
            if let Some((_, face)) = list_available_text_fonts().get(fidx) {
                st.font_family = face.clone();
                if let Some(ref mut edit) = st.inline_text {
                    edit.font_family = face.clone();
                }
            }
            st.show_font_dropdown = false;
            st.rebuild_toolbar();
            st.sync_ime_window(hwnd);
            return;
        }
        UiAction::ToggleSizeDropdown => {
            st.show_size_dropdown = !st.show_size_dropdown;
            st.show_font_dropdown = false;
            st.rebuild_toolbar();
            return;
        }
        UiAction::SelectFontSize(sz) => {
            st.font_size = (sz as f32).clamp(12.0, 72.0);
            if let Some(ref mut edit) = st.inline_text {
                edit.font_size = st.font_size;
            }
            st.show_size_dropdown = false;
            st.rebuild_toolbar();
            st.sync_ime_window(hwnd);
            return;
        }
        UiAction::Width(idx) => {
            if idx < 3 {
                st.width_idx = idx;
                st.rebuild_toolbar();
            }
            return;
        }
        _ => {}
    }

    st.show_font_dropdown = false;
    st.show_size_dropdown = false;

    // Any tool switch or output action commits the active inline text cleanly first
    st.commit_inline_text(hwnd);

    match action {
        UiAction::Tool(t) => {
            st.active_tool = if st.active_tool == t {
                ToolKind::Select
            } else {
                t
            };
            st.selected_ann = None;
            st.show_ai_menu = false;
            st.rebuild_toolbar();
        }
        UiAction::Undo => {
            st.stack.undo();
            st.selected_ann = None;
        }
        UiAction::Redo => {
            st.stack.redo();
            st.selected_ann = None;
        }
        UiAction::Copy => {
            if let Some((img, _)) = st.finalize_image(hwnd) {
                st.outcome = Some(OverlayOutcome::Copy(img));
                let _ = DestroyWindow(hwnd);
            }
        }
        UiAction::Save => {
            if let Some((img, _)) = st.finalize_image(hwnd) {
                st.outcome = Some(OverlayOutcome::Save(img));
                let _ = DestroyWindow(hwnd);
            }
        }
        UiAction::Pin => {
            if let Some((img, abs_r)) = st.finalize_image(hwnd) {
                st.outcome = Some(OverlayOutcome::Pin(img, abs_r));
                let _ = DestroyWindow(hwnd);
            }
        }
        UiAction::Ocr => {
            if let Some((img, _)) = st.finalize_image(hwnd) {
                st.outcome = Some(OverlayOutcome::Ocr(img));
                let _ = DestroyWindow(hwnd);
            }
        }
        UiAction::Qr => {
            if let Some((img, _)) = st.finalize_image(hwnd) {
                st.outcome = Some(OverlayOutcome::Qr(img));
                let _ = DestroyWindow(hwnd);
            }
        }
        UiAction::Scroll => {
            if let Some((_, abs_r)) = st.finalize_image(hwnd) {
                st.outcome = Some(OverlayOutcome::ScrollCapture(abs_r));
                let _ = DestroyWindow(hwnd);
            }
        }
        UiAction::Gif => {
            if let Some((_, abs_r)) = st.finalize_image(hwnd) {
                st.outcome = Some(OverlayOutcome::GifRecord(abs_r));
                let _ = DestroyWindow(hwnd);
            }
        }
        UiAction::AiMenu => {
            st.show_ai_menu = !st.show_ai_menu;
            st.rebuild_toolbar();
        }
        UiAction::AiTranslate => {
            if let Some((img, abs_rect)) = st.finalize_image(hwnd) {
                st.outcome = Some(OverlayOutcome::Ai(img, abs_rect, AiTask::Translate));
                let _ = DestroyWindow(hwnd);
            }
        }
        UiAction::AiFormula => {
            if let Some((img, abs_rect)) = st.finalize_image(hwnd) {
                st.outcome = Some(OverlayOutcome::Ai(img, abs_rect, AiTask::FormulaLatex));
                let _ = DestroyWindow(hwnd);
            }
        }
        UiAction::AiTable => {
            if let Some((img, abs_rect)) = st.finalize_image(hwnd) {
                st.outcome = Some(OverlayOutcome::Ai(img, abs_rect, AiTask::TableCsv));
                let _ = DestroyWindow(hwnd);
            }
        }
        UiAction::Beautify => {
            if let Some((img, _)) = st.finalize_image(hwnd) {
                st.outcome = Some(OverlayOutcome::Beautify(img));
                let _ = DestroyWindow(hwnd);
            }
        }
        UiAction::Cancel => {
            st.outcome = Some(OverlayOutcome::Cancelled);
            let _ = DestroyWindow(hwnd);
        }
        _ => {}
    }
}

unsafe fn paint_overlay(hwnd: HWND, st: &mut OverlayState) {
    let mut ps = PAINTSTRUCT::default();
    let hdc = BeginPaint(hwnd, &mut ps);

    let w = st.desktop.width as i32;
    let h = st.desktop.height as i32;

    let mem_dc = CreateCompatibleDC(hdc);
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        bmiColors: [Default::default(); 1],
    };
    let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
    if let Ok(hbm) = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
        let old_bm = SelectObject(mem_dc, hbm);
        let dst = std::slice::from_raw_parts_mut(bits as *mut u8, (w * h * 4) as usize);

        // 1. Dimmed background
        dst.copy_from_slice(&st.dimmed_bgra);

        // 2. Crisp undimmed (+ annotated + live inline text!) region inside selection
        if let Some(sel) = st.effective_selection() {
            let sr = sel.clamped_to(st.desktop.bounds());
            if sr.w > 0 && sr.h > 0 {
                let has_live_text = st
                    .inline_text
                    .as_ref()
                    .map(|e| !e.text.is_empty())
                    .unwrap_or(false);
                let has_anns =
                    !st.stack.items.is_empty() || st.drag_mode == DragMode::Drawing || has_live_text;
                if has_anns && st.selection.is_some() {
                    let mut all_anns = st.stack.items.clone();
                    if let Some(la) = st.build_live_annotation() {
                        all_anns.push(la);
                    }
                    if let Some(ref edit) = st.inline_text {
                        if !edit.text.is_empty() {
                            all_anns.push(edit.to_annotation());
                        }
                    }
                    let base = st.desktop.crop_rgba(sr);
                    let rendered = render_annotations(&base, &all_anns, sr.x as f32, sr.y as f32);
                    let bgra = crate::capture::rgba_to_bgra(&rendered);
                    for row in 0..(sr.h as usize) {
                        let d_off = ((sr.y as usize + row) * w as usize + sr.x as usize) * 4;
                        let s_off = row * sr.w as usize * 4;
                        dst[d_off..d_off + sr.w as usize * 4]
                            .copy_from_slice(&bgra[s_off..s_off + sr.w as usize * 4]);
                    }
                } else {
                    for row in 0..(sr.h as usize) {
                        let off = ((sr.y as usize + row) * w as usize + sr.x as usize) * 4;
                        let len = sr.w as usize * 4;
                        dst[off..off + len].copy_from_slice(&st.desktop.bgra[off..off + len]);
                    }
                }
            }
        }

        // 3. Render sleek anti-aliased glass chrome, icons, handles, magnifier, inline text box & tooltips
        let inline_chrome = st.inline_text.as_ref().map(|e| e.chrome());
        let sel_ann = st.selected_ann.and_then(|idx| st.stack.items.get(idx));
        let sel_ann_rect = sel_ann.map(|a| a.bounding_rect());
        let sel_ann_handles = sel_ann.map(|a| a.control_handles()).unwrap_or_default();

        let anchor_rect = st.selection.unwrap_or(ScreenRect {
            x: st.cursor.0,
            y: st.cursor.1,
            w: 1,
            h: 1,
        });
        let mon_bounds = monitor_bounds_for_selection(
            anchor_rect,
            st.desktop.origin_x,
            st.desktop.origin_y,
            st.desktop.width as i32,
            st.desktop.height as i32,
        );

        let text_items = render_ui_chrome_onto_bgra(
            dst,
            st.desktop.width,
            st.desktop.height,
            st.effective_selection(),
            st.selection.is_some(),
            st.drag_mode == DragMode::Selecting,
            st.toolbar.as_ref(),
            st.hover_btn,
            &st.desktop,
            st.cursor,
            st.color_fmt_rgb,
            inline_chrome,
            sel_ann_rect,
            &sel_ann_handles,
            st.dpi_scale,
            st.accent_rgb,
            st.show_size_badge,
            st.show_shortcut_hud,
            mon_bounds,
        );

        // 4. Crisp ClearType UI text labels (exclude dropdown rect for base labels so nothing bleeds through!)
        let dd_rect = st.toolbar.as_ref().and_then(|t| t.dropdown_panel);
        if let Some(dd) = dd_rect {
            let _ = ExcludeClipRect(mem_dc, dd.x, dd.y, dd.right(), dd.bottom());
        }
        for item in text_items.iter().filter(|it| !it.is_overlay) {
            let bgr = ((item.rgb[2] as u32) << 16) | ((item.rgb[1] as u32) << 8) | (item.rgb[0] as u32);
            draw_text_styled(
                mem_dc,
                item.rect.x,
                item.rect.y,
                item.rect.w,
                item.rect.h,
                bgr,
                &item.text,
                item.font_px,
                item.font_face.as_deref(),
                item.align_left,
            );
        }
        if dd_rect.is_some() {
            let _ = SelectClipRgn(mem_dc, None);
            for item in text_items.iter().filter(|it| it.is_overlay) {
                let bgr = ((item.rgb[2] as u32) << 16) | ((item.rgb[1] as u32) << 8) | (item.rgb[0] as u32);
                draw_text_styled(
                    mem_dc,
                    item.rect.x,
                    item.rect.y,
                    item.rect.w,
                    item.rect.h,
                    bgr,
                    &item.text,
                    item.font_px,
                    item.font_face.as_deref(),
                    item.align_left,
                );
            }
        }

        let _ = BitBlt(hdc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);
        SelectObject(mem_dc, old_bm);
        let _ = DeleteObject(hbm);
    }

    let _ = DeleteDC(mem_dc);
    let _ = EndPaint(hwnd, &ps);
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_text_styled(
    hdc: windows::Win32::Graphics::Gdi::HDC,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    fg_bgr: u32,
    text: &str,
    font_px: i32,
    font_face: Option<&str>,
    align_left: bool,
) {
    let face = to_wide(font_face.unwrap_or("Microsoft YaHei UI"));
    let weight = if font_face.is_some() { FW_NORMAL.0 as i32 } else { FW_SEMIBOLD.0 as i32 };
    let hfont = CreateFontW(
        -font_px,
        0,
        0,
        0,
        weight,
        0,
        0,
        0,
        DEFAULT_CHARSET.0 as u32,
        OUT_DEFAULT_PRECIS.0 as u32,
        CLIP_DEFAULT_PRECIS.0 as u32,
        CLEARTYPE_QUALITY.0 as u32,
        FF_DONTCARE.0 as u32,
        PCWSTR(face.as_ptr()),
    );
    let old = SelectObject(hdc, hfont);
    SetBkMode(hdc, TRANSPARENT);
    SetTextColor(hdc, COLORREF(fg_bgr));
    let mut rc = RECT {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    };
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    let align = if align_left { DT_LEFT } else { DT_CENTER };
    DrawTextW(
        hdc,
        &mut wide,
        &mut rc,
        align | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
    );
    SelectObject(hdc, old);
    let _ = DeleteObject(hfont);
}

pub fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Convert a physical Win32 monitor rectangle into clamped overlay-local coordinates.
/// Handles negative-origin secondary monitors (e.g. secondary monitor placed left/above primary).
pub(crate) fn clamp_monitor_rect_to_overlay(
    mon_left: i32,
    mon_top: i32,
    mon_right: i32,
    mon_bottom: i32,
    desk_ox: i32,
    desk_oy: i32,
    desk_w: i32,
    desk_h: i32,
) -> ScreenRect {
    let lx = (mon_left - desk_ox).max(0).min(desk_w.saturating_sub(1));
    let ty = (mon_top - desk_oy).max(0).min(desk_h.saturating_sub(1));
    let rx = (mon_right - desk_ox).max(lx + 1).min(desk_w);
    let by = (mon_bottom - desk_oy).max(ty + 1).min(desk_h);
    ScreenRect {
        x: lx,
        y: ty,
        w: rx - lx,
        h: by - ty,
    }
}

/// Resolve the active physical monitor's work area in overlay-local coordinates so
/// mixed-DPI multi-monitor setups never straddle the toolbar across screen bezels.
fn monitor_bounds_for_selection(
    sel: ScreenRect,
    desk_ox: i32,
    desk_oy: i32,
    desk_w: i32,
    desk_h: i32,
) -> ScreenRect {
    let fallback = ScreenRect { x: 0, y: 0, w: desk_w, h: desk_h };
    unsafe {
        let pt = POINT {
            x: desk_ox + sel.x + sel.w / 2,
            y: desk_oy + sel.y + sel.h / 2,
        };
        let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hmon, &mut mi).as_bool() {
            let rc = mi.rcMonitor;
            return clamp_monitor_rect_to_overlay(
                rc.left, rc.top, rc.right, rc.bottom, desk_ox, desk_oy, desk_w, desk_h,
            );
        }
    }
    fallback
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_multi_monitor_negative_origin_and_mixed_height_clamping() {
        // Left 1080p monitor at (-1920, 200)..(0, 1280), Right 2.5K primary at (0, 0)..(2560, 1600)
        // Virtual desktop: origin = (-1920, 0), size = (4480, 1600)
        let left_local = clamp_monitor_rect_to_overlay(-1920, 200, 0, 1280, -1920, 0, 4480, 1600);
        assert_eq!(left_local, ScreenRect { x: 0, y: 200, w: 1920, h: 1080 });

        let right_local = clamp_monitor_rect_to_overlay(0, 0, 2560, 1600, -1920, 0, 4480, 1600);
        assert_eq!(right_local, ScreenRect { x: 1920, y: 0, w: 2560, h: 1600 });
    }

    #[test]
    fn test_sticky_keys_guard_restores_exact_flags() {
        let mut before = STICKYKEYS {
            cbSize: std::mem::size_of::<STICKYKEYS>() as u32,
            ..Default::default()
        };
        let ok_before = unsafe {
            SystemParametersInfoW(
                SPI_GETSTICKYKEYS,
                before.cbSize,
                Some((&mut before as *mut STICKYKEYS).cast()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
            .is_ok()
        };
        assert!(ok_before);
        {
            let _guard = StickyKeysGuard::acquire();
        }
        let mut after = STICKYKEYS {
            cbSize: std::mem::size_of::<STICKYKEYS>() as u32,
            ..Default::default()
        };
        let ok_after = unsafe {
            SystemParametersInfoW(
                SPI_GETSTICKYKEYS,
                after.cbSize,
                Some((&mut after as *mut STICKYKEYS).cast()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
            .is_ok()
        };
        assert!(ok_after);
        assert_eq!(before.dwFlags, after.dwFlags);
    }
}

fn parse_hex_color(hex: &str) -> [u8; 3] {
    let s = hex.trim_start_matches('#');
    if s.len() == 6 {
        if let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&s[0..2], 16),
            u8::from_str_radix(&s[2..4], 16),
            u8::from_str_radix(&s[4..6], 16),
        ) {
            return [r, g, b];
        }
    }
    [249, 115, 22]
}

/// Re-open a pinned or historical image directly inside RustShot's full HiDPI annotation editor
/// right at `target_rect` on screen! Returns `Some(edited_img)` when the user confirms (`Enter`/Copy/Pin).
pub fn run_image_edit_overlay(
    img: RgbaImage,
    target_rect: ScreenRect,
    cfg: &AppConfig,
) -> Option<RgbaImage> {
    let mut desktop = crate::capture::capture_virtual_desktop().ok()?;
    let ox = desktop.origin_x;
    let oy = desktop.origin_y;
    let dw = desktop.width as i32;
    let dh = desktop.height as i32;

    let iw = (img.width() as i32).min(dw - 16).max(16);
    let ih = (img.height() as i32).min(dh - 16).max(16);
    let sx = (target_rect.x - ox).clamp(8, (dw - iw - 8).max(8));
    let sy = (target_rect.y - oy).clamp(8, (dh - ih - 8).max(8));

    let src_bgra = crate::capture::rgba_to_bgra(&img);
    for row in 0..ih {
        let d_off = ((sy + row) as usize * desktop.width as usize + sx as usize) * 4;
        let s_off = row as usize * img.width() as usize * 4;
        let len = iw as usize * 4;
        if d_off + len <= desktop.bgra.len() && s_off + len <= src_bgra.len() {
            desktop.bgra[d_off..d_off + len].copy_from_slice(&src_bgra[s_off..s_off + len]);
        }
    }

    let sel = ScreenRect { x: sx, y: sy, w: iw, h: ih };
    let outcome = run_capture_overlay_with_initial_sel(desktop, Vec::new(), cfg, 0, Some(sel));
    match outcome {
        OverlayOutcome::Copy(edited)
        | OverlayOutcome::Save(edited)
        | OverlayOutcome::Pin(edited, _)
        | OverlayOutcome::Beautify(edited) => Some(edited),
        _ => None,
    }
}

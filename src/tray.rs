use crate::clipboard;
use crate::overlay::to_wide;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateFontW, CreateSolidBrush, DeleteObject, ANTIALIASED_QUALITY, CLIP_DEFAULT_PRECIS,
    DEFAULT_CHARSET, FF_SWISS, FW_NORMAL, OUT_DEFAULT_PRECIS,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW,
    GetSystemMetrics, GetWindowLongPtrW, LoadCursorW, LoadIconW, MoveWindow, PostQuitMessage,
    RegisterClassW, SendMessageW, SetForegroundWindow, SetWindowLongPtrW, ShowWindow,
    TranslateMessage, CREATESTRUCTW, ES_AUTOVSCROLL, ES_MULTILINE, ES_READONLY, GWLP_USERDATA,
    HMENU, ICON_BIG, ICON_SMALL, IDC_ARROW, IDI_APPLICATION, MSG, SM_CXSCREEN, SM_CYSCREEN,
    SW_SHOW, WINDOW_STYLE, WM_COMMAND, WM_CREATE, WM_DESTROY, WM_SETFONT, WM_SETICON, WM_SIZE,
    WM_USER, WNDCLASSW, WS_BORDER, WS_CAPTION, WS_CHILD, WS_EX_TOPMOST, WS_OVERLAPPEDWINDOW,
    WS_SYSMENU, WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
};

pub const WM_TRAYICON: u32 = WM_USER + 101;
const TRAY_UID: u32 = 1;

pub fn add_tray_icon(hwnd: HWND, tooltip: &str) {
    unsafe {
        let icon = crate::settings_ui::create_app_hicon()
            .unwrap_or_else(|| LoadIconW(None, IDI_APPLICATION).unwrap_or_default());
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: TRAY_UID,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: WM_TRAYICON,
            hIcon: icon,
            ..Default::default()
        };
        copy_wide_into(&mut nid.szTip, tooltip);
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);
    }
}

pub fn remove_tray_icon(hwnd: HWND) {
    unsafe {
        let nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: TRAY_UID,
            ..Default::default()
        };
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}

pub fn show_tray_balloon(hwnd: HWND, title: &str, body: &str) {
    unsafe {
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: TRAY_UID,
            uFlags: NIF_INFO,
            dwInfoFlags: NIIF_INFO,
            ..Default::default()
        };
        copy_wide_into(&mut nid.szInfoTitle, title);
        copy_wide_into(&mut nid.szInfo, body);
        let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

fn copy_wide_into(dst: &mut [u16], text: &str) {
    let encoded: Vec<u16> = text.encode_utf16().collect();
    let len = encoded.len().min(dst.len().saturating_sub(1));
    dst[..len].copy_from_slice(&encoded[..len]);
    dst[len] = 0;
}

/// Show a clean, HiDPI-scaled, resizable always-on-top result popup with one-click Copy
/// (used for offline OCR, QR code scan, AI Translate / Formula / Table results).
pub fn show_text_popup(title: &str, content: &str) {
    let title = title.to_string();
    let content = content.to_string();
    std::thread::spawn(move || {
        run_text_popup(&title, &content);
    });
}

fn run_text_popup(title: &str, content: &str) {
    struct PopupState {
        content: String,
        edit: HWND,
        btn_copy: HWND,
        btn_close: HWND,
        scale: f32,
    }
    let st = Box::into_raw(Box::new(PopupState {
        content: content.to_string(),
        edit: HWND::default(),
        btn_copy: HWND::default(),
        btn_close: HWND::default(),
        scale: 1.0,
    }));

    unsafe fn layout_children(hwnd: HWND, ps: &PopupState) {
        let mut rc = RECT::default();
        let _ = GetClientRect(hwnd, &mut rc);
        let cw = (rc.right - rc.left).max(200);
        let ch = (rc.bottom - rc.top).max(160);
        let s = ps.scale.max(1.0);
        let pad = (16.0 * s).round() as i32;
        let btn_h = (34.0 * s).round() as i32;
        let btn_w = (104.0 * s).round() as i32;
        let gap = (10.0 * s).round() as i32;

        let edit_h = (ch - pad * 3 - btn_h).max(60);
        if !ps.edit.is_invalid() {
            let _ = MoveWindow(ps.edit, pad, pad, (cw - pad * 2).max(100), edit_h, true);
        }
        let by = pad * 2 + edit_h;
        if !ps.btn_close.is_invalid() {
            let _ = MoveWindow(ps.btn_close, cw - pad - btn_w, by, btn_w, btn_h, true);
        }
        if !ps.btn_copy.is_invalid() {
            let _ = MoveWindow(ps.btn_copy, cw - pad - btn_w * 2 - gap, by, btn_w, btn_h, true);
        }
    }

    unsafe extern "system" fn popup_proc(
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
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut PopupState;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let ps = &*ptr;
        match msg {
            WM_SIZE => {
                layout_children(hwnd, ps);
                LRESULT(0)
            }
            WM_COMMAND => {
                let id = (wparam.0 & 0xFFFF) as u16;
                if id == 101 {
                    let _ = clipboard::copy_text_to_clipboard(&ps.content);
                } else if id == 102 {
                    let _ = DestroyWindow(hwnd);
                }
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
        let cls = to_wide("RustShotResultPopup");
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(popup_proc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: CreateSolidBrush(COLORREF(0x00F4F7F8)),
            lpszClassName: PCWSTR(cls.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        let sx = GetSystemMetrics(SM_CXSCREEN).max(1024);
        let sy = GetSystemMetrics(SM_CYSCREEN).max(700);
        let est_s: f32 = if sx >= 2400 { 1.5 } else { 1.0 };
        let ww = (640.0 * est_s).round() as i32;
        let wh = (440.0 * est_s).round() as i32;
        let wx = ((sx - ww) / 2).max(40);
        let wy = ((sy - wh) / 2).max(40);

        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST,
            PCWSTR(cls.as_ptr()),
            PCWSTR(to_wide(title).as_ptr()),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE | WS_CAPTION | WS_SYSMENU,
            wx,
            wy,
            ww,
            wh,
            None,
            None,
            hinst,
            Some(st as *const _),
        );

        if let Ok(hwnd) = hwnd {
            let dpi = GetDpiForWindow(hwnd);
            let scale = if dpi >= 96 { dpi as f32 / 96.0 } else { 1.0 };
            (*st).scale = scale;

            if let Some(icon) = crate::settings_ui::create_app_hicon() {
                SendMessageW(hwnd, WM_SETICON, WPARAM(ICON_BIG as usize), LPARAM(icon.0 as isize));
                SendMessageW(hwnd, WM_SETICON, WPARAM(ICON_SMALL as usize), LPARAM(icon.0 as isize));
            }

            let face = to_wide("Microsoft YaHei UI");
            let font_px = -(15.5 * scale).round() as i32;
            let font = CreateFontW(
                font_px,
                0,
                0,
                0,
                FW_NORMAL.0 as i32,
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

            let edit_style = WS_CHILD
                | WS_VISIBLE
                | WS_BORDER
                | WS_VSCROLL
                | WINDOW_STYLE((ES_MULTILINE | ES_AUTOVSCROLL | ES_READONLY) as u32);
            if let Ok(edit) = CreateWindowExW(
                Default::default(),
                PCWSTR(to_wide("EDIT").as_ptr()),
                PCWSTR(to_wide(content).as_ptr()),
                edit_style,
                16,
                16,
                500,
                300,
                hwnd,
                None,
                hinst,
                None,
            ) {
                SendMessageW(edit, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));
                (*st).edit = edit;
            }

            if let Ok(btn_copy) = CreateWindowExW(
                Default::default(),
                PCWSTR(to_wide("BUTTON").as_ptr()),
                PCWSTR(to_wide("重新复制").as_ptr()),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP,
                340,
                340,
                100,
                34,
                hwnd,
                HMENU(101 as _),
                hinst,
                None,
            ) {
                SendMessageW(btn_copy, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));
                (*st).btn_copy = btn_copy;
            }

            if let Ok(btn_close) = CreateWindowExW(
                Default::default(),
                PCWSTR(to_wide("BUTTON").as_ptr()),
                PCWSTR(to_wide("关闭").as_ptr()),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP,
                450,
                340,
                100,
                34,
                hwnd,
                HMENU(102 as _),
                hinst,
                None,
            ) {
                SendMessageW(btn_close, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));
                (*st).btn_close = btn_close;
            }

            layout_children(hwnd, &*st);
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let _ = DeleteObject(font);
        }
        let _ = Box::from_raw(st);
    }
}

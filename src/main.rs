#![windows_subsystem = "windows"]

mod ai;
mod annotate;
mod beautify;
mod capture;
mod clipboard;
mod config;
mod gif_rec;
mod history;
mod inpaint;
mod ocr;
mod overlay;
mod pin;
mod qrcode;
mod scroll;
mod settings_ui;
mod tray;
mod uia;
mod ui_render;

use crate::capture::ScreenRect;
use crate::config::{parse_hotkey, AppConfig};
use crate::overlay::{to_wide, OverlayOutcome};
use crate::settings_ui::{
    NavTab, ACTION_CAPTURE, ACTION_PIN_CLIP, ACTION_QUICK_GIF, ACTION_QUICK_OCR, ACTION_QUICK_QR,
    ACTION_QUICK_SCROLL, WM_SETTINGS_ACTION, WM_SETTINGS_RELOAD,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT, WPARAM,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, FindWindowW, GetCursorPos, GetMessageW, GetWindowLongPtrW, PostMessageW,
    PostQuitMessage, RegisterClassW, SetForegroundWindow, SetWindowLongPtrW, TrackPopupMenu,
    TranslateMessage, CREATESTRUCTW, GWLP_USERDATA, MF_SEPARATOR, MF_STRING, MSG, SW_SHOWNORMAL,
    TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_CREATE, WM_DESTROY, WM_HOTKEY,
    WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_RBUTTONUP, WM_USER, WNDCLASSW,
};

const HK_CAPTURE: i32 = 1;
const HK_PIN_CLIP: i32 = 2;
const HK_QUICK_OCR: i32 = 3;
const HK_QUICK_GIF: i32 = 4;
const HK_QUICK_SCROLL: i32 = 5;
const HK_QUICK_QR: i32 = 6;

const WM_OPEN_SETTINGS: u32 = WM_USER + 212;

struct AppState {
    cfg: Arc<AppConfig>,
    busy: Arc<AtomicBool>,
}

fn main() {
    // 0. Install panic logger next to RustShot.exe so unexpected worker errors are always diagnosable
    //    on any user's machine (portable, no hardcoded drive letter)!
    std::panic::set_hook(Box::new(|info| {
        let log_path = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("last_crash.log")))
            .unwrap_or_else(|| std::path::PathBuf::from("last_crash.log"));
        let ts = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
        let _ = std::fs::write(log_path, format!("[{}] RustShot panic: {}\n", ts, info));
    }));

    // 1. Enable crisp Per-Monitor-V2 DPI scaling on Windows 10/11
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    let silent = std::env::args().any(|a| a == "--silent");
    let elevated_relaunch = std::env::args().any(|a| a == "--elevated-relaunch");

    // 2. Prevent duplicate background instances — if already running, bring up Settings UI!
    //    When relaunching with administrator privileges, briefly wait for the previous instance to exit.
    let mutex_name = to_wide("Global\\RustShotSingleInstanceMutex");
    let _mutex = unsafe {
        let mut handle = CreateMutexW(None, false, PCWSTR(mutex_name.as_ptr()));
        if elevated_relaunch && GetLastError() == ERROR_ALREADY_EXISTS {
            for _ in 0..20 {
                if let Ok(h) = handle {
                    let _ = windows::Win32::Foundation::CloseHandle(h);
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
                handle = CreateMutexW(None, false, PCWSTR(mutex_name.as_ptr()));
                if GetLastError() != ERROR_ALREADY_EXISTS {
                    break;
                }
            }
        }
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if !silent {
                let cls = to_wide("RustShotTrayHostClass");
                if let Ok(existing) = FindWindowW(PCWSTR(cls.as_ptr()), PCWSTR::null()) {
                    if !existing.is_invalid() {
                        let _ = PostMessageW(existing, WM_OPEN_SETTINGS, WPARAM(0), LPARAM(0));
                    }
                }
            }
            return;
        }
        handle
    };

    // 3. Support quick CLI self-test flag (`--self-test`) for automated verification
    if std::env::args().any(|a| a == "--self-test") {
        let cfg = AppConfig::load_or_create();
        let desktop = capture::capture_virtual_desktop().expect("capture desktop failed");
        println!(
            "RustShot self-test OK: desktop={}x{} save_dir={}",
            desktop.width, desktop.height, cfg.save_dir
        );
        return;
    }

    let cfg = Arc::new(AppConfig::load_or_create());
    let state = Box::into_raw(Box::new(AppState {
        cfg: cfg.clone(),
        busy: Arc::new(AtomicBool::new(false)),
    }));

    unsafe extern "system" fn main_proc(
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
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AppState;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let app = &mut *ptr;

        match msg {
            WM_HOTKEY => {
                let id = wparam.0 as i32;
                match id {
                    HK_CAPTURE => trigger_capture(hwnd, app, 0),
                    HK_PIN_CLIP => trigger_pin_clipboard(hwnd, app),
                    HK_QUICK_OCR => trigger_capture(hwnd, app, 1),
                    HK_QUICK_GIF => trigger_capture(hwnd, app, 2),
                    HK_QUICK_SCROLL => trigger_capture(hwnd, app, 3),
                    HK_QUICK_QR => trigger_capture(hwnd, app, 4),
                    _ => {}
                }
                LRESULT(0)
            }
            WM_SETTINGS_RELOAD => {
                app.cfg = Arc::new(AppConfig::load_or_create());
                unregister_all_hotkeys(hwnd);
                register_all_hotkeys(hwnd, &app.cfg);
                LRESULT(0)
            }
            WM_SETTINGS_ACTION => {
                match wparam.0 {
                    ACTION_CAPTURE => trigger_capture(hwnd, app, 0),
                    ACTION_PIN_CLIP => trigger_pin_clipboard(hwnd, app),
                    ACTION_QUICK_OCR => trigger_capture(hwnd, app, 1),
                    ACTION_QUICK_GIF => trigger_capture(hwnd, app, 2),
                    ACTION_QUICK_SCROLL => trigger_capture(hwnd, app, 3),
                    ACTION_QUICK_QR => trigger_capture(hwnd, app, 4),
                    _ => {}
                }
                LRESULT(0)
            }
            WM_OPEN_SETTINGS => {
                settings_ui::open_or_focus_settings_window(
                    hwnd,
                    (*app.cfg).clone(),
                    NavTab::Studio,
                );
                LRESULT(0)
            }
            tray::WM_TRAYICON => {
                let ev = (lparam.0 & 0xFFFF) as u32;
                if ev == WM_LBUTTONUP {
                    settings_ui::open_or_focus_settings_window(
                        hwnd,
                        (*app.cfg).clone(),
                        NavTab::Studio,
                    );
                } else if ev == WM_LBUTTONDBLCLK {
                    trigger_capture(hwnd, app, 0);
                } else if ev == WM_RBUTTONUP {
                    show_tray_menu(hwnd, app);
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                unregister_all_hotkeys(hwnd);
                tray::remove_tray_icon(hwnd);
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    unsafe {
        let cls = to_wide("RustShotTrayHostClass");
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(main_proc),
            hInstance: hinst.into(),
            lpszClassName: PCWSTR(cls.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        let hwnd = CreateWindowExW(
            Default::default(),
            PCWSTR(cls.as_ptr()),
            PCWSTR(to_wide("RustShot").as_ptr()),
            Default::default(),
            0,
            0,
            0,
            0,
            None,
            None,
            hinst,
            Some(state as *const _),
        )
        .expect("Failed to create tray host window");

        let conflicts = register_all_hotkeys(hwnd, &cfg);

        let tip = format!(
            "RustShot 轻量全能截图 | {} 截屏 | {} 贴图 | {} 识字 | 单击托盘打开配置",
            cfg.hotkeys.capture, cfg.hotkeys.pin_clipboard, cfg.hotkeys.quick_ocr
        );
        tray::add_tray_icon(hwnd, &tip);

        if !conflicts.is_empty() && cfg.general.show_tray_balloon {
            let list: Vec<String> = conflicts
                .iter()
                .map(|(lbl, key)| format!("{} ({})", key, lbl))
                .collect();
            tray::show_tray_balloon(
                hwnd,
                "检测到全局热键冲突",
                &format!("以下热键被其他软件占用：{}。可在快捷键中心一键重新录制。", list.join("、")),
            );
        }

        if !silent && cfg.general.open_settings_on_launch {
            settings_ui::open_or_focus_settings_window(hwnd, (*cfg).clone(), NavTab::Studio);
        } else if cfg.general.show_tray_balloon && conflicts.is_empty() {
            tray::show_tray_balloon(
                hwnd,
                "RustShot 已启动（纯 Rust 轻量截图）",
                &format!(
                    "按 {} 截屏/标注/长截图，{} 剪贴板贴图，{} 离线 OCR，单击托盘打开配置。",
                    cfg.hotkeys.capture, cfg.hotkeys.pin_clipboard, cfg.hotkeys.quick_ocr
                ),
            );
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = Box::from_raw(state);
    }
}

unsafe fn register_all_hotkeys(hwnd: HWND, cfg: &AppConfig) -> Vec<(String, String)> {
    let entries = [
        (HK_CAPTURE, "区域截屏", &cfg.hotkeys.capture),
        (HK_PIN_CLIP, "剪贴板贴图", &cfg.hotkeys.pin_clipboard),
        (HK_QUICK_OCR, "快速离线 OCR", &cfg.hotkeys.quick_ocr),
        (HK_QUICK_GIF, "区域录屏", &cfg.hotkeys.quick_gif),
        (HK_QUICK_SCROLL, "滚动长截屏", &cfg.hotkeys.quick_scroll),
        (HK_QUICK_QR, "二维码识别", &cfg.hotkeys.quick_qr),
    ];
    let mut conflicts = Vec::new();
    for (id, label, spec) in entries {
        if !register_configured_hotkey(hwnd, id, spec) {
            conflicts.push((label.to_string(), spec.clone()));
        }
    }
    settings_ui::set_hotkey_conflicts(conflicts.clone());
    conflicts
}

unsafe fn unregister_all_hotkeys(hwnd: HWND) {
    for id in [
        HK_CAPTURE,
        HK_PIN_CLIP,
        HK_QUICK_OCR,
        HK_QUICK_GIF,
        HK_QUICK_SCROLL,
        HK_QUICK_QR,
    ] {
        let _ = UnregisterHotKey(hwnd, id);
    }
}

unsafe fn register_configured_hotkey(hwnd: HWND, id: i32, spec: &str) -> bool {
    if let Some((mods, vk)) = parse_hotkey(spec) {
        RegisterHotKey(hwnd, id, HOT_KEY_MODIFIERS(mods), vk).is_ok()
    } else {
        false
    }
}

fn maybe_balloon(hwnd: HWND, cfg: &AppConfig, title: &str, body: &str) {
    if cfg.general.show_tray_balloon {
        tray::show_tray_balloon(hwnd, title, body);
    }
}

fn trigger_capture(hwnd: HWND, app: &AppState, direct_mode: u8) {
    if app.busy.swap(true, Ordering::SeqCst) {
        return;
    }
    let cfg = app.cfg.clone();
    let busy = app.busy.clone();
    let hwnd_raw = hwnd.0 as usize;

    std::thread::spawn(move || {
        // RAII guard ensures `busy` is ALWAYS released even if an inner Win32 call ever unwinds!
        struct BusyReset(Arc<AtomicBool>);
        impl Drop for BusyReset {
            fn drop(&mut self) {
                self.0.store(false, Ordering::SeqCst);
            }
        }
        let _guard = BusyReset(busy);

        // Brief delay if triggered from Settings UI button so minimize animation settles
        std::thread::sleep(std::time::Duration::from_millis(120));
        let hwnd = HWND(hwnd_raw as _);
        if let Ok(desktop) = capture::capture_virtual_desktop() {
            let top_windows = uia::enumerate_top_windows(desktop.origin_x, desktop.origin_y);
            let outcome = overlay::run_capture_overlay(desktop, top_windows, &cfg, direct_mode);
            match outcome {
                OverlayOutcome::Copy(img) => {
                    history::record_history(&img, "截屏");
                    if clipboard::copy_image_to_clipboard(&img).is_ok() {
                        maybe_balloon(hwnd, &cfg, "已复制截图", "图像已写入系统剪贴板。");
                    }
                }
                OverlayOutcome::Save(img) => match pin::save_image_with_dialog(&img, &cfg) {
                    Ok(Some(path)) => {
                        history::record_history(&img, "保存");
                        if cfg.capture.auto_copy_on_save {
                            let _ = clipboard::copy_image_to_clipboard(&img);
                        }
                        maybe_balloon(hwnd, &cfg, "截图已保存", &path);
                    }
                    Ok(None) => {}
                    Err(e) => tray::show_text_popup("保存失败", &e),
                },
                OverlayOutcome::Pin(img, abs_rect) => {
                    history::record_history(&img, "贴图");
                    pin::spawn_pin_window(img, abs_rect, cfg.clone());
                }
                OverlayOutcome::Beautify(img) => {
                    beautify::spawn_beautify_window(img, cfg.clone());
                }
                OverlayOutcome::Ocr(img) => {
                    let cfg_c = cfg.clone();
                    std::thread::spawn(move || ocr::run_ocr_and_show(img, &cfg_c));
                }
                OverlayOutcome::Qr(img) => {
                    std::thread::spawn(move || qrcode::run_qr_and_show(&img));
                }
                OverlayOutcome::Ai(img, abs_rect, task) => {
                    ai::spawn_ai_streaming_popup(img, abs_rect, task, cfg.clone());
                }
                OverlayOutcome::ScrollCapture(abs_rect) => {
                    match scroll::run_interactive_scroll_capture(abs_rect, &cfg.scroll) {
                        Ok(scroll::ScrollOutcome::Copy(stitched)) => {
                            history::record_history(&stitched, "长截屏");
                            let _ = clipboard::copy_image_to_clipboard(&stitched);
                            maybe_balloon(
                                hwnd,
                                &cfg,
                                "长截图已复制到剪贴板",
                                &format!("尺寸 {} × {} px", stitched.width(), stitched.height()),
                            );
                        }
                        Ok(scroll::ScrollOutcome::Save(stitched)) => {
                            match pin::save_image_with_dialog(&stitched, &cfg) {
                                Ok(Some(path)) => {
                                    history::record_history(&stitched, "长截屏");
                                    if cfg.capture.auto_copy_on_save {
                                        let _ = clipboard::copy_image_to_clipboard(&stitched);
                                    }
                                    maybe_balloon(hwnd, &cfg, "长截图已保存", &path);
                                }
                                Ok(None) => {}
                                Err(e) => tray::show_text_popup("保存失败", &e),
                            }
                        }
                        Ok(scroll::ScrollOutcome::Pin(stitched)) => {
                            history::record_history(&stitched, "长截屏");
                            let pin_rect = ScreenRect {
                                x: abs_rect.x,
                                y: abs_rect.y,
                                w: stitched.width() as i32,
                                h: stitched.height() as i32,
                            };
                            pin::spawn_pin_window(stitched, pin_rect, cfg.clone());
                        }
                        Ok(scroll::ScrollOutcome::Cancelled) => {}
                        Err(e) => tray::show_text_popup("滚动长截图失败", &e),
                    }
                }
                OverlayOutcome::GifRecord(abs_rect) => match gif_rec::run_gif_record(abs_rect, &cfg)
                {
                    Ok(path) => {
                        let _ = clipboard::copy_text_to_clipboard(&path);
                        maybe_balloon(hwnd, &cfg, "GIF 录制完成（路径已复制）", &path);
                    }
                    Err(e) => tray::show_text_popup("GIF 录制失败", &e),
                },
                OverlayOutcome::ColorCopied(hex) => {
                    let _ = clipboard::copy_text_to_clipboard(&hex);
                    maybe_balloon(hwnd, &cfg, "已取色", &format!("色号 {} 已复制到剪贴板", hex));
                }
                OverlayOutcome::Cancelled => {}
            }
        }
    });
}

fn trigger_pin_clipboard(hwnd: HWND, app: &AppState) {
    if let Some(img) = clipboard::get_image_from_clipboard() {
        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
        }
        let rect = ScreenRect {
            x: (pt.x - img.width() as i32 / 2).max(20),
            y: (pt.y - img.height() as i32 / 2).max(20),
            w: img.width() as i32,
            h: img.height() as i32,
        };
        pin::spawn_pin_window(img, rect, app.cfg.clone());
    } else {
        maybe_balloon(hwnd, &app.cfg, "剪贴板无图片", "请先复制一张图片再按贴图快捷键。");
    }
}

unsafe fn show_tray_menu(hwnd: HWND, app: &mut AppState) {
    let Ok(menu) = CreatePopupMenu() else { return };
    let add = |id: usize, label: &str| {
        let w = to_wide(label);
        let _ = AppendMenuW(menu, MF_STRING, id, PCWSTR(w.as_ptr()));
    };

    add(1, &format!("截图 / 标注 ({})", app.cfg.hotkeys.capture));
    add(5, &format!("滚动长截屏 ({})", app.cfg.hotkeys.quick_scroll));
    add(2, &format!("剪贴板贴图 ({})", app.cfg.hotkeys.pin_clipboard));
    add(3, &format!("快速离线 OCR ({})", app.cfg.hotkeys.quick_ocr));
    add(4, &format!("区域录屏转 GIF ({})", app.cfg.hotkeys.quick_gif));
    add(6, &format!("二维码识别 ({})", app.cfg.hotkeys.quick_qr));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    add(20, "打开 RustShot 工作台...");
    add(22, "查看截屏历史记录...");
    add(23, "回溯上次截图并置顶贴图");
    add(24, "恢复所有鼠标穿透贴图");
    add(21, "存储与关于");
    add(10, "打开截图保存目录");
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    add(99, "退出 RustShot");

    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let _ = SetForegroundWindow(hwnd);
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
        1 => trigger_capture(hwnd, app, 0),
        2 => trigger_pin_clipboard(hwnd, app),
        3 => trigger_capture(hwnd, app, 1),
        4 => trigger_capture(hwnd, app, 2),
        5 => trigger_capture(hwnd, app, 3),
        6 => trigger_capture(hwnd, app, 4),
        10 => {
            let _ = std::fs::create_dir_all(&app.cfg.save_dir);
            open_shell_path(&app.cfg.save_dir);
        }
        20 => settings_ui::open_or_focus_settings_window(hwnd, (*app.cfg).clone(), NavTab::Studio),
        21 => settings_ui::open_or_focus_settings_window(hwnd, (*app.cfg).clone(), NavTab::StorageAbout),
        22 => settings_ui::open_or_focus_settings_window(hwnd, (*app.cfg).clone(), NavTab::History),
        23 => {
            if let Some(img) = history::latest_history_image() {
                let r = ScreenRect { x: 160, y: 120, w: img.width() as i32, h: img.height() as i32 };
                pin::spawn_pin_window(img, r, app.cfg.clone());
            } else {
                maybe_balloon(hwnd, &app.cfg, "暂无历史截图", "请先截取至少一张图片。");
            }
        }
        24 => {
            let n = pin::restore_all_clickthrough_pins();
            maybe_balloon(
                hwnd,
                &app.cfg,
                "贴图状态已更新",
                &if n > 0 {
                    format!("已恢复 {} 个鼠标穿透贴图。", n)
                } else {
                    "当前没有处于鼠标穿透状态的贴图。".to_string()
                },
            );
        }
        99 => {
            let _ = DestroyWindow(hwnd);
        }
        _ => {}
    }
}

unsafe fn open_shell_path(path: &str) {
    let op = to_wide("open");
    let target = to_wide(path);
    ShellExecuteW(
        None,
        PCWSTR(op.as_ptr()),
        PCWSTR(target.as_ptr()),
        PCWSTR::null(),
        PCWSTR::null(),
        SW_SHOWNORMAL,
    );
}

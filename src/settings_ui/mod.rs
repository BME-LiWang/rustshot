mod catalog;
mod graphics;
mod onboarding;
mod theme;

use catalog::*;
use graphics::*;
use onboarding::*;
use theme::*;

use crate::ai;
use crate::beautify;
use crate::capture::ScreenRect;
use crate::clipboard;
use crate::config::{format_recorded_hotkey, sync_windows_autostart, AppConfig, SavedAiProvider};
use crate::history::{self, HistoryEntry};
use crate::overlay::to_wide;
use crate::pin;
use image::RgbaImage;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;
use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, Path as SkiaPath, PathBuilder, Pixmap, Stroke,
    Transform,
};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{BOOL, COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject,
    DrawTextW, EndPaint, ExcludeClipRect, GetDC, IntersectClipRect, InvalidateRect, ReleaseDC,
    SelectClipRgn, SelectObject, SetBkMode, SetTextColor, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DIB_RGB_COLORS, DT_CENTER,
    DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, FF_SWISS, FW_BOLD, FW_NORMAL,
    FW_SEMIBOLD, HBITMAP, HDC, HFONT, OUT_DEFAULT_PRECIS, PAINTSTRUCT, SRCCOPY, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, GetSaveFileNameW, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT,
    OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::Ime::{ImmAssociateContext, HIMC};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, VK_BACK, VK_CONTROL, VK_ESCAPE, VK_LEFT, VK_MENU, VK_RETURN, VK_RIGHT, VK_SHIFT,
};
use windows::Win32::UI::Shell::{
    SHBrowseForFolderW, SHGetPathFromIDListW, ShellExecuteW, BIF_NEWDIALOGSTYLE,
    BIF_RETURNONLYFSDIRS, BROWSEINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, CreateWindowExW, DefWindowProcW, DispatchMessageW, GetClientRect,
    GetMessageW, GetSystemMetrics, GetWindowLongPtrW, LoadCursorW, MessageBoxW, PostMessageW,
    PostQuitMessage, RegisterClassW, SendMessageW, SetCursor, SetForegroundWindow,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage, CREATESTRUCTW, CS_HREDRAW,
    CS_VREDRAW, GWLP_USERDATA, HICON, ICONINFO, ICON_BIG, ICON_SMALL, IDC_ARROW, IDC_HAND,
    IDC_IBEAM, IDYES, MB_DEFBUTTON2, MB_ICONWARNING, MB_YESNO, MINMAXINFO, MSG, SM_CXSCREEN,
    SM_CYSCREEN, SWP_NOACTIVATE, SWP_NOZORDER, SW_MINIMIZE, SW_RESTORE, SW_SHOW, SW_SHOWNORMAL,
    WM_CHAR, WM_CREATE, WM_DESTROY, WM_DPICHANGED, WM_ERASEBKGND, WM_GETMINMAXINFO, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_SETCURSOR, WM_SETICON, WM_SIZE,
    WM_SYSKEYDOWN, WM_USER, WNDCLASSW, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};

pub const WM_SETTINGS_RELOAD: u32 = WM_USER + 210;
pub const WM_SETTINGS_ACTION: u32 = WM_USER + 211;
const WM_AI_MODELS_DONE: u32 = WM_USER + 213;

pub const ACTION_CAPTURE: usize = 1;
pub const ACTION_PIN_CLIP: usize = 2;
pub const ACTION_QUICK_OCR: usize = 3;
pub const ACTION_QUICK_GIF: usize = 4;
pub const ACTION_QUICK_SCROLL: usize = 5;
pub const ACTION_QUICK_QR: usize = 6;

static SETTINGS_HWND: AtomicUsize = AtomicUsize::new(0);
static HOTKEY_CONFLICTS: OnceLock<Mutex<Vec<(String, String)>>> = OnceLock::new();

pub fn set_hotkey_conflicts(conflicts: Vec<(String, String)>) {
    let lock = HOTKEY_CONFLICTS.get_or_init(|| Mutex::new(Vec::new()));
    if let Ok(mut g) = lock.lock() {
        *g = conflicts;
    }
    let sh = SETTINGS_HWND.load(Ordering::SeqCst);
    if sh != 0 {
        unsafe {
            let _ = InvalidateRect(HWND(sh as _), None, false);
        }
    }
}

pub fn get_hotkey_conflicts() -> Vec<(String, String)> {
    HOTKEY_CONFLICTS
        .get()
        .and_then(|m| m.lock().ok().map(|g| g.clone()))
        .unwrap_or_default()
}

/// Check if the current RustShot process is running with Administrator (elevated) privileges.
pub fn is_process_elevated() -> bool {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{
        GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elev = TOKEN_ELEVATION::default();
        let mut ret_len = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elev as *mut _ as *mut _),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && elev.TokenIsElevated != 0
    }
}

/// Prompt UAC and relaunch RustShot with Administrator privileges so hotkeys work over elevated windows.
pub fn relaunch_as_admin() -> Result<(), String> {
    let exe = std::env::current_exe()
        .map_err(|e| e.to_string())?
        .to_string_lossy()
        .to_string();
    let op = to_wide("runas");
    let target = to_wide(&exe);
    let args = to_wide("--elevated-relaunch");
    unsafe {
        let res = ShellExecuteW(
            None,
            PCWSTR(op.as_ptr()),
            PCWSTR(target.as_ptr()),
            PCWSTR(args.as_ptr()),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
        if (res.0 as isize) > 32 {
            Ok(())
        } else {
            Err("已取消管理员提权或启动失败".to_string())
        }
    }
}

/// Original RustShot Optical Studio workspaces (8 curated card-based pages).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavTab {
    Studio = 0,
    History = 1,
    Optics = 2,
    AnnotatePin = 3,
    ScrollGif = 4,
    Keybinds = 5,
    OcrAi = 6,
    StorageAbout = 7,
}

impl NavTab {
    const ALL: [NavTab; 8] = [
        NavTab::Studio,
        NavTab::History,
        NavTab::Optics,
        NavTab::AnnotatePin,
        NavTab::ScrollGif,
        NavTab::Keybinds,
        NavTab::OcrAi,
        NavTab::StorageAbout,
    ];

    fn label(self) -> &'static str {
        match self {
            NavTab::Studio => "工作台",
            NavTab::History => "历史记录",
            NavTab::Optics => "视觉与捕获",
            NavTab::AnnotatePin => "标注与贴图",
            NavTab::ScrollGif => "长截屏与录屏",
            NavTab::Keybinds => "快捷键中心",
            NavTab::OcrAi => "OCR 与 AI",
            NavTab::StorageAbout => "存储与关于",
        }
    }

    fn subtitle(self) -> &'static str {
        match self {
            NavTab::Studio => "RustShot 光学截图工作台 · 实时状态与一键启动",
            NavTab::History => "自动归档最近 40 次截图 · 随时重复制、重贴图、二次美化套壳",
            NavTab::Optics => "实时预览选区边框、遮罩暗化与 UIA 智能元素捕捉",
            NavTab::AnnotatePin => "画布文字批注、贴图划词取字、二次标注与鼠标穿透",
            NavTab::ScrollGif => "ZNCC 防鬼影长截屏引擎与 MP4 / GIF 双格式录屏",
            NavTab::Keybinds => "点击任意热键胶囊直接录制全局热键，保存后立即生效",
            NavTab::OcrAi => "Windows 原生本地离线 OCR 与自定义视觉大模型接口",
            NavTab::StorageAbout => "默认保存路径、配置备份迁移与开机自启管理",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HotkeySlot {
    Capture,
    PinClip,
    QuickScroll,
    QuickOcr,
    QuickGif,
    QuickQr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TextField {
    SaveDir,
    FilenameTemplate,
    AiCustomName,
    AiEndpoint,
    AiApiKey,
    AiModel,
    AiTranslateTarget,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeybindSubTab {
    Capture = 0,
    Pin = 1,
    Scroll = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SliderKind {
    MaskOpacity,
    PinOpacity,
    PinZoom,
    FontSize,
    StrokeWidth,
    MosaicSize,
    ScrollMaxHeight,
    GifFps,
    GifMaxSec,
    JpegQuality,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WidgetId {
    Nav(NavTab),
    SetTheme(bool), // true = dark, false = light
    SetHighContrast(bool),
    SetUiFontSize(u16),
    TogglePresetDropdown,
    SelectThemePreset(usize),
    ResetAll,
    ResetCurrentTab,
    QuickAction(usize),

    // General toggles & Onboarding
    ToggleAutoStart,
    ToggleOpenOnLaunch,
    ToggleTrayBalloon,
    RelaunchAsAdmin,
    OpenOnboarding,
    OnboardingSkip,
    OnboardingPrev,
    OnboardingNext,
    OnboardingJump(usize),

    // Optics / Capture
    PickBorderColor(usize),
    SetMagnifierRgb(bool),
    ToggleSizeBadge,
    ToggleShortcutHud,
    ToggleUiaSnap,
    ToggleHideCursor,
    ToggleAutoCopyOnSave,

    // Pin & Annotate
    TogglePinDblClickClose,
    TogglePinShadow,
    ToggleTextOutline,
    ToggleTextBg,

    // Scroll & GIF
    StepScrollDelay(i32),
    StepScrollNotches(i32),
    ToggleGifClicks,

    // Interactive slider click/step
    SliderTrack(SliderKind),
    SliderStep(SliderKind, i32),

    // Save / Storage
    TextBox(TextField),
    BrowseSaveDir,
    OpenSaveDir,
    SetImageFormat(u8),

    // Hotkeys
    RecordHotkey(HotkeySlot),
    ResetHotkey(HotkeySlot),
    KeybindSub(KeybindSubTab),

    // OCR / AI (dsh-inspired provider management + multi-language translation)
    SetOcrLang(u8),
    ToggleAutoCopyOcr,
    SetTranslateTarget(u8), // 0=简体中文, 1=English, 2=日本語
    AiEditorTab(u8),        // 0=第三方模型提供商, 1=自定义模型 API
    ToggleAiVendorDropdown,
    SelectAiVendor(usize),
    SetAiProtocol(u8),      // 0=OpenAI Chat, 1=OpenAI Responses, 2=Google Gemini
    ToggleAiAdvanced,
    AiFetchModels,
    AiPickFetchedModel(usize),
    AiSaveProvider,
    AiNewProvider,
    AiActivateSaved(usize),
    AiEditSaved(usize),
    AiDeleteSaved(usize),
    AiSyncCodex,
    ToggleRevealApiKey,

    // Backup & History
    ExportConfig,
    ImportConfig,
    OpenConfigFolder,
    OpenConfigFile,
    HistoryRefresh,
    HistoryClear,
    HistoryOpenDir,
    RestoreGhostPins,
    HistoryCopy(usize),
    HistoryPin(usize),
    HistoryBeautify(usize),
    HistoryDelete(usize),
}

#[derive(Debug, Clone, Copy)]
struct HitItem {
    rect: ScreenRect,
    id: WidgetId,
    is_text_input: bool,
}

#[derive(Debug, Clone)]
struct TextDraw {
    rect: ScreenRect,
    text: String,
    color: u32,
    font: FontKind,
    align: TextAlign,
    clipped_body: bool,
}

#[derive(Debug, Clone, Copy)]
enum FontKind {
    Small12,
    Regular14,
    Medium14,
    CardTitle16,
    PageTitle22,
    Hero26,
    Mono13,
}

#[derive(Debug, Clone, Copy)]
enum TextAlign {
    Left,
    Center,
}


struct SettingsState {
    host_hwnd: usize,
    cfg: AppConfig,
    active_tab: NavTab,
    keybind_sub: KeybindSubTab,
    dpi_scale: f32,
    scroll_y: i32,
    max_scroll: i32,
    hover_id: Option<WidgetId>,
    active_text: Option<TextField>,
    recording_hotkey: Option<HotkeySlot>,
    reveal_api_key: bool,
    preset_dropdown_open: bool,
    ai_editor_tab: u8,
    ai_vendor_idx: usize,
    ai_vendor_dropdown_open: bool,
    ai_advanced_open: bool,
    ai_editing_id: Option<String>,
    ai_custom_name: String,
    ai_fetched_models: Vec<String>,
    ai_fetching_models: bool,
    ai_fetch_gen: u64,
    ai_fetch_result: Arc<Mutex<Option<(u64, Result<Vec<String>, String>)>>>,
    show_onboarding: bool,
    onboarding_step: usize,
    toast_msg: Option<(String, Instant)>,
    hit_items: Vec<HitItem>,
    history_items: Vec<(HistoryEntry, Option<RgbaImage>)>,
    saved_himc: HIMC,
    fonts: Option<FontCache>,
}

struct FontCache {
    scale_key: i32,
    small12: HFONT,
    reg14: HFONT,
    med14: HFONT,
    card16: HFONT,
    page22: HFONT,
    hero26: HFONT,
    mono13: HFONT,
}

impl FontCache {
    unsafe fn new(dpi_scale: f32, base_font_px: u16) -> Self {
        let s = dpi_scale.clamp(1.0, 3.0);
        let bpx = base_font_px.clamp(13, 16);
        let fmul = bpx as f32 / 14.0;
        let yahei = to_wide("Microsoft YaHei UI");
        let mono = to_wide("Consolas");
        let make = |face: &[u16], dip_px: f32, weight: u32| {
            let h = (dip_px * fmul * s).round().max(11.0) as i32;
            CreateFontW(
                -h,
                0,
                0,
                0,
                weight as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET.0 as u32,
                OUT_DEFAULT_PRECIS.0 as u32,
                CLIP_DEFAULT_PRECIS.0 as u32,
                CLEARTYPE_QUALITY.0 as u32,
                FF_SWISS.0 as u32,
                PCWSTR(face.as_ptr()),
            )
        };
        Self {
            scale_key: ((s * 100.0).round() as i32) * 100 + bpx as i32,
            small12: make(&yahei, 12.8, FW_NORMAL.0),
            reg14: make(&yahei, 14.5, FW_NORMAL.0),
            med14: make(&yahei, 14.5, FW_SEMIBOLD.0),
            card16: make(&yahei, 16.0, FW_SEMIBOLD.0),
            page22: make(&yahei, 22.0, FW_BOLD.0),
            hero26: make(&yahei, 26.0, FW_BOLD.0),
            mono13: make(&mono, 13.5, FW_NORMAL.0),
        }
    }

    fn get(&self, kind: FontKind) -> HFONT {
        match kind {
            FontKind::Small12 => self.small12,
            FontKind::Regular14 => self.reg14,
            FontKind::Medium14 => self.med14,
            FontKind::CardTitle16 => self.card16,
            FontKind::PageTitle22 => self.page22,
            FontKind::Hero26 => self.hero26,
            FontKind::Mono13 => self.mono13,
        }
    }
}

impl Drop for FontCache {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.small12);
            let _ = DeleteObject(self.reg14);
            let _ = DeleteObject(self.med14);
            let _ = DeleteObject(self.card16);
            let _ = DeleteObject(self.page22);
            let _ = DeleteObject(self.hero26);
            let _ = DeleteObject(self.mono13);
        }
    }
}

/// Generate RustShot's signature Forge-Amber + Optical-Teal viewfinder `HICON` (32x32).
pub fn create_app_hicon() -> Option<HICON> {
    let sz = 32u32;
    let mut pm = Pixmap::new(sz, sz)?;
    draw_brand_logo(&mut pm, 0.0, 0.0, sz as f32);

    let raw = pm.data();
    let mut bgra = vec![0u8; (sz * sz * 4) as usize];
    for i in 0..(sz * sz) as usize {
        let a = raw[i * 4 + 3];
        if a > 0 {
            let af = a as f32 / 255.0;
            let r = (raw[i * 4] as f32 / af).min(255.0) as u8;
            let g = (raw[i * 4 + 1] as f32 / af).min(255.0) as u8;
            let b = (raw[i * 4 + 2] as f32 / af).min(255.0) as u8;
            bgra[i * 4] = b;
            bgra[i * 4 + 1] = g;
            bgra[i * 4 + 2] = r;
            bgra[i * 4 + 3] = a;
        }
    }

    unsafe {
        let screen_dc = GetDC(None);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: sz as i32,
                biHeight: -(sz as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            bmiColors: [Default::default(); 1],
        };
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let hbm_color =
            CreateDIBSection(screen_dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        if !bits.is_null() {
            std::ptr::copy_nonoverlapping(bgra.as_ptr(), bits as *mut u8, bgra.len());
        }
        let mask_bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: sz as i32,
                biHeight: -(sz as i32),
                biPlanes: 1,
                biBitCount: 1,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            bmiColors: [Default::default(); 1],
        };
        let mut mask_bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let hbm_mask =
            CreateDIBSection(screen_dc, &mask_bmi, DIB_RGB_COLORS, &mut mask_bits, None, 0).ok()?;
        let _ = ReleaseDC(None, screen_dc);

        let ii = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: hbm_mask,
            hbmColor: hbm_color,
        };
        let icon = CreateIconIndirect(&ii).ok();
        let _ = DeleteObject(hbm_color);
        let _ = DeleteObject(hbm_mask);
        icon
    }
}

/// Sync Windows 11 DWM native titlebar to dark/light mode seamlessly.
unsafe fn apply_dwm_titlebar_theme(hwnd: HWND, dark: bool) {
    let val: BOOL = if dark { BOOL(1) } else { BOOL(0) };
    let _ = DwmSetWindowAttribute(
        hwnd,
        DWMWA_USE_IMMERSIVE_DARK_MODE,
        &val as *const _ as *const _,
        std::mem::size_of::<BOOL>() as u32,
    );
}

/// Open (or focus if already open) the RustShot Studio window on its own dedicated UI thread.
pub fn open_or_focus_settings_window(host_hwnd: HWND, initial_cfg: AppConfig, initial_tab: NavTab) {
    let existing = SETTINGS_HWND.load(Ordering::SeqCst);
    if existing != 0 {
        unsafe {
            let h = HWND(existing as _);
            let _ = ShowWindow(h, SW_RESTORE);
            let _ = SetForegroundWindow(h);
        }
        return;
    }

    let host_raw = host_hwnd.0 as usize;
    std::thread::spawn(move || {
        run_settings_window(host_raw, initial_cfg, initial_tab);
    });
}

fn run_settings_window(host_hwnd: usize, initial_cfg: AppConfig, initial_tab: NavTab) {
    let (init_ai_tab, init_vendor_idx, init_custom_name) =
        detect_ai_vendor_from_config(&initial_cfg.ai);
    let init_editing_id = if initial_cfg.ai.active_provider_id.is_empty() {
        None
    } else {
        Some(initial_cfg.ai.active_provider_id.clone())
    };
    let init_show_onboarding = !initial_cfg.general.onboarding_completed;
    let state = Box::into_raw(Box::new(SettingsState {
        host_hwnd,
        cfg: initial_cfg,
        active_tab: initial_tab,
        keybind_sub: KeybindSubTab::Capture,
        dpi_scale: 1.0,
        scroll_y: 0,
        max_scroll: 0,
        hover_id: None,
        active_text: None,
        recording_hotkey: None,
        reveal_api_key: false,
        preset_dropdown_open: false,
        ai_editor_tab: init_ai_tab,
        ai_vendor_idx: init_vendor_idx,
        ai_vendor_dropdown_open: false,
        ai_advanced_open: false,
        ai_editing_id: init_editing_id,
        ai_custom_name: init_custom_name,
        ai_fetched_models: Vec::new(),
        ai_fetching_models: false,
        ai_fetch_gen: 0,
        ai_fetch_result: Arc::new(Mutex::new(None)),
        show_onboarding: init_show_onboarding,
        onboarding_step: 0,
        toast_msg: None,
        hit_items: Vec::new(),
        history_items: load_cached_history(),
        saved_himc: HIMC::default(),
        fonts: None,
    }));

    unsafe extern "system" fn settings_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_CREATE {
            let cs = &*(lparam.0 as *const CREATESTRUCTW);
            let ptr = cs.lpCreateParams as *mut SettingsState;
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
            if !ptr.is_null() {
                let dpi = GetDpiForWindow(hwnd);
                let scale = if dpi >= 96 { dpi as f32 / 96.0 } else { 1.0 };
                (*ptr).dpi_scale = scale;
                (*ptr).fonts = Some(FontCache::new(scale, (*ptr).cfg.general.ui_font_size));
                (*ptr).saved_himc = ImmAssociateContext(hwnd, HIMC::default());
                apply_dwm_titlebar_theme(hwnd, (*ptr).cfg.general.dark_theme);
            }
            return LRESULT(0);
        }

        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SettingsState;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let st = &mut *ptr;

        match msg {
            WM_ERASEBKGND => LRESULT(1),
            WM_DPICHANGED => {
                let new_dpi = (wparam.0 & 0xFFFF) as u32;
                let new_scale = if new_dpi >= 96 { new_dpi as f32 / 96.0 } else { 1.0 };
                st.dpi_scale = new_scale;
                st.fonts = Some(FontCache::new(new_scale, st.cfg.general.ui_font_size));
                let suggested = &*(lparam.0 as *const RECT);
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    suggested.left,
                    suggested.top,
                    suggested.right - suggested.left,
                    suggested.bottom - suggested.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                let _ = InvalidateRect(hwnd, None, false);
                LRESULT(0)
            }
            WM_GETMINMAXINFO => {
                let mmi = &mut *(lparam.0 as *mut MINMAXINFO);
                let s = st.dpi_scale.max(1.0);
                mmi.ptMinTrackSize.x = (840.0 * s).round() as i32;
                mmi.ptMinTrackSize.y = (560.0 * s).round() as i32;
                LRESULT(0)
            }
            WM_SIZE => {
                let _ = InvalidateRect(hwnd, None, false);
                LRESULT(0)
            }
            WM_SETCURSOR => {
                let cursor = if let Some(hid) = st.hover_id {
                    let is_text = st.hit_items.iter().any(|it| it.id == hid && it.is_text_input);
                    if is_text { IDC_IBEAM } else { IDC_HAND }
                } else {
                    IDC_ARROW
                };
                if let Ok(hc) = LoadCursorW(None, cursor) {
                    SetCursor(hc);
                }
                LRESULT(1)
            }
            WM_MOUSEMOVE => {
                let mx = (lparam.0 & 0xFFFF) as i16 as i32;
                let my = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                let next_hover = hit_test(&st.hit_items, mx, my).map(|h| h.id);
                if next_hover != st.hover_id {
                    st.hover_id = next_hover;
                    let _ = InvalidateRect(hwnd, None, false);
                }
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                let delta = ((wparam.0 >> 16) as i16) as i32;
                let step_px = (56.0 * st.dpi_scale).round() as i32;
                let step = if delta > 0 { -step_px } else { step_px };
                let next = (st.scroll_y + step).clamp(0, st.max_scroll.max(0));
                if next != st.scroll_y {
                    st.scroll_y = next;
                    let _ = InvalidateRect(hwnd, None, false);
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                let mx = (lparam.0 & 0xFFFF) as i16 as i32;
                let my = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                let clicked = hit_test(&st.hit_items, mx, my);
                handle_click(hwnd, st, clicked, mx);
                let _ = InvalidateRect(hwnd, None, false);
                LRESULT(0)
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                let vk = wparam.0 as u32;
                if st.show_onboarding {
                    if vk == VK_ESCAPE.0 as u32 {
                        st.show_onboarding = false;
                        st.cfg.general.onboarding_completed = true;
                        st.save_and_notify("已跳过使用引导（随时可在左下角重新打开）");
                    } else if vk == VK_RIGHT.0 as u32 || vk == VK_RETURN.0 as u32 {
                        if st.onboarding_step + 1 < 4 {
                            st.onboarding_step += 1;
                        } else {
                            st.show_onboarding = false;
                            st.cfg.general.onboarding_completed = true;
                            st.save_and_notify("欢迎使用 RustShot Optical Studio");
                        }
                    } else if vk == VK_LEFT.0 as u32 {
                        st.onboarding_step = st.onboarding_step.saturating_sub(1);
                    }
                    let _ = InvalidateRect(hwnd, None, false);
                    return LRESULT(0);
                }
                if let Some(slot) = st.recording_hotkey {
                    if vk == VK_ESCAPE.0 as u32 {
                        st.recording_hotkey = None;
                        st.set_toast("已取消快捷键录制");
                    } else if vk != VK_CONTROL.0 as u32
                        && vk != VK_MENU.0 as u32
                        && vk != VK_SHIFT.0 as u32
                        && !(0xA0..=0xA5).contains(&vk)
                    {
                        let ctrl = (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
                        let alt = (GetKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0;
                        let shift = (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0;
                        if let Some(formatted) = format_recorded_hotkey(ctrl, alt, shift, vk) {
                            st.set_hotkey(slot, formatted.clone());
                            st.recording_hotkey = None;
                            st.save_and_notify(&format!("热键已更新为 {}", formatted));
                        } else {
                            st.set_toast("请用 F1-F12 或 Ctrl/Alt/Shift 组合键");
                        }
                    }
                    let _ = InvalidateRect(hwnd, None, false);
                    return LRESULT(0);
                }

                if let Some(tf) = st.active_text {
                    let ctrl = (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
                    if vk == VK_ESCAPE.0 as u32 || vk == VK_RETURN.0 as u32 {
                        st.active_text = None;
                        set_ime_enabled(hwnd, st.saved_himc, false);
                        st.save_and_notify("配置已保存");
                    } else if vk == VK_BACK.0 as u32 {
                        st.text_field_mut(tf).pop();
                        st.save_and_notify("已保存");
                    } else if ctrl && vk == b'V' as u32 {
                        if let Some(clip) = clipboard::get_text_from_clipboard() {
                            let clean: String = clip.chars().filter(|c| !c.is_control()).collect();
                            st.text_field_mut(tf).push_str(&clean);
                            st.save_and_notify("已粘贴并保存");
                        }
                    } else if ctrl && vk == b'C' as u32 {
                        let s = st.text_field_ref(tf).to_string();
                        let _ = clipboard::copy_text_to_clipboard(&s);
                        st.set_toast("已复制到剪贴板");
                    } else if ctrl && (vk == b'A' as u32 || vk == b'U' as u32) {
                        st.text_field_mut(tf).clear();
                        st.save_and_notify("已清空");
                    }
                    let _ = InvalidateRect(hwnd, None, false);
                    return LRESULT(0);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_CHAR => {
                if let Some(tf) = st.active_text {
                    let code = wparam.0 as u32;
                    if code >= 0x20 {
                        if let Some(ch) = char::from_u32(code) {
                            st.text_field_mut(tf).push(ch);
                            st.save_and_notify("已保存");
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    }
                    return LRESULT(0);
                }
                LRESULT(0)
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                let cw = (rc.right - rc.left).max(1);
                let ch = (rc.bottom - rc.top).max(1);

                // Keep DPI scale synced with monitor DPI
                let cur_dpi = GetDpiForWindow(hwnd);
                let cur_scale = if cur_dpi >= 96 { cur_dpi as f32 / 96.0 } else { 1.0 };
                let bpx = st.cfg.general.ui_font_size.clamp(13, 16);
                let desired_key = ((cur_scale * 100.0).round() as i32) * 100 + bpx as i32;
                if st.fonts.as_ref().map(|f| f.scale_key) != Some(desired_key) {
                    st.dpi_scale = cur_scale;
                    st.fonts = Some(FontCache::new(cur_scale, bpx));
                }

                if let Some((_, ts)) = &st.toast_msg {
                    if ts.elapsed().as_millis() > 2800 {
                        st.toast_msg = None;
                    }
                }

                if let Some(fonts) = st.fonts.as_ref() {
                    let (bgra, hits, max_scroll) = render_studio_frame(st, fonts, cw, ch);
                    st.hit_items = hits;
                    st.max_scroll = max_scroll;
                    if st.scroll_y > st.max_scroll {
                        st.scroll_y = st.max_scroll;
                    }
                    blit_bgra_to_hdc(hdc, &bgra, cw, ch);
                }

                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_AI_MODELS_DONE => {
                let fetched = st.ai_fetch_result.lock().ok().and_then(|mut g| g.take());
                if let Some((gen_id, res)) = fetched {
                    if gen_id == st.ai_fetch_gen {
                        st.ai_fetching_models = false;
                        match res {
                            Ok(models) => {
                                let cnt = models.len();
                                if st.cfg.ai.model.trim().is_empty() {
                                    if let Some(first) = models.first() {
                                        st.cfg.ai.model = first.clone();
                                    }
                                }
                                st.ai_fetched_models = models;
                                st.set_toast(&format!("已获取到 {} 个可用模型，点击下方标签即可选用", cnt));
                            }
                            Err(e) => {
                                st.set_toast(&e);
                            }
                        }
                    }
                }
                let _ = InvalidateRect(hwnd, None, false);
                LRESULT(0)
            }
            WM_DESTROY => {
                SETTINGS_HWND.store(0, Ordering::SeqCst);
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    unsafe {
        let cls = to_wide("RustShotStudioWindowClass");
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(settings_proc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: PCWSTR(cls.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        // Estimate initial DPI-scaled window size (comfortable 1120x740 dip clamped to 90% screen)
        let sx = GetSystemMetrics(SM_CXSCREEN).max(1024);
        let sy = GetSystemMetrics(SM_CYSCREEN).max(700);
        let est_scale: f32 = if sx >= 2400 {
            1.5
        } else if sx >= 1920 && sy >= 1200 {
            1.25
        } else {
            1.0
        };
        let win_w = ((1120.0 * est_scale).round() as i32).min((sx as f32 * 0.88) as i32);
        let win_h = ((740.0 * est_scale).round() as i32).min((sy as f32 * 0.88) as i32);
        let wx = ((sx - win_w) / 2).max(20);
        let wy = ((sy - win_h) / 2).max(20);

        if let Ok(hwnd) = CreateWindowExW(
            Default::default(),
            PCWSTR(cls.as_ptr()),
            PCWSTR(to_wide("RustShot Studio").as_ptr()),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            wx,
            wy,
            win_w,
            win_h,
            None,
            None,
            hinst,
            Some(state as *const _),
        ) {
            SETTINGS_HWND.store(hwnd.0 as usize, Ordering::SeqCst);
            // Resize precisely to true window DPI once HWND is created
            let real_dpi = GetDpiForWindow(hwnd);
            if real_dpi >= 96 {
                let real_scale = real_dpi as f32 / 96.0;
                let rw = ((1120.0 * real_scale).round() as i32).min((sx as f32 * 0.90) as i32);
                let rh = ((740.0 * real_scale).round() as i32).min((sy as f32 * 0.90) as i32);
                let rx = ((sx - rw) / 2).max(20);
                let ry = ((sy - rh) / 2).max(20);
                let _ = SetWindowPos(hwnd, None, rx, ry, rw, rh, SWP_NOZORDER);
            }
            if let Some(icon) = create_app_hicon() {
                SendMessageW(hwnd, WM_SETICON, WPARAM(ICON_BIG as usize), LPARAM(icon.0 as isize));
                SendMessageW(hwnd, WM_SETICON, WPARAM(ICON_SMALL as usize), LPARAM(icon.0 as isize));
            }
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        let _ = Box::from_raw(state);
    }
}

unsafe fn set_ime_enabled(hwnd: HWND, saved: HIMC, enable: bool) {
    if enable {
        let _ = ImmAssociateContext(hwnd, saved);
    } else {
        let _ = ImmAssociateContext(hwnd, HIMC::default());
    }
}

fn hit_test(items: &[HitItem], x: i32, y: i32) -> Option<HitItem> {
    for &it in items.iter().rev() {
        if x >= it.rect.x && x < it.rect.right() && y >= it.rect.y && y < it.rect.bottom() {
            return Some(it);
        }
    }
    None
}

impl SettingsState {
    fn set_toast(&mut self, msg: &str) {
        self.toast_msg = Some((msg.to_string(), Instant::now()));
    }

    fn save_and_notify(&mut self, toast: &str) {
        let _ = self.cfg.save_default();
        self.set_toast(toast);
        if self.host_hwnd != 0 {
            unsafe {
                let _ = PostMessageW(
                    HWND(self.host_hwnd as _),
                    WM_SETTINGS_RELOAD,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }

    fn text_field_ref(&self, tf: TextField) -> &str {
        match tf {
            TextField::SaveDir => &self.cfg.save_dir,
            TextField::FilenameTemplate => &self.cfg.capture.filename_template,
            TextField::AiCustomName => &self.ai_custom_name,
            TextField::AiEndpoint => &self.cfg.ai.endpoint,
            TextField::AiApiKey => &self.cfg.ai.api_key,
            TextField::AiModel => &self.cfg.ai.model,
            TextField::AiTranslateTarget => &self.cfg.ai.translate_target,
        }
    }

    fn text_field_mut(&mut self, tf: TextField) -> &mut String {
        match tf {
            TextField::SaveDir => &mut self.cfg.save_dir,
            TextField::FilenameTemplate => &mut self.cfg.capture.filename_template,
            TextField::AiCustomName => &mut self.ai_custom_name,
            TextField::AiEndpoint => &mut self.cfg.ai.endpoint,
            TextField::AiApiKey => &mut self.cfg.ai.api_key,
            TextField::AiModel => &mut self.cfg.ai.model,
            TextField::AiTranslateTarget => &mut self.cfg.ai.translate_target,
        }
    }

    fn hotkey_ref(&self, slot: HotkeySlot) -> &str {
        match slot {
            HotkeySlot::Capture => &self.cfg.hotkeys.capture,
            HotkeySlot::PinClip => &self.cfg.hotkeys.pin_clipboard,
            HotkeySlot::QuickScroll => &self.cfg.hotkeys.quick_scroll,
            HotkeySlot::QuickOcr => &self.cfg.hotkeys.quick_ocr,
            HotkeySlot::QuickGif => &self.cfg.hotkeys.quick_gif,
            HotkeySlot::QuickQr => &self.cfg.hotkeys.quick_qr,
        }
    }

    fn set_hotkey(&mut self, slot: HotkeySlot, val: String) {
        match slot {
            HotkeySlot::Capture => self.cfg.hotkeys.capture = val,
            HotkeySlot::PinClip => self.cfg.hotkeys.pin_clipboard = val,
            HotkeySlot::QuickScroll => self.cfg.hotkeys.quick_scroll = val,
            HotkeySlot::QuickOcr => self.cfg.hotkeys.quick_ocr = val,
            HotkeySlot::QuickGif => self.cfg.hotkeys.quick_gif = val,
            HotkeySlot::QuickQr => self.cfg.hotkeys.quick_qr = val,
        }
    }

    fn reset_hotkey(&mut self, slot: HotkeySlot) {
        let def = AppConfig::default().hotkeys;
        let val = match slot {
            HotkeySlot::Capture => def.capture,
            HotkeySlot::PinClip => def.pin_clipboard,
            HotkeySlot::QuickScroll => def.quick_scroll,
            HotkeySlot::QuickOcr => def.quick_ocr,
            HotkeySlot::QuickGif => def.quick_gif,
            HotkeySlot::QuickQr => def.quick_qr,
        };
        self.set_hotkey(slot, val);
    }

    fn apply_slider_fraction(&mut self, kind: SliderKind, frac: f32) -> &'static str {
        let f = frac.clamp(0.0, 1.0);
        match kind {
            SliderKind::MaskOpacity => {
                self.cfg.appearance.mask_opacity = (15.0 + f * 70.0).round() as u8;
                "遮罩暗化度已更新"
            }
            SliderKind::PinOpacity => {
                self.cfg.pin.default_opacity = (40.0 + f * 60.0).round() as u8;
                "贴图默认透明度已更新"
            }
            SliderKind::PinZoom => {
                self.cfg.pin.wheel_zoom_step = (5.0 + f * 20.0).round() as u8;
                "贴图滚轮缩放步长已更新"
            }
            SliderKind::FontSize => {
                self.cfg.annotate.default_font_size = (12.0 + f * 36.0).round() as u16;
                "默认文字字号已更新"
            }
            SliderKind::StrokeWidth => {
                self.cfg.annotate.default_stroke_width = (1.0 + f * 11.0).round() as u16;
                "默认画笔线宽已更新"
            }
            SliderKind::MosaicSize => {
                self.cfg.annotate.mosaic_block_size = (6.0 + f * 18.0).round() as u16;
                "马赛克粒度已更新"
            }
            SliderKind::ScrollMaxHeight => {
                let raw = 4000.0 + f * 36000.0;
                self.cfg.scroll.max_height = ((raw / 1000.0).round() as u32) * 1000;
                "长截屏最大高度已更新"
            }
            SliderKind::GifFps => {
                self.cfg.gif.fps = (5.0 + f * 19.0).round() as u16;
                "GIF 录制帧率已更新"
            }
            SliderKind::GifMaxSec => {
                self.cfg.gif.max_seconds = (5.0 + f * 115.0).round() as u32;
                "GIF 最长时长已更新"
            }
            SliderKind::JpegQuality => {
                self.cfg.capture.jpeg_quality = (60.0 + f * 40.0).round() as u8;
                "JPG 压缩质量已更新"
            }
        }
    }

    fn step_slider(&mut self, kind: SliderKind, delta: i32) -> &'static str {
        match kind {
            SliderKind::MaskOpacity => {
                self.cfg.appearance.mask_opacity =
                    (self.cfg.appearance.mask_opacity as i32 + delta).clamp(15, 85) as u8;
                "遮罩暗化度已更新"
            }
            SliderKind::PinOpacity => {
                self.cfg.pin.default_opacity =
                    (self.cfg.pin.default_opacity as i32 + delta).clamp(40, 100) as u8;
                "贴图默认透明度已更新"
            }
            SliderKind::PinZoom => {
                self.cfg.pin.wheel_zoom_step =
                    (self.cfg.pin.wheel_zoom_step as i32 + delta).clamp(5, 25) as u8;
                "贴图滚轮缩放步长已更新"
            }
            SliderKind::FontSize => {
                self.cfg.annotate.default_font_size =
                    (self.cfg.annotate.default_font_size as i32 + delta).clamp(12, 48) as u16;
                "默认文字字号已更新"
            }
            SliderKind::StrokeWidth => {
                self.cfg.annotate.default_stroke_width =
                    (self.cfg.annotate.default_stroke_width as i32 + delta).clamp(1, 12) as u16;
                "默认画笔线宽已更新"
            }
            SliderKind::MosaicSize => {
                self.cfg.annotate.mosaic_block_size =
                    (self.cfg.annotate.mosaic_block_size as i32 + delta).clamp(6, 24) as u16;
                "马赛克粒度已更新"
            }
            SliderKind::ScrollMaxHeight => {
                self.cfg.scroll.max_height =
                    (self.cfg.scroll.max_height as i32 + delta).clamp(4000, 40000) as u32;
                "长截屏最大高度已更新"
            }
            SliderKind::GifFps => {
                self.cfg.gif.fps = (self.cfg.gif.fps as i32 + delta).clamp(5, 24) as u16;
                "GIF 录制帧率已更新"
            }
            SliderKind::GifMaxSec => {
                self.cfg.gif.max_seconds =
                    (self.cfg.gif.max_seconds as i32 + delta).clamp(5, 120) as u32;
                "GIF 最长时长已更新"
            }
            SliderKind::JpegQuality => {
                self.cfg.capture.jpeg_quality =
                    (self.cfg.capture.jpeg_quality as i32 + delta).clamp(60, 100) as u8;
                "JPG 压缩质量已更新"
            }
        }
    }

    fn reset_current_tab(&mut self) {
        let def = AppConfig::default();
        match self.active_tab {
            NavTab::Studio | NavTab::History | NavTab::StorageAbout => {
                let dark = self.cfg.general.dark_theme;
                self.cfg.general = def.general;
                self.cfg.general.dark_theme = dark;
                self.cfg.save_dir = def.save_dir;
                self.cfg.image_format = def.image_format;
                self.cfg.capture.filename_template = def.capture.filename_template;
                self.cfg.capture.jpeg_quality = def.capture.jpeg_quality;
                let _ = sync_windows_autostart(false);
            }
            NavTab::Optics => {
                self.cfg.appearance = def.appearance;
                self.cfg.capture.enable_uia_snap = def.capture.enable_uia_snap;
                self.cfg.capture.hide_cursor = def.capture.hide_cursor;
                self.cfg.capture.auto_copy_on_save = def.capture.auto_copy_on_save;
            }
            NavTab::AnnotatePin => {
                self.cfg.annotate = def.annotate;
                self.cfg.pin = def.pin;
            }
            NavTab::ScrollGif => {
                self.cfg.scroll = def.scroll;
                self.cfg.gif = def.gif;
            }
            NavTab::Keybinds => {
                self.cfg.hotkeys = def.hotkeys;
            }
            NavTab::OcrAi => {
                self.cfg.ocr_language = def.ocr_language;
                self.cfg.auto_copy_after_ocr = def.auto_copy_after_ocr;
                self.cfg.ai = def.ai;
            }
        }
    }
}

unsafe fn handle_click(hwnd: HWND, st: &mut SettingsState, clicked: Option<HitItem>, click_x: i32) {
    match clicked.map(|h| h.id) {
        Some(WidgetId::TextBox(tf)) => {
            st.recording_hotkey = None;
            st.active_text = Some(tf);
            set_ime_enabled(hwnd, st.saved_himc, true);
            return;
        }
        Some(WidgetId::RecordHotkey(slot)) => {
            st.active_text = None;
            set_ime_enabled(hwnd, st.saved_himc, false);
            st.recording_hotkey = Some(slot);
            st.set_toast("请按下目标快捷键组合（Esc 取消）");
            return;
        }
        _ => {
            if st.active_text.is_some() {
                st.active_text = None;
                set_ime_enabled(hwnd, st.saved_himc, false);
                st.save_and_notify("已保存");
            }
            st.recording_hotkey = None;
        }
    }

    let Some(hit) = clicked else {
        st.preset_dropdown_open = false;
        st.ai_vendor_dropdown_open = false;
        return;
    };
    if !matches!(hit.id, WidgetId::TogglePresetDropdown | WidgetId::SelectThemePreset(_)) {
        st.preset_dropdown_open = false;
    }
    if !matches!(hit.id, WidgetId::ToggleAiVendorDropdown | WidgetId::SelectAiVendor(_)) {
        st.ai_vendor_dropdown_open = false;
    }
    match hit.id {
        WidgetId::Nav(tab) => {
            st.active_tab = tab;
            st.scroll_y = 0;
            st.preset_dropdown_open = false;
            st.ai_vendor_dropdown_open = false;
            if tab == NavTab::History {
                st.history_items = load_cached_history();
            }
        }
        WidgetId::SetTheme(dark) => {
            if st.cfg.general.dark_theme != dark {
                st.cfg.general.dark_theme = dark;
                // Keep preset synchronized with the selected light/dark mode
                let p = active_preset(&st.cfg.general);
                st.cfg.general.theme_preset = p.id.to_string();
                apply_dwm_titlebar_theme(hwnd, dark);
                st.save_and_notify(if dark { "已切换至暗房模式" } else { "已切换至明室模式" });
            }
        }
        WidgetId::SetHighContrast(hc) => {
            if st.cfg.general.high_contrast != hc {
                st.cfg.general.high_contrast = hc;
                st.save_and_notify(if hc { "对比度已设为增强" } else { "对比度已设为默认" });
            }
        }
        WidgetId::SetUiFontSize(sz) => {
            let clamped = sz.clamp(13, 16);
            if st.cfg.general.ui_font_size != clamped {
                st.cfg.general.ui_font_size = clamped;
                st.fonts = Some(FontCache::new(st.dpi_scale, clamped));
                st.save_and_notify(&format!("界面字号已设为 {}px", clamped));
            }
        }
        WidgetId::TogglePresetDropdown => {
            st.preset_dropdown_open = !st.preset_dropdown_open;
        }
        WidgetId::SelectThemePreset(idx) => {
            if let Some(p) = THEME_PRESETS.get(idx) {
                st.cfg.general.dark_theme = p.dark;
                st.cfg.general.theme_preset = p.id.to_string();
                st.preset_dropdown_open = false;
                apply_dwm_titlebar_theme(hwnd, p.dark);
                st.save_and_notify(&format!("已切换预设：{}", p.label));
            }
        }
        WidgetId::ResetAll => {
            let keep_dark = st.cfg.general.dark_theme;
            st.cfg = AppConfig::default();
            st.cfg.general.dark_theme = keep_dark;
            let _ = sync_windows_autostart(false);
            st.save_and_notify("已恢复全部默认设置");
        }
        WidgetId::ResetCurrentTab => {
            st.reset_current_tab();
            st.save_and_notify("已恢复本页默认");
        }
        WidgetId::QuickAction(act) => {
            if st.host_hwnd != 0 {
                if matches!(
                    act,
                    ACTION_CAPTURE
                        | ACTION_QUICK_OCR
                        | ACTION_QUICK_GIF
                        | ACTION_QUICK_SCROLL
                        | ACTION_QUICK_QR
                ) {
                    let _ = ShowWindow(hwnd, SW_MINIMIZE);
                }
                let _ = PostMessageW(
                    HWND(st.host_hwnd as _),
                    WM_SETTINGS_ACTION,
                    WPARAM(act),
                    LPARAM(0),
                );
            }
        }
        WidgetId::ToggleAutoStart => {
            st.cfg.general.auto_start = !st.cfg.general.auto_start;
            match sync_windows_autostart(st.cfg.general.auto_start) {
                Ok(()) => st.save_and_notify(if st.cfg.general.auto_start {
                    "已开启开机自启"
                } else {
                    "已关闭开机自启"
                }),
                Err(e) => {
                    st.cfg.general.auto_start = !st.cfg.general.auto_start;
                    st.set_toast(&e);
                }
            }
        }
        WidgetId::ToggleOpenOnLaunch => {
            st.cfg.general.open_settings_on_launch = !st.cfg.general.open_settings_on_launch;
            st.save_and_notify("启动行为已更新");
        }
        WidgetId::ToggleTrayBalloon => {
            st.cfg.general.show_tray_balloon = !st.cfg.general.show_tray_balloon;
            st.save_and_notify("托盘通知已更新");
        }
        WidgetId::RelaunchAsAdmin => {
            if is_process_elevated() {
                st.set_toast("当前已处于管理员权限模式");
            } else {
                match relaunch_as_admin() {
                    Ok(()) => {
                        if st.host_hwnd != 0 {
                            let _ = PostMessageW(
                                HWND(st.host_hwnd as _),
                                windows::Win32::UI::WindowsAndMessaging::WM_CLOSE,
                                WPARAM(0),
                                LPARAM(0),
                            );
                        }
                        let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(hwnd);
                    }
                    Err(e) => st.set_toast(&e),
                }
            }
        }
        WidgetId::OpenOnboarding => {
            st.show_onboarding = true;
            st.onboarding_step = 0;
            st.preset_dropdown_open = false;
            st.ai_vendor_dropdown_open = false;
        }
        WidgetId::OnboardingSkip => {
            st.show_onboarding = false;
            st.cfg.general.onboarding_completed = true;
            st.save_and_notify("已跳过引导，随时可在左下角查看使用引导");
        }
        WidgetId::OnboardingPrev => {
            st.onboarding_step = st.onboarding_step.saturating_sub(1);
        }
        WidgetId::OnboardingNext => {
            if st.onboarding_step + 1 < 4 {
                st.onboarding_step += 1;
            } else {
                st.show_onboarding = false;
                st.cfg.general.onboarding_completed = true;
                st.save_and_notify("设置已就绪，按 F1 随时开始截屏");
            }
        }
        WidgetId::OnboardingJump(step) => {
            st.onboarding_step = step.min(3);
        }
        WidgetId::PickBorderColor(idx) => {
            if let Some((hex, _)) = BORDER_PALETTE.get(idx) {
                st.cfg.appearance.selection_border_color = (*hex).to_string();
                st.save_and_notify(&format!("选区主色已设为 {}", hex));
            }
        }
        WidgetId::SetMagnifierRgb(rgb) => {
            st.cfg.appearance.magnifier_default_rgb = rgb;
            st.save_and_notify("放大镜默认色制已更新");
        }
        WidgetId::ToggleSizeBadge => {
            st.cfg.appearance.show_size_badge = !st.cfg.appearance.show_size_badge;
            st.save_and_notify("尺寸角标已更新");
        }
        WidgetId::ToggleShortcutHud => {
            st.cfg.appearance.show_shortcut_hud = !st.cfg.appearance.show_shortcut_hud;
            st.save_and_notify("左下角快捷键提示已更新");
        }
        WidgetId::ToggleUiaSnap => {
            st.cfg.capture.enable_uia_snap = !st.cfg.capture.enable_uia_snap;
            st.save_and_notify("UIA 智能框选已更新");
        }
        WidgetId::ToggleHideCursor => {
            st.cfg.capture.hide_cursor = !st.cfg.capture.hide_cursor;
            st.save_and_notify("隐藏光标设置已更新");
        }
        WidgetId::ToggleAutoCopyOnSave => {
            st.cfg.capture.auto_copy_on_save = !st.cfg.capture.auto_copy_on_save;
            st.save_and_notify("保存联动复制已更新");
        }
        WidgetId::TogglePinDblClickClose => {
            st.cfg.pin.double_click_close = !st.cfg.pin.double_click_close;
            st.save_and_notify("贴图双击关闭已更新");
        }
        WidgetId::TogglePinShadow => {
            st.cfg.pin.show_shadow = !st.cfg.pin.show_shadow;
            st.save_and_notify("贴图阴影已更新");
        }
        WidgetId::ToggleTextOutline => {
            st.cfg.annotate.text_outline_default = !st.cfg.annotate.text_outline_default;
            st.save_and_notify("文字默认描边已更新");
        }
        WidgetId::ToggleTextBg => {
            st.cfg.annotate.text_bg_default = !st.cfg.annotate.text_bg_default;
            st.save_and_notify("文字底色胶囊已更新");
        }
        WidgetId::StepScrollDelay(delta) => {
            st.cfg.scroll.delay_ms = (st.cfg.scroll.delay_ms as i32 + delta).clamp(120, 800) as u64;
            st.save_and_notify("自动滚轮间隔已更新");
        }
        WidgetId::StepScrollNotches(delta) => {
            st.cfg.scroll.wheel_notches = (st.cfg.scroll.wheel_notches + delta).clamp(1, 10);
            st.save_and_notify("自动滚轮格数已更新");
        }
        WidgetId::ToggleGifClicks => {
            st.cfg.gif.show_mouse_clicks = !st.cfg.gif.show_mouse_clicks;
            st.save_and_notify("点击波纹特效已更新");
        }
        WidgetId::SliderTrack(kind) => {
            let frac = if hit.rect.w > 0 {
                (click_x - hit.rect.x) as f32 / hit.rect.w as f32
            } else {
                0.5
            };
            let msg = st.apply_slider_fraction(kind, frac);
            st.save_and_notify(msg);
        }
        WidgetId::SliderStep(kind, delta) => {
            let msg = st.step_slider(kind, delta);
            st.save_and_notify(msg);
        }
        WidgetId::BrowseSaveDir => {
            if let Some(dir) = pick_folder_dialog(hwnd, "选择 RustShot 默认保存目录") {
                st.cfg.save_dir = dir;
                let _ = std::fs::create_dir_all(&st.cfg.save_dir);
                st.save_and_notify("默认保存路径已更新");
            }
        }
        WidgetId::OpenSaveDir => {
            let _ = std::fs::create_dir_all(&st.cfg.save_dir);
            open_shell(&st.cfg.save_dir);
        }
        WidgetId::SetImageFormat(fmt) => {
            st.cfg.image_format = match fmt {
                1 => "jpg".to_string(),
                2 => "bmp".to_string(),
                _ => "png".to_string(),
            };
            st.save_and_notify("默认保存格式已更新");
        }
        WidgetId::ResetHotkey(slot) => {
            st.reset_hotkey(slot);
            st.save_and_notify("已恢复默认热键");
        }
        WidgetId::KeybindSub(sub) => {
            st.keybind_sub = sub;
        }
        WidgetId::SetOcrLang(idx) => {
            st.cfg.ocr_language = match idx {
                1 => "en-US".to_string(),
                2 => "ja".to_string(),
                _ => "zh-Hans-CN".to_string(),
            };
            st.save_and_notify("离线 OCR 语言已更新");
        }
        WidgetId::ToggleAutoCopyOcr => {
            st.cfg.auto_copy_after_ocr = !st.cfg.auto_copy_after_ocr;
            st.save_and_notify("OCR 自动复制已更新");
        }
        WidgetId::SetTranslateTarget(idx) => {
            let lang = match idx {
                1 => "English",
                2 => "日本語",
                _ => "简体中文",
            };
            st.cfg.ai.translate_target = lang.to_string();
            st.save_and_notify(&format!("翻译目标语言已设为 {}", lang));
        }
        WidgetId::AiEditorTab(tab) => {
            st.ai_editor_tab = tab;
            st.ai_vendor_dropdown_open = false;
        }
        WidgetId::ToggleAiVendorDropdown => {
            st.ai_vendor_dropdown_open = !st.ai_vendor_dropdown_open;
        }
        WidgetId::SelectAiVendor(vidx) => {
            if let Some(v) = AI_VENDOR_CATALOG.get(vidx) {
                st.ai_vendor_idx = vidx;
                st.ai_vendor_dropdown_open = false;
                st.ai_fetch_gen = st.ai_fetch_gen.wrapping_add(1);
                st.ai_fetching_models = false;
                st.cfg.ai.provider = v.protocol.to_string();
                st.cfg.ai.endpoint = v.default_endpoint.to_string();
                st.cfg.ai.model = v.default_model.to_string();
                st.ai_custom_name = v.label.to_string();
                st.ai_fetched_models.clear();
                st.set_toast(&format!("已选择 {}，填入密钥后点击保存启用", v.label));
            }
        }
        WidgetId::SetAiProtocol(pidx) => {
            st.cfg.ai.provider = match pidx {
                1 => "responses".to_string(),
                2 => "gemini".to_string(),
                _ => "openai".to_string(),
            };
            st.save_and_notify("API 协议已更新");
        }
        WidgetId::ToggleAiAdvanced => {
            st.ai_advanced_open = !st.ai_advanced_open;
        }
        WidgetId::AiFetchModels => {
            st.ai_fetch_gen = st.ai_fetch_gen.wrapping_add(1);
            let my_gen = st.ai_fetch_gen;
            st.ai_fetching_models = true;
            st.set_toast("正在后台拉取可用模型列表...");
            let proto = st.cfg.ai.provider.clone();
            let ep = st.cfg.ai.endpoint.clone();
            let key = st.cfg.ai.api_key.clone();
            let slot = st.ai_fetch_result.clone();
            let hwnd_raw = hwnd.0 as usize;
            std::thread::spawn(move || {
                let res = ai::fetch_available_models(&proto, &ep, &key);
                if let Ok(mut g) = slot.lock() {
                    *g = Some((my_gen, res));
                }
                unsafe {
                    let _ = PostMessageW(HWND(hwnd_raw as _), WM_AI_MODELS_DONE, WPARAM(my_gen as usize), LPARAM(0));
                }
            });
        }
        WidgetId::AiPickFetchedModel(midx) => {
            if let Some(m) = st.ai_fetched_models.get(midx).cloned() {
                st.cfg.ai.model = m.clone();
                st.save_and_notify(&format!("已选用模型 {}", m));
            }
        }
        WidgetId::AiNewProvider => {
            st.ai_editing_id = None;
            st.ai_fetched_models.clear();
            if st.ai_editor_tab == 0 {
                let v = &AI_VENDOR_CATALOG[st.ai_vendor_idx.min(AI_VENDOR_CATALOG.len() - 1)];
                st.cfg.ai.provider = v.protocol.to_string();
                st.cfg.ai.endpoint = v.default_endpoint.to_string();
                st.cfg.ai.model = v.default_model.to_string();
                st.cfg.ai.api_key.clear();
                st.ai_custom_name = v.label.to_string();
            } else {
                st.ai_custom_name = "自定义 API".to_string();
                st.cfg.ai.provider = "openai".to_string();
                st.cfg.ai.endpoint.clear();
                st.cfg.ai.api_key.clear();
                st.cfg.ai.model.clear();
            }
            st.set_toast("已准备新增提供商配置");
        }
        WidgetId::AiSaveProvider => {
            let vendor = &AI_VENDOR_CATALOG[st.ai_vendor_idx.min(AI_VENDOR_CATALOG.len() - 1)];
            let (vendor_id, name, protocol, endpoint) = if st.ai_editor_tab == 0 {
                let ep = if st.cfg.ai.endpoint.trim().is_empty() {
                    vendor.default_endpoint.to_string()
                } else {
                    st.cfg.ai.endpoint.trim().to_string()
                };
                (
                    vendor.id.to_string(),
                    vendor.label.to_string(),
                    vendor.protocol.to_string(),
                    ep,
                )
            } else {
                let nm = if st.ai_custom_name.trim().is_empty() {
                    "自定义模型 API".to_string()
                } else {
                    st.ai_custom_name.trim().to_string()
                };
                (
                    "custom".to_string(),
                    nm,
                    st.cfg.ai.provider.clone(),
                    st.cfg.ai.endpoint.trim().to_string(),
                )
            };
            if endpoint.is_empty() {
                st.set_toast("请先填写 API 地址");
                return;
            }
            let model = if st.cfg.ai.model.trim().is_empty() {
                vendor.default_model.to_string()
            } else {
                st.cfg.ai.model.trim().to_string()
            };
            let id = st.ai_editing_id.clone().unwrap_or_else(|| {
                let ts = chrono::Local::now().format("%H%M%S%3f");
                format!("{}_{}", vendor_id, ts)
            });
            let entry = SavedAiProvider {
                id: id.clone(),
                name: name.clone(),
                vendor_id,
                protocol: protocol.clone(),
                endpoint: endpoint.clone(),
                api_key: st.cfg.ai.api_key.clone(),
                model: model.clone(),
            };
            if let Some(pos) = st.cfg.ai.saved_providers.iter().position(|p| p.id == id) {
                st.cfg.ai.saved_providers[pos] = entry;
            } else {
                st.cfg.ai.saved_providers.push(entry);
            }
            st.cfg.ai.active_provider_id = id.clone();
            st.ai_editing_id = Some(id);
            st.cfg.ai.provider = protocol;
            st.cfg.ai.endpoint = endpoint;
            st.cfg.ai.model = model;
            st.save_and_notify(&format!("已保存并启用「{}」", name));
        }
        WidgetId::AiActivateSaved(idx) => {
            if let Some(p) = st.cfg.ai.saved_providers.get(idx).cloned() {
                st.cfg.ai.active_provider_id = p.id.clone();
                st.cfg.ai.provider = p.protocol;
                st.cfg.ai.endpoint = p.endpoint;
                st.cfg.ai.api_key = p.api_key;
                st.cfg.ai.model = p.model;
                st.ai_editing_id = Some(p.id);
                st.ai_custom_name = p.name.clone();
                if let Some(vidx) = AI_VENDOR_CATALOG.iter().position(|v| v.id == p.vendor_id) {
                    st.ai_editor_tab = 0;
                    st.ai_vendor_idx = vidx;
                } else {
                    st.ai_editor_tab = 1;
                }
                st.save_and_notify(&format!("已切换至「{}」", p.name));
            }
        }
        WidgetId::AiEditSaved(idx) => {
            if let Some(p) = st.cfg.ai.saved_providers.get(idx).cloned() {
                st.ai_editing_id = Some(p.id);
                st.ai_custom_name = p.name.clone();
                st.cfg.ai.provider = p.protocol;
                st.cfg.ai.endpoint = p.endpoint;
                st.cfg.ai.api_key = p.api_key;
                st.cfg.ai.model = p.model;
                st.ai_fetched_models.clear();
                if let Some(vidx) = AI_VENDOR_CATALOG.iter().position(|v| v.id == p.vendor_id) {
                    st.ai_editor_tab = 0;
                    st.ai_vendor_idx = vidx;
                } else {
                    st.ai_editor_tab = 1;
                }
                st.set_toast(&format!("正在编辑「{}」", p.name));
            }
        }
        WidgetId::AiDeleteSaved(idx) => {
            if let Some(p) = st.cfg.ai.saved_providers.get(idx).cloned() {
                let prompt = format!("确定要删除模型提供商「{}」吗？", p.name);
                let ans = MessageBoxW(
                    hwnd,
                    PCWSTR(to_wide(&prompt).as_ptr()),
                    PCWSTR(to_wide("确认删除模型配置 · RustShot").as_ptr()),
                    MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
                );
                if ans == IDYES {
                    st.cfg.ai.saved_providers.remove(idx);
                    if st.cfg.ai.active_provider_id == p.id {
                        st.cfg.ai.active_provider_id.clear();
                    }
                    if st.ai_editing_id.as_deref() == Some(p.id.as_str()) {
                        st.ai_editing_id = None;
                    }
                    st.save_and_notify(&format!("已删除「{}」", p.name));
                }
            }
        }
        WidgetId::AiSyncCodex => {
            if let Some((ep, model, key)) = load_local_codex_preset() {
                st.ai_editor_tab = 1;
                st.ai_custom_name = "本机 Codex".to_string();
                st.cfg.ai.provider = "responses".to_string();
                st.cfg.ai.endpoint = ep;
                st.cfg.ai.model = model;
                st.cfg.ai.api_key = key;
                st.save_and_notify("已同步本机 Codex 接口配置");
            } else {
                st.set_toast("未检测到 ~/.codex 配置文件");
            }
        }
        WidgetId::ToggleRevealApiKey => {
            st.reveal_api_key = !st.reveal_api_key;
        }
        WidgetId::ExportConfig => {
            if let Some(path) = save_toml_dialog(hwnd, "rustshot_config.toml") {
                match st.cfg.save_to(Path::new(&path)) {
                    Ok(()) => st.set_toast("配置已导出"),
                    Err(e) => st.set_toast(&e),
                }
            }
        }
        WidgetId::ImportConfig => {
            if let Some(path) = open_toml_dialog(hwnd) {
                match std::fs::read_to_string(&path)
                    .map_err(|e| e.to_string())
                    .and_then(|s| toml::from_str::<AppConfig>(&s).map_err(|e| e.to_string()))
                {
                    Ok(loaded) => {
                        st.cfg = loaded;
                        apply_dwm_titlebar_theme(hwnd, st.cfg.general.dark_theme);
                        st.save_and_notify("已导入配置并生效");
                    }
                    Err(e) => st.set_toast(&format!("导入失败: {}", e)),
                }
            }
        }
        WidgetId::OpenConfigFolder => {
            let p = AppConfig::config_path();
            if let Some(dir) = p.parent() {
                open_shell(&dir.to_string_lossy());
            }
        }
        WidgetId::OpenConfigFile => {
            let p = AppConfig::config_path();
            let _ = st.cfg.save_to(&p);
            open_shell(&p.to_string_lossy());
        }
        WidgetId::HistoryRefresh => {
            st.history_items = load_cached_history();
            st.set_toast(&format!("已刷新 · 共 {} 条历史记录", st.history_items.len()));
        }
        WidgetId::HistoryClear => {
            if st.history_items.is_empty() {
                st.set_toast("历史记录已经为空");
            } else {
                let prompt = format!(
                    "确定要清空全部 {} 条截图历史记录吗？\n\n此操作将永久删除本地历史目录中的图片，无法撤销。",
                    st.history_items.len()
                );
                let ans = MessageBoxW(
                    hwnd,
                    PCWSTR(to_wide(&prompt).as_ptr()),
                    PCWSTR(to_wide("确认清空历史记录 · RustShot").as_ptr()),
                    MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
                );
                if ans == IDYES {
                    history::clear_history();
                    st.history_items.clear();
                    st.scroll_y = 0;
                    st.set_toast("已清空全部历史记录");
                }
            }
        }
        WidgetId::HistoryOpenDir => {
            open_shell(&history::history_dir().to_string_lossy());
        }
        WidgetId::RestoreGhostPins => {
            let n = pin::restore_all_clickthrough_pins();
            st.set_toast(&if n > 0 {
                format!("已恢复 {} 个鼠标穿透贴图", n)
            } else {
                "当前没有处于穿透状态的贴图".to_string()
            });
        }
        WidgetId::HistoryCopy(idx) => {
            if let Some((entry, _)) = st.history_items.get(idx) {
                if let Some(img) = history::load_history_image(entry) {
                    let _ = clipboard::copy_image_to_clipboard(&img);
                    st.set_toast("已重新复制到剪贴板");
                }
            }
        }
        WidgetId::HistoryPin(idx) => {
            if let Some((entry, _)) = st.history_items.get(idx) {
                if let Some(img) = history::load_history_image(entry) {
                    let r = ScreenRect { x: 160, y: 120, w: img.width() as i32, h: img.height() as i32 };
                    pin::spawn_pin_window(img, r, std::sync::Arc::new(st.cfg.clone()));
                    st.set_toast("已重新置顶贴图");
                }
            }
        }
        WidgetId::HistoryBeautify(idx) => {
            if let Some((entry, _)) = st.history_items.get(idx) {
                if let Some(img) = history::load_history_image(entry) {
                    beautify::spawn_beautify_window(img, std::sync::Arc::new(st.cfg.clone()));
                }
            }
        }
        WidgetId::HistoryDelete(idx) => {
            if let Some((entry, _)) = st.history_items.get(idx) {
                let prompt = format!(
                    "确定要删除这条截图历史记录吗？\n\n类型：{}\n时间：{}（{}×{}）\n\n删除后将从本地历史目录移除，无法撤销。",
                    entry.tag, entry.timestamp, entry.width, entry.height
                );
                let ans = MessageBoxW(
                    hwnd,
                    PCWSTR(to_wide(&prompt).as_ptr()),
                    PCWSTR(to_wide("确认删除历史记录 · RustShot").as_ptr()),
                    MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
                );
                if ans == IDYES {
                    let id = entry.id.clone();
                    history::delete_history_entry(&id);
                    st.history_items.remove(idx);
                    st.set_toast("已删除该条历史记录");
                }
            }
        }
        WidgetId::TextBox(_) | WidgetId::RecordHotkey(_) => {}
    }
}

fn load_cached_history() -> Vec<(HistoryEntry, Option<RgbaImage>)> {
    history::list_history()
        .into_iter()
        .map(|e| {
            let thumb = history::load_history_thumb(&e);
            (e, thumb)
        })
        .collect()
}


fn load_local_codex_preset() -> Option<(String, String, String)> {
    let profile = std::env::var("USERPROFILE").ok()?;
    let codex_dir = Path::new(&profile).join(".codex");
    let cfg_str = std::fs::read_to_string(codex_dir.join("config.toml")).ok()?;
    let cfg_val: toml::Value = toml::from_str(&cfg_str).ok()?;
    let model = cfg_val
        .get("model")
        .and_then(|v| v.as_str())
        .unwrap_or("gpt-4o-mini")
        .to_string();
    let provider_name = cfg_val
        .get("model_provider")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let prov = cfg_val
        .get("model_providers")
        .and_then(|m| m.get(provider_name));
    let base_url = prov
        .and_then(|p| p.get("base_url"))
        .and_then(|v| v.as_str())
        .unwrap_or("https://api.openai.com/v1")
        .trim_end_matches('/');
    let wire_api = prov
        .and_then(|p| p.get("wire_api"))
        .and_then(|v| v.as_str())
        .unwrap_or("responses");
    let endpoint = if wire_api == "responses" {
        format!("{}/responses", base_url)
    } else {
        format!("{}/chat/completions", base_url)
    };
    let auth_str = std::fs::read_to_string(codex_dir.join("auth.json")).ok()?;
    let auth_val: serde_json::Value = serde_json::from_str(&auth_str).ok()?;
    let key = auth_val
        .get("OPENAI_API_KEY")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    Some((endpoint, model, key))
}

unsafe fn open_shell(target: &str) {
    let op = to_wide("open");
    let t = to_wide(target);
    ShellExecuteW(
        None,
        PCWSTR(op.as_ptr()),
        PCWSTR(t.as_ptr()),
        PCWSTR::null(),
        PCWSTR::null(),
        SW_SHOWNORMAL,
    );
}

unsafe fn pick_folder_dialog(owner: HWND, title: &str) -> Option<String> {
    let title_w = to_wide(title);
    let bi = BROWSEINFOW {
        hwndOwner: owner,
        lpszTitle: PCWSTR(title_w.as_ptr()),
        ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE,
        ..Default::default()
    };
    let pidl = SHBrowseForFolderW(&bi);
    if pidl.is_null() {
        return None;
    }
    let mut buf = [0u16; 260];
    let ok = SHGetPathFromIDListW(pidl, &mut buf).as_bool();
    windows::Win32::System::Com::CoTaskMemFree(Some(pidl as *const _));
    if !ok {
        return None;
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let path = String::from_utf16_lossy(&buf[..end]);
    if path.is_empty() { None } else { Some(path) }
}

unsafe fn save_toml_dialog(owner: HWND, default_name: &str) -> Option<String> {
    let mut file_buf = [0u16; 1024];
    for (i, c) in default_name.encode_utf16().enumerate().take(file_buf.len() - 1) {
        file_buf[i] = c;
    }
    let filter: Vec<u16> = "TOML 配置文件 (*.toml)\0*.toml\0所有文件 (*.*)\0*.*\0\0"
        .encode_utf16()
        .collect();
    let title = to_wide("导出 RustShot 配置");
    let def_ext = to_wide("toml");
    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        nFilterIndex: 1,
        lpstrFile: windows::core::PWSTR(file_buf.as_mut_ptr()),
        nMaxFile: file_buf.len() as u32,
        lpstrTitle: PCWSTR(title.as_ptr()),
        Flags: OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        lpstrDefExt: PCWSTR(def_ext.as_ptr()),
        ..Default::default()
    };
    if GetSaveFileNameW(&mut ofn).as_bool() {
        let end = file_buf.iter().position(|&c| c == 0).unwrap_or(file_buf.len());
        Some(String::from_utf16_lossy(&file_buf[..end]))
    } else {
        None
    }
}

unsafe fn open_toml_dialog(owner: HWND) -> Option<String> {
    let mut file_buf = [0u16; 1024];
    let filter: Vec<u16> = "TOML 配置文件 (*.toml)\0*.toml\0所有文件 (*.*)\0*.*\0\0"
        .encode_utf16()
        .collect();
    let title = to_wide("导入 RustShot 配置");
    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        nFilterIndex: 1,
        lpstrFile: windows::core::PWSTR(file_buf.as_mut_ptr()),
        nMaxFile: file_buf.len() as u32,
        lpstrTitle: PCWSTR(title.as_ptr()),
        Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    if GetOpenFileNameW(&mut ofn).as_bool() {
        let end = file_buf.iter().position(|&c| c == 0).unwrap_or(file_buf.len());
        Some(String::from_utf16_lossy(&file_buf[..end]))
    } else {
        None
    }
}

// ============================================================================
// RustShot Optical Studio DPI-Aware Renderer
// ============================================================================

struct UiBuilder {
    pm: Pixmap,
    hits: Vec<HitItem>,
    texts: Vec<TextDraw>,
    scale: f32,
    theme: Theme,
    body_top: i32,
    body_bot: i32,
}

impl UiBuilder {
    fn new(w: i32, h: i32, scale: f32, theme: Theme, body_top: i32, body_bot: i32) -> Self {
        Self {
            pm: Pixmap::new(w.max(1) as u32, h.max(1) as u32)
                .unwrap_or_else(|| Pixmap::new(1, 1).unwrap()),
            hits: Vec::with_capacity(96),
            texts: Vec::with_capacity(140),
            scale,
            theme,
            body_top,
            body_bot,
        }
    }

    #[inline]
    fn dp(&self, v: f32) -> i32 {
        (v * self.scale).round() as i32
    }

    #[inline]
    fn dpf(&self, v: f32) -> f32 {
        v * self.scale
    }

    fn text(
        &mut self,
        rect: ScreenRect,
        text: impl Into<String>,
        color: u32,
        font: FontKind,
        align: TextAlign,
        clipped_body: bool,
    ) {
        if clipped_body && (rect.bottom() < self.body_top || rect.y > self.body_bot) {
            return;
        }
        self.texts.push(TextDraw {
            rect,
            text: text.into(),
            color,
            font,
            align,
            clipped_body,
        });
    }

    fn hit(&mut self, rect: ScreenRect, id: WidgetId, is_text_input: bool, clipped_body: bool) {
        if clipped_body {
            let y0 = rect.y.max(self.body_top);
            let y1 = rect.bottom().min(self.body_bot);
            if y1 <= y0 {
                return;
            }
            self.hits.push(HitItem {
                rect: ScreenRect { x: rect.x, y: y0, w: rect.w, h: y1 - y0 },
                id,
                is_text_input,
            });
        } else {
            self.hits.push(HitItem { rect, id, is_text_input });
        }
    }

    fn fill_rect(&mut self, r: ScreenRect, rgba: [u8; 4], radius_dp: f32) {
        let rad = self.dpf(radius_dp);
        fill_rrect(&mut self.pm, r.x as f32, r.y as f32, r.w as f32, r.h as f32, rad, rgba);
    }

    fn stroke_rect(&mut self, r: ScreenRect, rgba: [u8; 4], radius_dp: f32, width_dp: f32) {
        let rad = self.dpf(radius_dp);
        let bw = self.dpf(width_dp).max(1.0);
        stroke_rrect(&mut self.pm, r.x as f32, r.y as f32, r.w as f32, r.h as f32, rad, rgba, bw);
    }

    fn card(&mut self, r: ScreenRect) {
        // Soft multi-layer ambient elevation shadow for refined Studio card depth
        let (s1, s2) = if self.theme.dark {
            ([0, 0, 0, 26], [0, 0, 0, 42])
        } else {
            ([15, 23, 42, 10], [15, 23, 42, 18])
        };
        let o1 = self.dp(3.0);
        let o2 = self.dp(1.5).max(1);
        self.fill_rect(
            ScreenRect { x: r.x - o2, y: r.y + o1, w: r.w + o2 * 2, h: r.h + o2 },
            s1,
            14.0,
        );
        self.fill_rect(
            ScreenRect { x: r.x, y: r.y + o2, w: r.w, h: r.h + o2 },
            s2,
            12.5,
        );
        let bg = self.theme.card_bg;
        let bd = self.theme.card_border;
        self.fill_rect(r, bg, 12.0);
        self.stroke_rect(r, bd, 12.0, 1.0);
    }

    fn hline(&mut self, x0: i32, x1: i32, y: i32, rgba: [u8; 4]) {
        let hh = self.dpf(1.0).max(1.0);
        fill_rrect(&mut self.pm, x0 as f32, y as f32, (x1 - x0).max(0) as f32, hh, 0.0, rgba);
    }

    /// Tactile pill toggle switch row inside a card (label + subtitle on left, animated-look pill on right).
    fn draw_toggle_row(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        title: &str,
        desc: &str,
        checked: bool,
        id: WidgetId,
        hover: Option<WidgetId>,
    ) -> i32 {
        let row_h = self.dp(54.0);
        let row_r = ScreenRect { x, y, w, h: row_h };
        let hov = hover == Some(id);
        if hov {
            let hbg = self.theme.hover_bg;
            self.fill_rect(
                ScreenRect { x: x - self.dp(8.0), y, w: w + self.dp(16.0), h: row_h },
                hbg,
                8.0,
            );
        }

        let sw_w = self.dp(44.0);
        let sw_h = self.dp(24.0);
        let sw_x = x + w - sw_w;
        let sw_y = y + (row_h - sw_h) / 2;
        let text_w = (w - sw_w - self.dp(18.0)).max(self.dp(120.0));

        self.text(
            ScreenRect { x, y: y + self.dp(6.0), w: text_w, h: self.dp(22.0) },
            title,
            self.theme.text_primary,
            FontKind::Medium14,
            TextAlign::Left,
            true,
        );
        self.text(
            ScreenRect { x, y: y + self.dp(28.0), w: text_w, h: self.dp(18.0) },
            desc,
            self.theme.text_muted,
            FontKind::Small12,
            TextAlign::Left,
            true,
        );

        let track_col = if checked { self.theme.accent } else { self.theme.track_bg };
        self.fill_rect(ScreenRect { x: sw_x, y: sw_y, w: sw_w, h: sw_h }, track_col, 12.0);
        let knob_r = self.dpf(8.5);
        let knob_cx = if checked {
            (sw_x + sw_w) as f32 - self.dpf(12.0)
        } else {
            sw_x as f32 + self.dpf(12.0)
        };
        let knob_cy = sw_y as f32 + sw_h as f32 * 0.5;
        fill_circle(&mut self.pm, knob_cx, knob_cy, knob_r, [255, 255, 255, 255]);

        self.hit(row_r, id, false, true);
        y + row_h
    }

    /// Clickable progress slider with `-` / `+` fine buttons and value pill.
    fn draw_slider_row(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        label: &str,
        value_text: &str,
        fraction: f32,
        kind: SliderKind,
        step_delta: i32,
        hover: Option<WidgetId>,
    ) -> i32 {
        let h_top = self.dp(26.0);
        self.text(
            ScreenRect { x, y, w: w - self.dp(100.0), h: h_top },
            label,
            self.theme.text_primary,
            FontKind::Medium14,
            TextAlign::Left,
            true,
        );
        // Right value pill
        let pill_w = self.dp(88.0);
        let pill_r = ScreenRect { x: x + w - pill_w, y, w: pill_w, h: self.dp(24.0) };
        let pbg = self.theme.accent_soft;
        self.fill_rect(pill_r, pbg, 6.0);
        self.text(pill_r, value_text, self.theme.text_accent, FontKind::Mono13, TextAlign::Center, true);

        let bar_y = y + self.dp(32.0);
        let btn_sz = self.dp(26.0);
        let dec_r = ScreenRect { x, y: bar_y, w: btn_sz, h: btn_sz };
        let inc_r = ScreenRect { x: x + w - btn_sz, y: bar_y, w: btn_sz, h: btn_sz };
        self.draw_button(dec_r, "-", BtnStyle::Ghost, WidgetId::SliderStep(kind, -step_delta), hover, true);
        self.draw_button(inc_r, "+", BtnStyle::Ghost, WidgetId::SliderStep(kind, step_delta), hover, true);

        let track_x = x + btn_sz + self.dp(12.0);
        let track_w = (w - btn_sz * 2 - self.dp(24.0)).max(self.dp(60.0));
        let track_h = self.dp(6.0);
        let track_y = bar_y + (btn_sz - track_h) / 2;
        let tr_bg = self.theme.track_bg;
        let ac = self.theme.accent;
        self.fill_rect(ScreenRect { x: track_x, y: track_y, w: track_w, h: track_h }, tr_bg, 3.0);

        let frac = fraction.clamp(0.0, 1.0);
        let fill_w = ((track_w as f32) * frac).round() as i32;
        if fill_w > 0 {
            self.fill_rect(ScreenRect { x: track_x, y: track_y, w: fill_w.max(track_h), h: track_h }, ac, 3.0);
        }
        let thumb_cx = track_x as f32 + (track_w as f32) * frac;
        let thumb_cy = track_y as f32 + track_h as f32 * 0.5;
        let is_hov = hover == Some(WidgetId::SliderTrack(kind));
        let outer_r = self.dpf(if is_hov { 9.5 } else { 8.0 });
        let inner_r = self.dpf(4.2);
        fill_circle(&mut self.pm, thumb_cx, thumb_cy, outer_r, ac);
        fill_circle(&mut self.pm, thumb_cx, thumb_cy, inner_r, [255, 255, 255, 255]);

        let hit_r = ScreenRect { x: track_x, y: bar_y, w: track_w, h: btn_sz };
        self.hit(hit_r, WidgetId::SliderTrack(kind), false, true);

        y + self.dp(66.0)
    }

    fn draw_button(
        &mut self,
        r: ScreenRect,
        label: &str,
        style: BtnStyle,
        id: WidgetId,
        hover: Option<WidgetId>,
        clipped_body: bool,
    ) {
        let hov = hover == Some(id);
        let t = self.theme;
        let (bg, bd, fg) = match style {
            BtnStyle::Primary => (
                if hov { t.accent_hover } else { t.accent },
                None,
                t.accent_on_fill,
            ),
            BtnStyle::SoftAccent => (
                if hov { t.accent } else { t.accent_soft },
                Some(t.accent_border),
                if hov { t.accent_on_fill } else { t.text_accent },
            ),
            BtnStyle::Ghost => (
                if hov { t.hover_bg } else { t.card_alt_bg },
                Some(t.card_border),
                t.text_primary,
            ),
            BtnStyle::DangerGhost => (
                if hov { t.danger } else { t.danger_soft },
                Some(if hov { t.danger } else { [t.danger[0], t.danger[1], t.danger[2], 95] }),
                if hov { rgb(255, 255, 255) } else { t.text_danger },
            ),
        };
        self.fill_rect(r, bg, 8.0);
        if let Some(b) = bd {
            self.stroke_rect(r, b, 8.0, 1.0);
        }
        self.text(r, label, fg, FontKind::Medium14, TextAlign::Center, clipped_body);
        self.hit(r, id, false, clipped_body);
    }

    fn draw_segmented(
        &mut self,
        x: i32,
        y: i32,
        options: &[(&str, WidgetId, bool)],
        btn_w_dp: f32,
        hover: Option<WidgetId>,
        clipped_body: bool,
    ) {
        let bw = self.dp(btn_w_dp);
        let pad = self.dp(3.0);
        let bh = self.dp(30.0);
        let bg_r = ScreenRect {
            x,
            y,
            w: bw * options.len() as i32 + pad * 2,
            h: bh + pad * 2,
        };
        let t = self.theme;
        self.fill_rect(bg_r, t.card_alt_bg, 9.0);
        self.stroke_rect(bg_r, t.card_border, 9.0, 1.0);
        for (i, &(lbl, id, active)) in options.iter().enumerate() {
            let r = ScreenRect { x: x + pad + i as i32 * bw, y: y + pad, w: bw, h: bh };
            if active {
                self.fill_rect(r, t.accent, 6.5);
                self.text(r, lbl, t.accent_on_fill, FontKind::Medium14, TextAlign::Center, clipped_body);
            } else {
                if hover == Some(id) {
                    self.fill_rect(r, t.hover_bg, 6.5);
                }
                self.text(r, lbl, t.text_secondary, FontKind::Regular14, TextAlign::Center, clipped_body);
            }
            self.hit(r, id, false, clipped_body);
        }
    }

    fn draw_text_input(
        &mut self,
        r: ScreenRect,
        value: &str,
        placeholder: &str,
        masked: bool,
        field: TextField,
        active_field: Option<TextField>,
        hover: Option<WidgetId>,
    ) {
        let focused = active_field == Some(field);
        let id = WidgetId::TextBox(field);
        let hov = hover == Some(id);
        let t = self.theme;
        self.fill_rect(r, t.input_bg, 8.0);
        let (bd, bw) = if focused {
            (t.accent, 1.8)
        } else if hov {
            (t.accent_border, 1.2)
        } else {
            (t.input_border, 1.0)
        };
        self.stroke_rect(r, bd, 8.0, bw);

        let disp = if value.is_empty() {
            if focused { "|".to_string() } else { placeholder.to_string() }
        } else if masked {
            let stars = "•".repeat(value.chars().count().min(32));
            if focused { format!("{}|", stars) } else { stars }
        } else if focused {
            format!("{}|", value)
        } else {
            value.to_string()
        };
        let col = if value.is_empty() && !focused { t.text_muted } else { t.text_primary };
        let tr = ScreenRect {
            x: r.x + self.dp(12.0),
            y: r.y,
            w: (r.w - self.dp(24.0)).max(self.dp(20.0)),
            h: r.h,
        };
        self.text(tr, disp, col, FontKind::Mono13, TextAlign::Left, true);
        self.hit(r, id, true, true);
    }

    /// Physical mechanical keycap badge (e.g. `F1` or `Ctrl+Shift+L`).
    fn draw_keycap(&mut self, r: ScreenRect, key_text: &str, active: bool) {
        let t = self.theme;
        let bg = if active { t.accent_soft } else { t.card_alt_bg };
        let bd = if active { t.accent } else { t.input_border };
        self.fill_rect(r, bg, 6.0);
        self.stroke_rect(r, bd, 6.0, if active { 1.6 } else { 1.0 });
        self.text(
            r,
            key_text,
            if active { t.text_accent } else { t.text_primary },
            FontKind::Mono13,
            TextAlign::Center,
            true,
        );
    }
}

#[derive(Debug, Clone, Copy)]
enum BtnStyle {
    Primary,
    SoftAccent,
    Ghost,
    DangerGhost,
}


unsafe fn render_studio_frame(
    st: &SettingsState,
    fonts: &FontCache,
    w: i32,
    h: i32,
) -> (Vec<u8>, Vec<HitItem>, i32) {
    let s = st.dpi_scale.clamp(1.0, 3.0);
    let dp = |v: f32| -> i32 { (v * s).round() as i32 };
    let theme = Theme::from_general(&st.cfg.general);

    let rail_w = dp(236.0);
    let header_h = dp(74.0);
    let footer_h = dp(56.0);
    let body_top = header_h;
    let body_bot = (h - footer_h).max(body_top + dp(80.0));
    let body_x = rail_w;
    let body_w = (w - rail_w).max(dp(300.0));

    let mut ui = UiBuilder::new(w, h, s, theme, body_top, body_bot);

    // 1. Studio Canvas Base
    ui.pm.fill(Color::from_rgba8(
        theme.canvas_bg[0],
        theme.canvas_bg[1],
        theme.canvas_bg[2],
        255,
    ));

    // 2. Centered Responsive Content Container (caps at 960 dip on ultrawide/maximized 2.5K screens!)
    let pad_x = dp(32.0);
    let max_inner = dp(960.0);
    let inner_w = (body_w - pad_x * 2).min(max_inner).max(dp(360.0));
    let inner_x = body_x + (body_w - inner_w) / 2;

    let start_y = body_top + dp(20.0) - st.scroll_y;
    let (end_y, preset_anchor, ai_vendor_anchor) =
        render_workspace_body(&mut ui, st, inner_x, start_y, inner_w);
    let total_content_h = (end_y - start_y) + dp(34.0);
    let viewport_h = (body_bot - body_top).max(1);
    let max_scroll = (total_content_h - viewport_h).max(0);

    // Sleek right scrollbar thumb
    if max_scroll > 0 {
        let track_h = (viewport_h - dp(20.0)).max(dp(24.0));
        let min_thumb = (dp(34.0) as f32).min(track_h as f32);
        let thumb_h = ((viewport_h as f32 / total_content_h as f32) * track_h as f32)
            .clamp(min_thumb, track_h as f32) as i32;
        let frac = st.scroll_y as f32 / max_scroll as f32;
        let thumb_y = body_top + dp(10.0) + ((track_h - thumb_h) as f32 * frac) as i32;
        ui.fill_rect(
            ScreenRect { x: w - dp(12.0), y: thumb_y, w: dp(6.0), h: thumb_h },
            theme.card_border,
            3.0,
        );
    }

    // 3. Sticky Header (masks scrolled body above body_top)
    ui.fill_rect(ScreenRect { x: body_x, y: 0, w: body_w, h: header_h }, theme.canvas_bg, 0.0);
    ui.hline(body_x, w, header_h - dp(1.0).max(1), theme.divider);

    ui.text(
        ScreenRect { x: inner_x, y: dp(14.0), w: inner_w - dp(260.0), h: dp(28.0) },
        st.active_tab.label(),
        theme.text_primary,
        FontKind::PageTitle22,
        TextAlign::Left,
        false,
    );
    ui.text(
        ScreenRect { x: inner_x, y: dp(45.0), w: inner_w - dp(260.0), h: dp(20.0) },
        st.active_tab.subtitle(),
        theme.text_muted,
        FontKind::Small12,
        TextAlign::Left,
        false,
    );

    // Top-right Toast Pill OR Quick Capture CTA
    if let Some((msg, _)) = &st.toast_msg {
        let tw = dp((msg.chars().count() as f32 * 14.5 + 48.0).clamp(140.0, 360.0));
        let tr = ScreenRect { x: inner_x + inner_w - tw, y: dp(21.0), w: tw, h: dp(32.0) };
        ui.fill_rect(tr, theme.emerald_soft, 16.0);
        ui.stroke_rect(tr, theme.emerald, 16.0, 1.0);
        ui.text(tr, format!("✓  {}", msg), theme.text_emerald, FontKind::Medium14, TextAlign::Center, false);
    } else if st.active_tab != NavTab::Studio {
        let cta_w = dp(138.0);
        let cta_r = ScreenRect { x: inner_x + inner_w - cta_w, y: dp(20.0), w: cta_w, h: dp(34.0) };
        ui.draw_button(
            cta_r,
            &format!("截屏 ({})", st.cfg.hotkeys.capture),
            BtnStyle::Primary,
            WidgetId::QuickAction(ACTION_CAPTURE),
            st.hover_id,
            false,
        );
    }

    // 4. Sticky Footer (masks scrolled body below body_bot)
    ui.fill_rect(
        ScreenRect { x: body_x, y: body_bot, w: body_w, h: footer_h + 2 },
        theme.canvas_bg,
        0.0,
    );
    ui.hline(body_x, w, body_bot, theme.divider);

    // Live status dot + config note on left of footer
    let dot_r = ui.dpf(4.5);
    fill_circle(
        &mut ui.pm,
        (inner_x + dp(6.0)) as f32,
        (body_bot + footer_h / 2) as f32,
        dot_r,
        theme.emerald,
    );
    ui.text(
        ScreenRect { x: inner_x + dp(18.0), y: body_bot, w: inner_w - dp(180.0), h: footer_h },
        "所有更改实时写入 config.toml · 纯 Rust 本地运行，零联网遥测",
        theme.text_muted,
        FontKind::Small12,
        TextAlign::Left,
        false,
    );
    if st.active_tab != NavTab::Studio {
        let rst_w = dp(116.0);
        let rst_r = ScreenRect {
            x: inner_x + inner_w - rst_w,
            y: body_bot + dp(11.0),
            w: rst_w,
            h: dp(34.0),
        };
        ui.draw_button(
            rst_r,
            "恢复本页默认",
            BtnStyle::Ghost,
            WidgetId::ResetCurrentTab,
            st.hover_id,
            false,
        );
    }

    // 5. Left Signature RustShot Studio Rail
    ui.fill_rect(ScreenRect { x: 0, y: 0, w: rail_w, h }, theme.rail_bg, 0.0);
    fill_rrect(
        &mut ui.pm,
        (rail_w - dp(1.0).max(1)) as f32,
        0.0,
        dp(1.0).max(1) as f32,
        h as f32,
        0.0,
        theme.divider,
    );

    // Brand Identity Lockup
    let logo_pos = ui.dpf(18.0);
    let logo_sz = ui.dpf(36.0);
    draw_brand_logo(&mut ui.pm, logo_pos, logo_pos, logo_sz);
    ui.text(
        ScreenRect { x: dp(64.0), y: dp(16.0), w: rail_w - dp(76.0), h: dp(22.0) },
        "RustShot",
        theme.text_primary,
        FontKind::CardTitle16,
        TextAlign::Left,
        false,
    );
    ui.text(
        ScreenRect { x: dp(64.0), y: dp(38.0), w: rail_w - dp(76.0), h: dp(18.0) },
        "OPTICAL STUDIO v1.0",
        theme.text_accent,
        FontKind::Small12,
        TextAlign::Left,
        false,
    );

    // Dual-Theme Switcher Pill (`暗房 / 明室`) right inside the rail!
    let sw_y = dp(70.0);
    ui.draw_segmented(
        dp(16.0),
        sw_y,
        &[
            ("暗房深色", WidgetId::SetTheme(true), st.cfg.general.dark_theme),
            ("明室暖白", WidgetId::SetTheme(false), !st.cfg.general.dark_theme),
        ],
        98.0,
        st.hover_id,
        false,
    );

    // 7 Curated Studio Navigation Items
    let mut ny = dp(126.0);
    for tab in NavTab::ALL {
        let item_r = ScreenRect { x: dp(14.0), y: ny, w: rail_w - dp(28.0), h: dp(42.0) };
        let active = st.active_tab == tab;
        let hov = st.hover_id == Some(WidgetId::Nav(tab));
        if active {
            ui.fill_rect(item_r, theme.accent_soft, 9.0);
            ui.stroke_rect(item_r, theme.accent_border, 9.0, 1.0);
            // Left active glow bar (signature Studio accent, completely unlike PixPin!)
            ui.fill_rect(
                ScreenRect {
                    x: item_r.x + dp(3.0),
                    y: item_r.y + dp(10.0),
                    w: dp(3.5).max(3),
                    h: item_r.h - dp(20.0),
                },
                theme.accent,
                2.0,
            );
        } else if hov {
            ui.fill_rect(item_r, theme.hover_bg, 9.0);
        }
        let icon_col = if active {
            theme.accent
        } else if theme.dark {
            [148, 163, 184, 255]
        } else {
            [100, 116, 139, 255]
        };
        let icon_x = item_r.x as f32 + ui.dpf(15.0);
        let icon_y = item_r.y as f32 + ui.dpf(12.0);
        let icon_sz = ui.dpf(18.0);
        draw_nav_icon(&mut ui.pm, tab, icon_x, icon_y, icon_sz, icon_col);
        ui.text(
            ScreenRect {
                x: item_r.x + dp(44.0),
                y: item_r.y,
                w: item_r.w - dp(52.0),
                h: item_r.h,
            },
            tab.label(),
            if active { theme.text_accent } else { theme.text_secondary },
            if active { FontKind::Medium14 } else { FontKind::Regular14 },
            TextAlign::Left,
            false,
        );
        ui.hit(item_r, WidgetId::Nav(tab), false, false);
        ny += dp(48.0);
    }

    // Bottom Rail Footer: Re-open Guide Button + Reset Button
    let guide_r = ScreenRect {
        x: dp(16.0),
        y: h - dp(88.0),
        w: rail_w - dp(32.0),
        h: dp(32.0),
    };
    ui.draw_button(
        guide_r,
        "查看使用引导",
        BtnStyle::Ghost,
        WidgetId::OpenOnboarding,
        st.hover_id,
        false,
    );
    let reset_r = ScreenRect {
        x: dp(16.0),
        y: h - dp(48.0),
        w: rail_w - dp(32.0),
        h: dp(34.0),
    };
    ui.draw_button(
        reset_r,
        "恢复全部默认设置",
        BtnStyle::DangerGhost,
        WidgetId::ResetAll,
        st.hover_id,
        false,
    );

    // 6. Floating Antigravity-Style Theme Preset Dropdown Overlay (rendered ABOVE header/body/footer!)
    let mut overlay_clip: Option<ScreenRect> = None;
    if st.preset_dropdown_open {
        if let Some(anchor) = preset_anchor {
            let matching: Vec<(usize, &ThemePreset)> = THEME_PRESETS
                .iter()
                .enumerate()
                .filter(|(_, p)| p.dark == st.cfg.general.dark_theme)
                .collect();
            let row_h = dp(29.0);
            let pad = dp(6.0);
            let menu_w = dp(228.0).max(anchor.w);
            let menu_h = pad * 2 + matching.len() as i32 * row_h;
            let mx = (anchor.right() - menu_w).max(body_x + dp(12.0)).min((w - menu_w - dp(12.0)).max(dp(12.0)));
            let my = if anchor.bottom() + dp(5.0) + menu_h <= h - dp(10.0) {
                anchor.bottom() + dp(5.0)
            } else {
                (h - menu_h - dp(12.0)).max(dp(12.0))
            };
            let menu_r = ScreenRect { x: mx, y: my, w: menu_w, h: menu_h };
            overlay_clip = Some(menu_r);

            // Deep floating shadow + crisp elevated menu panel
            ui.fill_rect(
                ScreenRect { x: mx - dp(4.0), y: my + dp(6.0), w: menu_w + dp(8.0), h: menu_h + dp(8.0) },
                [0, 0, 0, if theme.dark { 95 } else { 32 }],
                14.0,
            );
            ui.fill_rect(
                ScreenRect { x: mx - dp(1.0), y: my + dp(2.0), w: menu_w + dp(2.0), h: menu_h + dp(3.0) },
                [0, 0, 0, if theme.dark { 75 } else { 22 }],
                12.0,
            );
            let menu_bg = if theme.dark { [22, 24, 30, 255] } else { [255, 255, 255, 255] };
            ui.fill_rect(menu_r, menu_bg, 12.0);
            ui.stroke_rect(menu_r, theme.card_border, 12.0, 1.0);

            let cur_p = active_preset(&st.cfg.general);
            for (i, &(pidx, preset)) in matching.iter().enumerate() {
                let ir = ScreenRect {
                    x: mx + pad,
                    y: my + pad + i as i32 * row_h,
                    w: menu_w - pad * 2,
                    h: row_h - dp(2.0),
                };
                let wid = WidgetId::SelectThemePreset(pidx);
                let is_cur = preset.id == cur_p.id;
                let hov = st.hover_id == Some(wid);
                if hov {
                    ui.fill_rect(ir, theme.hover_bg, 8.0);
                } else if is_cur {
                    ui.fill_rect(ir, theme.accent_soft, 8.0);
                }
                // Mini theme swatch dot on left
                let dot_x = (ir.x + dp(14.0)) as f32;
                let dot_y = (ir.y + ir.h / 2) as f32;
                let dr1 = ui.dpf(5.5);
                let doff = ui.dpf(5.0);
                let dr2 = ui.dpf(4.2);
                fill_circle(&mut ui.pm, dot_x, dot_y, dr1, [preset.canvas[0], preset.canvas[1], preset.canvas[2], 255]);
                fill_circle(&mut ui.pm, dot_x + doff, dot_y, dr2, [preset.accent[0], preset.accent[1], preset.accent[2], 255]);

                ui.text(
                    ScreenRect {
                        x: ir.x + dp(28.0),
                        y: ir.y,
                        w: ir.w - dp(54.0),
                        h: ir.h,
                    },
                    preset.label,
                    if is_cur { theme.text_primary } else { theme.text_secondary },
                    if is_cur { FontKind::Medium14 } else { FontKind::Regular14 },
                    TextAlign::Left,
                    false,
                );
                if is_cur {
                    let ckx = (ir.right() - dp(22.0)) as f32;
                    let cky = (ir.y + ir.h / 2) as f32;
                    let sc = ui.scale * 0.9;
                    draw_checkmark(&mut ui.pm, ckx, cky, sc, theme.accent);
                }
                // Push hit AFTER all underlying widgets so dropdown wins hit_test (rev search)!
                ui.hit(ir, wid, false, false);
            }
        }
    } else if st.ai_vendor_dropdown_open {
        // 6b. Floating dsh-style AI Provider Catalog Dropdown Overlay
        if let Some(anchor) = ai_vendor_anchor {
            let row_h = dp(30.0);
            let pad = dp(6.0);
            let menu_w = dp(356.0).max(anchor.w);
            let menu_h = pad * 2 + AI_VENDOR_CATALOG.len() as i32 * row_h;
            let mx = anchor
                .x
                .max(body_x + dp(12.0))
                .min((w - menu_w - dp(12.0)).max(dp(12.0)));
            let my = if anchor.bottom() + dp(5.0) + menu_h <= body_bot - dp(8.0) {
                anchor.bottom() + dp(5.0)
            } else {
                (body_bot - menu_h - dp(8.0)).max(body_top + dp(8.0))
            };
            let menu_r = ScreenRect { x: mx, y: my, w: menu_w, h: menu_h };
            overlay_clip = Some(menu_r);

            ui.fill_rect(
                ScreenRect { x: mx - dp(4.0), y: my + dp(6.0), w: menu_w + dp(8.0), h: menu_h + dp(8.0) },
                [0, 0, 0, if theme.dark { 95 } else { 32 }],
                14.0,
            );
            ui.fill_rect(
                ScreenRect { x: mx - dp(1.0), y: my + dp(2.0), w: menu_w + dp(2.0), h: menu_h + dp(3.0) },
                [0, 0, 0, if theme.dark { 75 } else { 22 }],
                12.0,
            );
            let menu_bg = if theme.dark { [22, 24, 30, 255] } else { [255, 255, 255, 255] };
            ui.fill_rect(menu_r, menu_bg, 12.0);
            ui.stroke_rect(menu_r, theme.card_border, 12.0, 1.0);

            for (vidx, v) in AI_VENDOR_CATALOG.iter().enumerate() {
                let ir = ScreenRect {
                    x: mx + pad,
                    y: my + pad + vidx as i32 * row_h,
                    w: menu_w - pad * 2,
                    h: row_h - dp(2.0),
                };
                let wid = WidgetId::SelectAiVendor(vidx);
                let is_cur = st.ai_vendor_idx == vidx;
                let hov = st.hover_id == Some(wid);
                if hov {
                    ui.fill_rect(ir, theme.hover_bg, 8.0);
                } else if is_cur {
                    ui.fill_rect(ir, theme.accent_soft, 8.0);
                }
                let dx = (ir.x + dp(14.0)) as f32;
                let dy = (ir.y + ir.h / 2) as f32;
                let dr = ui.dpf(4.6);
                fill_circle(&mut ui.pm, dx, dy, dr, [v.dot_rgb[0], v.dot_rgb[1], v.dot_rgb[2], 255]);
                ui.text(
                    ScreenRect { x: ir.x + dp(26.0), y: ir.y, w: dp(166.0), h: ir.h },
                    v.label,
                    if is_cur { theme.text_primary } else { theme.text_secondary },
                    if is_cur { FontKind::Medium14 } else { FontKind::Regular14 },
                    TextAlign::Left,
                    false,
                );
                ui.text(
                    ScreenRect { x: ir.x + dp(192.0), y: ir.y, w: (ir.w - dp(220.0)).max(dp(30.0)), h: ir.h },
                    v.tag,
                    theme.text_muted,
                    FontKind::Small12,
                    TextAlign::Left,
                    false,
                );
                if is_cur {
                    let ckx = (ir.right() - dp(20.0)) as f32;
                    let cky = (ir.y + ir.h / 2) as f32;
                    let sc = ui.scale * 0.9;
                    draw_checkmark(&mut ui.pm, ckx, cky, sc, theme.accent);
                }
                ui.hit(ir, wid, false, false);
            }
        }
    }

    let mut bgra = composite_pixmap_with_gdi_text(&ui.pm, &ui.texts, fonts, body_x, body_top, w, body_bot, overlay_clip);

    // 7. First-Launch Interactive Onboarding Guide Modal Overlay (clean layered compositing, zero bleed!)
    if st.show_onboarding {
        let modal_hits = render_onboarding_modal_onto_bgra(&mut bgra, st, theme, fonts, w, h);
        return (bgra, modal_hits, max_scroll);
    }

    (bgra, ui.hits, max_scroll)
}


fn render_workspace_body(
    ui: &mut UiBuilder,
    st: &SettingsState,
    x0: i32,
    y0: i32,
    cw: i32,
) -> (i32, Option<ScreenRect>, Option<ScreenRect>) {
    let mut y = y0;
    let mut preset_anchor: Option<ScreenRect> = None;
    let mut ai_vendor_anchor: Option<ScreenRect> = None;
    let t = ui.theme;
    let gap = ui.dp(16.0);
    let pad = ui.dp(20.0);

    match st.active_tab {
        NavTab::Studio => {
            // 1. Studio Hero Banner Card (unique RustShot visual identity!)
            let hero_h = ui.dp(134.0);
            let hero_r = ScreenRect { x: x0, y, w: cw, h: hero_h };
            ui.card(hero_r);
            // Subtle warm ambient accent strip on left of hero card
            ui.fill_rect(
                ScreenRect { x: x0 + ui.dp(1.0), y: y + ui.dp(18.0), w: ui.dp(4.0), h: hero_h - ui.dp(36.0) },
                t.accent,
                2.0,
            );
            // Subtle decorative viewfinder crosshair watermark in hero background
            let gx = x0 + cw - ui.dp(230.0);
            let gy = y + ui.dp(10.0);
            let gw = ui.dp(210.0);
            let gh = hero_h - ui.dp(20.0);
            draw_subtle_grid_accent(&mut ui.pm, gx, gy, gw, gh, t.accent);

            ui.text(
                ScreenRect { x: x0 + pad + ui.dp(6.0), y: y + ui.dp(20.0), w: cw - ui.dp(250.0), h: ui.dp(32.0) },
                "随时捕获，零延迟响应",
                t.text_primary,
                FontKind::Hero26,
                TextAlign::Left,
                true,
            );
            ui.text(
                ScreenRect { x: x0 + pad + ui.dp(6.0), y: y + ui.dp(58.0), w: cw - ui.dp(250.0), h: ui.dp(22.0) },
                "纯 Rust 原生 Win32 引擎 · UIA 元素级框选 · 深色 ZNCC 长截屏 · 离线 OCR · 零付费墙",
                t.text_secondary,
                FontKind::Regular14,
                TextAlign::Left,
                true,
            );

            // Live status pill inside hero
            let st_pill = ScreenRect { x: x0 + pad + ui.dp(6.0), y: y + ui.dp(90.0), w: ui.dp(218.0), h: ui.dp(26.0) };
            ui.fill_rect(st_pill, t.emerald_soft, 13.0);
            let sdx = (st_pill.x + ui.dp(14.0)) as f32;
            let sdy = (st_pill.y + st_pill.h / 2) as f32;
            let sdr = ui.dpf(4.0);
            fill_circle(&mut ui.pm, sdx, sdy, sdr, t.emerald);
            ui.text(
                ScreenRect { x: st_pill.x + ui.dp(24.0), y: st_pill.y, w: st_pill.w - ui.dp(30.0), h: st_pill.h },
                "全局 6 组热键监听中",
                t.text_emerald,
                FontKind::Small12,
                TextAlign::Left,
                true,
            );

            // Hero Primary CTA
            let cta_w = ui.dp(178.0);
            let cta_h = ui.dp(46.0);
            let cta_r = ScreenRect {
                x: x0 + cw - cta_w - pad,
                y: y + (hero_h - cta_h) / 2,
                w: cta_w,
                h: cta_h,
            };
            ui.draw_button(
                cta_r,
                &format!("开始截屏  {}", st.cfg.hotkeys.capture),
                BtnStyle::Primary,
                WidgetId::QuickAction(ACTION_CAPTURE),
                st.hover_id,
                true,
            );
            y += hero_h + ui.dp(22.0);

            // 2. 2x3 Visual Tool Cards Grid (responds cleanly to width!)
            ui.text(
                ScreenRect { x: x0, y, w: cw, h: ui.dp(24.0) },
                "核心工具箱（点击卡片立即启动）",
                t.text_primary,
                FontKind::CardTitle16,
                TextAlign::Left,
                true,
            );
            y += ui.dp(34.0);

            let tools: &[(&str, &str, &str, usize, [u8; 4], NavTab)] = &[
                ("区域截图与标注", "智能 UIA 控件捕捉、画布直接打字与离线擦除", &st.cfg.hotkeys.capture, ACTION_CAPTURE, [249, 115, 22, 255], NavTab::Optics),
                ("滚动长截屏", "手动滚轮自由范围，ZNCC 防鬼影与顶底栏去重", &st.cfg.hotkeys.quick_scroll, ACTION_QUICK_SCROLL, [6, 182, 212, 255], NavTab::ScrollGif),
                ("剪贴板贴图", "无边框置顶参考图，支持滚轮缩放与透明调节", &st.cfg.hotkeys.pin_clipboard, ACTION_PIN_CLIP, [168, 85, 247, 255], NavTab::AnnotatePin),
                ("本地离线 OCR", "调用 Windows 原生识别引擎，断网也能秒提文字", &st.cfg.hotkeys.quick_ocr, ACTION_QUICK_OCR, [16, 185, 129, 255], NavTab::OcrAi),
                ("区域录屏转 GIF", "点击波纹特效 + 轻量 GIF89a 实时编码输出", &st.cfg.hotkeys.quick_gif, ACTION_QUICK_GIF, [244, 63, 94, 255], NavTab::ScrollGif),
                ("二维码离线解码", "框选屏幕任意二维码直接本地解析并复制链接", &st.cfg.hotkeys.quick_qr, ACTION_QUICK_QR, [234, 179, 8, 255], NavTab::Keybinds),
            ];

            let cols = if cw >= ui.dp(680.0) { 3 } else { 2 };
            let card_w = (cw - gap * (cols - 1)) / cols;
            let card_h = ui.dp(118.0);
            for (i, &(title, desc, hk, act, col, icon_tab)) in tools.iter().enumerate() {
                let r_idx = (i as i32) / cols;
                let c_idx = (i as i32) % cols;
                let cx = x0 + c_idx * (card_w + gap);
                let cy = y + r_idx * (card_h + gap);
                let cr = ScreenRect { x: cx, y: cy, w: card_w, h: card_h };
                let id = WidgetId::QuickAction(act);
                let hov = st.hover_id == Some(id);
                ui.fill_rect(cr, if hov { t.card_alt_bg } else { t.card_bg }, 12.0);
                ui.stroke_rect(cr, if hov { col } else { t.card_border }, 12.0, if hov { 1.5 } else { 1.0 });

                // Colored translucent icon badge
                let icon_bg = [col[0], col[1], col[2], if t.dark { 42 } else { 28 }];
                let ib = ScreenRect { x: cx + ui.dp(16.0), y: cy + ui.dp(16.0), w: ui.dp(36.0), h: ui.dp(36.0) };
                ui.fill_rect(ib, icon_bg, 9.0);
                let ix = ib.x as f32 + ui.dpf(9.0);
                let iy = ib.y as f32 + ui.dpf(9.0);
                let isz = ui.dpf(18.0);
                draw_nav_icon(&mut ui.pm, icon_tab, ix, iy, isz, col);

                // Top-right hotkey chip
                let kw = ui.dp((hk.len() as f32 * 8.5 + 18.0).clamp(44.0, 128.0));
                let kr = ScreenRect { x: cx + card_w - kw - ui.dp(14.0), y: cy + ui.dp(20.0), w: kw, h: ui.dp(24.0) };
                ui.draw_keycap(kr, hk, false);

                ui.text(
                    ScreenRect { x: cx + ui.dp(16.0), y: cy + ui.dp(62.0), w: card_w - ui.dp(32.0), h: ui.dp(22.0) },
                    title,
                    t.text_primary,
                    FontKind::CardTitle16,
                    TextAlign::Left,
                    true,
                );
                ui.text(
                    ScreenRect { x: cx + ui.dp(16.0), y: cy + ui.dp(86.0), w: card_w - ui.dp(32.0), h: ui.dp(20.0) },
                    desc,
                    t.text_muted,
                    FontKind::Small12,
                    TextAlign::Left,
                    true,
                );
                ui.hit(cr, id, false, true);
            }
            let rows = ((tools.len() as i32) + cols - 1) / cols;
            y += rows * (card_h + gap) + ui.dp(8.0);

            // 3. System, Startup & Privilege Card
            let elevated = is_process_elevated();
            let sys_h = ui.dp(310.0);
            ui.card(ScreenRect { x: x0, y, w: cw, h: sys_h });
            ui.text(
                ScreenRect { x: x0 + pad, y: y + ui.dp(16.0), w: cw - pad * 2, h: ui.dp(24.0) },
                "启动、托盘与系统权限",
                t.text_primary,
                FontKind::CardTitle16,
                TextAlign::Left,
                true,
            );
            let mut iy = y + ui.dp(48.0);
            iy = ui.draw_toggle_row(
                x0 + pad,
                iy,
                cw - pad * 2,
                "随 Windows 开机静默启动",
                "登录系统后自动驻留托盘，无需手动启动即可随时按热键截屏",
                st.cfg.general.auto_start,
                WidgetId::ToggleAutoStart,
                st.hover_id,
            );
            iy = ui.draw_toggle_row(
                x0 + pad,
                iy,
                cw - pad * 2,
                "手动启动时自动打开工作台",
                "双击 RustShot.exe 时弹出此主界面；关闭后仍常驻系统托盘",
                st.cfg.general.open_settings_on_launch,
                WidgetId::ToggleOpenOnLaunch,
                st.hover_id,
            );
            iy = ui.draw_toggle_row(
                x0 + pad,
                iy,
                cw - pad * 2,
                "操作完成右下角托盘提示",
                "截图复制、长截图拼接、GIF 导出完成后给出轻量化状态通知",
                st.cfg.general.show_tray_balloon,
                WidgetId::ToggleTrayBalloon,
                st.hover_id,
            );
            ui.hline(x0 + pad, x0 + cw - pad, iy + ui.dp(4.0), t.divider);
            let priv_y = iy + ui.dp(14.0);
            ui.text(
                ScreenRect { x: x0 + pad, y: priv_y, w: cw - ui.dp(210.0), h: ui.dp(22.0) },
                if elevated { "管理员权限运行中（可捕获任务管理器等提权窗口）" } else { "以管理员身份运行（可选）" },
                t.text_primary,
                FontKind::Medium14,
                TextAlign::Left,
                true,
            );
            ui.text(
                ScreenRect { x: x0 + pad, y: priv_y + ui.dp(22.0), w: cw - ui.dp(210.0), h: ui.dp(18.0) },
                "当焦点位于管理员终端、任务管理器等高权限窗口时，提权运行可保证全局热键正常触发",
                t.text_muted,
                FontKind::Small12,
                TextAlign::Left,
                true,
            );
            let btn_r = ScreenRect {
                x: x0 + cw - pad - ui.dp(146.0),
                y: priv_y + ui.dp(5.0),
                w: ui.dp(146.0),
                h: ui.dp(32.0),
            };
            if elevated {
                ui.fill_rect(btn_r, t.emerald_soft, 8.0);
                ui.text(btn_r, "● 已获管理员权限", t.text_emerald, FontKind::Small12, TextAlign::Center, true);
            } else {
                ui.draw_button(btn_r, "以管理员身份重启", BtnStyle::SoftAccent, WidgetId::RelaunchAsAdmin, st.hover_id, true);
            }
            y += sys_h + ui.dp(16.0);
        }

        NavTab::History => {
            // Top Action Strip for History Archive
            let bar_h = ui.dp(56.0);
            ui.card(ScreenRect { x: x0, y, w: cw, h: bar_h });
            ui.text(
                ScreenRect { x: x0 + pad, y, w: cw - ui.dp(420.0), h: bar_h },
                format!(
                    "已本地归档 {} 张截图（最多保留最近 40 张，存放于 {}）",
                    st.history_items.len(),
                    history::history_dir().to_string_lossy()
                ),
                t.text_secondary,
                FontKind::Regular14,
                TextAlign::Left,
                true,
            );
            let bh = ui.dp(32.0);
            let by = y + (bar_h - bh) / 2;
            let mut rx = x0 + cw - pad;
            let w_clr = ui.dp(84.0);
            rx -= w_clr;
            ui.draw_button(ScreenRect { x: rx, y: by, w: w_clr, h: bh }, "清空历史", BtnStyle::DangerGhost, WidgetId::HistoryClear, st.hover_id, true);
            rx -= ui.dp(8.0);
            let w_gh = ui.dp(108.0);
            rx -= w_gh;
            ui.draw_button(ScreenRect { x: rx, y: by, w: w_gh, h: bh }, "恢复穿透贴图", BtnStyle::Ghost, WidgetId::RestoreGhostPins, st.hover_id, true);
            rx -= ui.dp(8.0);
            let w_dir = ui.dp(88.0);
            rx -= w_dir;
            ui.draw_button(ScreenRect { x: rx, y: by, w: w_dir, h: bh }, "打开目录", BtnStyle::Ghost, WidgetId::HistoryOpenDir, st.hover_id, true);
            rx -= ui.dp(8.0);
            let w_ref = ui.dp(68.0);
            rx -= w_ref;
            ui.draw_button(ScreenRect { x: rx, y: by, w: w_ref, h: bh }, "刷新", BtnStyle::SoftAccent, WidgetId::HistoryRefresh, st.hover_id, true);
            y += bar_h + ui.dp(18.0);

            if st.history_items.is_empty() {
                let empty_h = ui.dp(180.0);
                ui.card(ScreenRect { x: x0, y, w: cw, h: empty_h });
                ui.text(
                    ScreenRect { x: x0, y: y + ui.dp(56.0), w: cw, h: ui.dp(28.0) },
                    "暂无截屏历史记录",
                    t.text_primary,
                    FontKind::CardTitle16,
                    TextAlign::Center,
                    true,
                );
                ui.text(
                    ScreenRect { x: x0, y: y + ui.dp(92.0), w: cw, h: ui.dp(24.0) },
                    "按 F1 截屏、复制、贴图、长截屏或美化导出后，会自动在这里生成缩略图卡片",
                    t.text_muted,
                    FontKind::Regular14,
                    TextAlign::Center,
                    true,
                );
                y += empty_h + ui.dp(16.0);
            } else {
                let cols = if cw >= ui.dp(740.0) { 3 } else { 2 };
                let card_w = (cw - gap * (cols - 1)) / cols;
                let thumb_h = ui.dp(146.0);
                let card_h = thumb_h + ui.dp(92.0);

                for (idx, (entry, thumb_opt)) in st.history_items.iter().enumerate() {
                    let r_i = (idx as i32) / cols;
                    let c_i = (idx as i32) % cols;
                    let cx = x0 + c_i * (card_w + gap);
                    let cy = y + r_i * (card_h + gap);
                    if cy + card_h < ui.body_top || cy > ui.body_bot {
                        continue;
                    }
                    ui.card(ScreenRect { x: cx, y: cy, w: card_w, h: card_h });

                    // Refined recessed thumbnail stage with hairline frame + floating category badge
                    let well = ScreenRect {
                        x: cx + ui.dp(10.0),
                        y: cy + ui.dp(10.0),
                        w: card_w - ui.dp(20.0),
                        h: thumb_h - ui.dp(10.0),
                    };
                    ui.fill_rect(well, t.input_bg, 9.0);
                    if let Some(th) = thumb_opt {
                        blit_rgba_thumb_into_pixmap(&mut ui.pm, th, well);
                    }
                    ui.stroke_rect(well, t.divider, 9.0, 1.0);

                    // Top-left floating frosted tag pill inside thumbnail stage
                    let tag_w = ui.dp((entry.tag.chars().count() as f32 * 13.5 + 18.0).clamp(44.0, 88.0));
                    let tag_r = ScreenRect {
                        x: well.x + ui.dp(8.0),
                        y: well.y + ui.dp(8.0),
                        w: tag_w,
                        h: ui.dp(22.0),
                    };
                    ui.fill_rect(tag_r, [15, 20, 30, 195], 6.0);
                    ui.text(tag_r, &entry.tag, rgb(248, 250, 252), FontKind::Small12, TextAlign::Center, true);

                    // Crisp high-contrast timestamp & dimensions row
                    let meta_y = cy + thumb_h + ui.dp(8.0);
                    ui.text(
                        ScreenRect { x: cx + ui.dp(12.0), y: meta_y, w: card_w - ui.dp(24.0), h: ui.dp(20.0) },
                        format!("{}  ·  {} × {} px", entry.timestamp, entry.width, entry.height),
                        t.text_secondary,
                        FontKind::Small12,
                        TextAlign::Left,
                        true,
                    );

                    // 3 crisp pill action buttons (`复制` `贴图` `美化`) + vector Trash-Can delete icon button!
                    let by = cy + thumb_h + ui.dp(36.0);
                    let bh = ui.dp(32.0);
                    let bgap = ui.dp(6.0);
                    let inner_bw = card_w - ui.dp(24.0);
                    let del_w = ui.dp(34.0);
                    let act_w = (inner_bw - del_w - bgap * 3) / 3;
                    let bx0 = cx + ui.dp(12.0);
                    ui.draw_button(ScreenRect { x: bx0, y: by, w: act_w, h: bh }, "复制", BtnStyle::Primary, WidgetId::HistoryCopy(idx), st.hover_id, true);
                    ui.draw_button(ScreenRect { x: bx0 + act_w + bgap, y: by, w: act_w, h: bh }, "贴图", BtnStyle::Ghost, WidgetId::HistoryPin(idx), st.hover_id, true);
                    ui.draw_button(ScreenRect { x: bx0 + (act_w + bgap) * 2, y: by, w: act_w, h: bh }, "美化", BtnStyle::SoftAccent, WidgetId::HistoryBeautify(idx), st.hover_id, true);

                    // Crisp vector Trash-Can delete button (hover turns danger red; click asks confirmation!)
                    let del_r = ScreenRect { x: bx0 + (act_w + bgap) * 3, y: by, w: del_w, h: bh };
                    let del_id = WidgetId::HistoryDelete(idx);
                    let del_hov = st.hover_id == Some(del_id);
                    ui.fill_rect(del_r, if del_hov { t.danger } else { t.card_alt_bg }, 8.0);
                    ui.stroke_rect(del_r, if del_hov { t.danger } else { t.card_border }, 8.0, 1.0);
                    let trash_col = if del_hov {
                        [255, 255, 255, 255]
                    } else if t.dark {
                        [180, 188, 204, 255]
                    } else {
                        [90, 96, 110, 255]
                    };
                    let tcx = del_r.x as f32 + del_r.w as f32 * 0.5;
                    let tcy = del_r.y as f32 + del_r.h as f32 * 0.5;
                    let tsc = ui.scale;
                    draw_trash_icon(&mut ui.pm, tcx, tcy, tsc, trash_col);
                    ui.hit(del_r, del_id, false, true);
                }

                let rows = ((st.history_items.len() as i32) + cols - 1) / cols;
                y += rows * (card_h + gap) + ui.dp(12.0);
            }
        }

        NavTab::Optics => {
            // 0. ANTIGRAVITY-INSPIRED APPEARANCE & THEME PRESETS SECTION!
            ui.text(
                ScreenRect { x: x0, y, w: cw, h: ui.dp(24.0) },
                "外观",
                t.text_primary,
                FontKind::CardTitle16,
                TextAlign::Left,
                true,
            );
            y += ui.dp(32.0);

            let row_h = ui.dp(56.0);
            let app_card_h = row_h * 3;
            ui.card(ScreenRect { x: x0, y, w: cw, h: app_card_h });

            // Row 1: 主题 (明室 / 暗房)
            ui.text(
                ScreenRect { x: x0 + pad, y, w: cw - ui.dp(260.0), h: row_h },
                "主题模式",
                t.text_primary,
                FontKind::Medium14,
                TextAlign::Left,
                true,
            );
            ui.draw_segmented(
                x0 + cw - pad - ui.dp(198.0),
                y + (row_h - ui.dp(36.0)) / 2,
                &[
                    ("明室浅色", WidgetId::SetTheme(false), !st.cfg.general.dark_theme),
                    ("暗房深色", WidgetId::SetTheme(true), st.cfg.general.dark_theme),
                ],
                96.0,
                st.hover_id,
                true,
            );
            ui.hline(x0 + pad, x0 + cw - pad, y + row_h, t.divider);

            // Row 2: 对比度 (默认 / 增强)
            let r2y = y + row_h;
            ui.text(
                ScreenRect { x: x0 + pad, y: r2y + ui.dp(8.0), w: cw - ui.dp(260.0), h: ui.dp(22.0) },
                "对比度",
                t.text_primary,
                FontKind::Medium14,
                TextAlign::Left,
                true,
            );
            ui.text(
                ScreenRect { x: x0 + pad, y: r2y + ui.dp(30.0), w: cw - ui.dp(260.0), h: ui.dp(18.0) },
                "增强模式下加深提示文字与卡片边框，浅色主题更清晰锐利",
                t.text_muted,
                FontKind::Small12,
                TextAlign::Left,
                true,
            );
            ui.draw_segmented(
                x0 + cw - pad - ui.dp(170.0),
                r2y + (row_h - ui.dp(36.0)) / 2,
                &[
                    ("默认", WidgetId::SetHighContrast(false), !st.cfg.general.high_contrast),
                    ("增强", WidgetId::SetHighContrast(true), st.cfg.general.high_contrast),
                ],
                82.0,
                st.hover_id,
                true,
            );
            ui.hline(x0 + pad, x0 + cw - pad, r2y + row_h, t.divider);

            // Row 3: 界面字号 (13px / 14px / 15px / 16px)
            let r3y = r2y + row_h;
            let cur_fsz = st.cfg.general.ui_font_size.clamp(13, 16);
            ui.text(
                ScreenRect { x: x0 + pad, y: r3y, w: cw - ui.dp(300.0), h: row_h },
                "字体大小",
                t.text_primary,
                FontKind::Medium14,
                TextAlign::Left,
                true,
            );
            ui.draw_segmented(
                x0 + cw - pad - ui.dp(246.0),
                r3y + (row_h - ui.dp(36.0)) / 2,
                &[
                    ("13px", WidgetId::SetUiFontSize(13), cur_fsz == 13),
                    ("14px", WidgetId::SetUiFontSize(14), cur_fsz == 14),
                    ("15px", WidgetId::SetUiFontSize(15), cur_fsz == 15),
                    ("16px", WidgetId::SetUiFontSize(16), cur_fsz == 16),
                ],
                60.0,
                st.hover_id,
                true,
            );
            y += app_card_h + ui.dp(22.0);

            // Antigravity-style Theme Presets & Live Hex Swatch Card
            ui.text(
                ScreenRect { x: x0, y, w: cw, h: ui.dp(24.0) },
                if st.cfg.general.dark_theme { "深色主题" } else { "浅色主题" },
                t.text_primary,
                FontKind::CardTitle16,
                TextAlign::Left,
                true,
            );
            y += ui.dp(32.0);

            let prow_h = ui.dp(50.0);
            let theme_card_h = prow_h * 4;
            ui.card(ScreenRect { x: x0, y, w: cw, h: theme_card_h });

            // Row 1: 预设 dropdown pill
            ui.text(
                ScreenRect { x: x0 + pad, y, w: ui.dp(180.0), h: prow_h },
                "预设",
                t.text_primary,
                FontKind::Medium14,
                TextAlign::Left,
                true,
            );
            let pill_w = ui.dp(228.0);
            let pill_h = ui.dp(34.0);
            let pill_r = ScreenRect {
                x: x0 + cw - pad - pill_w,
                y: y + (prow_h - pill_h) / 2,
                w: pill_w,
                h: pill_h,
            };
            preset_anchor = Some(pill_r);
            let p_hov = st.hover_id == Some(WidgetId::TogglePresetDropdown);
            ui.fill_rect(pill_r, if p_hov || st.preset_dropdown_open { t.hover_bg } else { t.card_alt_bg }, 17.0);
            ui.stroke_rect(pill_r, if st.preset_dropdown_open { t.accent } else { t.card_border }, 17.0, 1.0);
            ui.text(
                ScreenRect { x: pill_r.x + ui.dp(14.0), y: pill_r.y, w: pill_r.w - ui.dp(38.0), h: pill_r.h },
                t.preset_label,
                t.text_primary,
                FontKind::Medium14,
                TextAlign::Left,
                true,
            );
            // Right chevron inside preset pill
            let ch_x = (pill_r.right() - ui.dp(16.0)) as f32;
            let ch_y = (pill_r.y + pill_r.h / 2) as f32;
            let ch_s = ui.scale;
            let ch_col = if t.dark { [196, 204, 218, 255] } else { [72, 78, 92, 255] };
            draw_dropdown_chevron(&mut ui.pm, ch_x, ch_y, ch_s, st.preset_dropdown_open, ch_col);
            ui.hit(pill_r, WidgetId::TogglePresetDropdown, false, true);

            // Rows 2-4: Live 背景 / 前景 / 强调色 Hex Chips
            let swatches: &[(&str, [u8; 3])] = &[
                ("背景", t.bg_rgb),
                ("前景", t.fg_rgb),
                ("强调色", t.accent_rgb),
            ];
            for (i, &(label, col)) in swatches.iter().enumerate() {
                let ry = y + (i as i32 + 1) * prow_h;
                ui.hline(x0 + pad, x0 + cw - pad, ry, t.divider);
                ui.text(
                    ScreenRect { x: x0 + pad, y: ry, w: ui.dp(180.0), h: prow_h },
                    label,
                    t.text_primary,
                    FontKind::Medium14,
                    TextAlign::Left,
                    true,
                );
                let chip_w = ui.dp(136.0);
                let chip_h = ui.dp(32.0);
                let chip_r = ScreenRect {
                    x: x0 + cw - pad - chip_w,
                    y: ry + (prow_h - chip_h) / 2,
                    w: chip_w,
                    h: chip_h,
                };
                ui.fill_rect(chip_r, t.card_alt_bg, 16.0);
                ui.stroke_rect(chip_r, t.card_border, 16.0, 1.0);
                let sw_r = ScreenRect {
                    x: chip_r.x + ui.dp(8.0),
                    y: chip_r.y + ui.dp(6.0),
                    w: ui.dp(20.0),
                    h: ui.dp(20.0),
                };
                ui.fill_rect(sw_r, [col[0], col[1], col[2], 255], 5.0);
                ui.stroke_rect(sw_r, t.card_border, 5.0, 1.0);
                ui.text(
                    ScreenRect { x: chip_r.x + ui.dp(36.0), y: chip_r.y, w: chip_r.w - ui.dp(44.0), h: chip_r.h },
                    format!("# {}", hex_str(col)),
                    t.text_primary,
                    FontKind::Mono13,
                    TextAlign::Left,
                    true,
                );
            }
            y += theme_card_h + ui.dp(20.0);

            // 1. LIVE INTERACTIVE CAPTURE OPTICS PREVIEW CARD!
            let prev_h = ui.dp(186.0);
            let prev_r = ScreenRect { x: x0, y, w: cw, h: prev_h };
            ui.card(prev_r);
            ui.text(
                ScreenRect { x: x0 + pad, y: y + ui.dp(14.0), w: cw - pad * 2, h: ui.dp(22.0) },
                "实时截屏取景预览（调整下方配色或遮罩浓度时实时联动）",
                t.text_secondary,
                FontKind::Medium14,
                TextAlign::Left,
                true,
            );

            // Miniature simulated desktop + dimmed mask + selected bright window + live border color!
            let stage_r = ScreenRect {
                x: x0 + pad,
                y: y + ui.dp(44.0),
                w: cw - pad * 2,
                h: prev_h - ui.dp(60.0),
            };
            ui.fill_rect(stage_r, [38, 46, 66, 255], 10.0);
            // Decorative mock content lines inside stage
            for row in 0..4 {
                let ly = stage_r.y + ui.dp(18.0 + row as f32 * 24.0);
                let lw = stage_r.w - ui.dp(80.0 + (row % 2) as f32 * 70.0);
                ui.fill_rect(
                    ScreenRect { x: stage_r.x + ui.dp(28.0), y: ly, w: lw.max(ui.dp(60.0)), h: ui.dp(10.0) },
                    [84, 98, 128, 160],
                    4.0,
                );
            }
            // Dimmed overlay outside selection using user's actual `mask_opacity`!
            let mask_alpha = ((st.cfg.appearance.mask_opacity as f32 / 100.0) * 235.0) as u8;
            ui.fill_rect(stage_r, [8, 10, 16, mask_alpha], 10.0);

            // Bright crisp selected cutout in center
            let sel_w = (stage_r.w / 2).clamp(ui.dp(210.0), ui.dp(380.0));
            let sel_h = stage_r.h - ui.dp(34.0);
            let sel_r = ScreenRect {
                x: stage_r.x + (stage_r.w - sel_w) / 2,
                y: stage_r.y + ui.dp(18.0),
                w: sel_w,
                h: sel_h,
            };
            ui.fill_rect(sel_r, [52, 64, 92, 255], 4.0);
            for row in 0..3 {
                let ly = sel_r.y + ui.dp(18.0 + row as f32 * 22.0);
                ui.fill_rect(
                    ScreenRect { x: sel_r.x + ui.dp(18.0), y: ly, w: sel_w - ui.dp(50.0 + row as f32 * 26.0), h: ui.dp(9.0) },
                    [203, 213, 225, 220],
                    4.0,
                );
            }
            let bc = parse_hex_rgb(&st.cfg.appearance.selection_border_color);
            let border_rgba = [bc[0], bc[1], bc[2], 255];
            ui.stroke_rect(sel_r, border_rgba, 4.0, 2.2);
            // Corner anchor dots
            let r_out = ui.dpf(4.5);
            let r_in = ui.dpf(2.2);
            for &(ax, ay) in &[
                (sel_r.x, sel_r.y),
                (sel_r.right(), sel_r.y),
                (sel_r.x, sel_r.bottom()),
                (sel_r.right(), sel_r.bottom()),
            ] {
                fill_circle(&mut ui.pm, ax as f32, ay as f32, r_out, border_rgba);
                fill_circle(&mut ui.pm, ax as f32, ay as f32, r_in, [255, 255, 255, 255]);
            }
            // Live size badge
            if st.cfg.appearance.show_size_badge {
                let br = ScreenRect { x: sel_r.x + ui.dp(8.0), y: sel_r.y - ui.dp(12.0), w: ui.dp(86.0), h: ui.dp(22.0) };
                ui.fill_rect(br, [15, 23, 42, 235], 6.0);
                ui.text(br, "480 × 260", rgb(248, 250, 252), FontKind::Mono13, TextAlign::Center, true);
            }
            // Live magnifier format preview pill
            let mag_txt = if st.cfg.appearance.magnifier_default_rgb {
                format!("RGB({},{},{})", bc[0], bc[1], bc[2])
            } else {
                st.cfg.appearance.selection_border_color.clone()
            };
            let mr = ScreenRect { x: sel_r.right() + ui.dp(14.0), y: sel_r.y + ui.dp(16.0), w: ui.dp(136.0), h: ui.dp(28.0) };
            if mr.right() < stage_r.right() - ui.dp(8.0) {
                ui.fill_rect(mr, [15, 23, 42, 235], 7.0);
                ui.stroke_rect(mr, border_rgba, 7.0, 1.0);
                ui.text(mr, mag_txt, rgb(241, 245, 249), FontKind::Mono13, TextAlign::Center, true);
            }
            y += prev_h + ui.dp(18.0);

            // 2. Optics Appearance Card
            let card1_h = ui.dp(256.0);
            ui.card(ScreenRect { x: x0, y, w: cw, h: card1_h });
            ui.text(
                ScreenRect { x: x0 + pad, y: y + ui.dp(16.0), w: cw - pad * 2, h: ui.dp(24.0) },
                "取景框配色与遮罩",
                t.text_primary,
                FontKind::CardTitle16,
                TextAlign::Left,
                true,
            );
            let mut iy = y + ui.dp(50.0);
            ui.text(
                ScreenRect { x: x0 + pad, y: iy, w: ui.dp(160.0), h: ui.dp(32.0) },
                "选区高亮主色",
                t.text_primary,
                FontKind::Medium14,
                TextAlign::Left,
                true,
            );
            for (i, &(hex, c)) in BORDER_PALETTE.iter().enumerate() {
                let sw = ScreenRect {
                    x: x0 + pad + ui.dp(170.0) + i as i32 * ui.dp(46.0),
                    y: iy + ui.dp(1.0),
                    w: ui.dp(30.0),
                    h: ui.dp(30.0),
                };
                let sel = st.cfg.appearance.selection_border_color.eq_ignore_ascii_case(hex);
                ui.fill_rect(sw, [c[0], c[1], c[2], 255], 15.0);
                if sel {
                    ui.stroke_rect(
                        ScreenRect {
                            x: sw.x - ui.dp(4.0),
                            y: sw.y - ui.dp(4.0),
                            w: sw.w + ui.dp(8.0),
                            h: sw.h + ui.dp(8.0),
                        },
                        [c[0], c[1], c[2], 255],
                        19.0,
                        2.0,
                    );
                    let ckx = sw.x as f32 + ui.dpf(9.0);
                    let cky = sw.y as f32 + ui.dpf(15.5);
                    let sc = ui.scale;
                    draw_checkmark(&mut ui.pm, ckx, cky, sc, [255, 255, 255, 255]);
                }
                ui.hit(sw, WidgetId::PickBorderColor(i), false, true);
            }
            iy += ui.dp(48.0);

            iy = ui.draw_slider_row(
                x0 + pad,
                iy,
                cw - pad * 2,
                "未选中区域遮罩暗化浓度",
                &format!("{}%", st.cfg.appearance.mask_opacity),
                (st.cfg.appearance.mask_opacity as f32 - 15.0) / 70.0,
                SliderKind::MaskOpacity,
                5,
                st.hover_id,
            );

            ui.text(
                ScreenRect { x: x0 + pad, y: iy + ui.dp(4.0), w: ui.dp(160.0), h: ui.dp(34.0) },
                "放大镜默认色制",
                t.text_primary,
                FontKind::Medium14,
                TextAlign::Left,
                true,
            );
            ui.draw_segmented(
                x0 + pad + ui.dp(170.0),
                iy + ui.dp(2.0),
                &[
                    ("HEX (#RRGGBB)", WidgetId::SetMagnifierRgb(false), !st.cfg.appearance.magnifier_default_rgb),
                    ("RGB (r, g, b)", WidgetId::SetMagnifierRgb(true), st.cfg.appearance.magnifier_default_rgb),
                ],
                138.0,
                st.hover_id,
                true,
            );
            y += card1_h + ui.dp(18.0);

            // 3. Smart Capture Card
            let card2_h = ui.dp(330.0);
            ui.card(ScreenRect { x: x0, y, w: cw, h: card2_h });
            ui.text(
                ScreenRect { x: x0 + pad, y: y + ui.dp(16.0), w: cw - pad * 2, h: ui.dp(24.0) },
                "智能识别与捕获行为",
                t.text_primary,
                FontKind::CardTitle16,
                TextAlign::Left,
                true,
            );
            let mut cy = y + ui.dp(48.0);
            cy = ui.draw_toggle_row(
                x0 + pad,
                cy,
                cw - pad * 2,
                "UIA 子控件级自动捕捉",
                "鼠标悬停即可精准吸附按钮、卡片、聊天气泡等小框，滚轮切换父子层级",
                st.cfg.capture.enable_uia_snap,
                WidgetId::ToggleUiaSnap,
                st.hover_id,
            );
            cy = ui.draw_toggle_row(
                x0 + pad,
                cy,
                cw - pad * 2,
                "显示选区像素尺寸角标",
                "在选区左上角实时悬浮显示「宽 × 高」像素胶囊",
                st.cfg.appearance.show_size_badge,
                WidgetId::ToggleSizeBadge,
                st.hover_id,
            );
            cy = ui.draw_toggle_row(
                x0 + pad,
                cy,
                cw - pad * 2,
                "截屏时显示左下角快捷键提示",
                "进入截屏界面时在屏幕左下角悬浮显示常用操作提示（截屏中按 H 可随时开关）",
                st.cfg.appearance.show_shortcut_hud,
                WidgetId::ToggleShortcutHud,
                st.hover_id,
            );
            cy = ui.draw_toggle_row(
                x0 + pad,
                cy,
                cw - pad * 2,
                "保存截图时同步写入剪贴板",
                "使用另存为导出图片后，同时复制一份到剪贴板方便直接粘贴发送",
                st.cfg.capture.auto_copy_on_save,
                WidgetId::ToggleAutoCopyOnSave,
                st.hover_id,
            );
            let _ = ui.draw_toggle_row(
                x0 + pad,
                cy,
                cw - pad * 2,
                "捕获时隐藏鼠标指针",
                "避免鼠标箭头遮挡静态截图画面中的文字或图标",
                st.cfg.capture.hide_cursor,
                WidgetId::ToggleHideCursor,
                st.hover_id,
            );
            y += card2_h + ui.dp(16.0);
        }

        NavTab::AnnotatePin => {
            // Card 1: Annotation Parameters
            let c1_h = ui.dp(366.0);
            ui.card(ScreenRect { x: x0, y, w: cw, h: c1_h });
            ui.text(
                ScreenRect { x: x0 + pad, y: y + ui.dp(16.0), w: cw - pad * 2, h: ui.dp(24.0) },
                "画布标注默认参数",
                t.text_primary,
                FontKind::CardTitle16,
                TextAlign::Left,
                true,
            );
            let mut iy = y + ui.dp(50.0);
            iy = ui.draw_slider_row(
                x0 + pad,
                iy,
                cw - pad * 2,
                "文字批注默认字号",
                &format!("{} px", st.cfg.annotate.default_font_size),
                (st.cfg.annotate.default_font_size as f32 - 12.0) / 36.0,
                SliderKind::FontSize,
                2,
                st.hover_id,
            );
            iy = ui.draw_slider_row(
                x0 + pad,
                iy,
                cw - pad * 2,
                "图形与画笔默认线宽",
                &format!("{} px", st.cfg.annotate.default_stroke_width),
                (st.cfg.annotate.default_stroke_width as f32 - 1.0) / 11.0,
                SliderKind::StrokeWidth,
                1,
                st.hover_id,
            );
            iy = ui.draw_slider_row(
                x0 + pad,
                iy,
                cw - pad * 2,
                "马赛克方块粒度",
                &format!("{} px", st.cfg.annotate.mosaic_block_size),
                (st.cfg.annotate.mosaic_block_size as f32 - 6.0) / 18.0,
                SliderKind::MosaicSize,
                2,
                st.hover_id,
            );
            iy = ui.draw_toggle_row(
                x0 + pad,
                iy,
                cw - pad * 2,
                "文字默认开启清晰描边",
                "在浅色或复杂背景上写字时自动添加高对比轮廓描边",
                st.cfg.annotate.text_outline_default,
                WidgetId::ToggleTextOutline,
                st.hover_id,
            );
            let _ = ui.draw_toggle_row(
                x0 + pad,
                iy,
                cw - pad * 2,
                "文字默认附带半透明底色胶囊",
                "让画布批注文字拥有类似字幕标签的柔和底色衬托",
                st.cfg.annotate.text_bg_default,
                WidgetId::ToggleTextBg,
                st.hover_id,
            );
            y += c1_h + ui.dp(18.0);

            // Card 2: Pin Window Settings
            let c2_h = ui.dp(300.0);
            ui.card(ScreenRect { x: x0, y, w: cw, h: c2_h });
            ui.text(
                ScreenRect { x: x0 + pad, y: y + ui.dp(16.0), w: cw - pad * 2, h: ui.dp(24.0) },
                "屏幕置顶贴图",
                t.text_primary,
                FontKind::CardTitle16,
                TextAlign::Left,
                true,
            );
            let mut py = y + ui.dp(50.0);
            py = ui.draw_slider_row(
                x0 + pad,
                py,
                cw - pad * 2,
                "贴图初始不透明度",
                &format!("{}%", st.cfg.pin.default_opacity),
                (st.cfg.pin.default_opacity as f32 - 40.0) / 60.0,
                SliderKind::PinOpacity,
                10,
                st.hover_id,
            );
            py = ui.draw_slider_row(
                x0 + pad,
                py,
                cw - pad * 2,
                "鼠标滚轮单次缩放步长",
                &format!("{}%", st.cfg.pin.wheel_zoom_step),
                (st.cfg.pin.wheel_zoom_step as f32 - 5.0) / 20.0,
                SliderKind::PinZoom,
                5,
                st.hover_id,
            );
            py = ui.draw_toggle_row(
                x0 + pad,
                py,
                cw - pad * 2,
                "左键双击快速关闭贴图",
                "无需寻找关闭按钮，双击贴图任意位置即可立即销毁",
                st.cfg.pin.double_click_close,
                WidgetId::TogglePinDblClickClose,
                st.hover_id,
            );
            let _ = ui.draw_toggle_row(
                x0 + pad,
                py,
                cw - pad * 2,
                "贴图边缘细边框与阴影",
                "防止白色截图与底层白色文档融为一体",
                st.cfg.pin.show_shadow,
                WidgetId::TogglePinShadow,
                st.hover_id,
            );
            y += c2_h + ui.dp(16.0);
        }

        NavTab::ScrollGif => {
            // Card 1: Long Scroll Engine
            let c1_h = ui.dp(224.0);
            ui.card(ScreenRect { x: x0, y, w: cw, h: c1_h });
            ui.text(
                ScreenRect { x: x0 + pad, y: y + ui.dp(16.0), w: cw - pad * 2, h: ui.dp(24.0) },
                "ZNCC 双向防鬼影长截屏引擎",
                t.text_primary,
                FontKind::CardTitle16,
                TextAlign::Left,
                true,
            );
            let mut sy = y + ui.dp(50.0);
            sy = ui.draw_slider_row(
                x0 + pad,
                sy,
                cw - pad * 2,
                "单张长截图最大拼接高度",
                &format!("{} px", st.cfg.scroll.max_height),
                (st.cfg.scroll.max_height as f32 - 4000.0) / 36000.0,
                SliderKind::ScrollMaxHeight,
                2000,
                st.hover_id,
            );

            // Compact inline steppers for optional Auto-Scroll mode
            ui.text(
                ScreenRect { x: x0 + pad, y: sy + ui.dp(4.0), w: ui.dp(160.0), h: ui.dp(32.0) },
                "自动滚动步长 / 间隔",
                t.text_primary,
                FontKind::Medium14,
                TextAlign::Left,
                true,
            );
            let bx = x0 + pad + ui.dp(170.0);
            let bsz = ui.dp(30.0);
            ui.draw_button(ScreenRect { x: bx, y: sy + ui.dp(4.0), w: bsz, h: bsz }, "-", BtnStyle::Ghost, WidgetId::StepScrollNotches(-1), st.hover_id, true);
            let m1 = ScreenRect { x: bx + bsz + ui.dp(6.0), y: sy + ui.dp(4.0), w: ui.dp(72.0), h: bsz };
            ui.fill_rect(m1, t.card_alt_bg, 6.0);
            ui.text(m1, format!("{} 格", st.cfg.scroll.wheel_notches), t.text_primary, FontKind::Mono13, TextAlign::Center, true);
            ui.draw_button(ScreenRect { x: m1.right() + ui.dp(6.0), y: sy + ui.dp(4.0), w: bsz, h: bsz }, "+", BtnStyle::Ghost, WidgetId::StepScrollNotches(1), st.hover_id, true);

            let bx2 = m1.right() + bsz + ui.dp(28.0);
            ui.draw_button(ScreenRect { x: bx2, y: sy + ui.dp(4.0), w: bsz, h: bsz }, "-", BtnStyle::Ghost, WidgetId::StepScrollDelay(-40), st.hover_id, true);
            let m2 = ScreenRect { x: bx2 + bsz + ui.dp(6.0), y: sy + ui.dp(4.0), w: ui.dp(86.0), h: bsz };
            ui.fill_rect(m2, t.card_alt_bg, 6.0);
            ui.text(m2, format!("{} ms", st.cfg.scroll.delay_ms), t.text_primary, FontKind::Mono13, TextAlign::Center, true);
            ui.draw_button(ScreenRect { x: m2.right() + ui.dp(6.0), y: sy + ui.dp(4.0), w: bsz, h: bsz }, "+", BtnStyle::Ghost, WidgetId::StepScrollDelay(40), st.hover_id, true);

            ui.text(
                ScreenRect { x: x0 + pad, y: sy + ui.dp(44.0), w: cw - pad * 2, h: ui.dp(20.0) },
                "默认推荐手动滚动滚轮自由控速（支持上下双向防重复，自动剔除顶/底固定栏与悬浮 ↑/↓ 按钮）。",
                t.text_muted,
                FontKind::Small12,
                TextAlign::Left,
                true,
            );
            y += c1_h + ui.dp(18.0);

            // Card 2: GIF Recorder
            let c2_h = ui.dp(250.0);
            ui.card(ScreenRect { x: x0, y, w: cw, h: c2_h });
            ui.text(
                ScreenRect { x: x0 + pad, y: y + ui.dp(16.0), w: cw - pad * 2, h: ui.dp(24.0) },
                "区域录屏转 GIF",
                t.text_primary,
                FontKind::CardTitle16,
                TextAlign::Left,
                true,
            );
            let mut gy = y + ui.dp(50.0);
            gy = ui.draw_slider_row(
                x0 + pad,
                gy,
                cw - pad * 2,
                "录制帧率 (FPS)",
                &format!("{} FPS", st.cfg.gif.fps),
                (st.cfg.gif.fps as f32 - 5.0) / 19.0,
                SliderKind::GifFps,
                2,
                st.hover_id,
            );
            gy = ui.draw_slider_row(
                x0 + pad,
                gy,
                cw - pad * 2,
                "单次最长录制时长",
                &format!("{} 秒", st.cfg.gif.max_seconds),
                (st.cfg.gif.max_seconds as f32 - 5.0) / 115.0,
                SliderKind::GifMaxSec,
                5,
                st.hover_id,
            );
            let _ = ui.draw_toggle_row(
                x0 + pad,
                gy,
                cw - pad * 2,
                "鼠标点击波纹高亮",
                "录屏教程演示时，每次点击左键都会渲染柔和扩散圆环",
                st.cfg.gif.show_mouse_clicks,
                WidgetId::ToggleGifClicks,
                st.hover_id,
            );
            y += c2_h + ui.dp(16.0);
        }

        NavTab::Keybinds => {
            // Optional explicit Hotkey Conflict Warning Banner!
            let conflicts = get_hotkey_conflicts();
            if !conflicts.is_empty() {
                let warn_h = ui.dp(64.0);
                let wr = ScreenRect { x: x0, y, w: cw, h: warn_h };
                ui.fill_rect(wr, t.danger_soft, 10.0);
                ui.stroke_rect(wr, t.danger, 10.0, 1.2);
                let desc: Vec<String> = conflicts
                    .iter()
                    .map(|(lbl, key)| format!("{} ({})", key, lbl))
                    .collect();
                ui.text(
                    ScreenRect { x: x0 + pad, y: y + ui.dp(10.0), w: cw - pad * 2, h: ui.dp(22.0) },
                    "检测到全局热键冲突（被其他后台软件占用）",
                    t.text_danger,
                    FontKind::Medium14,
                    TextAlign::Left,
                    true,
                );
                ui.text(
                    ScreenRect { x: x0 + pad, y: y + ui.dp(34.0), w: cw - pad * 2, h: ui.dp(20.0) },
                    format!("受影响热键：{} — 请点击下方对应红色状态键帽重新录制", desc.join("、")),
                    t.text_secondary,
                    FontKind::Small12,
                    TextAlign::Left,
                    true,
                );
                y += warn_h + ui.dp(14.0);
            }

            // Card 1: Global Hotkey Recorder (2-column cards on wide screens, crisp keycap pills!)
            let rows: &[(&str, &str, HotkeySlot)] = &[
                ("区域截图与标注", "进入取景与标注模式", HotkeySlot::Capture),
                ("剪贴板贴图置顶", "将剪贴板图片悬浮置顶", HotkeySlot::PinClip),
                ("快速滚动长截屏", "框选后直接进入长截屏", HotkeySlot::QuickScroll),
                ("快速离线 OCR", "框选后直接本地识字", HotkeySlot::QuickOcr),
                ("快速区域录 GIF", "框选后立即开始录屏", HotkeySlot::QuickGif),
                ("快速二维码识别", "框选后本地解析二维码", HotkeySlot::QuickQr),
            ];
            let c1_h = ui.dp(62.0 + rows.len() as f32 * 56.0);
            ui.card(ScreenRect { x: x0, y, w: cw, h: c1_h });
            ui.text(
                ScreenRect { x: x0 + pad, y: y + ui.dp(16.0), w: cw - pad * 2, h: ui.dp(24.0) },
                "全局热键录制（点击键帽框后直接按目标按键，无需重启即刻生效）",
                t.text_primary,
                FontKind::CardTitle16,
                TextAlign::Left,
                true,
            );
            let mut ky = y + ui.dp(50.0);
            for (idx, &(title, desc, slot)) in rows.iter().enumerate() {
                let row_h = ui.dp(52.0);
                let hk_val = st.hotkey_ref(slot);
                let is_conflict = conflicts.iter().any(|(_, k)| k.eq_ignore_ascii_case(hk_val));
                let valid = crate::config::parse_hotkey(hk_val).is_some() && !is_conflict;
                let dcx = (x0 + pad + ui.dp(6.0)) as f32;
                let dcy = (ky + row_h / 2) as f32;
                let dcr = ui.dpf(4.5);
                fill_circle(&mut ui.pm, dcx, dcy, dcr, if valid { t.emerald } else { t.danger });

                ui.text(
                    ScreenRect { x: x0 + pad + ui.dp(20.0), y: ky + ui.dp(4.0), w: ui.dp(210.0), h: ui.dp(22.0) },
                    title,
                    t.text_primary,
                    FontKind::Medium14,
                    TextAlign::Left,
                    true,
                );
                ui.text(
                    ScreenRect { x: x0 + pad + ui.dp(20.0), y: ky + ui.dp(26.0), w: ui.dp(210.0), h: ui.dp(18.0) },
                    desc,
                    t.text_muted,
                    FontKind::Small12,
                    TextAlign::Left,
                    true,
                );

                let rst_w = ui.dp(64.0);
                let key_w = (cw - pad * 2 - ui.dp(250.0) - rst_w - ui.dp(14.0)).clamp(ui.dp(170.0), ui.dp(320.0));
                let key_x = x0 + cw - pad - rst_w - ui.dp(10.0) - key_w;
                let key_r = ScreenRect { x: key_x, y: ky + ui.dp(8.0), w: key_w, h: ui.dp(36.0) };

                let is_rec = st.recording_hotkey == Some(slot);
                let rec_id = WidgetId::RecordHotkey(slot);
                let label = if is_rec {
                    "请按下快捷键... (Esc 取消)"
                } else {
                    st.hotkey_ref(slot)
                };
                ui.draw_keycap(key_r, label, is_rec || st.hover_id == Some(rec_id));
                ui.hit(key_r, rec_id, false, true);

                let rst_r = ScreenRect { x: x0 + cw - pad - rst_w, y: ky + ui.dp(9.0), w: rst_w, h: ui.dp(34.0) };
                ui.draw_button(rst_r, "默认", BtnStyle::Ghost, WidgetId::ResetHotkey(slot), st.hover_id, true);

                if idx + 1 < rows.len() {
                    ui.hline(x0 + pad, x0 + cw - pad, ky + row_h + ui.dp(2.0), t.divider);
                }
                ky += ui.dp(56.0);
            }
            y += c1_h + ui.dp(18.0);

            // Card 2: Compact 2-column Internal Shortcuts Cheat-Sheet
            let entries: &[(&str, &str)] = match st.keybind_sub {
                KeybindSubTab::Capture => &[
                    ("复制完成", "Enter / 双击"),
                    ("取消退出", "Esc / 右键"),
                    ("另存为图片", "S"),
                    ("贴图置顶", "P"),
                    ("手动滚动长截屏", "L (免切换输入法)"),
                    ("区域录屏转 GIF", "G"),
                    ("离线 OCR 识字", "O"),
                    ("二维码解码", "Q"),
                    ("视觉 AI 菜单", "A"),
                    ("复制鼠标色号", "C"),
                    ("切换 HEX / RGB", "Shift"),
                    ("切换 UIA 层级", "鼠标滚轮"),
                    ("图形/画笔/马赛克", "1 ~ 9"),
                    ("画布直接打字", "T"),
                    ("撤销 / 重做", "Ctrl+Z / Ctrl+Y"),
                    ("二次编辑标注", "拖动端点/角点 · 滚轮调粗细"),
                ],
                KeybindSubTab::Pin => &[
                    ("自由拖动贴图", "左键按住拖拽"),
                    ("缩放贴图尺寸", "鼠标滚轮"),
                    ("调节窗口透明度", "Ctrl + 滚轮"),
                    ("快速关闭贴图", "双击 / Esc"),
                    ("复制/保存/OCR", "右键菜单"),
                ],
                KeybindSubTab::Scroll => &[
                    ("自由选择长截范围", "蓝框内上下滑滚轮"),
                    ("双向回滚防重复", "支持回滚自动对齐"),
                    ("完成并复制", "Enter / 完成复制"),
                    ("另存为路径", "点击「另存为」"),
                    ("转为置顶贴图", "点击「贴图」"),
                    ("切换自动滚屏", "点击「自动滚」"),
                ],
            };
            let pair_rows = ((entries.len() as i32) + 1) / 2;
            let c2_h = ui.dp(106.0 + pair_rows as f32 * 40.0);
            ui.card(ScreenRect { x: x0, y, w: cw, h: c2_h });
            ui.text(
                ScreenRect { x: x0 + pad, y: y + ui.dp(16.0), w: ui.dp(220.0), h: ui.dp(24.0) },
                "内置快捷交互速查",
                t.text_primary,
                FontKind::CardTitle16,
                TextAlign::Left,
                true,
            );
            ui.draw_segmented(
                x0 + pad,
                y + ui.dp(50.0),
                &[
                    ("截屏与标注", WidgetId::KeybindSub(KeybindSubTab::Capture), st.keybind_sub == KeybindSubTab::Capture),
                    ("置顶贴图", WidgetId::KeybindSub(KeybindSubTab::Pin), st.keybind_sub == KeybindSubTab::Pin),
                    ("滚动长截屏", WidgetId::KeybindSub(KeybindSubTab::Scroll), st.keybind_sub == KeybindSubTab::Scroll),
                ],
                114.0,
                st.hover_id,
                true,
            );

            let grid_y = y + ui.dp(98.0);
            let col_w = (cw - pad * 2 - gap) / 2;
            for (i, &(act, key)) in entries.iter().enumerate() {
                let r_i = (i as i32) / 2;
                let c_i = (i as i32) % 2;
                let rx = x0 + pad + c_i * (col_w + gap);
                let ry = grid_y + r_i * ui.dp(40.0);
                ui.text(
                    ScreenRect { x: rx, y: ry, w: col_w / 2 + ui.dp(10.0), h: ui.dp(32.0) },
                    act,
                    t.text_secondary,
                    FontKind::Regular14,
                    TextAlign::Left,
                    true,
                );
                let kr = ScreenRect {
                    x: rx + col_w / 2 + ui.dp(12.0),
                    y: ry + ui.dp(2.0),
                    w: col_w / 2 - ui.dp(12.0),
                    h: ui.dp(28.0),
                };
                ui.draw_keycap(kr, key, false);
            }
            y += c2_h + ui.dp(16.0);
        }

        NavTab::OcrAi => {
            // Card 1: Offline Windows OCR
            let c1_h = ui.dp(164.0);
            ui.card(ScreenRect { x: x0, y, w: cw, h: c1_h });
            ui.text(
                ScreenRect { x: x0 + pad, y: y + ui.dp(16.0), w: cw - pad * 2, h: ui.dp(24.0) },
                "Windows 原生离线 OCR 引擎（100% 本地识别，断网可用）",
                t.text_primary,
                FontKind::CardTitle16,
                TextAlign::Left,
                true,
            );
            let mut oy = y + ui.dp(50.0);
            ui.text(
                ScreenRect { x: x0 + pad, y: oy + ui.dp(4.0), w: ui.dp(150.0), h: ui.dp(32.0) },
                "首选识别语言",
                t.text_primary,
                FontKind::Medium14,
                TextAlign::Left,
                true,
            );
            ui.draw_segmented(
                x0 + pad + ui.dp(160.0),
                oy,
                &[
                    ("简体中文", WidgetId::SetOcrLang(0), st.cfg.ocr_language.starts_with("zh")),
                    ("English", WidgetId::SetOcrLang(1), st.cfg.ocr_language.starts_with("en")),
                    ("日本語", WidgetId::SetOcrLang(2), st.cfg.ocr_language.starts_with("ja")),
                ],
                104.0,
                st.hover_id,
                true,
            );
            oy += ui.dp(48.0);
            let _ = ui.draw_toggle_row(
                x0 + pad,
                oy,
                cw - pad * 2,
                "识别成功后自动写入剪贴板",
                "弹出文本核对窗的同时，自动将完整文字复制到系统剪贴板",
                st.cfg.auto_copy_after_ocr,
                WidgetId::ToggleAutoCopyOcr,
                st.hover_id,
            );
            y += c1_h + ui.dp(18.0);

            // Card 2: AI Translation Target Language (简体中文 / English / 日本語 + Custom)
            let c_tr_h = ui.dp(106.0);
            ui.card(ScreenRect { x: x0, y, w: cw, h: c_tr_h });
            ui.text(
                ScreenRect { x: x0 + pad, y: y + ui.dp(14.0), w: cw - pad * 2, h: ui.dp(24.0) },
                "AI 截屏翻译目标语言",
                t.text_primary,
                FontKind::CardTitle16,
                TextAlign::Left,
                true,
            );
            let ty_row = y + ui.dp(48.0);
            let cur_tl = st.cfg.ai.translate_target.trim();
            let is_zh = cur_tl == "简体中文";
            let is_en = cur_tl.eq_ignore_ascii_case("English");
            let is_ja = cur_tl == "日本語" || cur_tl == "日语";
            ui.draw_segmented(
                x0 + pad,
                ty_row,
                &[
                    ("简体中文", WidgetId::SetTranslateTarget(0), is_zh),
                    ("English", WidgetId::SetTranslateTarget(1), is_en),
                    ("日本語", WidgetId::SetTranslateTarget(2), is_ja),
                ],
                104.0,
                st.hover_id,
                true,
            );
            let custom_x = x0 + pad + ui.dp(334.0);
            let custom_w = (x0 + cw - pad - custom_x).max(ui.dp(140.0));
            ui.draw_text_input(
                ScreenRect { x: custom_x, y: ty_row, w: custom_w, h: ui.dp(36.0) },
                &st.cfg.ai.translate_target,
                "其他语言（如 한국어 / Français）",
                false,
                TextField::AiTranslateTarget,
                st.active_text,
                st.hover_id,
            );
            y += c_tr_h + ui.dp(20.0);

            // Section Header: dsh-style Model Providers
            ui.text(
                ScreenRect { x: x0, y, w: cw - ui.dp(150.0), h: ui.dp(24.0) },
                "模型接口管理",
                t.text_primary,
                FontKind::CardTitle16,
                TextAlign::Left,
                true,
            );
            ui.draw_button(
                ScreenRect { x: x0 + cw - ui.dp(132.0), y: y - ui.dp(4.0), w: ui.dp(132.0), h: ui.dp(30.0) },
                "+ 添加提供商",
                BtnStyle::SoftAccent,
                WidgetId::AiNewProvider,
                st.hover_id,
                true,
            );
            y += ui.dp(34.0);

            // Card 3: Saved Model Providers List (like dsh's clean active/saved provider rows!)
            let prov_row_h = ui.dp(54.0);
            let list_rows = st.cfg.ai.saved_providers.len().max(1) as i32;
            let list_h = list_rows * prov_row_h;
            ui.card(ScreenRect { x: x0, y, w: cw, h: list_h });
            if st.cfg.ai.saved_providers.is_empty() {
                let host = st
                    .cfg
                    .ai
                    .endpoint
                    .split("://")
                    .nth(1)
                    .unwrap_or(&st.cfg.ai.endpoint)
                    .split('/')
                    .next()
                    .unwrap_or("未配置");
                let summary = if st.cfg.ai.model.trim().is_empty() {
                    "尚未保存提供商 · 请在下方选择厂商并填入 API 密钥".to_string()
                } else {
                    format!("当前生效：{}  （{}）", st.cfg.ai.model, host)
                };
                let dot_x = (x0 + pad + ui.dp(6.0)) as f32;
                let dot_y = (y + prov_row_h / 2) as f32;
                let dr = ui.dpf(4.5);
                fill_circle(&mut ui.pm, dot_x, dot_y, dr, t.emerald);
                ui.text(
                    ScreenRect { x: x0 + pad + ui.dp(20.0), y, w: cw - pad * 2 - ui.dp(120.0), h: prov_row_h },
                    summary,
                    t.text_primary,
                    FontKind::Medium14,
                    TextAlign::Left,
                    true,
                );
                let pill_r = ScreenRect {
                    x: x0 + cw - pad - ui.dp(82.0),
                    y: y + (prov_row_h - ui.dp(24.0)) / 2,
                    w: ui.dp(82.0),
                    h: ui.dp(24.0),
                };
                ui.fill_rect(pill_r, t.emerald_soft, 12.0);
                ui.text(pill_r, "● 已启用", t.text_emerald, FontKind::Small12, TextAlign::Center, true);
            } else {
                for (pidx, prov) in st.cfg.ai.saved_providers.iter().enumerate() {
                    let ry = y + pidx as i32 * prov_row_h;
                    if pidx > 0 {
                        ui.hline(x0 + pad, x0 + cw - pad, ry, t.divider);
                    }
                    let is_active = st.cfg.ai.active_provider_id == prov.id;
                    ui.text(
                        ScreenRect { x: x0 + pad, y: ry + ui.dp(7.0), w: cw - ui.dp(340.0), h: ui.dp(22.0) },
                        &prov.name,
                        t.text_primary,
                        FontKind::Medium14,
                        TextAlign::Left,
                        true,
                    );
                    let proto_lbl = match prov.protocol.as_str() {
                        "gemini" => "Gemini",
                        "responses" => "Responses",
                        _ => "OpenAI",
                    };
                    ui.text(
                        ScreenRect { x: x0 + pad, y: ry + ui.dp(29.0), w: cw - ui.dp(340.0), h: ui.dp(18.0) },
                        format!("{} · 模型 {}", proto_lbl, prov.model),
                        t.text_muted,
                        FontKind::Small12,
                        TextAlign::Left,
                        true,
                    );

                    let by = ry + (prov_row_h - ui.dp(30.0)) / 2;
                    let bh = ui.dp(30.0);
                    let mut rx = x0 + cw - pad;
                    // Trash icon delete button
                    let del_w = ui.dp(32.0);
                    rx -= del_w;
                    let del_r = ScreenRect { x: rx, y: by, w: del_w, h: bh };
                    let del_id = WidgetId::AiDeleteSaved(pidx);
                    let del_hov = st.hover_id == Some(del_id);
                    ui.fill_rect(del_r, if del_hov { t.danger } else { t.card_alt_bg }, 7.0);
                    ui.stroke_rect(del_r, if del_hov { t.danger } else { t.card_border }, 7.0, 1.0);
                    let tcol = if del_hov { [255, 255, 255, 255] } else if t.dark { [180, 188, 204, 255] } else { [90, 96, 110, 255] };
                    let (tcx, tcy, tsc) = (del_r.x as f32 + del_r.w as f32 * 0.5, del_r.y as f32 + del_r.h as f32 * 0.5, ui.scale);
                    draw_trash_icon(&mut ui.pm, tcx, tcy, tsc, tcol);
                    ui.hit(del_r, del_id, false, true);

                    rx -= ui.dp(8.0);
                    let ed_w = ui.dp(60.0);
                    rx -= ed_w;
                    ui.draw_button(ScreenRect { x: rx, y: by, w: ed_w, h: bh }, "编辑", BtnStyle::Ghost, WidgetId::AiEditSaved(pidx), st.hover_id, true);

                    rx -= ui.dp(8.0);
                    let act_w = ui.dp(74.0);
                    rx -= act_w;
                    if is_active {
                        let pr = ScreenRect { x: rx, y: by + ui.dp(3.0), w: act_w, h: ui.dp(24.0) };
                        ui.fill_rect(pr, t.emerald_soft, 12.0);
                        ui.text(pr, "● 已启用", t.text_emerald, FontKind::Small12, TextAlign::Center, true);
                    } else {
                        ui.draw_button(ScreenRect { x: rx, y: by, w: act_w, h: bh }, "启用", BtnStyle::SoftAccent, WidgetId::AiActivateSaved(pidx), st.hover_id, true);
                    }
                }
            }
            y += list_h + ui.dp(18.0);

            // Card 4: dsh-style Two-Tab Provider Configuration Card (`第三方模型提供商` | `自定义模型 API`)
            let has_fetched = !st.ai_fetched_models.is_empty();
            let fetched_extra = if has_fetched { ui.dp(42.0) } else { 0 };
            let adv_extra = if st.ai_editor_tab == 0 && st.ai_advanced_open { ui.dp(106.0) } else { 0 };
            let c4_h = if st.ai_editor_tab == 0 {
                ui.dp(366.0) + fetched_extra + adv_extra
            } else {
                ui.dp(448.0) + fetched_extra
            };
            ui.card(ScreenRect { x: x0, y, w: cw, h: c4_h });

            let mut ay = y + ui.dp(18.0);
            // Two-tab switcher (exact dsh pattern!)
            ui.draw_segmented(
                x0 + pad,
                ay,
                &[
                    ("第三方模型提供商", WidgetId::AiEditorTab(0), st.ai_editor_tab == 0),
                    ("自定义模型 API", WidgetId::AiEditorTab(1), st.ai_editor_tab == 1),
                ],
                156.0,
                st.hover_id,
                true,
            );
            ay += ui.dp(46.0);

            let fw = cw - pad * 2;
            let ih = ui.dp(36.0);

            if st.ai_editor_tab == 0 {
                let vendor = &AI_VENDOR_CATALOG[st.ai_vendor_idx.min(AI_VENDOR_CATALOG.len() - 1)];
                ui.text(
                    ScreenRect { x: x0 + pad, y: ay, w: fw, h: ui.dp(20.0) },
                    "从内置目录中选择 OpenAI、Gemini、DeepSeek、通义千问、Kimi 等提供商，填入 API 密钥即可使用。",
                    t.text_muted,
                    FontKind::Small12,
                    TextAlign::Left,
                    true,
                );
                ay += ui.dp(28.0);

                // Provider dropdown pill
                ui.text(ScreenRect { x: x0 + pad, y: ay, w: fw, h: ui.dp(20.0) }, "提供商", t.text_primary, FontKind::Medium14, TextAlign::Left, true);
                ay += ui.dp(24.0);
                let dd_r = ScreenRect { x: x0 + pad, y: ay, w: ui.dp(340.0).min(fw), h: ih };
                ai_vendor_anchor = Some(dd_r);
                let dd_hov = st.hover_id == Some(WidgetId::ToggleAiVendorDropdown);
                ui.fill_rect(dd_r, if dd_hov || st.ai_vendor_dropdown_open { t.hover_bg } else { t.input_bg }, 8.0);
                ui.stroke_rect(dd_r, if st.ai_vendor_dropdown_open { t.accent } else { t.input_border }, 8.0, 1.0);
                let (vdx, vdy, vdr) = ((dd_r.x + ui.dp(14.0)) as f32, (dd_r.y + dd_r.h / 2) as f32, ui.dpf(4.6));
                fill_circle(&mut ui.pm, vdx, vdy, vdr, [vendor.dot_rgb[0], vendor.dot_rgb[1], vendor.dot_rgb[2], 255]);
                ui.text(
                    ScreenRect { x: dd_r.x + ui.dp(28.0), y: dd_r.y, w: dd_r.w - ui.dp(56.0), h: dd_r.h },
                    format!("{}  ·  {}", vendor.label, vendor.tag),
                    t.text_primary,
                    FontKind::Medium14,
                    TextAlign::Left,
                    true,
                );
                let (chx, chy, chs) = ((dd_r.right() - ui.dp(16.0)) as f32, (dd_r.y + dd_r.h / 2) as f32, ui.scale);
                let chcol = if t.dark { [196, 204, 218, 255] } else { [72, 78, 92, 255] };
                draw_dropdown_chevron(&mut ui.pm, chx, chy, chs, st.ai_vendor_dropdown_open, chcol);
                ui.hit(dd_r, WidgetId::ToggleAiVendorDropdown, false, true);
                ay += ih + ui.dp(14.0);

                // API Key row
                ui.text(ScreenRect { x: x0 + pad, y: ay, w: fw, h: ui.dp(20.0) }, "API 密钥", t.text_primary, FontKind::Medium14, TextAlign::Left, true);
                ay += ui.dp(24.0);
                let rev_w = ui.dp(74.0);
                ui.draw_text_input(
                    ScreenRect { x: x0 + pad, y: ay, w: (fw - rev_w - ui.dp(10.0)).max(ui.dp(160.0)), h: ih },
                    &st.cfg.ai.api_key,
                    vendor.key_hint,
                    !st.reveal_api_key,
                    TextField::AiApiKey,
                    st.active_text,
                    st.hover_id,
                );
                ui.draw_button(
                    ScreenRect { x: x0 + pad + fw - rev_w, y: ay, w: rev_w, h: ih },
                    if st.reveal_api_key { "隐藏" } else { "显示" },
                    BtnStyle::Ghost,
                    WidgetId::ToggleRevealApiKey,
                    st.hover_id,
                    true,
                );
                ay += ih + ui.dp(14.0);

                // Model row + Async Fetch Available Models button (just like dsh!)
                ui.text(ScreenRect { x: x0 + pad, y: ay, w: ui.dp(180.0), h: ui.dp(20.0) }, "模型", t.text_primary, FontKind::Medium14, TextAlign::Left, true);
                let fetch_w = ui.dp(118.0);
                ui.draw_button(
                    ScreenRect { x: x0 + pad + fw - fetch_w, y: ay - ui.dp(4.0), w: fetch_w, h: ui.dp(26.0) },
                    if st.ai_fetching_models { "获取中..." } else { "获取可用模型" },
                    BtnStyle::Ghost,
                    WidgetId::AiFetchModels,
                    st.hover_id,
                    true,
                );
                ay += ui.dp(26.0);
                ui.draw_text_input(
                    ScreenRect { x: x0 + pad, y: ay, w: fw, h: ih },
                    &st.cfg.ai.model,
                    vendor.default_model,
                    false,
                    TextField::AiModel,
                    st.active_text,
                    st.hover_id,
                );
                ay += ih + ui.dp(10.0);

                // Clickable fetched model chips (if user clicked "获取可用模型")
                if has_fetched {
                    let mut cx = x0 + pad;
                    let max_r = x0 + pad + fw;
                    for (midx, mname) in st.ai_fetched_models.iter().take(8).enumerate() {
                        let mw = ui.dp((mname.len() as f32 * 7.8 + 24.0).clamp(76.0, 210.0));
                        if cx + mw > max_r {
                            break;
                        }
                        let is_sel = st.cfg.ai.model == *mname;
                        ui.draw_button(
                            ScreenRect { x: cx, y: ay, w: mw, h: ui.dp(28.0) },
                            mname,
                            if is_sel { BtnStyle::Primary } else { BtnStyle::SoftAccent },
                            WidgetId::AiPickFetchedModel(midx),
                            st.hover_id,
                            true,
                        );
                        cx += mw + ui.dp(8.0);
                    }
                    ay += ui.dp(38.0);
                }

                // Collapsible "高级设置" (like dsh — hides API URL override & Codex sync for clean everyday UX!)
                let adv_btn_r = ScreenRect { x: x0 + pad, y: ay, w: ui.dp(116.0), h: ui.dp(28.0) };
                ui.draw_button(
                    adv_btn_r,
                    if st.ai_advanced_open { "高级设置 ▲" } else { "高级设置 ▼" },
                    BtnStyle::Ghost,
                    WidgetId::ToggleAiAdvanced,
                    st.hover_id,
                    true,
                );
                ay += ui.dp(36.0);

                if st.ai_advanced_open {
                    ui.text(
                        ScreenRect { x: x0 + pad, y: ay, w: fw - ui.dp(170.0), h: ui.dp(20.0) },
                        "自定义 API 地址覆盖（留空则自动使用提供商默认地址）",
                        t.text_muted,
                        FontKind::Small12,
                        TextAlign::Left,
                        true,
                    );
                    ui.draw_button(
                        ScreenRect { x: x0 + pad + fw - ui.dp(156.0), y: ay - ui.dp(4.0), w: ui.dp(156.0), h: ui.dp(26.0) },
                        "导入本机 Codex 配置",
                        BtnStyle::Ghost,
                        WidgetId::AiSyncCodex,
                        st.hover_id,
                        true,
                    );
                    ay += ui.dp(26.0);
                    ui.draw_text_input(
                        ScreenRect { x: x0 + pad, y: ay, w: fw, h: ih },
                        &st.cfg.ai.endpoint,
                        vendor.default_endpoint,
                        false,
                        TextField::AiEndpoint,
                        st.active_text,
                        st.hover_id,
                    );
                    ay += ih + ui.dp(14.0);
                }

                // Save & Activate CTA
                let save_w = ui.dp(136.0);
                ui.draw_button(
                    ScreenRect { x: x0 + pad + fw - save_w, y: ay + ui.dp(2.0), w: save_w, h: ui.dp(36.0) },
                    "保存并启用",
                    BtnStyle::Primary,
                    WidgetId::AiSaveProvider,
                    st.hover_id,
                    true,
                );
            } else {
                // Tab 2: Custom Model API (exact dsh layout: Display Name / Protocol / API URL / API Key / Model)
                ui.text(
                    ScreenRect { x: x0 + pad, y: ay, w: fw, h: ui.dp(20.0) },
                    "连接中转站、私有网关或本地 OpenAI / Gemini 兼容服务，自由配置协议、API 地址与模型名称。",
                    t.text_muted,
                    FontKind::Small12,
                    TextAlign::Left,
                    true,
                );
                ay += ui.dp(28.0);

                ui.text(ScreenRect { x: x0 + pad, y: ay, w: fw, h: ui.dp(20.0) }, "显示名称", t.text_primary, FontKind::Medium14, TextAlign::Left, true);
                ay += ui.dp(24.0);
                ui.draw_text_input(
                    ScreenRect { x: x0 + pad, y: ay, w: fw, h: ih },
                    &st.ai_custom_name,
                    "例如：我的中转站 / 本地 Qwen3.5",
                    false,
                    TextField::AiCustomName,
                    st.active_text,
                    st.hover_id,
                );
                ay += ih + ui.dp(14.0);

                ui.text(ScreenRect { x: x0 + pad, y: ay, w: fw, h: ui.dp(20.0) }, "API 协议", t.text_primary, FontKind::Medium14, TextAlign::Left, true);
                ay += ui.dp(24.0);
                ui.draw_segmented(
                    x0 + pad,
                    ay,
                    &[
                        ("OpenAI Chat", WidgetId::SetAiProtocol(0), !st.cfg.ai.provider.eq_ignore_ascii_case("gemini") && !st.cfg.ai.provider.eq_ignore_ascii_case("responses")),
                        ("OpenAI Responses", WidgetId::SetAiProtocol(1), st.cfg.ai.provider.eq_ignore_ascii_case("responses")),
                        ("Google Gemini", WidgetId::SetAiProtocol(2), st.cfg.ai.provider.eq_ignore_ascii_case("gemini")),
                    ],
                    152.0,
                    st.hover_id,
                    true,
                );
                ay += ui.dp(46.0);

                ui.text(ScreenRect { x: x0 + pad, y: ay, w: fw, h: ui.dp(20.0) }, "API 地址", t.text_primary, FontKind::Medium14, TextAlign::Left, true);
                ay += ui.dp(24.0);
                ui.draw_text_input(
                    ScreenRect { x: x0 + pad, y: ay, w: fw, h: ih },
                    &st.cfg.ai.endpoint,
                    "https://gateway.example.com/v1/chat/completions",
                    false,
                    TextField::AiEndpoint,
                    st.active_text,
                    st.hover_id,
                );
                ay += ih + ui.dp(14.0);

                ui.text(ScreenRect { x: x0 + pad, y: ay, w: fw, h: ui.dp(20.0) }, "API 密钥", t.text_primary, FontKind::Medium14, TextAlign::Left, true);
                ay += ui.dp(24.0);
                let rev_w = ui.dp(74.0);
                ui.draw_text_input(
                    ScreenRect { x: x0 + pad, y: ay, w: (fw - rev_w - ui.dp(10.0)).max(ui.dp(160.0)), h: ih },
                    &st.cfg.ai.api_key,
                    "输入 API 密钥（本地服务可留空）",
                    !st.reveal_api_key,
                    TextField::AiApiKey,
                    st.active_text,
                    st.hover_id,
                );
                ui.draw_button(
                    ScreenRect { x: x0 + pad + fw - rev_w, y: ay, w: rev_w, h: ih },
                    if st.reveal_api_key { "隐藏" } else { "显示" },
                    BtnStyle::Ghost,
                    WidgetId::ToggleRevealApiKey,
                    st.hover_id,
                    true,
                );
                ay += ih + ui.dp(14.0);

                ui.text(ScreenRect { x: x0 + pad, y: ay, w: ui.dp(180.0), h: ui.dp(20.0) }, "模型名称", t.text_primary, FontKind::Medium14, TextAlign::Left, true);
                let fetch_w = ui.dp(118.0);
                ui.draw_button(
                    ScreenRect { x: x0 + pad + fw - fetch_w, y: ay - ui.dp(4.0), w: fetch_w, h: ui.dp(26.0) },
                    if st.ai_fetching_models { "获取中..." } else { "获取可用模型" },
                    BtnStyle::Ghost,
                    WidgetId::AiFetchModels,
                    st.hover_id,
                    true,
                );
                ay += ui.dp(26.0);
                ui.draw_text_input(
                    ScreenRect { x: x0 + pad, y: ay, w: fw, h: ih },
                    &st.cfg.ai.model,
                    "例如：gpt-4o-mini / qwen3.5:4b",
                    false,
                    TextField::AiModel,
                    st.active_text,
                    st.hover_id,
                );
                ay += ih + ui.dp(10.0);

                if has_fetched {
                    let mut cx = x0 + pad;
                    let max_r = x0 + pad + fw;
                    for (midx, mname) in st.ai_fetched_models.iter().take(8).enumerate() {
                        let mw = ui.dp((mname.len() as f32 * 7.8 + 24.0).clamp(76.0, 210.0));
                        if cx + mw > max_r {
                            break;
                        }
                        let is_sel = st.cfg.ai.model == *mname;
                        ui.draw_button(
                            ScreenRect { x: cx, y: ay, w: mw, h: ui.dp(28.0) },
                            mname,
                            if is_sel { BtnStyle::Primary } else { BtnStyle::SoftAccent },
                            WidgetId::AiPickFetchedModel(midx),
                            st.hover_id,
                            true,
                        );
                        cx += mw + ui.dp(8.0);
                    }
                    ay += ui.dp(38.0);
                }

                let save_w = ui.dp(150.0);
                ui.draw_button(
                    ScreenRect { x: x0 + pad + fw - save_w, y: ay + ui.dp(2.0), w: save_w, h: ui.dp(36.0) },
                    "保存提供商并启用",
                    BtnStyle::Primary,
                    WidgetId::AiSaveProvider,
                    st.hover_id,
                    true,
                );
            }
            y += c4_h + ui.dp(18.0);
        }

        NavTab::StorageAbout => {
            // Card 1: Save Path & Format
            let c1_h = ui.dp(304.0);
            ui.card(ScreenRect { x: x0, y, w: cw, h: c1_h });
            ui.text(
                ScreenRect { x: x0 + pad, y: y + ui.dp(16.0), w: cw - pad * 2, h: ui.dp(24.0) },
                "截图保存路径与编码格式",
                t.text_primary,
                FontKind::CardTitle16,
                TextAlign::Left,
                true,
            );
            let mut sy = y + ui.dp(50.0);
            let col_in = x0 + pad + ui.dp(152.0);
            let fw = (cw - pad * 2 - ui.dp(152.0)).max(ui.dp(220.0));
            let ih = ui.dp(36.0);

            ui.text(ScreenRect { x: x0 + pad, y: sy, w: ui.dp(144.0), h: ih }, "默认保存目录", t.text_primary, FontKind::Medium14, TextAlign::Left, true);
            let b_w = ui.dp(82.0);
            let path_w = (fw - b_w * 2 - ui.dp(16.0)).max(ui.dp(150.0));
            ui.draw_text_input(
                ScreenRect { x: col_in, y: sy, w: path_w, h: ih },
                &st.cfg.save_dir,
                r".\captures",
                false,
                TextField::SaveDir,
                st.active_text,
                st.hover_id,
            );
            ui.draw_button(ScreenRect { x: col_in + path_w + ui.dp(8.0), y: sy, w: b_w, h: ih }, "浏览...", BtnStyle::Ghost, WidgetId::BrowseSaveDir, st.hover_id, true);
            ui.draw_button(ScreenRect { x: col_in + path_w + b_w + ui.dp(16.0), y: sy, w: b_w, h: ih }, "打开目录", BtnStyle::Ghost, WidgetId::OpenSaveDir, st.hover_id, true);
            sy += ui.dp(48.0);

            ui.text(ScreenRect { x: x0 + pad, y: sy, w: ui.dp(144.0), h: ih }, "文件名模板", t.text_primary, FontKind::Medium14, TextAlign::Left, true);
            ui.draw_text_input(
                ScreenRect { x: col_in, y: sy, w: fw, h: ih },
                &st.cfg.capture.filename_template,
                "RustShot_{yyyyMMdd}_{HHmmss}",
                false,
                TextField::FilenameTemplate,
                st.active_text,
                st.hover_id,
            );
            sy += ui.dp(48.0);

            ui.text(ScreenRect { x: x0 + pad, y: sy + ui.dp(4.0), w: ui.dp(144.0), h: ui.dp(32.0) }, "默认图像格式", t.text_primary, FontKind::Medium14, TextAlign::Left, true);
            ui.draw_segmented(
                col_in,
                sy,
                &[
                    ("PNG 无损", WidgetId::SetImageFormat(0), st.cfg.image_format.eq_ignore_ascii_case("png")),
                    ("JPG 紧凑", WidgetId::SetImageFormat(1), st.cfg.image_format.eq_ignore_ascii_case("jpg")),
                    ("BMP 原始", WidgetId::SetImageFormat(2), st.cfg.image_format.eq_ignore_ascii_case("bmp")),
                ],
                104.0,
                st.hover_id,
                true,
            );
            sy += ui.dp(50.0);

            let _ = ui.draw_slider_row(
                x0 + pad,
                sy,
                cw - pad * 2,
                "JPG 压缩质量",
                &format!("{}%", st.cfg.capture.jpeg_quality),
                (st.cfg.capture.jpeg_quality as f32 - 60.0) / 40.0,
                SliderKind::JpegQuality,
                5,
                st.hover_id,
            );
            y += c1_h + ui.dp(18.0);

            // Card 2: Config Backup & Export
            let c2_h = ui.dp(166.0);
            ui.card(ScreenRect { x: x0, y, w: cw, h: c2_h });
            ui.text(
                ScreenRect { x: x0 + pad, y: y + ui.dp(16.0), w: cw - pad * 2, h: ui.dp(24.0) },
                "配置文件备份与迁移",
                t.text_primary,
                FontKind::CardTitle16,
                TextAlign::Left,
                true,
            );
            let cfg_path = AppConfig::config_path().to_string_lossy().to_string();
            ui.text(
                ScreenRect { x: x0 + pad, y: y + ui.dp(46.0), w: cw - pad * 2, h: ui.dp(22.0) },
                format!("当前配置路径：{}", cfg_path),
                t.text_muted,
                FontKind::Mono13,
                TextAlign::Left,
                true,
            );
            let btn_w = (cw - pad * 2 - gap * 3) / 4;
            let by = y + ui.dp(86.0);
            let bh = ui.dp(38.0);
            ui.draw_button(ScreenRect { x: x0 + pad, y: by, w: btn_w, h: bh }, "导出配置...", BtnStyle::Primary, WidgetId::ExportConfig, st.hover_id, true);
            ui.draw_button(ScreenRect { x: x0 + pad + (btn_w + gap), y: by, w: btn_w, h: bh }, "导入配置...", BtnStyle::Ghost, WidgetId::ImportConfig, st.hover_id, true);
            ui.draw_button(ScreenRect { x: x0 + pad + (btn_w + gap) * 2, y: by, w: btn_w, h: bh }, "打开配置目录", BtnStyle::Ghost, WidgetId::OpenConfigFolder, st.hover_id, true);
            ui.draw_button(ScreenRect { x: x0 + pad + (btn_w + gap) * 3, y: by, w: btn_w, h: bh }, "编辑 TOML", BtnStyle::Ghost, WidgetId::OpenConfigFile, st.hover_id, true);
            y += c2_h + ui.dp(18.0);

            // Card 3: RustShot Studio About Banner
            let c3_h = ui.dp(118.0);
            ui.card(ScreenRect { x: x0, y, w: cw, h: c3_h });
            let ly = (y + ui.dp(26.0)) as f32;
            let lsz = ui.dpf(64.0);
            draw_brand_logo(&mut ui.pm, (x0 + pad) as f32, ly, lsz);
            ui.text(
                ScreenRect { x: x0 + pad + ui.dp(82.0), y: y + ui.dp(24.0), w: cw - ui.dp(140.0), h: ui.dp(28.0) },
                "RustShot Optical Studio · v1.0.1",
                t.text_primary,
                FontKind::PageTitle22,
                TextAlign::Left,
                true,
            );
            ui.text(
                ScreenRect { x: x0 + pad + ui.dp(82.0), y: y + ui.dp(56.0), w: cw - ui.dp(140.0), h: ui.dp(22.0) },
                "纯 Rust + Win32 + tiny-skia 原生构建 · 单文件 ~5.2 MB · 全部功能永久本地离线免费",
                t.text_secondary,
                FontKind::Regular14,
                TextAlign::Left,
                true,
            );
            ui.text(
                ScreenRect { x: x0 + pad + ui.dp(82.0), y: y + ui.dp(82.0), w: cw - ui.dp(140.0), h: ui.dp(20.0) },
                "Per-Monitor-V2 HiDPI 自适应渲染 · 暗房 / 明室双主题 · 默认工作区落盘 D 盘",
                t.text_muted,
                FontKind::Small12,
                TextAlign::Left,
                true,
            );
            y += c3_h + ui.dp(16.0);
        }
    }

    (y, preset_anchor, ai_vendor_anchor)
}


#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, Rgba, RgbaImage};

    fn render_studio_test_png(
        tab: NavTab,
        dark: bool,
        preset: &str,
        high_contrast: bool,
        preset_open: bool,
        with_mock_history: bool,
        dpi_scale: f32,
        w: i32,
        h: i32,
    ) -> RgbaImage {
        let mut cfg = AppConfig::default();
        cfg.general.dark_theme = dark;
        cfg.general.theme_preset = preset.to_string();
        cfg.general.high_contrast = high_contrast;
        let history_items = if with_mock_history {
            let mk_thumb = |r: u8, g: u8, b: u8| {
                RgbaImage::from_fn(240, 140, |x, y| {
                    let dr = ((x as u32 * 40) / 240) as u8;
                    let dg = ((y as u32 * 40) / 140) as u8;
                    Rgba([r.saturating_add(dr), g.saturating_add(dg), b, 255])
                })
            };
            vec![
                (
                    HistoryEntry {
                        id: "1".into(),
                        timestamp: "12-25 15:09:39".into(),
                        width: 1503,
                        height: 347,
                        tag: "长截屏".into(),
                        image_file: "1.png".into(),
                        thumb_file: "1_t.png".into(),
                    },
                    Some(mk_thumb(45, 78, 130)),
                ),
                (
                    HistoryEntry {
                        id: "2".into(),
                        timestamp: "12-25 15:04:03".into(),
                        width: 1191,
                        height: 807,
                        tag: "美化".into(),
                        image_file: "2.png".into(),
                        thumb_file: "2_t.png".into(),
                    },
                    Some(mk_thumb(88, 52, 132)),
                ),
                (
                    HistoryEntry {
                        id: "3".into(),
                        timestamp: "12-25 15:02:23".into(),
                        width: 1080,
                        height: 655,
                        tag: "贴图".into(),
                        image_file: "3.png".into(),
                        thumb_file: "3_t.png".into(),
                    },
                    Some(mk_thumb(28, 108, 128)),
                ),
            ]
        } else {
            Vec::new()
        };
        let st = SettingsState {
            host_hwnd: 0,
            cfg,
            active_tab: tab,
            keybind_sub: KeybindSubTab::Capture,
            dpi_scale,
            scroll_y: 0,
            max_scroll: 0,
            hover_id: None,
            active_text: None,
            recording_hotkey: None,
            reveal_api_key: false,
            preset_dropdown_open: preset_open && tab == NavTab::Optics,
            ai_editor_tab: 0,
            ai_vendor_idx: 2,
            ai_vendor_dropdown_open: preset_open && tab == NavTab::OcrAi,
            ai_advanced_open: false,
            ai_editing_id: None,
            ai_custom_name: "DeepSeek".to_string(),
            ai_fetched_models: Vec::new(),
            ai_fetching_models: false,
            ai_fetch_gen: 0,
            ai_fetch_result: Arc::new(Mutex::new(None)),
            show_onboarding: false,
            onboarding_step: 0,
            toast_msg: None,
            hit_items: Vec::new(),
            history_items,
            saved_himc: HIMC::default(),
            fonts: None,
        };
        let bgra = unsafe {
            let fonts = FontCache::new(dpi_scale, st.cfg.general.ui_font_size);
            let (buf, _, _) = render_studio_frame(&st, &fonts, w, h);
            buf
        };
        let mut rgba = vec![0u8; bgra.len()];
        for i in 0..(w * h) as usize {
            rgba[i * 4] = bgra[i * 4 + 2];
            rgba[i * 4 + 1] = bgra[i * 4 + 1];
            rgba[i * 4 + 2] = bgra[i * 4];
            rgba[i * 4 + 3] = 255;
        }
        ImageBuffer::from_raw(w as u32, h as u32, rgba).unwrap()
    }

    #[test]
    fn test_render_studio_pages_hidpi_and_dual_theme() {
        assert!(create_app_hicon().is_some(), "Brand HICON must render cleanly");
        assert!(THEME_PRESETS.len() >= 18);
        let cases = [
            (NavTab::Optics, true, "default_dark", false, true, false, 1.5, 1680, 1110, "v08_optics_antigravity_dark_dropdown"),
            (NavTab::History, false, "alabaster", false, false, true, 1.5, 1680, 1050, "v08_history_light_polished"),
            (NavTab::OcrAi, true, "nord", false, false, false, 1.5, 1680, 1200, "v085_ocr_ai_dsh_nord"),
            (NavTab::OcrAi, true, "nord", false, true, false, 1.5, 1680, 1200, "v085_ocr_ai_vendor_dropdown"),
        ];
        for (tab, dark, preset, hc, open, mock_h, scale, w, h, name) in cases {
            let img = render_studio_test_png(tab, dark, preset, hc, open, mock_h, scale, w, h);
            assert_eq!(img.dimensions(), (w as u32, h as u32));
            if let Ok(dir) = std::env::var("RUSTSHOT_DUMP_UI_DIR") {
                let _ = std::fs::create_dir_all(&dir);
                let _ = img.save(format!("{}/{}.png", dir, name));
            }
        }

        // Also verify Onboarding Guide Steps 1 & 4 render cleanly with skip button!
        for (step_idx, name) in [(0usize, "v10_onboarding_step1"), (3usize, "v10_onboarding_step4")] {
            let mut cfg = AppConfig::default();
            cfg.general.dark_theme = true;
            cfg.general.theme_preset = "nord".to_string();
            let st = SettingsState {
                host_hwnd: 0,
                cfg,
                active_tab: NavTab::Studio,
                keybind_sub: KeybindSubTab::Capture,
                dpi_scale: 1.5,
                scroll_y: 0,
                max_scroll: 0,
                hover_id: None,
                active_text: None,
                recording_hotkey: None,
                reveal_api_key: false,
                preset_dropdown_open: false,
                ai_editor_tab: 0,
                ai_vendor_idx: 0,
                ai_vendor_dropdown_open: false,
                ai_advanced_open: false,
                ai_editing_id: None,
                ai_custom_name: String::new(),
                ai_fetched_models: Vec::new(),
                ai_fetching_models: false,
                ai_fetch_gen: 0,
                ai_fetch_result: Arc::new(Mutex::new(None)),
                show_onboarding: true,
                onboarding_step: step_idx,
                toast_msg: None,
                hit_items: Vec::new(),
                history_items: Vec::new(),
                saved_himc: HIMC::default(),
                fonts: None,
            };
            let (bgra, hits, _) = unsafe {
                let fonts = FontCache::new(1.5, 14);
                render_studio_frame(&st, &fonts, 1680, 1050)
            };
            assert!(hits.iter().any(|h| h.id == WidgetId::OnboardingSkip));
            assert!(hits.iter().any(|h| h.id == WidgetId::OnboardingNext));
            let mut rgba = vec![0u8; bgra.len()];
            for i in 0..(1680 * 1050) {
                rgba[i * 4] = bgra[i * 4 + 2];
                rgba[i * 4 + 1] = bgra[i * 4 + 1];
                rgba[i * 4 + 2] = bgra[i * 4];
                rgba[i * 4 + 3] = 255;
            }
            let img: RgbaImage = ImageBuffer::from_raw(1680, 1050, rgba).unwrap();
            if let Ok(dir) = std::env::var("RUSTSHOT_DUMP_UI_DIR") {
                let _ = std::fs::create_dir_all(&dir);
                let _ = img.save(format!("{}/{}.png", dir, name));
            }
        }
    }

    #[test]
    fn test_zero_gdi_handle_leak_over_120_studio_frames() {
        use windows::Win32::System::Threading::{GetCurrentProcess, GetGuiResources, GR_GDIOBJECTS};

        let mut cfg = AppConfig::default();
        cfg.general.dark_theme = true;
        cfg.general.theme_preset = "nord".to_string();
        let mut st = SettingsState {
            host_hwnd: 0,
            cfg,
            active_tab: NavTab::Studio,
            keybind_sub: KeybindSubTab::Capture,
            dpi_scale: 1.5,
            scroll_y: 0,
            max_scroll: 0,
            hover_id: None,
            active_text: None,
            recording_hotkey: None,
            reveal_api_key: false,
            preset_dropdown_open: false,
            ai_editor_tab: 0,
            ai_vendor_idx: 2,
            ai_vendor_dropdown_open: false,
            ai_advanced_open: false,
            ai_editing_id: None,
            ai_custom_name: String::new(),
            ai_fetched_models: Vec::new(),
            ai_fetching_models: false,
            ai_fetch_gen: 0,
            ai_fetch_result: Arc::new(Mutex::new(None)),
            show_onboarding: false,
            onboarding_step: 0,
            toast_msg: None,
            hit_items: Vec::new(),
            history_items: Vec::new(),
            saved_himc: HIMC::default(),
            fonts: None,
        };

        let tabs = [
            NavTab::Studio,
            NavTab::History,
            NavTab::Optics,
            NavTab::OcrAi,
            NavTab::Keybinds,
        ];
        unsafe {
            let fonts = FontCache::new(1.5, 14);
            // Warm up GDI subsystem
            for i in 0..5 {
                st.active_tab = tabs[i % tabs.len()];
                let _ = render_studio_frame(&st, &fonts, 1280, 820);
            }
            let proc = GetCurrentProcess();
            let gdi_before = GetGuiResources(proc, GR_GDIOBJECTS);
            let t0 = Instant::now();
            for i in 0..120 {
                st.active_tab = tabs[i % tabs.len()];
                st.show_onboarding = i % 12 == 0;
                st.onboarding_step = (i / 12) % 4;
                st.preset_dropdown_open = st.active_tab == NavTab::Optics && i % 2 == 0;
                let _ = render_studio_frame(&st, &fonts, 1280, 820);
            }
            let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
            let gdi_after = GetGuiResources(proc, GR_GDIOBJECTS);
            let delta = gdi_after as i64 - gdi_before as i64;
            println!(
                "GDI stress benchmark (120 HiDPI Studio frames): before={}, after={}, delta={}, avg={:.2}ms/frame",
                gdi_before,
                gdi_after,
                delta,
                elapsed_ms / 120.0
            );
            assert!(
                delta <= 4,
                "Detected GDI handle leak across 120 frames: before={}, after={} (delta={})",
                gdi_before,
                gdi_after,
                delta
            );
        }
    }
}

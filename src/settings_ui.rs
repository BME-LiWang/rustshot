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

/// Curated Antigravity-inspired Studio theme presets (12 dark + 6 light).
#[derive(Debug, Clone, Copy)]
struct ThemePreset {
    id: &'static str,
    label: &'static str,
    dark: bool,
    canvas: [u8; 3],
    rail: [u8; 3],
    card: [u8; 3],
    accent: [u8; 3],
    fg: [u8; 3],
}

const THEME_PRESETS: &[ThemePreset] = &[
    // --- 12 Dark Presets ---
    ThemePreset { id: "default_dark", label: "默认深色", dark: true, canvas: [7, 7, 8], rail: [12, 12, 14], card: [18, 19, 22], accent: [47, 113, 227], fg: [255, 255, 255] },
    ThemePreset { id: "obsidian", label: "琥珀暗房 (Obsidian)", dark: true, canvas: [15, 17, 23], rail: [19, 22, 30], card: [24, 28, 38], accent: [249, 115, 22], fg: [243, 246, 252] },
    ThemePreset { id: "catppuccin", label: "Catppuccin", dark: true, canvas: [30, 30, 46], rail: [24, 24, 37], card: [37, 38, 56], accent: [203, 166, 247], fg: [205, 214, 244] },
    ThemePreset { id: "dracula", label: "Dracula", dark: true, canvas: [30, 31, 41], rail: [25, 26, 33], card: [40, 42, 54], accent: [189, 147, 249], fg: [248, 248, 242] },
    ThemePreset { id: "everforest", label: "Everforest", dark: true, canvas: [30, 35, 38], rail: [35, 42, 46], card: [45, 53, 59], accent: [167, 192, 128], fg: [211, 198, 170] },
    ThemePreset { id: "gruvbox", label: "Gruvbox Material", dark: true, canvas: [29, 32, 33], rail: [35, 37, 38], card: [42, 43, 43], accent: [231, 138, 78], fg: [212, 190, 152] },
    ThemePreset { id: "monokai", label: "Monokai", dark: true, canvas: [30, 31, 28], rail: [34, 35, 31], card: [42, 43, 37], accent: [166, 226, 46], fg: [248, 248, 242] },
    ThemePreset { id: "nord", label: "Nord", dark: true, canvas: [36, 41, 51], rail: [41, 46, 57], card: [46, 52, 64], accent: [136, 192, 208], fg: [236, 239, 244] },
    ThemePreset { id: "one_dark", label: "One Dark Pro", dark: true, canvas: [33, 37, 43], rail: [28, 31, 36], card: [40, 44, 52], accent: [97, 175, 239], fg: [220, 225, 235] },
    ThemePreset { id: "tokyo_night", label: "Tokyo Night", dark: true, canvas: [22, 22, 30], rail: [26, 27, 38], card: [33, 36, 52], accent: [122, 162, 247], fg: [192, 202, 245] },
    ThemePreset { id: "solarized_dark", label: "Solarized Dark", dark: true, canvas: [0, 43, 54], rail: [3, 49, 61], card: [7, 54, 66], accent: [38, 139, 210], fg: [238, 232, 213] },
    ThemePreset { id: "vesper", label: "Vesper", dark: true, canvas: [16, 16, 16], rail: [20, 20, 20], card: [28, 28, 28], accent: [255, 199, 153], fg: [255, 255, 255] },
    // --- 6 Light Presets ---
    ThemePreset { id: "alabaster", label: "暖白明室 (Alabaster)", dark: false, canvas: [246, 245, 241], rail: [238, 236, 230], card: [255, 255, 255], accent: [234, 88, 12], fg: [20, 21, 26] },
    ThemePreset { id: "crisp_white", label: "极简纯白 (Crisp White)", dark: false, canvas: [245, 247, 250], rail: [236, 239, 244], card: [255, 255, 255], accent: [37, 99, 235], fg: [17, 24, 39] },
    ThemePreset { id: "catppuccin_latte", label: "Catppuccin Latte", dark: false, canvas: [239, 241, 245], rail: [230, 233, 239], card: [255, 255, 255], accent: [136, 57, 239], fg: [36, 40, 56] },
    ThemePreset { id: "solarized_light", label: "Solarized Light", dark: false, canvas: [253, 246, 227], rail: [244, 236, 216], card: [255, 251, 240], accent: [38, 139, 210], fg: [24, 40, 46] },
    ThemePreset { id: "nord_snow", label: "Nord Snow", dark: false, canvas: [236, 239, 244], rail: [227, 232, 240], card: [255, 255, 255], accent: [59, 108, 212], fg: [27, 34, 46] },
    ThemePreset { id: "paper", label: "宣纸柔灰 (Paper)", dark: false, canvas: [243, 242, 238], rail: [234, 232, 225], card: [252, 251, 248], accent: [13, 148, 136], fg: [24, 24, 24] },
];

fn active_preset(cfg: &crate::config::GeneralConfig) -> &'static ThemePreset {
    if let Some(p) = THEME_PRESETS
        .iter()
        .find(|p| p.id == cfg.theme_preset && p.dark == cfg.dark_theme)
    {
        return p;
    }
    if cfg.dark_theme {
        &THEME_PRESETS[1] // Obsidian default for dark
    } else {
        &THEME_PRESETS[12] // Alabaster default for light
    }
}

fn blend_rgb(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 4] {
    let f = t.clamp(0.0, 1.0);
    let r = (a[0] as f32 * (1.0 - f) + b[0] as f32 * f).round().clamp(0.0, 255.0) as u8;
    let g = (a[1] as f32 * (1.0 - f) + b[1] as f32 * f).round().clamp(0.0, 255.0) as u8;
    let bl = (a[2] as f32 * (1.0 - f) + b[2] as f32 * f).round().clamp(0.0, 255.0) as u8;
    [r, g, bl, 255]
}

fn hex_str(c: [u8; 3]) -> String {
    format!("{:02X}{:02X}{:02X}", c[0], c[1], c[2])
}

/// Multi-preset Studio Theme with optional High-Contrast legibility mode.
#[derive(Debug, Clone, Copy)]
struct Theme {
    dark: bool,
    preset_label: &'static str,
    bg_rgb: [u8; 3],
    fg_rgb: [u8; 3],
    accent_rgb: [u8; 3],
    canvas_bg: [u8; 4],
    rail_bg: [u8; 4],
    card_bg: [u8; 4],
    card_alt_bg: [u8; 4],
    card_border: [u8; 4],
    divider: [u8; 4],
    accent: [u8; 4],
    accent_hover: [u8; 4],
    accent_soft: [u8; 4],
    accent_border: [u8; 4],
    accent_on_fill: u32,
    emerald: [u8; 4],
    emerald_soft: [u8; 4],
    danger: [u8; 4],
    danger_soft: [u8; 4],
    hover_bg: [u8; 4],
    input_bg: [u8; 4],
    input_border: [u8; 4],
    track_bg: [u8; 4],
    text_primary: u32,
    text_secondary: u32,
    text_muted: u32,
    text_accent: u32,
    text_emerald: u32,
    text_danger: u32,
}

impl Theme {
    fn from_general(cfg: &crate::config::GeneralConfig) -> Self {
        let p = active_preset(cfg);
        let hc = cfg.high_contrast;
        let ac = p.accent;
        let ac_luma = (ac[0] as u32 * 299 + ac[1] as u32 * 587 + ac[2] as u32 * 114) / 1000;
        let accent_on_fill = if ac_luma > 175 { rgb(18, 20, 26) } else { rgb(255, 255, 255) };

        if p.dark {
            let border_t = if hc { 0.24 } else { 0.14 };
            let div_t = if hc { 0.18 } else { 0.09 };
            let text_sec = if hc {
                blend_rgb(p.fg, p.canvas, 0.12)
            } else {
                blend_rgb(p.fg, p.canvas, 0.22)
            };
            let text_mut = if hc {
                blend_rgb(p.fg, p.canvas, 0.28)
            } else {
                blend_rgb(p.fg, p.canvas, 0.42)
            };
            let text_ac = blend_rgb(ac, [255, 255, 255], 0.18);
            Self {
                dark: true,
                preset_label: p.label,
                bg_rgb: p.canvas,
                fg_rgb: p.fg,
                accent_rgb: ac,
                canvas_bg: [p.canvas[0], p.canvas[1], p.canvas[2], 255],
                rail_bg: [p.rail[0], p.rail[1], p.rail[2], 255],
                card_bg: [p.card[0], p.card[1], p.card[2], 255],
                card_alt_bg: blend_rgb(p.card, [255, 255, 255], 0.06),
                card_border: blend_rgb(p.card, [255, 255, 255], border_t),
                divider: blend_rgb(p.card, [255, 255, 255], div_t),
                accent: [ac[0], ac[1], ac[2], 255],
                accent_hover: blend_rgb(ac, [0, 0, 0], 0.14),
                accent_soft: blend_rgb(p.card, ac, 0.18),
                accent_border: blend_rgb(p.card, ac, 0.56),
                accent_on_fill,
                emerald: [16, 185, 129, 255],
                emerald_soft: blend_rgb(p.card, [16, 185, 129], 0.18),
                danger: [239, 68, 68, 255],
                danger_soft: blend_rgb(p.card, [239, 68, 68], 0.16),
                hover_bg: blend_rgb(p.card, [255, 255, 255], 0.09),
                input_bg: blend_rgb(p.canvas, [0, 0, 0], 0.18),
                input_border: blend_rgb(p.card, [255, 255, 255], if hc { 0.30 } else { 0.18 }),
                track_bg: blend_rgb(p.card, [255, 255, 255], 0.17),
                text_primary: rgb(p.fg[0], p.fg[1], p.fg[2]),
                text_secondary: rgb(text_sec[0], text_sec[1], text_sec[2]),
                text_muted: rgb(text_mut[0], text_mut[1], text_mut[2]),
                text_accent: rgb(text_ac[0], text_ac[1], text_ac[2]),
                text_emerald: rgb(52, 211, 153),
                text_danger: rgb(248, 113, 113),
            }
        } else {
            // High-legibility Light Theme: dark crisp muted/secondary text so hints NEVER fade on white!
            let border_t = if hc { 0.28 } else { 0.15 };
            let div_t = if hc { 0.20 } else { 0.10 };
            let text_sec = if hc {
                blend_rgb(p.fg, p.canvas, 0.08)
            } else {
                blend_rgb(p.fg, p.canvas, 0.18)
            };
            let text_mut = if hc {
                blend_rgb(p.fg, p.canvas, 0.20)
            } else {
                blend_rgb(p.fg, p.canvas, 0.32)
            };
            let text_ac = blend_rgb(ac, [0, 0, 0], 0.12);
            Self {
                dark: false,
                preset_label: p.label,
                bg_rgb: p.canvas,
                fg_rgb: p.fg,
                accent_rgb: ac,
                canvas_bg: [p.canvas[0], p.canvas[1], p.canvas[2], 255],
                rail_bg: [p.rail[0], p.rail[1], p.rail[2], 255],
                card_bg: [p.card[0], p.card[1], p.card[2], 255],
                card_alt_bg: blend_rgb(p.card, p.fg, 0.05),
                card_border: blend_rgb(p.card, p.fg, border_t),
                divider: blend_rgb(p.card, p.fg, div_t),
                accent: [ac[0], ac[1], ac[2], 255],
                accent_hover: blend_rgb(ac, [0, 0, 0], 0.16),
                accent_soft: blend_rgb(p.card, ac, 0.12),
                accent_border: blend_rgb(p.card, ac, 0.45),
                accent_on_fill,
                emerald: [5, 150, 105, 255],
                emerald_soft: blend_rgb(p.card, [5, 150, 105], 0.12),
                danger: [220, 38, 38, 255],
                danger_soft: blend_rgb(p.card, [220, 38, 38], 0.09),
                hover_bg: blend_rgb(p.card, p.fg, 0.08),
                input_bg: blend_rgb(p.canvas, [255, 255, 255], 0.65),
                input_border: blend_rgb(p.card, p.fg, if hc { 0.35 } else { 0.22 }),
                track_bg: blend_rgb(p.card, p.fg, 0.22),
                text_primary: rgb(p.fg[0], p.fg[1], p.fg[2]),
                text_secondary: rgb(text_sec[0], text_sec[1], text_sec[2]),
                text_muted: rgb(text_mut[0], text_mut[1], text_mut[2]),
                text_accent: rgb(text_ac[0], text_ac[1], text_ac[2]),
                text_emerald: rgb(4, 120, 87),
                text_danger: rgb(185, 28, 28),
            }
        }
    }
}

const BORDER_PALETTE: &[(&str, [u8; 3])] = &[
    ("#F97316", [249, 115, 22]),
    ("#38BDF8", [56, 189, 248]),
    ("#10B981", [16, 185, 129]),
    ("#EAB308", [234, 179, 8]),
    ("#F43F5E", [244, 63, 94]),
    ("#A855F7", [168, 85, 247]),
];

/// Built-in mainstream AI provider catalog (inspired by dsh's clean provider picker).
#[derive(Debug, Clone, Copy)]
struct AiVendorSpec {
    id: &'static str,
    label: &'static str,
    tag: &'static str,
    protocol: &'static str,
    default_endpoint: &'static str,
    default_model: &'static str,
    key_hint: &'static str,
    dot_rgb: [u8; 3],
}

const AI_VENDOR_CATALOG: &[AiVendorSpec] = &[
    AiVendorSpec {
        id: "openai",
        label: "OpenAI",
        tag: "GPT-4o / GPT-4.1",
        protocol: "openai",
        default_endpoint: "https://api.openai.com/v1/chat/completions",
        default_model: "gpt-4o-mini",
        key_hint: "输入 API 密钥，或填 $OPENAI_API_KEY",
        dot_rgb: [16, 163, 127],
    },
    AiVendorSpec {
        id: "gemini",
        label: "Google Gemini",
        tag: "Gemini 2.5 Flash",
        protocol: "gemini",
        default_endpoint: "https://generativelanguage.googleapis.com/v1beta",
        default_model: "gemini-2.5-flash",
        key_hint: "输入 API 密钥，或填 $GEMINI_API_KEY",
        dot_rgb: [66, 133, 244],
    },
    AiVendorSpec {
        id: "deepseek",
        label: "DeepSeek",
        tag: "DeepSeek API",
        protocol: "openai",
        default_endpoint: "https://api.deepseek.com/v1/chat/completions",
        default_model: "deepseek-chat",
        key_hint: "输入 API 密钥，或填 $DEEPSEEK_API_KEY",
        dot_rgb: [77, 107, 254],
    },
    AiVendorSpec {
        id: "qwen",
        label: "通义千问 (Qwen)",
        tag: "阿里云百炼",
        protocol: "openai",
        default_endpoint: "https://dashscope.aliyuncs.com/compatible-mode/v1/chat/completions",
        default_model: "qwen-vl-max-latest",
        key_hint: "输入 API 密钥，或填 $DASHSCOPE_API_KEY",
        dot_rgb: [115, 103, 240],
    },
    AiVendorSpec {
        id: "kimi",
        label: "Kimi (Moonshot)",
        tag: "月之暗面",
        protocol: "openai",
        default_endpoint: "https://api.moonshot.cn/v1/chat/completions",
        default_model: "moonshot-v1-8k-vision-preview",
        key_hint: "输入 API 密钥，或填 $MOONSHOT_API_KEY",
        dot_rgb: [56, 189, 248],
    },
    AiVendorSpec {
        id: "zhipu",
        label: "智谱清言 (GLM)",
        tag: "GLM-4V 视觉",
        protocol: "openai",
        default_endpoint: "https://open.bigmodel.cn/api/paas/v4/chat/completions",
        default_model: "glm-4v-flash",
        key_hint: "输入 API 密钥，或填 $ZHIPU_API_KEY",
        dot_rgb: [99, 102, 241],
    },
    AiVendorSpec {
        id: "openrouter",
        label: "OpenRouter",
        tag: "多模型聚合网关",
        protocol: "openai",
        default_endpoint: "https://openrouter.ai/api/v1/chat/completions",
        default_model: "google/gemini-2.5-flash",
        key_hint: "输入 API 密钥，或填 $OPENROUTER_API_KEY",
        dot_rgb: [168, 85, 247],
    },
    AiVendorSpec {
        id: "siliconflow",
        label: "硅基流动 (SiliconFlow)",
        tag: "国内高速视觉模型",
        protocol: "openai",
        default_endpoint: "https://api.siliconflow.cn/v1/chat/completions",
        default_model: "Qwen/Qwen2.5-VL-72B-Instruct",
        key_hint: "输入 API 密钥，或填 $SILICONFLOW_API_KEY",
        dot_rgb: [236, 72, 153],
    },
    AiVendorSpec {
        id: "groq",
        label: "Groq",
        tag: "Llama 4 极速推理",
        protocol: "openai",
        default_endpoint: "https://api.groq.com/openai/v1/chat/completions",
        default_model: "meta-llama/llama-4-scout-17b-16e-instruct",
        key_hint: "输入 API 密钥，或填 $GROQ_API_KEY",
        dot_rgb: [249, 115, 22],
    },
    AiVendorSpec {
        id: "minimax",
        label: "MiniMax",
        tag: "MiniMax 开放平台",
        protocol: "openai",
        default_endpoint: "https://api.minimax.chat/v1/text/chatcompletion_v2",
        default_model: "MiniMax-Text-01",
        key_hint: "输入 API 密钥，或填 $MINIMAX_API_KEY",
        dot_rgb: [234, 179, 8],
    },
    AiVendorSpec {
        id: "ollama",
        label: "Ollama / 本地服务",
        tag: "本机私有部署",
        protocol: "openai",
        default_endpoint: "http://127.0.0.1:11434/v1/chat/completions",
        default_model: "qwen2.5vl",
        key_hint: "本地服务可留空（如设置了鉴权则填入密钥）",
        dot_rgb: [34, 197, 94],
    },
];

fn detect_ai_vendor_from_config(ai: &crate::config::AiConfig) -> (u8, usize, String) {
    let ep = ai.endpoint.to_ascii_lowercase();
    if ai.provider.eq_ignore_ascii_case("gemini") || ep.contains("generativelanguage.googleapis.com") {
        return (0, 1, "Google Gemini".to_string());
    }
    let host_checks: &[(&str, usize)] = &[
        ("api.openai.com", 0),
        ("api.deepseek.com", 2),
        ("dashscope.aliyuncs.com", 3),
        ("api.moonshot.cn", 4),
        ("open.bigmodel.cn", 5),
        ("openrouter.ai", 6),
        ("api.siliconflow.cn", 7),
        ("api.groq.com", 8),
        ("api.minimax.chat", 9),
        ("127.0.0.1:11434", 10),
        ("localhost:11434", 10),
    ];
    for &(needle, idx) in host_checks {
        if ep.contains(needle) {
            return (0, idx, AI_VENDOR_CATALOG[idx].label.to_string());
        }
    }
    if ep.is_empty() {
        (0, 0, "OpenAI".to_string())
    } else {
        let host = ep
            .split("://")
            .nth(1)
            .unwrap_or(&ep)
            .split('/')
            .next()
            .unwrap_or("自定义 API");
        (1, 0, format!("自定义 · {}", host))
    }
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
    ai_fetch_result: Arc<Mutex<Option<Result<Vec<String>, String>>>>,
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
                st.ai_fetching_models = false;
                let fetched = st.ai_fetch_result.lock().ok().and_then(|mut g| g.take());
                if let Some(res) = fetched {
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
            if st.ai_fetching_models {
                return;
            }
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
                    *g = Some(res);
                }
                unsafe {
                    let _ = PostMessageW(HWND(hwnd_raw as _), WM_AI_MODELS_DONE, WPARAM(0), LPARAM(0));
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

/// Draw a thumbnail `RgbaImage` aspect-ratio-fitted and centered inside `well` on `pm`!
fn blit_rgba_thumb_into_pixmap(pm: &mut Pixmap, thumb: &RgbaImage, well: ScreenRect) {
    let sw = thumb.width().max(1);
    let sh = thumb.height().max(1);
    let max_w = (well.w - 8).max(1) as f32;
    let max_h = (well.h - 8).max(1) as f32;
    let sc = (max_w / sw as f32).min(max_h / sh as f32).min(1.0);
    let dw = (sw as f32 * sc).round().max(1.0) as i32;
    let dh = (sh as f32 * sc).round().max(1.0) as i32;
    let ox = well.x + (well.w - dw) / 2;
    let oy = well.y + (well.h - dh) / 2;

    let pm_w = pm.width() as i32;
    let pm_h = pm.height() as i32;
    let dst = pm.data_mut();
    let src = thumb.as_raw();

    for dy in 0..dh {
        let py = oy + dy;
        if py < 0 || py >= pm_h {
            continue;
        }
        let sy = ((dy as f32 / dh as f32) * sh as f32).floor().min((sh - 1) as f32) as usize;
        for dx in 0..dw {
            let px = ox + dx;
            if px < 0 || px >= pm_w {
                continue;
            }
            let sx = ((dx as f32 / dw as f32) * sw as f32).floor().min((sw - 1) as f32) as usize;
            let si = (sy * sw as usize + sx) * 4;
            let di = (py as usize * pm_w as usize + px as usize) * 4;
            dst[di] = src[si];
            dst[di + 1] = src[si + 1];
            dst[di + 2] = src[si + 2];
            dst[di + 3] = 255;
        }
    }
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

fn rgb(r: u8, g: u8, b: u8) -> u32 {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

fn parse_hex_rgb(hex: &str) -> [u8; 3] {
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

/// Composite a sleek 4-step interactive onboarding modal directly over the dimmed live Studio frame.
unsafe fn render_onboarding_modal_onto_bgra(
    dst_bgra: &mut [u8],
    st: &SettingsState,
    theme: Theme,
    fonts: &FontCache,
    w: i32,
    h: i32,
) -> Vec<HitItem> {
    let s = st.dpi_scale.clamp(1.0, 3.0);
    let mut ui = UiBuilder::new(w, h, s, theme, 0, h);

    // Translucent backdrop veil
    let veil_a = if theme.dark { 172 } else { 118 };
    ui.pm.fill(Color::from_rgba8(8, 12, 20, veil_a));

    let mw = (w - ui.dp(64.0)).min(ui.dp(700.0)).max(ui.dp(460.0));
    let mh = (h - ui.dp(64.0)).min(ui.dp(520.0)).max(ui.dp(420.0));
    let mx = (w - mw) / 2;
    let my = (h - mh) / 2;
    let mr = ScreenRect { x: mx, y: my, w: mw, h: mh };

    // Deep floating modal elevation shadow + card body
    let sh1 = ui.dp(8.0);
    let sh2 = ui.dp(3.0);
    ui.fill_rect(
        ScreenRect { x: mx - sh1, y: my + sh1, w: mw + sh1 * 2, h: mh + sh1 },
        [0, 0, 0, if theme.dark { 115 } else { 42 }],
        20.0,
    );
    ui.fill_rect(
        ScreenRect { x: mx - sh2, y: my + sh2, w: mw + sh2 * 2, h: mh + sh2 },
        [0, 0, 0, if theme.dark { 85 } else { 28 }],
        18.0,
    );
    ui.fill_rect(mr, theme.card_bg, 16.0);
    ui.stroke_rect(mr, theme.card_border, 16.0, 1.2);

    let pad = ui.dp(26.0);
    let step = st.onboarding_step.min(3);

    // Modal Header: Step badge + clickable progress dots + "跳过引导" button
    let badge_r = ScreenRect { x: mx + pad, y: my + ui.dp(20.0), w: ui.dp(92.0), h: ui.dp(26.0) };
    ui.fill_rect(badge_r, theme.accent_soft, 13.0);
    ui.stroke_rect(badge_r, theme.accent_border, 13.0, 1.0);
    ui.text(
        badge_r,
        format!("引导 {} / 4", step + 1),
        theme.text_accent,
        FontKind::Small12,
        TextAlign::Center,
        false,
    );

    // Progress dots (clickable to jump to any step)
    let dot_total_w = ui.dp(96.0);
    let dot_x0 = mx + (mw - dot_total_w) / 2;
    let dot_y = my + ui.dp(29.0);
    for i in 0..4 {
        let is_cur = i == step;
        let dw = if is_cur { ui.dp(24.0) } else { ui.dp(10.0) };
        let dx = dot_x0 + i as i32 * ui.dp(22.0) + if i > step { ui.dp(12.0) } else { 0 };
        let dr = ScreenRect { x: dx, y: dot_y, w: dw, h: ui.dp(8.0) };
        ui.fill_rect(dr, if is_cur { theme.accent } else { theme.track_bg }, 4.0);
        ui.hit(
            ScreenRect { x: dx - ui.dp(4.0), y: dot_y - ui.dp(8.0), w: dw + ui.dp(8.0), h: ui.dp(24.0) },
            WidgetId::OnboardingJump(i),
            false,
            false,
        );
    }

    // Always-visible Top-Right "跳过引导" button!
    let skip_w = ui.dp(96.0);
    let skip_r = ScreenRect { x: mx + mw - pad - skip_w, y: my + ui.dp(18.0), w: skip_w, h: ui.dp(30.0) };
    ui.draw_button(skip_r, "跳过引导", BtnStyle::Ghost, WidgetId::OnboardingSkip, st.hover_id, false);

    ui.hline(mx + pad, mx + mw - pad, my + ui.dp(60.0), theme.divider);

    // Visual Hero Illustration Banner inside modal
    let ill_r = ScreenRect {
        x: mx + pad,
        y: my + ui.dp(74.0),
        w: mw - pad * 2,
        h: ui.dp(136.0),
    };
    ui.fill_rect(ill_r, theme.card_alt_bg, 12.0);
    ui.stroke_rect(ill_r, theme.divider, 12.0, 1.0);
    draw_onboarding_illustration(&mut ui, ill_r, step, st);

    // Step Title & Subtitle
    let (title, subtitle) = match step {
        0 => (
            "欢迎使用 RustShot Optical Studio",
            "纯 Rust 原生打造 · 单文件 ~5.2 MB · 全部专业功能永久本地免费",
        ),
        1 => (
            "智能框选、矢量精修与长截屏",
            "悬停吸附子控件、端点拖拽微调、手滚长截屏与零依赖 MP4/GIF 录屏",
        ),
        2 => (
            "贴图划词、离线 OCR 与流式视觉 AI",
            "贴图直接拖选复制文字，内置 11 家主流 AI 厂商目录，支持中/英/日互译",
        ),
        _ => (
            "按您的习惯完成快速定制",
            "现在就可以切换主题或开机自启，点击完成即可随时按快捷键截屏",
        ),
    };
    let text_y = ill_r.bottom() + ui.dp(16.0);
    ui.text(
        ScreenRect { x: mx + pad, y: text_y, w: mw - pad * 2, h: ui.dp(28.0) },
        title,
        theme.text_primary,
        FontKind::PageTitle22,
        TextAlign::Left,
        false,
    );
    ui.text(
        ScreenRect { x: mx + pad, y: text_y + ui.dp(30.0), w: mw - pad * 2, h: ui.dp(20.0) },
        subtitle,
        theme.text_muted,
        FontKind::Regular14,
        TextAlign::Left,
        false,
    );

    // Step Content Body
    let body_y = text_y + ui.dp(62.0);
    let inner_w = mw - pad * 2;
    if step < 3 {
        let bullets: &[(&str, &str)] = match step {
            0 => &[
                ("全局一键唤起", &format!("按 {} 区域截屏 · {} 剪贴板贴图 · {} 快速离线 OCR", st.cfg.hotkeys.capture, st.cfg.hotkeys.pin_clipboard, st.cfg.hotkeys.quick_ocr)),
                ("自由拖拽高分工具栏", "截屏工具条支持按左侧手柄自由拖动，免切输入法单键直达所有功能"),
                ("100% 本地隐私与便携", "所有截图历史与配置均落盘于本地目录，不上传数据、无付费解锁弹窗"),
            ],
            1 => &[
                ("UIA 子控件级捕捉", "悬停自动吸附按钮/卡片/聊天气泡，滚动鼠标滚轮可自由切换父子层级"),
                ("矢量端点微调 & 升级文字", "画完箭头/矩形直接拖圆柄改大小（Shift 吸附 45°），文字支持本机字体字形预览"),
                ("长截屏 (L) & 录屏 (G)", "手动滚轮控制长截屏范围并自动去重顶底栏；录屏直出原生 H.264 MP4 或 GIF"),
            ],
            _ => &[
                ("贴图直接划词复制", "贴图置顶后无需切工具即可直接拖选文字复制，按 E 二次标注、B 一键美化"),
                ("Windows 原生离线 OCR", "断网也能秒提中/英/日文字，并内置本地二维码解码与 40 条历史归档"),
                ("多服务商流式视觉 AI", "在「OCR 与 AI」选 OpenAI / Gemini / DeepSeek / 通义千问等，填密钥即可 0ms 流式翻译"),
            ],
        };
        for (i, &(head, desc)) in bullets.iter().enumerate() {
            let ry = body_y + i as i32 * ui.dp(44.0);
            let dot_x = (mx + pad + ui.dp(7.0)) as f32;
            let dot_y = (ry + ui.dp(11.0)) as f32;
            let dr = ui.dpf(4.2);
            fill_circle(&mut ui.pm, dot_x, dot_y, dr, theme.accent);
            ui.text(
                ScreenRect { x: mx + pad + ui.dp(20.0), y: ry, w: inner_w - ui.dp(20.0), h: ui.dp(20.0) },
                head,
                theme.text_primary,
                FontKind::Medium14,
                TextAlign::Left,
                false,
            );
            ui.text(
                ScreenRect { x: mx + pad + ui.dp(20.0), y: ry + ui.dp(20.0), w: inner_w - ui.dp(20.0), h: ui.dp(18.0) },
                desc,
                theme.text_secondary,
                FontKind::Small12,
                TextAlign::Left,
                false,
            );
        }
    } else {
        // Step 4: Live Interactive Quick-Setup Controls!
        // Row 1: Theme switcher (live preview behind the modal!)
        let r1 = ScreenRect { x: mx + pad, y: body_y, w: inner_w, h: ui.dp(54.0) };
        ui.fill_rect(r1, theme.card_alt_bg, 10.0);
        ui.stroke_rect(r1, theme.divider, 10.0, 1.0);
        ui.text(
            ScreenRect { x: r1.x + ui.dp(14.0), y: r1.y + ui.dp(7.0), w: inner_w - ui.dp(230.0), h: ui.dp(22.0) },
            "外观风格（稍后可在「视觉与捕获」切换 18 套预设）",
            theme.text_primary,
            FontKind::Medium14,
            TextAlign::Left,
            false,
        );
        ui.text(
            ScreenRect { x: r1.x + ui.dp(14.0), y: r1.y + ui.dp(29.0), w: inner_w - ui.dp(230.0), h: ui.dp(18.0) },
            "切换后背景界面即时预览，支持 ClearType 高对比度优化",
            theme.text_muted,
            FontKind::Small12,
            TextAlign::Left,
            false,
        );
        ui.draw_segmented(
            r1.right() - ui.dp(204.0),
            r1.y + ui.dp(9.0),
            &[
                ("暗房深色", WidgetId::SetTheme(true), st.cfg.general.dark_theme),
                ("明室暖白", WidgetId::SetTheme(false), !st.cfg.general.dark_theme),
            ],
            92.0,
            st.hover_id,
            false,
        );

        // Row 2: Auto-start toggle
        let r2 = ScreenRect { x: mx + pad, y: body_y + ui.dp(66.0), w: inner_w, h: ui.dp(54.0) };
        ui.fill_rect(r2, theme.card_alt_bg, 10.0);
        ui.stroke_rect(r2, theme.divider, 10.0, 1.0);
        ui.text(
            ScreenRect { x: r2.x + ui.dp(14.0), y: r2.y + ui.dp(7.0), w: inner_w - ui.dp(90.0), h: ui.dp(22.0) },
            "随 Windows 开机静默启动",
            theme.text_primary,
            FontKind::Medium14,
            TextAlign::Left,
            false,
        );
        ui.text(
            ScreenRect { x: r2.x + ui.dp(14.0), y: r2.y + ui.dp(29.0), w: inner_w - ui.dp(90.0), h: ui.dp(18.0) },
            "登录后自动常驻系统托盘，随时按 F1 即刻截屏",
            theme.text_muted,
            FontKind::Small12,
            TextAlign::Left,
            false,
        );
        let sw_w = ui.dp(44.0);
        let sw_h = ui.dp(24.0);
        let sw_x = r2.right() - ui.dp(16.0) - sw_w;
        let sw_y = r2.y + (r2.h - sw_h) / 2;
        let checked = st.cfg.general.auto_start;
        ui.fill_rect(ScreenRect { x: sw_x, y: sw_y, w: sw_w, h: sw_h }, if checked { theme.accent } else { theme.track_bg }, 12.0);
        let kr = ui.dpf(8.5);
        let kcx = if checked { (sw_x + sw_w) as f32 - ui.dpf(12.0) } else { sw_x as f32 + ui.dpf(12.0) };
        let kcy = sw_y as f32 + sw_h as f32 * 0.5;
        fill_circle(&mut ui.pm, kcx, kcy, kr, [255, 255, 255, 255]);
        ui.hit(r2, WidgetId::ToggleAutoStart, false, false);
    }

    // Modal Footer: Prev / Next or Finish CTA
    let foot_y = my + mh - ui.dp(62.0);
    ui.hline(mx + pad, mx + mw - pad, foot_y, theme.divider);

    let btn_y = foot_y + ui.dp(14.0);
    let btn_h = ui.dp(36.0);
    if step > 0 {
        ui.draw_button(
            ScreenRect { x: mx + pad, y: btn_y, w: ui.dp(104.0), h: btn_h },
            "← 上一步",
            BtnStyle::Ghost,
            WidgetId::OnboardingPrev,
            st.hover_id,
            false,
        );
    } else {
        ui.text(
            ScreenRect { x: mx + pad, y: btn_y, w: ui.dp(280.0), h: btn_h },
            "提示：方向键可翻页 · Esc 随时跳过",
            theme.text_muted,
            FontKind::Small12,
            TextAlign::Left,
            false,
        );
    }

    let next_w = if step == 3 { ui.dp(146.0) } else { ui.dp(116.0) };
    let next_lbl = if step == 3 { "立即开始使用 ✓" } else { "下一步 →" };
    ui.draw_button(
        ScreenRect { x: mx + mw - pad - next_w, y: btn_y, w: next_w, h: btn_h },
        next_lbl,
        BtnStyle::Primary,
        WidgetId::OnboardingNext,
        st.hover_id,
        false,
    );

    // Alpha-blend modal pixmap over the live Studio BGRA buffer, then draw crisp modal ClearType labels!
    composite_overlay_pixmap_and_text_onto_bgra(dst_bgra, &ui.pm, &ui.texts, fonts, w, h);
    ui.hits
}

/// Custom `tiny-skia` vector mini-illustrations for each onboarding step.
fn draw_onboarding_illustration(ui: &mut UiBuilder, r: ScreenRect, step: usize, st: &SettingsState) {
    let t = ui.theme;
    match step {
        0 => {
            // Hero Brand Logo + 3 Floating Hotkey Keycap Chips
            let lsz = ui.dpf(64.0);
            let lx = (r.x + ui.dp(36.0)) as f32;
            let ly = r.y as f32 + (r.h as f32 - lsz) * 0.5;
            draw_brand_logo(&mut ui.pm, lx, ly, lsz);

            let chips = [
                (st.cfg.hotkeys.capture.as_str(), "区域截屏与标注"),
                (st.cfg.hotkeys.pin_clipboard.as_str(), "剪贴板置顶贴图"),
                (st.cfg.hotkeys.quick_ocr.as_str(), "本地离线 OCR"),
            ];
            let chip_w = ui.dp(156.0);
            let gap = ui.dp(12.0);
            let start_x = r.x + ui.dp(126.0);
            let cy = r.y + ui.dp(28.0);
            for (i, &(hk, lbl)) in chips.iter().enumerate() {
                let cx = start_x + i as i32 * (chip_w + gap);
                if cx + chip_w > r.right() - ui.dp(12.0) {
                    break;
                }
                let cr = ScreenRect { x: cx, y: cy, w: chip_w, h: ui.dp(80.0) };
                ui.fill_rect(cr, t.card_bg, 10.0);
                ui.stroke_rect(cr, t.card_border, 10.0, 1.0);
                let kr = ScreenRect { x: cx + ui.dp(14.0), y: cy + ui.dp(14.0), w: ui.dp(68.0), h: ui.dp(24.0) };
                ui.fill_rect(kr, t.accent_soft, 6.0);
                ui.stroke_rect(kr, t.accent_border, 6.0, 1.0);
                ui.text(kr, hk, t.text_accent, FontKind::Mono13, TextAlign::Center, false);
                ui.text(
                    ScreenRect { x: cx + ui.dp(14.0), y: cy + ui.dp(46.0), w: chip_w - ui.dp(28.0), h: ui.dp(20.0) },
                    lbl,
                    t.text_primary,
                    FontKind::Small12,
                    TextAlign::Left,
                    false,
                );
            }
        }
        1 => {
            // Mini Selection Box + Vector Arrow with Endpoint Handles + Text Style Pill
            let box_r = ScreenRect { x: r.x + ui.dp(34.0), y: r.y + ui.dp(20.0), w: ui.dp(230.0), h: ui.dp(96.0) };
            ui.fill_rect(box_r, t.card_bg, 8.0);
            ui.stroke_rect(box_r, t.accent, 8.0, 2.0);
            // Vector arrow with dual endpoint handles inside mock box
            let ax0 = (box_r.x + ui.dp(34.0)) as f32;
            let ay0 = (box_r.y + ui.dp(68.0)) as f32;
            let ax1 = (box_r.x + ui.dp(174.0)) as f32;
            let ay1 = (box_r.y + ui.dp(30.0)) as f32;
            let mut pb = PathBuilder::new();
            pb.move_to(ax0, ay0);
            pb.line_to(ax1, ay1);
            if let Some(p) = pb.finish() {
                let mut paint = Paint::default();
                paint.anti_alias = true;
                paint.set_color(Color::from_rgba8(239, 68, 68, 255));
                let mut st_l = Stroke::default();
                st_l.width = ui.dpf(3.0);
                st_l.line_cap = LineCap::Round;
                ui.pm.stroke_path(&p, &paint, &st_l, Transform::identity(), None);
            }
            let hr = ui.dpf(5.5);
            for (hx, hy) in [(ax0, ay0), (ax1, ay1)] {
                fill_circle(&mut ui.pm, hx, hy, hr, [255, 255, 255, 255]);
                let mut spaint = Paint::default();
                spaint.anti_alias = true;
                spaint.set_color(Color::from_rgba8(t.accent[0], t.accent[1], t.accent[2], 255));
                if let Some(cp) = PathBuilder::from_circle(hx, hy, hr) {
                    let mut st_c = Stroke::default();
                    st_c.width = ui.dpf(1.8);
                    ui.pm.stroke_path(&cp, &spaint, &st_c, Transform::identity(), None);
                }
            }

            // Right mini toolbar badges
            let pills = ["B  I  T  宋体 ⌄", "Shift 吸附 45°", "L 长截屏 · G 录屏"];
            for (i, lbl) in pills.iter().enumerate() {
                let pr = ScreenRect {
                    x: box_r.right() + ui.dp(28.0),
                    y: r.y + ui.dp(20.0) + i as i32 * ui.dp(34.0),
                    w: (r.right() - box_r.right() - ui.dp(56.0)).max(ui.dp(140.0)),
                    h: ui.dp(28.0),
                };
                ui.fill_rect(pr, t.card_bg, 7.0);
                ui.stroke_rect(pr, t.card_border, 7.0, 1.0);
                ui.text(pr, *lbl, t.text_primary, FontKind::Small12, TextAlign::Center, false);
            }
        }
        2 => {
            // Pinned Card with Highlighted Selectable Text + AI Streaming Bubble
            let pin_r = ScreenRect { x: r.x + ui.dp(32.0), y: r.y + ui.dp(20.0), w: ui.dp(250.0), h: ui.dp(96.0) };
            ui.fill_rect(pin_r, t.card_bg, 10.0);
            ui.stroke_rect(pin_r, t.accent_border, 10.0, 1.2);
            ui.fill_rect(
                ScreenRect { x: pin_r.x + ui.dp(14.0), y: pin_r.y + ui.dp(16.0), w: ui.dp(168.0), h: ui.dp(22.0) },
                [56, 189, 248, 75],
                4.0,
            );
            ui.text(
                ScreenRect { x: pin_r.x + ui.dp(18.0), y: pin_r.y + ui.dp(16.0), w: pin_r.w - ui.dp(28.0), h: ui.dp(22.0) },
                "贴图上直接拖选文字复制",
                t.text_primary,
                FontKind::Small12,
                TextAlign::Left,
                false,
            );
            ui.text(
                ScreenRect { x: pin_r.x + ui.dp(18.0), y: pin_r.y + ui.dp(46.0), w: pin_r.w - ui.dp(28.0), h: ui.dp(20.0) },
                "E 原地标注 · B 美化 · Ctrl+T 穿透",
                t.text_muted,
                FontKind::Small12,
                TextAlign::Left,
                false,
            );

            let ai_r = ScreenRect {
                x: pin_r.right() + ui.dp(22.0),
                y: r.y + ui.dp(20.0),
                w: (r.right() - pin_r.right() - ui.dp(54.0)).max(ui.dp(160.0)),
                h: ui.dp(96.0),
            };
            ui.fill_rect(ai_r, t.card_bg, 10.0);
            ui.stroke_rect(ai_r, t.emerald, 10.0, 1.2);
            ui.text(
                ScreenRect { x: ai_r.x + ui.dp(16.0), y: ai_r.y + ui.dp(16.0), w: ai_r.w - ui.dp(32.0), h: ui.dp(22.0) },
                "✦ 0ms 流式视觉 AI",
                t.text_emerald,
                FontKind::Medium14,
                TextAlign::Left,
                false,
            );
            ui.text(
                ScreenRect { x: ai_r.x + ui.dp(16.0), y: ai_r.y + ui.dp(44.0), w: ai_r.w - ui.dp(32.0), h: ui.dp(20.0) },
                "简体中文 / English / 日本語 互译",
                t.text_primary,
                FontKind::Small12,
                TextAlign::Left,
                false,
            );
            ui.text(
                ScreenRect { x: ai_r.x + ui.dp(16.0), y: ai_r.y + ui.dp(66.0), w: ai_r.w - ui.dp(32.0), h: ui.dp(20.0) },
                "公式 LaTeX · 表格 CSV · 11 家主流厂商",
                t.text_muted,
                FontKind::Small12,
                TextAlign::Left,
                false,
            );
        }
        _ => {
            // Theme Preset Palette Row Showcase
            ui.text(
                ScreenRect { x: r.x + ui.dp(24.0), y: r.y + ui.dp(16.0), w: r.w - ui.dp(48.0), h: ui.dp(22.0) },
                "内置 18 套深/浅精选主题预设 · 支持高对比度与自定义字号",
                t.text_secondary,
                FontKind::Medium14,
                TextAlign::Center,
                false,
            );
            let sample_indices = [0, 1, 2, 3, 7, 9, 12, 13];
            let sw_w = ui.dp(58.0);
            let sw_h = ui.dp(54.0);
            let gap = ui.dp(12.0);
            let total_w = sample_indices.len() as i32 * sw_w + (sample_indices.len() as i32 - 1) * gap;
            let sx0 = r.x + (r.w - total_w) / 2;
            let sy = r.y + ui.dp(54.0);
            for (i, &pidx) in sample_indices.iter().enumerate() {
                let p = &THEME_PRESETS[pidx];
                let sr = ScreenRect { x: sx0 + i as i32 * (sw_w + gap), y: sy, w: sw_w, h: sw_h };
                ui.fill_rect(sr, [p.canvas[0], p.canvas[1], p.canvas[2], 255], 10.0);
                ui.stroke_rect(sr, t.card_border, 10.0, 1.0);
                let cx = (sr.x + sr.w / 2) as f32;
                let cy = (sr.y + sr.h / 2) as f32;
                let rad = ui.dpf(11.0);
                fill_circle(&mut ui.pm, cx, cy, rad, [p.accent[0], p.accent[1], p.accent[2], 255]);
            }
        }
    }
}

/// Alpha-blend a premultiplied `tiny-skia` overlay pixmap over an existing BGRA buffer, then draw GDI text on top.
unsafe fn composite_overlay_pixmap_and_text_onto_bgra(
    dst_bgra: &mut [u8],
    pm: &Pixmap,
    texts: &[TextDraw],
    fonts: &FontCache,
    w: i32,
    h: i32,
) {
    let raw = pm.data();
    let total_px = (w * h) as usize;
    for i in 0..total_px {
        let sa = raw[i * 4 + 3] as u32;
        if sa == 0 {
            continue;
        }
        let sr = raw[i * 4] as u32;
        let sg = raw[i * 4 + 1] as u32;
        let sb = raw[i * 4 + 2] as u32;
        if sa == 255 {
            dst_bgra[i * 4] = sb as u8;
            dst_bgra[i * 4 + 1] = sg as u8;
            dst_bgra[i * 4 + 2] = sr as u8;
            dst_bgra[i * 4 + 3] = 255;
        } else {
            let inv = 255 - sa;
            let db = dst_bgra[i * 4] as u32;
            let dg = dst_bgra[i * 4 + 1] as u32;
            let dr = dst_bgra[i * 4 + 2] as u32;
            dst_bgra[i * 4] = (sb + (db * inv) / 255).min(255) as u8;
            dst_bgra[i * 4 + 1] = (sg + (dg * inv) / 255).min(255) as u8;
            dst_bgra[i * 4 + 2] = (sr + (dr * inv) / 255).min(255) as u8;
            dst_bgra[i * 4 + 3] = 255;
        }
    }

    if texts.is_empty() {
        return;
    }

    let screen_dc = GetDC(None);
    let mem_dc = CreateCompatibleDC(screen_dc);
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
    let mut bits_ptr: *mut std::ffi::c_void = std::ptr::null_mut();
    if let Ok(hbm) = CreateDIBSection(screen_dc, &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0) {
        let old_bm = SelectObject(mem_dc, hbm);
        let buf = std::slice::from_raw_parts_mut(bits_ptr as *mut u8, total_px * 4);
        buf.copy_from_slice(dst_bgra);
        SetBkMode(mem_dc, TRANSPARENT);
        for td in texts {
            draw_gdi_label(mem_dc, fonts, td);
        }
        dst_bgra.copy_from_slice(buf);
        SelectObject(mem_dc, old_bm);
        let _ = DeleteObject(hbm);
    }
    let _ = DeleteDC(mem_dc);
    let _ = ReleaseDC(None, screen_dc);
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
            let card2_h = ui.dp(276.0);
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
                "RustShot Optical Studio · v1.0.0",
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

// ============================================================================
// Signature RustShot Vector Graphics (`tiny-skia`)
// ============================================================================

/// Signature RustShot Logo: Forge-Amber squircle + precision white viewfinder + optical-teal shutter dot.
fn draw_brand_logo(pm: &mut Pixmap, x: f32, y: f32, sz: f32) {
    let r = sz * 0.26;
    // Deep carbon outer rim + warm Rust Forge Amber core
    fill_rrect(pm, x, y, sz, sz, r, [234, 88, 12, 255]);
    fill_rrect(
        pm,
        x + sz * 0.06,
        y + sz * 0.06,
        sz * 0.88,
        sz * 0.44,
        r * 0.78,
        [251, 146, 60, 110],
    );

    let mut stroke = Stroke::default();
    stroke.width = (sz * 0.085).max(1.6);
    stroke.line_cap = LineCap::Round;
    stroke.line_join = LineJoin::Round;
    let mut paint = Paint::default();
    paint.anti_alias = true;
    paint.set_color(Color::from_rgba8(255, 255, 255, 255));

    let pad = sz * 0.22;
    let arm = sz * 0.17;
    let mut pb = PathBuilder::new();
    pb.move_to(x + pad, y + pad + arm);
    pb.line_to(x + pad, y + pad);
    pb.line_to(x + pad + arm, y + pad);

    pb.move_to(x + sz - pad - arm, y + pad);
    pb.line_to(x + sz - pad, y + pad);
    pb.line_to(x + sz - pad, y + pad + arm);

    pb.move_to(x + sz - pad, y + sz - pad - arm);
    pb.line_to(x + sz - pad, y + sz - pad);
    pb.line_to(x + sz - pad - arm, y + sz - pad);

    pb.move_to(x + pad + arm, y + sz - pad);
    pb.line_to(x + pad, y + sz - pad);
    pb.line_to(x + pad, y + sz - pad - arm);
    if let Some(p) = pb.finish() {
        pm.stroke_path(&p, &paint, &stroke, Transform::identity(), None);
    }

    // Precision optical lens center
    fill_circle(pm, x + sz * 0.5, y + sz * 0.5, sz * 0.145, [255, 255, 255, 255]);
    fill_circle(pm, x + sz * 0.5, y + sz * 0.5, sz * 0.065, [6, 182, 212, 255]);
}

fn draw_subtle_grid_accent(pm: &mut Pixmap, x: i32, y: i32, w: i32, h: i32, accent: [u8; 4]) {
    let mut paint = Paint::default();
    paint.anti_alias = true;
    paint.set_color(Color::from_rgba8(accent[0], accent[1], accent[2], 26));
    let mut st = Stroke::default();
    st.width = 1.2;
    let cx = x as f32 + w as f32 * 0.45;
    let cy = y as f32 + h as f32 * 0.5;
    for rad in [h as f32 * 0.24, h as f32 * 0.40] {
        if let Some(p) = PathBuilder::from_circle(cx, cy, rad) {
            pm.stroke_path(&p, &paint, &st, Transform::identity(), None);
        }
    }
    let mut pb = PathBuilder::new();
    pb.move_to(cx - h as f32 * 0.5, cy);
    pb.line_to(cx + h as f32 * 0.5, cy);
    pb.move_to(cx, cy - h as f32 * 0.5);
    pb.line_to(cx, cy + h as f32 * 0.5);
    if let Some(p) = pb.finish() {
        pm.stroke_path(&p, &paint, &st, Transform::identity(), None);
    }
}

fn draw_nav_icon(pm: &mut Pixmap, tab: NavTab, x: f32, y: f32, sz: f32, rgba: [u8; 4]) {
    let s = sz / 16.0;
    let mut paint = Paint::default();
    paint.anti_alias = true;
    paint.set_color(Color::from_rgba8(rgba[0], rgba[1], rgba[2], rgba[3]));
    let mut st = Stroke::default();
    st.width = (1.6 * s).max(1.2);
    st.line_cap = LineCap::Round;
    st.line_join = LineJoin::Round;

    let mut pb = PathBuilder::new();
    match tab {
        NavTab::Studio => {
            // 4-tile studio grid
            stroke_rrect(pm, x + 1.5 * s, y + 1.5 * s, 5.2 * s, 5.2 * s, 1.4 * s, rgba, st.width);
            stroke_rrect(pm, x + 9.3 * s, y + 1.5 * s, 5.2 * s, 5.2 * s, 1.4 * s, rgba, st.width);
            stroke_rrect(pm, x + 1.5 * s, y + 9.3 * s, 5.2 * s, 5.2 * s, 1.4 * s, rgba, st.width);
            stroke_rrect(pm, x + 9.3 * s, y + 9.3 * s, 5.2 * s, 5.2 * s, 1.4 * s, rgba, st.width);
        }
        NavTab::History => {
            // Clock / history circle + hands
            stroke_rrect(pm, x + 2.0 * s, y + 2.0 * s, 12.0 * s, 12.0 * s, 6.0 * s, rgba, st.width);
            pb.move_to(x + 8.0 * s, y + 4.8 * s);
            pb.line_to(x + 8.0 * s, y + 8.2 * s);
            pb.line_to(x + 10.8 * s, y + 9.8 * s);
            if let Some(p) = pb.finish() {
                pm.stroke_path(&p, &paint, &st, Transform::identity(), None);
            }
        }
        NavTab::Optics => {
            // Precision camera aperture / viewfinder
            stroke_rrect(pm, x + 1.5 * s, y + 2.5 * s, 13.0 * s, 11.0 * s, 2.8 * s, rgba, st.width);
            fill_circle(pm, x + 8.0 * s, y + 8.0 * s, 2.6 * s, rgba);
        }
        NavTab::AnnotatePin => {
            // Pen tip
            pb.move_to(x + 2.5 * s, y + 13.5 * s);
            pb.line_to(x + 11.2 * s, y + 4.8 * s);
            pb.line_to(x + 13.4 * s, y + 7.0 * s);
            pb.line_to(x + 4.7 * s, y + 15.2 * s);
            pb.line_to(x + 2.2 * s, y + 15.2 * s);
            pb.close();
            if let Some(p) = pb.finish() {
                pm.stroke_path(&p, &paint, &st, Transform::identity(), None);
            }
        }
        NavTab::ScrollGif => {
            // Vertical scroll film strip
            stroke_rrect(pm, x + 2.5 * s, y + 1.5 * s, 11.0 * s, 13.0 * s, 2.2 * s, rgba, st.width);
            pb.move_to(x + 8.0 * s, y + 4.5 * s);
            pb.line_to(x + 8.0 * s, y + 11.5 * s);
            pb.move_to(x + 5.6 * s, y + 9.2 * s);
            pb.line_to(x + 8.0 * s, y + 11.7 * s);
            pb.line_to(x + 10.4 * s, y + 9.2 * s);
            if let Some(p) = pb.finish() {
                pm.stroke_path(&p, &paint, &st, Transform::identity(), None);
            }
        }
        NavTab::Keybinds => {
            // Lightning command bolt
            pb.move_to(x + 9.5 * s, y + 1.5 * s);
            pb.line_to(x + 3.8 * s, y + 8.6 * s);
            pb.line_to(x + 8.4 * s, y + 8.6 * s);
            pb.line_to(x + 6.5 * s, y + 14.6 * s);
            pb.line_to(x + 12.6 * s, y + 7.2 * s);
            pb.line_to(x + 8.2 * s, y + 7.2 * s);
            pb.close();
            if let Some(p) = pb.finish() {
                pm.stroke_path(&p, &paint, &st, Transform::identity(), None);
            }
        }
        NavTab::OcrAi => {
            // Sparkle star
            pb.move_to(x + 8.0 * s, y + 1.5 * s);
            pb.line_to(x + 9.9 * s, y + 6.1 * s);
            pb.line_to(x + 14.5 * s, y + 8.0 * s);
            pb.line_to(x + 9.9 * s, y + 9.9 * s);
            pb.line_to(x + 8.0 * s, y + 14.5 * s);
            pb.line_to(x + 6.1 * s, y + 9.9 * s);
            pb.line_to(x + 1.5 * s, y + 8.0 * s);
            pb.line_to(x + 6.1 * s, y + 6.1 * s);
            pb.close();
            if let Some(p) = pb.finish() {
                pm.stroke_path(&p, &paint, &st, Transform::identity(), None);
            }
        }
        NavTab::StorageAbout => {
            // Hard drive / folder
            stroke_rrect(pm, x + 1.5 * s, y + 3.0 * s, 13.0 * s, 10.5 * s, 2.2 * s, rgba, st.width);
            pb.move_to(x + 1.8 * s, y + 7.2 * s);
            pb.line_to(x + 14.2 * s, y + 7.2 * s);
            if let Some(p) = pb.finish() {
                pm.stroke_path(&p, &paint, &st, Transform::identity(), None);
            }
            fill_circle(pm, x + 11.2 * s, y + 10.4 * s, 1.2 * s, rgba);
        }
    }
}

fn draw_checkmark(pm: &mut Pixmap, x: f32, y: f32, scale: f32, rgba: [u8; 4]) {
    let mut pb = PathBuilder::new();
    pb.move_to(x, y);
    pb.line_to(x + 3.5 * scale, y + 3.5 * scale);
    pb.line_to(x + 10.0 * scale, y - 3.8 * scale);
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.anti_alias = true;
        paint.set_color(Color::from_rgba8(rgba[0], rgba[1], rgba[2], rgba[3]));
        let mut st = Stroke::default();
        st.width = (2.1 * scale).max(1.5);
        st.line_cap = LineCap::Round;
        st.line_join = LineJoin::Round;
        pm.stroke_path(&path, &paint, &st, Transform::identity(), None);
    }
}

fn draw_dropdown_chevron(pm: &mut Pixmap, cx: f32, cy: f32, scale: f32, up: bool, rgba: [u8; 4]) {
    let mut pb = PathBuilder::new();
    let dy = if up { -2.4 * scale } else { 2.4 * scale };
    pb.move_to(cx - 4.2 * scale, cy - dy * 0.6);
    pb.line_to(cx, cy + dy);
    pb.line_to(cx + 4.2 * scale, cy - dy * 0.6);
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.anti_alias = true;
        paint.set_color(Color::from_rgba8(rgba[0], rgba[1], rgba[2], rgba[3]));
        let mut st = Stroke::default();
        st.width = (1.6 * scale).max(1.2);
        st.line_cap = LineCap::Round;
        st.line_join = LineJoin::Round;
        pm.stroke_path(&path, &paint, &st, Transform::identity(), None);
    }
}

/// Crisp vector trash-can icon (replaces single-character "删" on History cards).
fn draw_trash_icon(pm: &mut Pixmap, cx: f32, cy: f32, scale: f32, rgba: [u8; 4]) {
    let mut paint = Paint::default();
    paint.anti_alias = true;
    paint.set_color(Color::from_rgba8(rgba[0], rgba[1], rgba[2], rgba[3]));
    let mut st = Stroke::default();
    st.width = (1.55 * scale).max(1.25);
    st.line_cap = LineCap::Round;
    st.line_join = LineJoin::Round;

    let mut pb = PathBuilder::new();
    // Top handle
    pb.move_to(cx - 2.3 * scale, cy - 5.2 * scale);
    pb.line_to(cx - 2.3 * scale, cy - 6.8 * scale);
    pb.line_to(cx + 2.3 * scale, cy - 6.8 * scale);
    pb.line_to(cx + 2.3 * scale, cy - 5.2 * scale);
    // Lid bar
    pb.move_to(cx - 6.2 * scale, cy - 4.8 * scale);
    pb.line_to(cx + 6.2 * scale, cy - 4.8 * scale);
    // Tapered bin body
    pb.move_to(cx - 4.8 * scale, cy - 4.8 * scale);
    pb.line_to(cx - 4.1 * scale, cy + 5.6 * scale);
    pb.line_to(cx + 4.1 * scale, cy + 5.6 * scale);
    pb.line_to(cx + 4.8 * scale, cy - 4.8 * scale);
    // Two inner vertical ribs
    pb.move_to(cx - 1.7 * scale, cy - 1.8 * scale);
    pb.line_to(cx - 1.5 * scale, cy + 3.0 * scale);
    pb.move_to(cx + 1.7 * scale, cy - 1.8 * scale);
    pb.line_to(cx + 1.5 * scale, cy + 3.0 * scale);

    if let Some(path) = pb.finish() {
        pm.stroke_path(&path, &paint, &st, Transform::identity(), None);
    }
}

fn fill_circle(pm: &mut Pixmap, cx: f32, cy: f32, r: f32, rgba: [u8; 4]) {
    if let Some(path) = PathBuilder::from_circle(cx, cy, r) {
        let mut paint = Paint::default();
        paint.anti_alias = true;
        paint.set_color(Color::from_rgba8(rgba[0], rgba[1], rgba[2], rgba[3]));
        pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }
}

fn rrect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<SkiaPath> {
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

fn fill_rrect(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, rgba: [u8; 4]) {
    if let Some(path) = rrect_path(x, y, w, h, r) {
        let mut paint = Paint::default();
        paint.anti_alias = true;
        paint.set_color(Color::from_rgba8(rgba[0], rgba[1], rgba[2], rgba[3]));
        pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }
}

fn stroke_rrect(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, rgba: [u8; 4], width: f32) {
    if let Some(path) = rrect_path(x + 0.5, y + 0.5, (w - 1.0).max(0.0), (h - 1.0).max(0.0), r) {
        let mut paint = Paint::default();
        paint.anti_alias = true;
        paint.set_color(Color::from_rgba8(rgba[0], rgba[1], rgba[2], rgba[3]));
        let mut st = Stroke::default();
        st.width = width;
        pm.stroke_path(&path, &paint, &st, Transform::identity(), None);
    }
}

unsafe fn composite_pixmap_with_gdi_text(
    pm: &Pixmap,
    texts: &[TextDraw],
    fonts: &FontCache,
    body_x: i32,
    body_top: i32,
    w: i32,
    body_bot: i32,
    overlay_clip: Option<ScreenRect>,
) -> Vec<u8> {
    let h = pm.height() as i32;
    let screen_dc = GetDC(None);
    let mem_dc = CreateCompatibleDC(screen_dc);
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
    let mut bits_ptr: *mut std::ffi::c_void = std::ptr::null_mut();
    let Ok(hbm): Result<HBITMAP, _> =
        CreateDIBSection(screen_dc, &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0)
    else {
        let _ = DeleteDC(mem_dc);
        let _ = ReleaseDC(None, screen_dc);
        return vec![0u8; (w * h * 4) as usize];
    };

    let old_bm = SelectObject(mem_dc, hbm);
    let raw = pm.data();
    let total_px = (w * h) as usize;
    let dst = std::slice::from_raw_parts_mut(bits_ptr as *mut u8, total_px * 4);
    for i in 0..total_px {
        dst[i * 4] = raw[i * 4 + 2];
        dst[i * 4 + 1] = raw[i * 4 + 1];
        dst[i * 4 + 2] = raw[i * 4];
        dst[i * 4 + 3] = 255;
    }

    SetBkMode(mem_dc, TRANSPARENT);

    let _ = IntersectClipRect(mem_dc, body_x, body_top, w, body_bot);
    if let Some(oc) = overlay_clip {
        let _ = ExcludeClipRect(mem_dc, oc.x, oc.y, oc.right(), oc.bottom());
    }
    for td in texts.iter().filter(|t| t.clipped_body) {
        draw_gdi_label(mem_dc, fonts, td);
    }

    let _ = SelectClipRgn(mem_dc, None);
    for td in texts.iter().filter(|t| !t.clipped_body) {
        // Also exclude header/footer/rail text if covered by an open floating dropdown
        if let Some(oc) = overlay_clip {
            let cx = td.rect.x + td.rect.w / 2;
            let cy = td.rect.y + td.rect.h / 2;
            if !oc.contains(cx, cy) {
                let _ = IntersectClipRect(mem_dc, 0, 0, w, h);
                let _ = ExcludeClipRect(mem_dc, oc.x, oc.y, oc.right(), oc.bottom());
                draw_gdi_label(mem_dc, fonts, td);
                let _ = SelectClipRgn(mem_dc, None);
                continue;
            }
        }
        draw_gdi_label(mem_dc, fonts, td);
    }

    let out = dst.to_vec();
    SelectObject(mem_dc, old_bm);
    let _ = DeleteObject(hbm);
    let _ = DeleteDC(mem_dc);
    let _ = ReleaseDC(None, screen_dc);
    out
}

unsafe fn draw_gdi_label(hdc: HDC, fonts: &FontCache, td: &TextDraw) {
    let old_f = SelectObject(hdc, fonts.get(td.font));
    SetTextColor(hdc, COLORREF(td.color));
    let mut rc = RECT {
        left: td.rect.x,
        top: td.rect.y,
        right: td.rect.right(),
        bottom: td.rect.bottom(),
    };
    let mut wide: Vec<u16> = td.text.encode_utf16().collect();
    let align = match td.align {
        TextAlign::Left => DT_LEFT,
        TextAlign::Center => DT_CENTER,
    };
    DrawTextW(
        hdc,
        &mut wide,
        &mut rc,
        align | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
    );
    SelectObject(hdc, old_f);
}

unsafe fn blit_bgra_to_hdc(hdc: HDC, bgra: &[u8], w: i32, h: i32) {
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
    let mut bits_ptr: *mut std::ffi::c_void = std::ptr::null_mut();
    if let Ok(hbm) = CreateDIBSection(hdc, &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0) {
        if !bits_ptr.is_null() {
            std::ptr::copy_nonoverlapping(bgra.as_ptr(), bits_ptr as *mut u8, bgra.len());
        }
        let old = SelectObject(mem_dc, hbm);
        let _ = BitBlt(hdc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);
        SelectObject(mem_dc, old);
        let _ = DeleteObject(hbm);
    }
    let _ = DeleteDC(mem_dc);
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
}

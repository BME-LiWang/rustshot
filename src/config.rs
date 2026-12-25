use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralConfig {
    pub auto_start: bool,
    pub open_settings_on_launch: bool,
    pub show_tray_balloon: bool,
    pub play_sound: bool,
    pub dark_theme: bool,
    /// Curated theme preset ID (e.g. "obsidian", "vesper", "catppuccin", "dracula", "alabaster", "crisp_white", ...)
    pub theme_preset: String,
    /// High-contrast legibility boost for muted text, borders, and dividers
    pub high_contrast: bool,
    /// Base Studio UI font size in logical px (13..=16, default 14)
    pub ui_font_size: u16,
    /// Whether the first-launch interactive onboarding guide has been completed or skipped
    pub onboarding_completed: bool,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            auto_start: false,
            open_settings_on_launch: true,
            show_tray_balloon: true,
            play_sound: false,
            dark_theme: true,
            theme_preset: "obsidian".to_string(),
            high_contrast: false,
            ui_font_size: 14,
            onboarding_completed: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceConfig {
    pub selection_border_color: String,
    pub mask_opacity: u8,
    pub magnifier_default_rgb: bool,
    pub show_size_badge: bool,
    pub show_shortcut_hud: bool,
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            selection_border_color: "#38BDF8".to_string(),
            mask_opacity: 52,
            magnifier_default_rgb: false,
            show_size_badge: true,
            show_shortcut_hud: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct CaptureConfig {
    pub enable_uia_snap: bool,
    pub hide_cursor: bool,
    pub auto_copy_on_save: bool,
    pub filename_template: String,
    pub jpeg_quality: u8,
}

impl Default for CaptureConfig {
    fn default() -> Self {
        Self {
            enable_uia_snap: true,
            hide_cursor: false,
            auto_copy_on_save: true,
            filename_template: "RustShot_{yyyyMMdd}_{HHmmss}".to_string(),
            jpeg_quality: 92,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PinConfig {
    pub default_opacity: u8,
    pub wheel_zoom_step: u8,
    pub double_click_close: bool,
    pub show_shadow: bool,
}

impl Default for PinConfig {
    fn default() -> Self {
        Self {
            default_opacity: 100,
            wheel_zoom_step: 10,
            double_click_close: true,
            show_shadow: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AnnotateConfig {
    pub default_font_size: u16,
    pub default_font_family: String,
    pub text_bold_default: bool,
    pub text_italic_default: bool,
    pub default_stroke_width: u16,
    pub text_outline_default: bool,
    pub text_bg_default: bool,
    pub mosaic_block_size: u16,
}

impl Default for AnnotateConfig {
    fn default() -> Self {
        Self {
            default_font_size: 20,
            default_font_family: "Microsoft YaHei UI".to_string(),
            text_bold_default: false,
            text_italic_default: false,
            default_stroke_width: 3,
            text_outline_default: true,
            text_bg_default: false,
            mosaic_block_size: 12,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct HotkeyConfig {
    /// Screenshot capture hotkey (default: "F1")
    pub capture: String,
    /// Pin clipboard image hotkey (default: "F3")
    pub pin_clipboard: String,
    /// Quick offline OCR hotkey (default: "F4")
    pub quick_ocr: String,
    /// Quick GIF record hotkey (default: "Ctrl+Shift+G")
    pub quick_gif: String,
    /// Quick long-scroll capture hotkey (default: "Ctrl+Shift+L")
    pub quick_scroll: String,
    /// Quick QR scan hotkey (default: "Ctrl+Shift+Q")
    pub quick_qr: String,
}

impl Default for HotkeyConfig {
    fn default() -> Self {
        Self {
            capture: "F1".to_string(),
            pin_clipboard: "F3".to_string(),
            quick_ocr: "F4".to_string(),
            quick_gif: "Ctrl+Shift+G".to_string(),
            quick_scroll: "Ctrl+Shift+L".to_string(),
            quick_qr: "Ctrl+Shift+Q".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GifConfig {
    pub fps: u16,
    pub max_seconds: u32,
    pub show_mouse_clicks: bool,
    pub show_keystrokes: bool,
}

impl Default for GifConfig {
    fn default() -> Self {
        Self {
            fps: 12,
            max_seconds: 30,
            show_mouse_clicks: true,
            show_keystrokes: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ScrollConfig {
    pub wheel_notches: i32,
    pub delay_ms: u64,
    pub max_frames: usize,
    pub max_height: u32,
}

impl Default for ScrollConfig {
    fn default() -> Self {
        Self {
            wheel_notches: 3,
            delay_ms: 280,
            max_frames: 45,
            max_height: 16000,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedAiProvider {
    pub id: String,
    pub name: String,
    /// Catalog vendor id ("openai", "gemini", "deepseek", "qwen", "kimi", "zhipu", "openrouter", "siliconflow", "groq", "minimax", "ollama", "custom")
    pub vendor_id: String,
    /// Wire protocol: "openai" (Chat Completions), "responses" (OpenAI Responses), or "gemini"
    pub protocol: String,
    pub endpoint: String,
    pub api_key: String,
    pub model: String,
}

impl Default for SavedAiProvider {
    fn default() -> Self {
        Self {
            id: "openai".to_string(),
            name: "OpenAI".to_string(),
            vendor_id: "openai".to_string(),
            protocol: "openai".to_string(),
            endpoint: "https://api.openai.com/v1/chat/completions".to_string(),
            api_key: String::new(),
            model: "gpt-4o-mini".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AiConfig {
    /// Active protocol: "openai", "responses", or "gemini"
    pub provider: String,
    /// Active API endpoint URL
    pub endpoint: String,
    /// Active API Key (can be empty for local Ollama; or env var like "$OPENAI_API_KEY")
    pub api_key: String,
    /// Active model name, e.g. "gpt-4o-mini", "gemini-2.5-flash", "deepseek-chat"
    pub model: String,
    /// Target translation language ("简体中文", "English", "日本語", or custom)
    pub translate_target: String,
    /// ID of the active entry in `saved_providers`
    pub active_provider_id: String,
    /// User-saved model providers (shown as clean cards in Studio settings)
    pub saved_providers: Vec<SavedAiProvider>,
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            provider: "openai".to_string(),
            endpoint: "https://api.openai.com/v1/chat/completions".to_string(),
            api_key: String::new(),
            model: "gpt-4o-mini".to_string(),
            translate_target: "简体中文".to_string(),
            active_provider_id: String::new(),
            saved_providers: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub save_dir: String,
    pub image_format: String,
    pub auto_copy_after_ocr: bool,
    pub ocr_language: String,
    pub general: GeneralConfig,
    pub appearance: AppearanceConfig,
    pub capture: CaptureConfig,
    pub pin: PinConfig,
    pub annotate: AnnotateConfig,
    pub hotkeys: HotkeyConfig,
    pub gif: GifConfig,
    pub scroll: ScrollConfig,
    pub ai: AiConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        let default_save = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("captures")))
            .unwrap_or_else(|| PathBuf::from("captures"))
            .to_string_lossy()
            .to_string();
        Self {
            save_dir: default_save,
            image_format: "png".to_string(),
            auto_copy_after_ocr: true,
            ocr_language: "zh-Hans-CN".to_string(),
            general: GeneralConfig::default(),
            appearance: AppearanceConfig::default(),
            capture: CaptureConfig::default(),
            pin: PinConfig::default(),
            annotate: AnnotateConfig::default(),
            hotkeys: HotkeyConfig::default(),
            gif: GifConfig::default(),
            scroll: ScrollConfig::default(),
            ai: AiConfig::default(),
        }
    }
}

impl AppConfig {
    pub fn config_path() -> PathBuf {
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.to_path_buf()))
            .unwrap_or_else(|| PathBuf::from("."));
        let local = exe_dir.join("config.toml");
        if local.exists() {
            return local;
        }
        if exe_dir.file_name().and_then(|n| n.to_str()) == Some("dist") {
            if let Some(parent_cfg) = exe_dir.parent().map(|p| p.join("config.toml")) {
                if parent_cfg.exists() {
                    return parent_cfg;
                }
            }
        }
        local
    }

    pub fn load_or_create() -> Self {
        let path = Self::config_path();
        if path.exists() {
            if let Ok(text) = std::fs::read_to_string(&path) {
                if let Ok(cfg) = toml::from_str::<AppConfig>(&text) {
                    let _ = std::fs::create_dir_all(&cfg.save_dir);
                    return cfg;
                }
            }
        }
        let cfg = Self::default();
        let _ = cfg.save_to(&path);
        let _ = std::fs::create_dir_all(&cfg.save_dir);
        cfg
    }

    pub fn save_default(&self) -> Result<(), String> {
        let path = Self::config_path();
        self.save_to(&path)
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let content = toml::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(path, content).map_err(|e| e.to_string())
    }

    pub fn resolved_api_key(&self) -> String {
        let trimmed = self.ai.api_key.trim();
        if let Some(env_name) = trimmed.strip_prefix('$') {
            std::env::var(env_name).unwrap_or_default()
        } else {
            trimmed.to_string()
        }
    }
}

/// Enable or disable Windows startup entry (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run\RustShot`).
pub fn sync_windows_autostart(enable: bool) -> Result<(), String> {
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
        KEY_SET_VALUE, REG_SZ,
    };

    let subkey: Vec<u16> = "Software\\Microsoft\\Windows\\CurrentVersion\\Run\0"
        .encode_utf16()
        .collect();
    let val_name: Vec<u16> = "RustShot\0".encode_utf16().collect();

    unsafe {
        let mut hkey = HKEY::default();
        let rc = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            0,
            KEY_SET_VALUE,
            &mut hkey,
        );
        if rc.is_err() {
            return Err(format!("打开自启注册表失败: {:?}", rc));
        }
        let res = if enable {
            let exe = std::env::current_exe()
                .map_err(|e| e.to_string())?
                .to_string_lossy()
                .to_string();
            let cmd = format!("\"{}\" --silent\0", exe);
            let wide: Vec<u16> = cmd.encode_utf16().collect();
            let bytes = std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2);
            RegSetValueExW(hkey, PCWSTR(val_name.as_ptr()), 0, REG_SZ, Some(bytes))
        } else {
            let _ = RegDeleteValueW(hkey, PCWSTR(val_name.as_ptr()));
            windows::Win32::Foundation::ERROR_SUCCESS
        };
        let _ = RegCloseKey(hkey);
        if res.is_err() {
            Err(format!("写入自启项失败: {:?}", res))
        } else {
            Ok(())
        }
    }
}

/// Parse a hotkey string like "F1", "Ctrl+Shift+A", "Alt+1", "PrintScreen" into (MOD_* flags, VK code)
pub fn parse_hotkey(spec: &str) -> Option<(u32, u32)> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN,
    };
    let mut mods = MOD_NOREPEAT.0;
    let mut key_part = "";
    for token in spec.split('+').map(|s| s.trim()) {
        match token.to_ascii_uppercase().as_str() {
            "CTRL" | "CONTROL" => mods |= MOD_CONTROL.0,
            "ALT" => mods |= MOD_ALT.0,
            "SHIFT" => mods |= MOD_SHIFT.0,
            "WIN" | "SUPER" => mods |= MOD_WIN.0,
            "" => {}
            _ => key_part = token,
        }
    }
    let vk = match key_part.to_ascii_uppercase().as_str() {
        "F1" => 0x70,
        "F2" => 0x71,
        "F3" => 0x72,
        "F4" => 0x73,
        "F5" => 0x74,
        "F6" => 0x75,
        "F7" => 0x76,
        "F8" => 0x77,
        "F9" => 0x78,
        "F10" => 0x79,
        "F11" => 0x7A,
        "F12" => 0x7B,
        "PRINTSCREEN" | "PRTSC" => 0x2C,
        "SPACE" => 0x20,
        "TAB" => 0x09,
        "INSERT" | "INS" => 0x2D,
        "DELETE" | "DEL" => 0x2E,
        "HOME" => 0x24,
        "END" => 0x23,
        "PAGEUP" | "PGUP" => 0x21,
        "PAGEDOWN" | "PGDN" => 0x22,
        "`" | "TILDE" => 0xC0,
        "-" => 0xBD,
        "=" => 0xBB,
        "[" => 0xDB,
        "]" => 0xDD,
        s if s.len() == 1 => {
            let b = s.as_bytes()[0];
            if b.is_ascii_alphanumeric() {
                b as u32
            } else {
                return None;
            }
        }
        _ => return None,
    };
    Some((mods, vk))
}

/// Format a recorded (ctrl, alt, shift, vk) tuple back into a canonical hotkey string like `"Ctrl+Shift+A"`.
pub fn format_recorded_hotkey(ctrl: bool, alt: bool, shift: bool, vk: u32) -> Option<String> {
    let key_name = match vk {
        0x70..=0x7B => format!("F{}", vk - 0x70 + 1),
        0x2C => "PrintScreen".to_string(),
        0x20 => "Space".to_string(),
        0x2D => "Insert".to_string(),
        0x2E => "Delete".to_string(),
        0x24 => "Home".to_string(),
        0x23 => "End".to_string(),
        0x21 => "PageUp".to_string(),
        0x22 => "PageDown".to_string(),
        0xC0 => "`".to_string(),
        0xBD => "-".to_string(),
        0xBB => "=".to_string(),
        0xDB => "[".to_string(),
        0xDD => "]".to_string(),
        0x30..=0x39 | 0x41..=0x5A => (vk as u8 as char).to_string(),
        _ => return None,
    };
    // Single letter/digit without modifiers or F-key is dangerous as global hotkey — require modifier unless F1-F12/PrintScreen
    let is_fn = (0x70..=0x7B).contains(&vk) || vk == 0x2C;
    if !is_fn && !ctrl && !alt && !shift {
        return None;
    }
    let mut parts = Vec::new();
    if ctrl {
        parts.push("Ctrl".to_string());
    }
    if alt {
        parts.push("Alt".to_string());
    }
    if shift {
        parts.push("Shift".to_string());
    }
    parts.push(key_name);
    Some(parts.join("+"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_hotkeys() {
        let (m1, vk1) = parse_hotkey("F1").unwrap();
        assert_eq!(vk1, 0x70);
        assert!(m1 != 0);

        let (m2, vk2) = parse_hotkey("Ctrl+Shift+A").unwrap();
        assert_eq!(vk2, b'A' as u32);
        assert!(m2 != m1);

        assert_eq!(
            format_recorded_hotkey(true, false, true, b'L' as u32).as_deref(),
            Some("Ctrl+Shift+L")
        );
        assert_eq!(format_recorded_hotkey(false, false, false, b'A' as u32), None);
    }

    #[test]
    fn test_default_config_roundtrip() {
        let cfg = AppConfig::default();
        let text = toml::to_string_pretty(&cfg).unwrap();
        let parsed: AppConfig = toml::from_str(&text).unwrap();
        assert_eq!(parsed.hotkeys.capture, "F1");
        assert_eq!(parsed.hotkeys.quick_scroll, "Ctrl+Shift+L");
        assert_eq!(parsed.gif.fps, 12);
    }
}

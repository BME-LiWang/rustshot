/// Curated Antigravity-inspired Studio theme presets (12 dark + 6 light).
#[derive(Debug, Clone, Copy)]
pub(super) struct ThemePreset {
    pub(super) id: &'static str,
    pub(super) label: &'static str,
    pub(super) dark: bool,
    pub(super) canvas: [u8; 3],
    pub(super) rail: [u8; 3],
    pub(super) card: [u8; 3],
    pub(super) accent: [u8; 3],
    pub(super) fg: [u8; 3],
}

pub(super) const THEME_PRESETS: &[ThemePreset] = &[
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

pub(super) fn active_preset(cfg: &crate::config::GeneralConfig) -> &'static ThemePreset {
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

pub(super) fn blend_rgb(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 4] {
    let f = t.clamp(0.0, 1.0);
    let r = (a[0] as f32 * (1.0 - f) + b[0] as f32 * f).round().clamp(0.0, 255.0) as u8;
    let g = (a[1] as f32 * (1.0 - f) + b[1] as f32 * f).round().clamp(0.0, 255.0) as u8;
    let bl = (a[2] as f32 * (1.0 - f) + b[2] as f32 * f).round().clamp(0.0, 255.0) as u8;
    [r, g, bl, 255]
}

pub(super) fn hex_str(c: [u8; 3]) -> String {
    format!("{:02X}{:02X}{:02X}", c[0], c[1], c[2])
}

/// Multi-preset Studio Theme with optional High-Contrast legibility mode.
#[derive(Debug, Clone, Copy)]
pub(super) struct Theme {
    pub(super) dark: bool,
    pub(super) preset_label: &'static str,
    pub(super) bg_rgb: [u8; 3],
    pub(super) fg_rgb: [u8; 3],
    pub(super) accent_rgb: [u8; 3],
    pub(super) canvas_bg: [u8; 4],
    pub(super) rail_bg: [u8; 4],
    pub(super) card_bg: [u8; 4],
    pub(super) card_alt_bg: [u8; 4],
    pub(super) card_border: [u8; 4],
    pub(super) divider: [u8; 4],
    pub(super) accent: [u8; 4],
    pub(super) accent_hover: [u8; 4],
    pub(super) accent_soft: [u8; 4],
    pub(super) accent_border: [u8; 4],
    pub(super) accent_on_fill: u32,
    pub(super) emerald: [u8; 4],
    pub(super) emerald_soft: [u8; 4],
    pub(super) danger: [u8; 4],
    pub(super) danger_soft: [u8; 4],
    pub(super) hover_bg: [u8; 4],
    pub(super) input_bg: [u8; 4],
    pub(super) input_border: [u8; 4],
    pub(super) track_bg: [u8; 4],
    pub(super) text_primary: u32,
    pub(super) text_secondary: u32,
    pub(super) text_muted: u32,
    pub(super) text_accent: u32,
    pub(super) text_emerald: u32,
    pub(super) text_danger: u32,
}

impl Theme {
    pub(super) fn from_general(cfg: &crate::config::GeneralConfig) -> Self {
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

pub(super) const BORDER_PALETTE: &[(&str, [u8; 3])] = &[
    ("#F97316", [249, 115, 22]),
    ("#38BDF8", [56, 189, 248]),
    ("#10B981", [16, 185, 129]),
    ("#EAB308", [234, 179, 8]),
    ("#F43F5E", [244, 63, 94]),
    ("#A855F7", [168, 85, 247]),
];

pub(super) fn rgb(r: u8, g: u8, b: u8) -> u32 {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

pub(super) fn parse_hex_rgb(hex: &str) -> [u8; 3] {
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

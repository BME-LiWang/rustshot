use crate::annotate::{
    font_display_name, list_available_text_fonts, ToolKind, PALETTE, TEXT_FONT_SIZES,
};
use crate::capture::{CapturedDesktop, ScreenRect};
use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, Path, PathBuilder, Pixmap, Stroke, Transform,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiAction {
    Tool(ToolKind),
    Color(usize),
    PickCustomColor,
    Width(usize),
    ToggleTextBold,
    ToggleTextItalic,
    ToggleTextOutline,
    ToggleTextBg,
    ToggleFontDropdown,
    SelectFont(usize),
    ToggleSizeDropdown,
    SelectFontSize(u16),
    Undo,
    Redo,
    Scroll,
    Gif,
    Ocr,
    Qr,
    AiMenu,
    AiTranslate,
    AiFormula,
    AiTable,
    Beautify,
    Pin,
    Save,
    Copy,
    Cancel,
}

#[derive(Debug, Clone)]
pub struct UiTextItem {
    pub rect: ScreenRect,
    pub text: String,
    pub rgb: [u8; 3],
    pub font_px: i32,
    pub font_face: Option<String>,
    pub align_left: bool,
    pub is_overlay: bool,
}

impl UiTextItem {
    pub fn centered(rect: ScreenRect, text: impl Into<String>, rgb: [u8; 3], font_px: i32) -> Self {
        Self {
            rect,
            text: text.into(),
            rgb,
            font_px,
            font_face: None,
            align_left: false,
            is_overlay: false,
        }
    }

    pub fn left(
        rect: ScreenRect,
        text: impl Into<String>,
        rgb: [u8; 3],
        font_px: i32,
        font_face: Option<String>,
    ) -> Self {
        Self {
            rect,
            text: text.into(),
            rgb,
            font_px,
            font_face,
            align_left: true,
            is_overlay: false,
        }
    }

    pub fn as_overlay(mut self) -> Self {
        self.is_overlay = true;
        self
    }
}

#[derive(Debug, Clone)]
pub struct TextStyleUi {
    pub font_size: f32,
    pub font_family: String,
    pub bold: bool,
    pub italic: bool,
    pub outline: bool,
    pub bg_fill: bool,
    pub active_color: [u8; 4],
    pub show_font_dropdown: bool,
    pub show_size_dropdown: bool,
    pub font_scroll: usize,
}

#[derive(Debug, Clone, Copy)]
pub struct InlineTextChrome {
    pub box_rect: ScreenRect,
    pub caret_x: i32,
    pub caret_y: i32,
    pub caret_h: i32,
    pub caret_visible: bool,
    pub is_empty: bool,
    pub color: [u8; 4],
}

#[derive(Debug, Clone)]
pub struct UiButton {
    pub rect: ScreenRect,
    pub tooltip: &'static str,
    pub text_label: String,
    pub font_face: Option<String>,
    pub action: UiAction,
    pub active: bool,
    pub is_primary: bool,
    pub is_danger: bool,
    pub row: u8, // 0 = main bar, 1 = sub bar, 2 = floating dropdown item
}

#[derive(Debug, Clone)]
pub struct ToolbarLayout {
    pub main_panel: ScreenRect,
    pub grip_rect: ScreenRect,
    pub sub_panel: Option<ScreenRect>,
    pub dropdown_panel: Option<ScreenRect>,
    pub dropdown_scroll: Option<(usize, usize, usize)>, // (offset, visible, total)
    pub active_color: [u8; 4],
    pub dividers: Vec<(i32, i32, i32)>, // (x, y0, y1)
    pub buttons: Vec<UiButton>,
    pub dpi_scale: f32,
}

/// Build a HiDPI-crisp, generously sized, freely draggable grouped toolbar layout.
/// - Scales every button, gap, padding, and sub-panel by `dpi_scale` (so 150%/200% screens stay sharp & comfortable!)
/// - Includes a left 6-dot drag grip handle (`grip_rect`) so the user can drag the toolbar anywhere on screen
/// - Honors `custom_bar_pos` once the user drags the toolbar manually
pub fn compute_toolbar_layout(
    sel: ScreenRect,
    bounds: ScreenRect,
    active_tool: ToolKind,
    color_idx: usize,
    width_idx: usize,
    text_style: &TextStyleUi,
    show_ai_menu: bool,
    dpi_scale: f32,
    custom_bar_pos: Option<(i32, i32)>,
) -> ToolbarLayout {
    let min_bx = bounds.x;
    let min_by = bounds.y;
    let desk_w = bounds.right();
    let desk_h = bounds.bottom();
    let s = dpi_scale.clamp(1.0, 2.5);
    let dp = |v: f32| -> i32 { (v * s).round() as i32 };

    enum Item {
        Btn(&'static str, UiAction, bool, bool),
        Sep,
    }

    use Item::*;
    let main_items: &[Item] = &[
        Btn("矩形 (1)", UiAction::Tool(ToolKind::Rect), false, false),
        Btn("椭圆 (2)", UiAction::Tool(ToolKind::Ellipse), false, false),
        Btn("箭头 (3)", UiAction::Tool(ToolKind::Arrow), false, false),
        Btn("画笔 (4)", UiAction::Tool(ToolKind::Pen), false, false),
        Btn("荧光笔 (5)", UiAction::Tool(ToolKind::Highlighter), false, false),
        Btn("马赛克 (6)", UiAction::Tool(ToolKind::Mosaic), false, false),
        Btn("高斯模糊 (7)", UiAction::Tool(ToolKind::Blur), false, false),
        Btn("离线智能擦除 (8)", UiAction::Tool(ToolKind::SmartErase), false, false),
        Btn("步骤序号 ① (9)", UiAction::Tool(ToolKind::StepBadge), false, false),
        Btn("文字标注 (T)", UiAction::Tool(ToolKind::Text), false, false),
        Sep,
        Btn("撤销 (Ctrl+Z)", UiAction::Undo, false, false),
        Btn("重做 (Ctrl+Y)", UiAction::Redo, false, false),
        Sep,
        Btn("滚动长截图 (L)", UiAction::Scroll, false, false),
        Btn("区域录屏 MP4/GIF (G)", UiAction::Gif, false, false),
        Btn("离线 OCR 识字 (O)", UiAction::Ocr, false, false),
        Btn("识别二维码 (Q)", UiAction::Qr, false, false),
        Btn("AI 翻译 / 公式 / 表格 (A)", UiAction::AiMenu, false, false),
        Sep,
        Btn("一键美化套壳 (B)", UiAction::Beautify, false, false),
        Btn("贴图置顶 (P)", UiAction::Pin, false, false),
        Btn("保存图片 (S)", UiAction::Save, false, false),
        Btn("取消 (Esc)", UiAction::Cancel, false, true),
        Btn("复制到剪贴板 (Enter)", UiAction::Copy, true, false),
    ];

    let btn_sz = dp(38.0);
    let copy_w = dp(48.0);
    let grip_w = dp(20.0);
    let gap = dp(3.0).max(2);
    let sep_w = dp(11.0);
    let pad_x = dp(8.0);
    let pad_y = dp(6.0);
    let bar_h = btn_sz + pad_y * 2;
    let sub_h = dp(46.0);
    let margin = dp(12.0);

    let mut total_w = pad_x * 2 + grip_w + dp(4.0);
    for item in main_items {
        match item {
            Btn(_, UiAction::Copy, _, _) => total_w += copy_w + gap,
            Btn(_, _, _, _) => total_w += btn_sz + gap,
            Sep => total_w += sep_w,
        }
    }
    total_w -= gap;

    let (bar_x, bar_y) = if let Some((ux, uy)) = custom_bar_pos {
        (
            ux.max(min_bx + margin).min((desk_w - total_w - margin).max(min_bx + margin)),
            uy.max(min_by + margin).min((desk_h - bar_h - margin).max(min_by + margin)),
        )
    } else {
        let bx = (sel.right() - total_w)
            .max(min_bx + margin)
            .min((desk_w - total_w - margin).max(min_bx + margin));
        let by = if sel.bottom() + dp(12.0) + bar_h + sub_h + dp(38.0) < desk_h {
            sel.bottom() + dp(12.0)
        } else if sel.y - dp(12.0) - bar_h - sub_h - dp(38.0) > min_by {
            sel.y - bar_h - dp(12.0)
        } else {
            (sel.bottom() - bar_h - dp(12.0)).max(min_by + margin)
        };
        (bx, by)
    };

    let main_panel = ScreenRect {
        x: bar_x,
        y: bar_y,
        w: total_w,
        h: bar_h,
    };
    let grip_rect = ScreenRect {
        x: bar_x + dp(4.0),
        y: bar_y + pad_y,
        w: grip_w,
        h: btn_sz,
    };

    let mut buttons = Vec::with_capacity(main_items.len() + 14);
    let mut dividers = Vec::new();
    let mut cx = bar_x + pad_x + grip_w + dp(4.0);
    let cy = bar_y + pad_y;

    // Subtle divider separating grip handle from tool buttons
    dividers.push((bar_x + grip_w + dp(6.0), cy + dp(8.0), cy + btn_sz - dp(8.0)));

    for item in main_items {
        match item {
            Sep => {
                let sx = cx + sep_w / 2;
                dividers.push((sx, cy + dp(7.0), cy + btn_sz - dp(7.0)));
                cx += sep_w;
            }
            Btn(tip, act, is_primary, is_danger) => {
                let bw = if *act == UiAction::Copy { copy_w } else { btn_sz };
                let active = match act {
                    UiAction::Tool(t) => active_tool == *t,
                    UiAction::AiMenu => show_ai_menu,
                    _ => false,
                };
                buttons.push(UiButton {
                    rect: ScreenRect {
                        x: cx,
                        y: cy,
                        w: bw,
                        h: btn_sz,
                    },
                    tooltip: tip,
                    text_label: String::new(),
                    font_face: None,
                    action: *act,
                    active,
                    is_primary: *is_primary,
                    is_danger: *is_danger,
                    row: 0,
                });
                cx += bw + gap;
            }
        }
    }

    // Secondary floating pill: either AI submenu OR upgraded Text Style bar OR stroke width + color palette
    let sub_y = if bar_y + bar_h + dp(8.0) + sub_h + dp(34.0) < desk_h {
        bar_y + bar_h + dp(8.0)
    } else {
        (bar_y - sub_h - dp(8.0)).max(min_by + margin)
    };

    let mut sub_panel = None;
    let mut dropdown_panel = None;
    let mut dropdown_scroll = None;
    let sub_btn_h = sub_h - dp(12.0);
    let sub_btn_y = sub_y + dp(6.0);
    let color_tips = ["红色", "橙色", "黄色", "绿色", "蓝色", "紫色", "深灰", "纯白"];

    if show_ai_menu {
        let ai_entries = [
            ("AI 截图翻译", "AI 翻译", UiAction::AiTranslate),
            ("识别数学公式并输出 LaTeX", "公式 → LaTeX", UiAction::AiFormula),
            ("识别表格并输出 Markdown & CSV", "表格 → CSV", UiAction::AiTable),
        ];
        let bw = dp(116.0);
        let bgap = dp(8.0);
        let sw = pad_x * 2 + ai_entries.len() as i32 * bw + (ai_entries.len() as i32 - 1) * bgap;
        let ai_x = buttons
            .iter()
            .find(|b| b.action == UiAction::AiMenu)
            .map(|b| b.rect.x + b.rect.w / 2 - sw / 2)
            .unwrap_or(bar_x + total_w - sw);
        let sx = ai_x.max(margin).min((desk_w - sw - margin).max(margin));
        sub_panel = Some(ScreenRect { x: sx, y: sub_y, w: sw, h: sub_h });
        let mut bx = sx + pad_x;
        for (tip, lbl, act) in ai_entries {
            buttons.push(UiButton {
                rect: ScreenRect { x: bx, y: sub_btn_y, w: bw, h: sub_btn_h },
                tooltip: tip,
                text_label: lbl.to_string(),
                font_face: None,
                action: act,
                active: false,
                is_primary: false,
                is_danger: false,
                row: 1,
            });
            bx += bw + bgap;
        }
    } else if active_tool == ToolKind::Text {
        // Upgraded Text Style Sub-Toolbar:
        // [B] [I] [T描边] [□底色] | [T 字体选择 ⌄] [A↕ 字号 ⌄] | [当前自定义色] [8 圆角色块]
        let w_ico = dp(34.0);
        let igap = dp(3.0).max(2);
        let w_sep = dp(12.0);
        let w_font = dp(148.0);
        let w_size = dp(78.0);
        let w_active_col = dp(34.0);
        let w_col = dp(27.0);
        let sw = pad_x * 2
            + w_ico * 4
            + igap * 3
            + w_sep
            + w_font
            + dp(6.0)
            + w_size
            + w_sep
            + w_active_col
            + dp(6.0)
            + PALETTE.len() as i32 * w_col;
        let sx = bar_x.max(margin).min((desk_w - sw - margin).max(margin));
        sub_panel = Some(ScreenRect { x: sx, y: sub_y, w: sw, h: sub_h });
        let mut bx = sx + pad_x;

        let style_toggles = [
            ("加粗 (Bold)", UiAction::ToggleTextBold, text_style.bold),
            ("斜体 (Italic)", UiAction::ToggleTextItalic, text_style.italic),
            ("文字描边（复杂背景更清晰）", UiAction::ToggleTextOutline, text_style.outline),
            ("文字底色背景框", UiAction::ToggleTextBg, text_style.bg_fill),
        ];
        for (tip, act, active) in style_toggles {
            buttons.push(UiButton {
                rect: ScreenRect { x: bx, y: sub_btn_y, w: w_ico, h: sub_btn_h },
                tooltip: tip,
                text_label: String::new(),
                font_face: None,
                action: act,
                active,
                is_primary: false,
                is_danger: false,
                row: 1,
            });
            bx += w_ico + igap;
        }
        bx -= igap;
        dividers.push((bx + w_sep / 2, sub_y + dp(10.0), sub_y + sub_h - dp(10.0)));
        bx += w_sep;

        // Font family selector pill
        let font_btn_rect = ScreenRect { x: bx, y: sub_btn_y, w: w_font, h: sub_btn_h };
        buttons.push(UiButton {
            rect: font_btn_rect,
            tooltip: "选择字体（点击展开系统字体列表）",
            text_label: font_display_name(&text_style.font_family),
            font_face: None,
            action: UiAction::ToggleFontDropdown,
            active: text_style.show_font_dropdown,
            is_primary: false,
            is_danger: false,
            row: 1,
        });
        bx += w_font + dp(6.0);

        // Font size selector pill
        let size_btn_rect = ScreenRect { x: bx, y: sub_btn_y, w: w_size, h: sub_btn_h };
        buttons.push(UiButton {
            rect: size_btn_rect,
            tooltip: "选择字号（也可用滚轮实时缩放）",
            text_label: format!("{}", text_style.font_size.round() as i32),
            font_face: None,
            action: UiAction::ToggleSizeDropdown,
            active: text_style.show_size_dropdown,
            is_primary: false,
            is_danger: false,
            row: 1,
        });
        bx += w_size;
        dividers.push((bx + w_sep / 2, sub_y + dp(10.0), sub_y + sub_h - dp(10.0)));
        bx += w_sep;

        // Active custom color swatch (click to open Windows color picker!)
        buttons.push(UiButton {
            rect: ScreenRect { x: bx, y: sub_btn_y, w: w_active_col, h: sub_btn_h },
            tooltip: "当前颜色（点击打开自定义调色板）",
            text_label: String::new(),
            font_face: None,
            action: UiAction::PickCustomColor,
            active: false,
            is_primary: false,
            is_danger: false,
            row: 1,
        });
        bx += w_active_col + dp(6.0);

        for cidx in 0..PALETTE.len() {
            let is_sel = text_style.active_color == PALETTE[cidx];
            buttons.push(UiButton {
                rect: ScreenRect { x: bx, y: sub_btn_y, w: w_col - dp(2.0), h: sub_btn_h },
                tooltip: color_tips[cidx],
                text_label: String::new(),
                font_face: None,
                action: UiAction::Color(cidx),
                active: is_sel,
                is_primary: false,
                is_danger: false,
                row: 1,
            });
            bx += w_col;
        }

        // Floating Font Family Dropdown List (renders each font in its OWN typeface!)
        if text_style.show_font_dropdown {
            let fonts = list_available_text_fonts();
            let row_h = dp(32.0);
            let dpad = dp(6.0);
            let avail_below = (desk_h - margin - (sub_y + sub_h + dp(6.0))).max(0);
            let avail_above = (sub_y - dp(6.0) - margin).max(0);
            let place_below = avail_below >= dp(180.0) || avail_below >= avail_above;
            let avail_h = if place_below { avail_below } else { avail_above };
            let max_vis = ((avail_h - dpad * 2) / row_h).clamp(4, 10) as usize;
            let visible = fonts.len().min(max_vis).max(1);
            let max_off = fonts.len().saturating_sub(visible);
            let offset = text_style.font_scroll.min(max_off);
            let dw = dp(188.0);
            let dh = dpad * 2 + visible as i32 * row_h;
            let dx = font_btn_rect
                .x
                .max(margin)
                .min((desk_w - dw - margin).max(margin));
            let dy = if place_below {
                sub_y + sub_h + dp(6.0)
            } else {
                (sub_y - dh - dp(6.0)).max(margin)
            };
            dropdown_panel = Some(ScreenRect { x: dx, y: dy, w: dw, h: dh });
            dropdown_scroll = Some((offset, visible, fonts.len()));
            let item_w = if fonts.len() > visible { dw - dpad * 2 - dp(10.0) } else { dw - dpad * 2 };
            for i in 0..visible {
                let fidx = offset + i;
                let (ref lbl, ref face) = fonts[fidx];
                let is_cur = face.eq_ignore_ascii_case(&text_style.font_family)
                    || lbl == &text_style.font_family;
                buttons.push(UiButton {
                    rect: ScreenRect {
                        x: dx + dpad,
                        y: dy + dpad + i as i32 * row_h,
                        w: item_w,
                        h: row_h - dp(2.0),
                    },
                    tooltip: "",
                    text_label: lbl.clone(),
                    font_face: Some(face.clone()),
                    action: UiAction::SelectFont(fidx),
                    active: is_cur,
                    is_primary: false,
                    is_danger: false,
                    row: 2,
                });
            }
        } else if text_style.show_size_dropdown {
            // Compact 2-column × 6-row Font Size Dropdown (12..72px)
            let cols = 2i32;
            let rows = ((TEXT_FONT_SIZES.len() as i32) + cols - 1) / cols;
            let cell_w = dp(52.0);
            let cell_h = dp(32.0);
            let cgap = dp(4.0);
            let dpad = dp(6.0);
            let dw = dpad * 2 + cols * cell_w + (cols - 1) * cgap;
            let dh = dpad * 2 + rows * cell_h + (rows - 1) * cgap;
            let dx = size_btn_rect
                .x
                .max(margin)
                .min((desk_w - dw - margin).max(margin));
            let dy = if sub_y + sub_h + dp(6.0) + dh < desk_h - margin {
                sub_y + sub_h + dp(6.0)
            } else {
                (sub_y - dh - dp(6.0)).max(margin)
            };
            dropdown_panel = Some(ScreenRect { x: dx, y: dy, w: dw, h: dh });
            let cur_sz = text_style.font_size.round() as u16;
            for (i, &sz) in TEXT_FONT_SIZES.iter().enumerate() {
                let r = (i as i32) / cols;
                let c = (i as i32) % cols;
                buttons.push(UiButton {
                    rect: ScreenRect {
                        x: dx + dpad + c * (cell_w + cgap),
                        y: dy + dpad + r * (cell_h + cgap),
                        w: cell_w,
                        h: cell_h,
                    },
                    tooltip: "",
                    text_label: format!("{}", sz),
                    font_face: None,
                    action: UiAction::SelectFontSize(sz),
                    active: cur_sz == sz,
                    is_primary: false,
                    is_danger: false,
                    row: 2,
                });
            }
        }
    } else if active_tool != ToolKind::Select {
        let w_dot = dp(34.0);
        let w_active_col = dp(34.0);
        let w_col = dp(27.0);
        let w_sep = dp(12.0);
        let sw = pad_x * 2 + 3 * w_dot + w_sep + w_active_col + dp(6.0) + PALETTE.len() as i32 * w_col;
        let sx = bar_x.max(margin).min((desk_w - sw - margin).max(margin));
        sub_panel = Some(ScreenRect { x: sx, y: sub_y, w: sw, h: sub_h });
        let mut bx = sx + pad_x;
        let width_tips = ["细线宽", "中线宽", "粗线宽"];
        for i in 0..3 {
            buttons.push(UiButton {
                rect: ScreenRect { x: bx, y: sub_btn_y, w: w_dot - dp(2.0), h: sub_btn_h },
                tooltip: width_tips[i],
                text_label: String::new(),
                font_face: None,
                action: UiAction::Width(i),
                active: width_idx == i,
                is_primary: false,
                is_danger: false,
                row: 1,
            });
            bx += w_dot;
        }
        dividers.push((bx + w_sep / 2, sub_y + dp(10.0), sub_y + sub_h - dp(10.0)));
        bx += w_sep;
        buttons.push(UiButton {
            rect: ScreenRect { x: bx, y: sub_btn_y, w: w_active_col, h: sub_btn_h },
            tooltip: "当前颜色（点击打开自定义调色板）",
            text_label: String::new(),
            font_face: None,
            action: UiAction::PickCustomColor,
            active: false,
            is_primary: false,
            is_danger: false,
            row: 1,
        });
        bx += w_active_col + dp(6.0);
        for cidx in 0..PALETTE.len() {
            let is_sel = text_style.active_color == PALETTE[cidx] || (color_idx == cidx && text_style.active_color == PALETTE[cidx]);
            buttons.push(UiButton {
                rect: ScreenRect { x: bx, y: sub_btn_y, w: w_col - dp(2.0), h: sub_btn_h },
                tooltip: color_tips[cidx],
                text_label: String::new(),
                font_face: None,
                action: UiAction::Color(cidx),
                active: is_sel,
                is_primary: false,
                is_danger: false,
                row: 1,
            });
            bx += w_col;
        }
    }

    ToolbarLayout {
        main_panel,
        grip_rect,
        sub_panel,
        dropdown_panel,
        dropdown_scroll,
        active_color: text_style.active_color,
        dividers,
        buttons,
        dpi_scale: s,
    }
}

/// Composite an entire HiDPI anti-aliased `tiny-skia` overlay (selection border, handles, toolbar,
/// icons, shadows, magnifier frame) directly onto a top-down BGRA buffer!
pub fn render_ui_chrome_onto_bgra(
    dst_bgra: &mut [u8],
    desk_w: u32,
    desk_h: u32,
    sel: Option<ScreenRect>,
    is_locked_sel: bool,
    is_selecting: bool,
    layout: Option<&ToolbarLayout>,
    hover_btn: Option<usize>,
    desktop: &CapturedDesktop,
    cursor: (i32, i32),
    color_fmt_rgb: bool,
    inline_text: Option<InlineTextChrome>,
    selected_ann_rect: Option<ScreenRect>,
    selected_ann_handles: &[(f32, f32)],
    dpi_scale: f32,
    accent_rgb: [u8; 3],
    show_size_badge: bool,
    show_shortcut_hud: bool,
    mon_bounds: ScreenRect,
) -> Vec<UiTextItem> {
    let s = dpi_scale.clamp(1.0, 2.5);
    let dp = |v: f32| -> i32 { (v * s).round() as i32 };
    let mut text_items: Vec<UiTextItem> = Vec::new();

    // 1. Selection border + handles + HiDPI dimension pill
    if let Some(sr) = sel {
        let pad = dp(18.0);
        let top_pad = dp(46.0);
        let rx0 = (sr.x - pad).max(0);
        let ry0 = (sr.y - top_pad).max(0);
        let rx1 = (sr.right() + pad).min(desk_w as i32);
        let ry1 = (sr.bottom() + pad).min(desk_h as i32);
        let rw = (rx1 - rx0).max(1) as u32;
        let rh = (ry1 - ry0).max(1) as u32;
        if let Some(mut pm) = Pixmap::new(rw, rh) {
            let lx = (sr.x - rx0) as f32;
            let ty = (sr.y - ry0) as f32;
            let sw = sr.w as f32;
            let sh = sr.h as f32;

            stroke_rounded_rect(&mut pm, lx - 0.5, ty - 0.5, sw + 1.0, sh + 1.0, 1.5, [0, 0, 0, 95], 3.2 * s);
            let border_col = if is_locked_sel {
                [accent_rgb[0], accent_rgb[1], accent_rgb[2], 255]
            } else {
                [accent_rgb[0], accent_rgb[1], accent_rgb[2], 230]
            };
            stroke_rounded_rect(&mut pm, lx, ty, sw, sh, 1.5, border_col, 2.0 * s);

            if is_locked_sel && !is_selecting {
                let mx = lx + sw * 0.5;
                let my = ty + sh * 0.5;
                let pts = [
                    (lx, ty),
                    (mx, ty),
                    (lx + sw, ty),
                    (lx + sw, my),
                    (lx + sw, ty + sh),
                    (mx, ty + sh),
                    (lx, ty + sh),
                    (lx, my),
                ];
                let hr = 4.8 * s;
                for (hx, hy) in pts {
                    fill_circle(&mut pm, hx, hy + 1.0 * s, hr + 0.7 * s, [0, 0, 0, 90]);
                    fill_circle(&mut pm, hx, hy, hr, [255, 255, 255, 255]);
                    stroke_circle(&mut pm, hx, hy, hr, border_col, 1.7 * s);
                }
            }

            if show_size_badge {
                let dim_txt = format!(
                    "{},{}  {} × {} px",
                    sr.x + desktop.origin_x,
                    sr.y + desktop.origin_y,
                    sr.w,
                    sr.h
                );
                let fpx = dp(13.5);
                let badge_w = (dim_txt.len() as i32 * dp(8.0) + dp(22.0)).max(dp(145.0));
                let badge_h = dp(28.0);
                let bx = sr.x.min((desk_w as i32 - badge_w - dp(8.0)).max(dp(8.0)));
                let by = if sr.y >= badge_h + dp(8.0) {
                    sr.y - badge_h - dp(6.0)
                } else {
                    sr.y + dp(8.0)
                };
                let blx = (bx - rx0) as f32;
                let bly = (by - ry0) as f32;
                draw_glass_panel(&mut pm, blx, bly, badge_w as f32, badge_h as f32, 7.0 * s);
                text_items.push(UiTextItem::centered(
                    ScreenRect { x: bx, y: by, w: badge_w, h: badge_h },
                    dim_txt,
                    [248, 250, 252],
                    fpx,
                ));
            }

            composite_pixmap_onto_bgra(dst_bgra, desk_w, desk_h, &pm, rx0, ry0);
        }
    }

    // 2. HiDPI Pixel Magnifier Loupe
    if !is_locked_sel || is_selecting {
        draw_modern_magnifier(dst_bgra, desk_w, desk_h, desktop, cursor, color_fmt_rgb, s, accent_rgb, &mut text_items);
    }

    // 2.5 Selected annotation dashed frame + interactive endpoint/corner handles + Inline WYSIWYG Text Box chrome
    if let Some(ar) = selected_ann_rect {
        if selected_ann_handles.len() != 2 {
            draw_dashed_selection_box(dst_bgra, desk_w, desk_h, ar, [250, 204, 21, 230], false, s);
        }
    }
    if !selected_ann_handles.is_empty() {
        draw_annotation_handles(dst_bgra, desk_w, desk_h, selected_ann_handles, [249, 115, 22, 255], s);
    }
    if let Some(it) = inline_text {
        draw_inline_text_chrome(dst_bgra, desk_w, desk_h, it, s, &mut text_items);
    }

    // 3. HiDPI Draggable Glass Toolbar + Crisp Vector Icons + Hover Tooltip
    if let Some(lay) = layout {
        render_toolbar_onto_bgra(dst_bgra, desk_w, desk_h, lay, hover_btn, &mut text_items);
    }

    // 4. PixPin / RustPin-style Bottom-Left Contextual Shortcut HUD (auto-dodges cursor/selection/toolbar!)
    if show_shortcut_hud && !is_selecting {
        draw_shortcut_hud(
            dst_bgra,
            desk_w,
            desk_h,
            mon_bounds,
            is_locked_sel,
            cursor,
            sel,
            layout,
            s,
            accent_rgb,
            &mut text_items,
        );
    }

    text_items
}

fn rects_overlap(a: ScreenRect, b: ScreenRect) -> bool {
    a.x < b.right() && a.right() > b.x && a.y < b.bottom() && a.bottom() > b.y
}

#[allow(clippy::too_many_arguments)]
pub fn draw_shortcut_hud(
    dst_bgra: &mut [u8],
    desk_w: u32,
    desk_h: u32,
    mon_bounds: ScreenRect,
    is_locked_sel: bool,
    cursor: (i32, i32),
    sel: Option<ScreenRect>,
    layout: Option<&ToolbarLayout>,
    s: f32,
    accent_rgb: [u8; 3],
    text_items: &mut Vec<UiTextItem>,
) {
    let dp = |v: f32| -> i32 { (v * s).round() as i32 };
    let rows: &[(&str, &str)] = if is_locked_sel {
        &[
            ("Enter / 双击", "复制截图并完成"),
            ("1~9 / T", "图形 · 擦除 · 文字"),
            ("Shift + 拖柄", "45° / 1:1 精准吸附"),
            ("P / B / S", "贴图 · 美化 · 另存为"),
            ("L / G / O / A", "长截 · 录屏 · OCR · AI"),
            ("方向键", "1px 微调选区"),
            ("Ctrl+Z / H", "撤销 · 隐藏本提示"),
        ]
    } else {
        &[
            ("左键拖拽", "框选截屏区域"),
            ("鼠标滚轮", "切换 UIA 控件层级"),
            ("Shift", "切换 HEX / RGB 色制"),
            ("C", "复制当前像素色号"),
            ("L", "悬停区域直接长截屏"),
            ("右键 / Esc", "取消退出"),
            ("H", "隐藏 / 显示本提示"),
        ]
    };

    let pad_x = dp(12.0);
    let pad_y = dp(10.0);
    let hdr_h = dp(24.0);
    let row_h = dp(25.0);
    let key_w = dp(96.0);
    let desc_w = dp(142.0);
    let gap = dp(10.0);
    let card_w = pad_x * 2 + key_w + gap + desc_w;
    let card_h = pad_y * 2 + hdr_h + dp(6.0) + rows.len() as i32 * row_h;
    let margin = dp(16.0);

    let bl = ScreenRect {
        x: (mon_bounds.x + margin).max(0),
        y: (mon_bounds.bottom() - card_h - margin).max(mon_bounds.y + margin),
        w: card_w,
        h: card_h,
    };
    let br = ScreenRect {
        x: (mon_bounds.right() - card_w - margin).max(mon_bounds.x + margin),
        y: bl.y,
        w: card_w,
        h: card_h,
    };

    let is_blocked = |cand: ScreenRect| -> bool {
        let padded = ScreenRect {
            x: cand.x - dp(12.0),
            y: cand.y - dp(12.0),
            w: cand.w + dp(24.0),
            h: cand.h + dp(24.0),
        };
        if padded.contains(cursor.0, cursor.1) {
            return true;
        }
        if is_locked_sel {
            if let Some(sr) = sel {
                if rects_overlap(padded, sr) {
                    return true;
                }
            }
        }
        if let Some(lay) = layout {
            if rects_overlap(padded, lay.main_panel) {
                return true;
            }
            if let Some(sp) = lay.sub_panel {
                if rects_overlap(padded, sp) {
                    return true;
                }
            }
            if let Some(dd) = lay.dropdown_panel {
                if rects_overlap(padded, dd) {
                    return true;
                }
            }
        }
        false
    };

    let card = if !is_blocked(bl) {
        bl
    } else if !is_blocked(br) {
        br
    } else {
        return;
    };

    let sh_pad = dp(14.0);
    let ox = (card.x - sh_pad).max(0);
    let oy = (card.y - sh_pad).max(0);
    let ex = (card.right() + sh_pad).min(desk_w as i32);
    let ey = (card.bottom() + sh_pad).min(desk_h as i32);
    let pw = (ex - ox).max(1) as u32;
    let ph = (ey - oy).max(1) as u32;
    let Some(mut pm) = Pixmap::new(pw, ph) else { return };

    let fx = (card.x - ox) as f32;
    let fy = (card.y - oy) as f32;
    draw_glass_panel(&mut pm, fx, fy, card.w as f32, card.h as f32, 10.0 * s);

    // Subtle header with live accent dot + divider
    fill_circle(
        &mut pm,
        fx + pad_x as f32 + 4.5 * s,
        fy + pad_y as f32 + hdr_h as f32 * 0.5,
        3.6 * s,
        [accent_rgb[0], accent_rgb[1], accent_rgb[2], 255],
    );
    let hdr_fpx = dp(12.5);
    let row_fpx = dp(12.0);
    text_items.push(UiTextItem::left(
        ScreenRect {
            x: card.x + pad_x + dp(14.0),
            y: card.y + pad_y,
            w: card.w - pad_x * 2 - dp(72.0),
            h: hdr_h,
        },
        if is_locked_sel { "标注快捷键提示" } else { "截屏快捷键提示" },
        [248, 250, 252],
        hdr_fpx,
        None,
    ));
    text_items.push(UiTextItem::centered(
        ScreenRect {
            x: card.right() - pad_x - dp(56.0),
            y: card.y + pad_y,
            w: dp(56.0),
            h: hdr_h,
        },
        "H 隐藏",
        [148, 163, 184],
        dp(11.5),
    ));

    let div_y = fy + (pad_y + hdr_h + dp(2.0)) as f32;
    draw_line(
        &mut pm,
        fx + pad_x as f32,
        div_y,
        fx + (card.w - pad_x) as f32,
        div_y,
        [255, 255, 255, 28],
        1.0 * s,
    );

    let y0 = card.y + pad_y + hdr_h + dp(6.0);
    let key_h = row_h - dp(4.0);
    for (i, &(k_lbl, d_lbl)) in rows.iter().enumerate() {
        let ry = y0 + i as i32 * row_h;
        let kr = ScreenRect {
            x: card.x + pad_x,
            y: ry + dp(2.0),
            w: key_w,
            h: key_h,
        };
        let kfx = (kr.x - ox) as f32;
        let kfy = (kr.y - oy) as f32;
        fill_rounded_rect(&mut pm, kfx, kfy, kr.w as f32, kr.h as f32, 5.0 * s, [255, 255, 255, 22]);
        stroke_rounded_rect(&mut pm, kfx + 0.5, kfy + 0.5, kr.w as f32 - 1.0, kr.h as f32 - 1.0, 5.0 * s, [255, 255, 255, 56], 1.0 * s);

        text_items.push(UiTextItem::centered(kr, k_lbl, [248, 250, 252], row_fpx));
        text_items.push(UiTextItem::left(
            ScreenRect {
                x: kr.right() + gap,
                y: ry,
                w: desc_w,
                h: row_h,
            },
            d_lbl,
            [203, 213, 225],
            row_fpx,
            None,
        ));
    }

    composite_pixmap_onto_bgra(dst_bgra, desk_w, desk_h, &pm, ox, oy);
}

pub fn render_toolbar_onto_bgra(
    dst_bgra: &mut [u8],
    desk_w: u32,
    desk_h: u32,
    lay: &ToolbarLayout,
    hover_btn: Option<usize>,
    text_items: &mut Vec<UiTextItem>,
) {
    let s = lay.dpi_scale.clamp(1.0, 2.5);
    let dp = |v: f32| -> i32 { (v * s).round() as i32 };

    let mut min_x = lay.main_panel.x;
    let mut min_y = lay.main_panel.y;
    let mut max_x = lay.main_panel.right();
    let mut max_y = lay.main_panel.bottom();
    if let Some(sp) = lay.sub_panel {
        min_x = min_x.min(sp.x);
        min_y = min_y.min(sp.y);
        max_x = max_x.max(sp.right());
        max_y = max_y.max(sp.bottom());
    }
    if let Some(dp_rect) = lay.dropdown_panel {
        min_x = min_x.min(dp_rect.x);
        min_y = min_y.min(dp_rect.y);
        max_x = max_x.max(dp_rect.right());
        max_y = max_y.max(dp_rect.bottom());
    }

    let tip_fpx = dp(14.5);
    let tooltip_info = if lay.dropdown_panel.is_some() {
        None
    } else {
        hover_btn
            .and_then(|idx| lay.buttons.get(idx))
            .filter(|b| !b.tooltip.is_empty())
            .map(|b| {
                let txt_w: i32 = b
                    .tooltip
                    .chars()
                    .map(|c| if c.is_ascii() { dp(8.5) } else { dp(15.0) })
                    .sum();
                let tw = (txt_w + dp(24.0)).max(dp(72.0));
                let th = dp(32.0);
                let tx = (b.rect.x + b.rect.w / 2 - tw / 2)
                    .max(dp(8.0))
                    .min((desk_w as i32 - tw - dp(8.0)).max(dp(8.0)));
                let ty = if b.row == 0 {
                    if lay.main_panel.y >= th + dp(12.0) {
                        lay.main_panel.y - th - dp(8.0)
                    } else {
                        lay.main_panel.bottom() + dp(8.0)
                    }
                } else {
                    let base = lay.sub_panel.unwrap_or(lay.main_panel);
                    if base.bottom() + th + dp(12.0) < desk_h as i32 {
                        base.bottom() + dp(8.0)
                    } else {
                        base.y - th - dp(8.0)
                    }
                };
                (ScreenRect { x: tx, y: ty, w: tw, h: th }, b.tooltip)
            })
    };

    if let Some((tr, _)) = tooltip_info {
        min_x = min_x.min(tr.x);
        min_y = min_y.min(tr.y);
        max_x = max_x.max(tr.right());
        max_y = max_y.max(tr.bottom());
    }

    let pad = dp(20.0);
    let ox = (min_x - pad).max(0);
    let oy = (min_y - pad).max(0);
    let ex = (max_x + pad).min(desk_w as i32);
    let ey = (max_y + pad).min(desk_h as i32);
    let pw = (ex - ox).max(1) as u32;
    let ph = (ey - oy).max(1) as u32;

    let Some(mut pm) = Pixmap::new(pw, ph) else {
        return;
    };

    // Main frosted glass panel
    draw_glass_panel(
        &mut pm,
        (lay.main_panel.x - ox) as f32,
        (lay.main_panel.y - oy) as f32,
        lay.main_panel.w as f32,
        lay.main_panel.h as f32,
        12.0 * s,
    );

    // Tactile 6-dot drag grip handle (`⋮⋮`) on left edge of toolbar!
    let gx = (lay.grip_rect.x - ox) as f32 + lay.grip_rect.w as f32 * 0.5;
    let gy = (lay.grip_rect.y - oy) as f32 + lay.grip_rect.h as f32 * 0.5;
    let dot_r = 1.65 * s;
    for row in [-1.0f32, 0.0, 1.0] {
        for col in [-1.0f32, 1.0] {
            fill_circle(
                &mut pm,
                gx + col * 3.2 * s,
                gy + row * 5.2 * s,
                dot_r,
                [148, 163, 184, 180],
            );
        }
    }

    if let Some(sp) = lay.sub_panel {
        draw_glass_panel(
            &mut pm,
            (sp.x - ox) as f32,
            (sp.y - oy) as f32,
            sp.w as f32,
            sp.h as f32,
            10.0 * s,
        );
    }

    for &(dx, y0, y1) in &lay.dividers {
        draw_line(
            &mut pm,
            (dx - ox) as f32 + 0.5,
            (y0 - oy) as f32,
            (dx - ox) as f32 + 0.5,
            (y1 - oy) as f32,
            [255, 255, 255, 38],
            1.1 * s,
        );
    }

    let sub_fpx = dp(13.8);
    let icon_scale = s * 1.12;

    // Pass 1: Draw main bar (row 0) and sub bar (row 1) buttons
    for (idx, b) in lay.buttons.iter().enumerate() {
        if b.row == 2 {
            continue;
        }
        let hovered = hover_btn == Some(idx);
        let bx = (b.rect.x - ox) as f32;
        let by = (b.rect.y - oy) as f32;
        let bw = b.rect.w as f32;
        let bh = b.rect.h as f32;
        let cx = bx + bw * 0.5;
        let cy = by + bh * 0.5;
        let is_color = matches!(b.action, UiAction::Color(_) | UiAction::PickCustomColor);
        let is_dropdown_pill = matches!(
            b.action,
            UiAction::ToggleFontDropdown | UiAction::ToggleSizeDropdown
        );

        if b.is_primary {
            let col = if hovered { [22, 163, 74, 255] } else { [34, 197, 94, 245] };
            fill_rounded_rect(&mut pm, bx, by + 1.0, bw, bh - 2.0, 8.5 * s, col);
        } else if b.is_danger && hovered {
            fill_rounded_rect(&mut pm, bx, by, bw, bh, 8.5 * s, [220, 38, 38, 220]);
        } else if is_dropdown_pill {
            let fill = if b.active {
                [249, 115, 22, 46]
            } else if hovered {
                [255, 255, 255, 28]
            } else {
                [255, 255, 255, 16]
            };
            let border = if b.active {
                [251, 146, 60, 210]
            } else {
                [255, 255, 255, 44]
            };
            fill_rounded_rect(&mut pm, bx, by + 1.0, bw, bh - 2.0, 8.0 * s, fill);
            stroke_rounded_rect(&mut pm, bx + 0.5, by + 1.5, bw - 1.0, bh - 3.0, 8.0 * s, border, 1.1 * s);
        } else if b.active && !is_color {
            fill_rounded_rect(&mut pm, bx, by, bw, bh, 8.5 * s, [249, 115, 22, 58]);
            stroke_rounded_rect(&mut pm, bx + 0.5, by + 0.5, bw - 1.0, bh - 1.0, 8.5 * s, [251, 146, 60, 195], 1.3 * s);
        } else if hovered && !is_color {
            fill_rounded_rect(&mut pm, bx, by, bw, bh, 8.5 * s, [255, 255, 255, 30]);
        }

        match b.action {
            UiAction::PickCustomColor => {
                // Active color swatch with rainbow-accented outer ring (like Photoshop / PixPin!)
                let sz = 21.0 * s;
                let rx = cx - sz * 0.5;
                let ry = cy - sz * 0.5;
                // Vibrant multi-hue outer ring frame
                stroke_rounded_rect(&mut pm, rx - 2.2 * s, ry - 2.2 * s, sz + 4.4 * s, sz + 4.4 * s, 6.2 * s, [56, 189, 248, 220], 2.0 * s);
                draw_line(&mut pm, rx - 1.0 * s, ry - 2.2 * s, rx + sz * 0.55, ry - 2.2 * s, [249, 115, 22, 245], 2.1 * s);
                draw_line(&mut pm, rx + sz * 0.5, ry - 2.2 * s, rx + sz + 1.0 * s, ry - 2.2 * s, [234, 179, 8, 245], 2.1 * s);
                draw_line(&mut pm, rx - 2.2 * s, ry + sz * 0.4, rx - 2.2 * s, ry + sz + 1.0 * s, [168, 85, 247, 240], 2.1 * s);
                draw_line(&mut pm, rx + sz + 2.2 * s, ry + sz * 0.4, rx + sz + 2.2 * s, ry + sz + 1.0 * s, [34, 197, 94, 240], 2.1 * s);
                fill_rounded_rect(&mut pm, rx, ry, sz, sz, 4.5 * s, lay.active_color);
                stroke_rounded_rect(&mut pm, rx, ry, sz, sz, 4.5 * s, [255, 255, 255, 190], 1.1 * s);
            }
            UiAction::Color(cidx) => {
                // Crisp rounded-square palette swatches (matching upgraded design!)
                let c = PALETTE[cidx];
                let sz = 18.0 * s;
                let rx = cx - sz * 0.5;
                let ry = cy - sz * 0.5;
                if b.active {
                    stroke_rounded_rect(&mut pm, rx - 2.6 * s, ry - 2.6 * s, sz + 5.2 * s, sz + 5.2 * s, 6.5 * s, [255, 255, 255, 248], 1.9 * s);
                } else if hovered {
                    stroke_rounded_rect(&mut pm, rx - 2.0 * s, ry - 2.0 * s, sz + 4.0 * s, sz + 4.0 * s, 6.0 * s, [255, 255, 255, 145], 1.3 * s);
                }
                fill_rounded_rect(&mut pm, rx, ry, sz, sz, 4.5 * s, c);
                let border_alpha = if c[0] > 230 && c[1] > 230 && c[2] > 230 { 165 } else { 85 };
                stroke_rounded_rect(&mut pm, rx, ry, sz, sz, 4.5 * s, [255, 255, 255, border_alpha], 1.0 * s);
            }
            UiAction::ToggleTextBold => {
                let col = if b.active { [251, 146, 60, 255] } else { [241, 245, 249, 248] };
                draw_text_style_icon(&mut pm, b.action, cx, cy, s, col);
            }
            UiAction::ToggleTextItalic => {
                let col = if b.active { [251, 146, 60, 255] } else { [241, 245, 249, 248] };
                draw_text_style_icon(&mut pm, b.action, cx, cy, s, col);
            }
            UiAction::ToggleTextOutline => {
                let col = if b.active { [251, 146, 60, 255] } else { [241, 245, 249, 248] };
                draw_text_style_icon(&mut pm, b.action, cx, cy, s, col);
            }
            UiAction::ToggleTextBg => {
                let col = if b.active { [251, 146, 60, 255] } else { [241, 245, 249, 248] };
                draw_text_style_icon(&mut pm, b.action, cx, cy, s, col);
            }
            UiAction::ToggleFontDropdown => {
                // Left 'T' glyph + font name + right chevron
                let col = if b.active { [251, 146, 60, 255] } else { [203, 213, 225, 240] };
                draw_small_t_glyph(&mut pm, bx + 13.0 * s, cy, s, col);
                draw_chevron(&mut pm, bx + bw - 13.0 * s, cy, s, b.active, [203, 213, 225, 235]);
                let tc = if b.active { [253, 186, 116] } else { [248, 250, 252] };
                text_items.push(UiTextItem::left(
                    ScreenRect {
                        x: b.rect.x + dp(25.0),
                        y: b.rect.y,
                        w: (b.rect.w - dp(46.0)).max(dp(20.0)),
                        h: b.rect.h,
                    },
                    b.text_label.clone(),
                    tc,
                    sub_fpx,
                    None,
                ));
            }
            UiAction::ToggleSizeDropdown => {
                // Left 'A↕' indicator + numeric size + right chevron
                let col = if b.active { [251, 146, 60, 255] } else { [203, 213, 225, 240] };
                draw_small_size_glyph(&mut pm, bx + 14.0 * s, cy, s, col);
                draw_chevron(&mut pm, bx + bw - 12.0 * s, cy, s, b.active, [203, 213, 225, 235]);
                let tc = if b.active { [253, 186, 116] } else { [248, 250, 252] };
                text_items.push(UiTextItem::centered(
                    ScreenRect {
                        x: b.rect.x + dp(22.0),
                        y: b.rect.y,
                        w: (b.rect.w - dp(40.0)).max(dp(18.0)),
                        h: b.rect.h,
                    },
                    b.text_label.clone(),
                    tc,
                    sub_fpx,
                ));
            }
            UiAction::Width(widx) => {
                let r = match widx {
                    0 => 2.8 * s,
                    1 => 4.6 * s,
                    _ => 6.8 * s,
                };
                let col = if b.active { [251, 146, 60, 255] } else { [226, 232, 240, 240] };
                fill_circle(&mut pm, cx, cy, r, col);
            }
            UiAction::AiTranslate | UiAction::AiFormula | UiAction::AiTable => {
                if !hovered {
                    fill_rounded_rect(&mut pm, bx, by, bw, bh, 7.5 * s, [139, 92, 246, 44]);
                    stroke_rounded_rect(&mut pm, bx + 0.5, by + 0.5, bw - 1.0, bh - 1.0, 7.5 * s, [167, 139, 250, 105], 1.1 * s);
                } else {
                    fill_rounded_rect(&mut pm, bx, by, bw, bh, 7.5 * s, [139, 92, 246, 135]);
                }
                text_items.push(UiTextItem::centered(b.rect, b.text_label.clone(), [248, 246, 255], sub_fpx));
            }
            other => {
                let icon_col = if b.is_primary {
                    [255, 255, 255, 255]
                } else if b.is_danger && hovered {
                    [255, 255, 255, 255]
                } else if b.active {
                    [251, 146, 60, 255]
                } else if other == UiAction::AiMenu {
                    [196, 181, 253, 255]
                } else if other == UiAction::Beautify {
                    [253, 186, 116, 255]
                } else {
                    [241, 245, 249, 248]
                };
                draw_vector_icon_scaled(&mut pm, other, cx, cy, icon_scale, icon_col);
            }
        }
    }

    // Pass 2: Floating Dropdown Panel + Items (drawn ON TOP of everything!)
    if let Some(dp_rect) = lay.dropdown_panel {
        draw_glass_panel(
            &mut pm,
            (dp_rect.x - ox) as f32,
            (dp_rect.y - oy) as f32,
            dp_rect.w as f32,
            dp_rect.h as f32,
            10.0 * s,
        );

        // Optional scrollbar thumb on right edge of font dropdown
        if let Some((offset, visible, total)) = lay.dropdown_scroll {
            if total > visible {
                let track_x = (dp_rect.right() - ox) as f32 - 7.5 * s;
                let track_y = (dp_rect.y - oy) as f32 + 8.0 * s;
                let track_h = (dp_rect.h as f32 - 16.0 * s).max(20.0);
                fill_rounded_rect(&mut pm, track_x, track_y, 3.6 * s, track_h, 2.0 * s, [255, 255, 255, 22]);
                let thumb_h = ((visible as f32 / total as f32) * track_h).max(22.0 * s).min(track_h);
                let max_off = (total - visible).max(1) as f32;
                let thumb_y = track_y + (offset as f32 / max_off) * (track_h - thumb_h);
                fill_rounded_rect(&mut pm, track_x, thumb_y, 3.6 * s, thumb_h, 2.0 * s, [203, 213, 225, 165]);
            }
        }

        let item_fpx = dp(15.0);
        for (idx, b) in lay.buttons.iter().enumerate() {
            if b.row != 2 {
                continue;
            }
            let hovered = hover_btn == Some(idx);
            let bx = (b.rect.x - ox) as f32;
            let by = (b.rect.y - oy) as f32;
            let bw = b.rect.w as f32;
            let bh = b.rect.h as f32;
            if b.active {
                fill_rounded_rect(&mut pm, bx, by, bw, bh, 7.0 * s, [249, 115, 22, 56]);
                stroke_rounded_rect(&mut pm, bx + 0.5, by + 0.5, bw - 1.0, bh - 1.0, 7.0 * s, [251, 146, 60, 185], 1.1 * s);
            } else if hovered {
                fill_rounded_rect(&mut pm, bx, by, bw, bh, 7.0 * s, [255, 255, 255, 28]);
            }

            let tc = if b.active { [253, 186, 116] } else { [241, 245, 249] };
            match b.action {
                UiAction::SelectFont(_) => {
                    text_items.push(
                        UiTextItem::left(
                            ScreenRect {
                                x: b.rect.x + dp(10.0),
                                y: b.rect.y,
                                w: (b.rect.w - dp(30.0)).max(dp(20.0)),
                                h: b.rect.h,
                            },
                            b.text_label.clone(),
                            tc,
                            item_fpx,
                            b.font_face.clone(),
                        )
                        .as_overlay(),
                    );
                    if b.active {
                        draw_small_check(&mut pm, bx + bw - 18.0 * s, by + bh * 0.5, s, [251, 146, 60, 255]);
                    }
                }
                _ => {
                    text_items.push(
                        UiTextItem::centered(b.rect, b.text_label.clone(), tc, sub_fpx).as_overlay(),
                    );
                }
            }
        }
    }

    if let Some((tr, tip)) = tooltip_info {
        draw_glass_panel(
            &mut pm,
            (tr.x - ox) as f32,
            (tr.y - oy) as f32,
            tr.w as f32,
            tr.h as f32,
            8.0 * s,
        );
        text_items.push(UiTextItem::centered(tr, tip, [248, 250, 252], tip_fpx));
    }

    composite_pixmap_onto_bgra(dst_bgra, desk_w, desk_h, &pm, ox, oy);
}

fn draw_chevron(pm: &mut Pixmap, cx: f32, cy: f32, s: f32, up: bool, col: [u8; 4]) {
    let mut pb = PathBuilder::new();
    let dy = if up { -2.2 * s } else { 2.2 * s };
    pb.move_to(cx - 4.0 * s, cy - dy * 0.6);
    pb.line_to(cx, cy + dy);
    pb.line_to(cx + 4.0 * s, cy - dy * 0.6);
    if let Some(p) = pb.finish() {
        stroke_path(pm, &p, col, 1.55 * s);
    }
}

fn draw_small_check(pm: &mut Pixmap, cx: f32, cy: f32, s: f32, col: [u8; 4]) {
    let mut pb = PathBuilder::new();
    pb.move_to(cx - 4.5 * s, cy + 0.2 * s);
    pb.line_to(cx - 1.2 * s, cy + 3.5 * s);
    pb.line_to(cx + 4.8 * s, cy - 3.4 * s);
    if let Some(p) = pb.finish() {
        stroke_path(pm, &p, col, 1.8 * s);
    }
}

fn draw_small_t_glyph(pm: &mut Pixmap, cx: f32, cy: f32, s: f32, col: [u8; 4]) {
    let mut pb = PathBuilder::new();
    pb.move_to(cx - 4.8 * s, cy - 5.2 * s);
    pb.line_to(cx + 4.8 * s, cy - 5.2 * s);
    pb.move_to(cx, cy - 5.2 * s);
    pb.line_to(cx, cy + 5.8 * s);
    pb.move_to(cx - 2.4 * s, cy + 5.8 * s);
    pb.line_to(cx + 2.4 * s, cy + 5.8 * s);
    if let Some(p) = pb.finish() {
        stroke_path(pm, &p, col, 1.55 * s);
    }
}

fn draw_small_size_glyph(pm: &mut Pixmap, cx: f32, cy: f32, s: f32, col: [u8; 4]) {
    // Crisp 'A' on left + vertical '↕' arrow on right
    let ax = cx - 3.5 * s;
    let mut pb = PathBuilder::new();
    pb.move_to(ax - 3.8 * s, cy + 5.2 * s);
    pb.line_to(ax, cy - 5.0 * s);
    pb.line_to(ax + 3.8 * s, cy + 5.2 * s);
    pb.move_to(ax - 2.3 * s, cy + 1.8 * s);
    pb.line_to(ax + 2.3 * s, cy + 1.8 * s);
    // Up-down arrow
    let ux = cx + 4.6 * s;
    pb.move_to(ux, cy - 4.8 * s);
    pb.line_to(ux, cy + 4.8 * s);
    pb.move_to(ux - 2.0 * s, cy - 2.6 * s);
    pb.line_to(ux, cy - 4.8 * s);
    pb.line_to(ux + 2.0 * s, cy - 2.6 * s);
    pb.move_to(ux - 2.0 * s, cy + 2.6 * s);
    pb.line_to(ux, cy + 4.8 * s);
    pb.line_to(ux + 2.0 * s, cy + 2.6 * s);
    if let Some(p) = pb.finish() {
        stroke_path(pm, &p, col, 1.35 * s);
    }
}

fn draw_text_style_icon(pm: &mut Pixmap, action: UiAction, cx: f32, cy: f32, s: f32, col: [u8; 4]) {
    match action {
        UiAction::ToggleTextBold => {
            // Crisp bold 'B'
            let mut pb = PathBuilder::new();
            let lx = cx - 4.2 * s;
            let ty = cy - 6.0 * s;
            let by = cy + 6.0 * s;
            pb.move_to(lx, ty);
            pb.line_to(lx, by);
            pb.move_to(lx, ty);
            pb.line_to(cx + 1.2 * s, ty);
            pb.cubic_to(cx + 5.0 * s, ty, cx + 5.0 * s, cy - 0.3 * s, cx + 1.2 * s, cy - 0.3 * s);
            pb.line_to(lx, cy - 0.3 * s);
            pb.move_to(lx, cy - 0.3 * s);
            pb.line_to(cx + 1.8 * s, cy - 0.3 * s);
            pb.cubic_to(cx + 5.8 * s, cy - 0.3 * s, cx + 5.8 * s, by, cx + 1.8 * s, by);
            pb.line_to(lx, by);
            if let Some(p) = pb.finish() {
                stroke_path(pm, &p, col, 2.35 * s);
            }
        }
        UiAction::ToggleTextItalic => {
            // Crisp slanted 'I' with subtle serifs
            let mut pb = PathBuilder::new();
            pb.move_to(cx - 1.5 * s, cy - 6.0 * s);
            pb.line_to(cx + 4.5 * s, cy - 6.0 * s);
            pb.move_to(cx + 1.6 * s, cy - 6.0 * s);
            pb.line_to(cx - 1.6 * s, cy + 6.0 * s);
            pb.move_to(cx - 4.5 * s, cy + 6.0 * s);
            pb.line_to(cx + 1.5 * s, cy + 6.0 * s);
            if let Some(p) = pb.finish() {
                stroke_path(pm, &p, col, 1.85 * s);
            }
        }
        UiAction::ToggleTextOutline => {
            // Hollow outline 'T' (matching Image 5's outline T icon!)
            let mut pb = PathBuilder::new();
            pb.move_to(cx - 6.2 * s, cy - 6.2 * s);
            pb.line_to(cx + 6.2 * s, cy - 6.2 * s);
            pb.line_to(cx + 6.2 * s, cy - 3.2 * s);
            pb.line_to(cx + 2.0 * s, cy - 3.2 * s);
            pb.line_to(cx + 2.0 * s, cy + 6.2 * s);
            pb.line_to(cx - 2.0 * s, cy + 6.2 * s);
            pb.line_to(cx - 2.0 * s, cy - 3.2 * s);
            pb.line_to(cx - 6.2 * s, cy - 3.2 * s);
            pb.close();
            if let Some(p) = pb.finish() {
                stroke_path(pm, &p, col, 1.45 * s);
            }
        }
        UiAction::ToggleTextBg => {
            // Dashed rounded square with subtle bottom-right drop shadow (matching Image 5's 4th icon!)
            let x0 = cx - 6.2 * s;
            let y0 = cy - 6.2 * s;
            let sz = 10.8 * s;
            // Offset shadow L-accent
            let sh = [col[0], col[1], col[2], 125];
            let mut spb = PathBuilder::new();
            spb.move_to(x0 + 3.2 * s, y0 + sz + 2.4 * s);
            spb.line_to(x0 + sz + 2.4 * s, y0 + sz + 2.4 * s);
            spb.line_to(x0 + sz + 2.4 * s, y0 + 3.2 * s);
            if let Some(p) = spb.finish() {
                stroke_path(pm, &p, sh, 1.65 * s);
            }
            // Dashed box segments
            let d = 3.2 * s;
            draw_line(pm, x0, y0, x0 + d, y0, col, 1.5 * s);
            draw_line(pm, x0 + sz - d, y0, x0 + sz, y0, col, 1.5 * s);
            draw_line(pm, x0, y0 + sz, x0 + d, y0 + sz, col, 1.5 * s);
            draw_line(pm, x0 + sz - d, y0 + sz, x0 + sz, y0 + sz, col, 1.5 * s);
            draw_line(pm, x0, y0, x0, y0 + d, col, 1.5 * s);
            draw_line(pm, x0, y0 + sz - d, x0, y0 + sz, col, 1.5 * s);
            draw_line(pm, x0 + sz, y0, x0 + sz, y0 + d, col, 1.5 * s);
            draw_line(pm, x0 + sz, y0 + sz - d, x0 + sz, y0 + sz, col, 1.5 * s);
        }
        _ => {}
    }
}

fn draw_modern_magnifier(
    dst_bgra: &mut [u8],
    desk_w: u32,
    desk_h: u32,
    desktop: &CapturedDesktop,
    cursor: (i32, i32),
    color_fmt_rgb: bool,
    s: f32,
    accent_rgb: [u8; 3],
    text_items: &mut Vec<UiTextItem>,
) {
    let dp = |v: f32| -> i32 { (v * s).round() as i32 };
    let (cx, cy) = cursor;
    let grid = 13i32;
    let cell = dp(11.0);
    let grid_px = grid * cell;
    let pad = dp(8.0);
    let card_w = (grid_px + pad * 2).max(dp(196.0));
    let card_h = grid_px + pad * 2 + dp(74.0);

    let off = dp(24.0);
    let lx = if cx + off + card_w < desk_w as i32 {
        cx + off
    } else {
        (cx - off - card_w).max(dp(10.0))
    };
    let ly = if cy + off + card_h < desk_h as i32 {
        cy + off
    } else {
        (cy - off - card_h).max(dp(10.0))
    };

    let margin = dp(16.0);
    let ox = (lx - margin).max(0);
    let oy = (ly - margin).max(0);
    let pw = ((lx + card_w + margin).min(desk_w as i32) - ox).max(1) as u32;
    let ph = ((ly + card_h + margin).min(desk_h as i32) - oy).max(1) as u32;
    let Some(mut pm) = Pixmap::new(pw, ph) else { return };

    let fx = (lx - ox) as f32;
    let fy = (ly - oy) as f32;
    draw_glass_panel(&mut pm, fx, fy, card_w as f32, card_h as f32, 11.0 * s);

    let gx0 = fx + ((card_w - grid_px) / 2) as f32;
    let gy0 = fy + pad as f32;
    let half = grid / 2;
    for dy in -half..=half {
        for dx in -half..=half {
            let (r, g, b) = desktop.pixel_rgb(cx + dx, cy + dy);
            let px = gx0 + ((dx + half) * cell) as f32;
            let py = gy0 + ((dy + half) * cell) as f32;
            fill_rect(&mut pm, px, py, cell as f32, cell as f32, [r, g, b, 255]);
        }
    }

    for i in 1..grid {
        let o = (i * cell) as f32;
        draw_line(&mut pm, gx0 + o, gy0, gx0 + o, gy0 + grid_px as f32, [255, 255, 255, 28], 1.0);
        draw_line(&mut pm, gx0, gy0 + o, gx0 + grid_px as f32, gy0 + o, [255, 255, 255, 28], 1.0);
    }

    let mid_px = gx0 + (half * cell) as f32;
    let mid_py = gy0 + (half * cell) as f32;
    stroke_rounded_rect(&mut pm, mid_px - 0.5, mid_py - 0.5, cell as f32 + 1.0, cell as f32 + 1.0, 1.5, [0, 0, 0, 195], 2.5 * s);
    stroke_rounded_rect(&mut pm, mid_px, mid_py, cell as f32, cell as f32, 1.5, [accent_rgb[0], accent_rgb[1], accent_rgb[2], 255], 1.6 * s);
    stroke_rounded_rect(&mut pm, gx0, gy0, grid_px as f32, grid_px as f32, 4.0 * s, [255, 255, 255, 52], 1.0 * s);

    let (r, g, b) = desktop.pixel_rgb(cx, cy);
    let sw_sz = 14.0 * s;
    let sw_x = fx + pad as f32 + 4.0 * s;
    let sw_y = gy0 + grid_px as f32 + 9.0 * s;
    fill_rounded_rect(&mut pm, sw_x, sw_y, sw_sz, sw_sz, 3.5 * s, [r, g, b, 255]);
    stroke_rounded_rect(&mut pm, sw_x, sw_y, sw_sz, sw_sz, 3.5 * s, [255, 255, 255, 190], 1.0 * s);

    let color_str = if color_fmt_rgb {
        format!("rgb({}, {}, {})", r, g, b)
    } else {
        format!("#{:02X}{:02X}{:02X} ({},{})", r, g, b, cx + desktop.origin_x, cy + desktop.origin_y)
    };
    let fpx_main = dp(13.0);
    let fpx_sub = dp(12.0);
    text_items.push(UiTextItem::centered(
        ScreenRect {
            x: lx + pad + dp(22.0),
            y: ly + pad + grid_px + dp(6.0),
            w: card_w - pad * 2 - dp(22.0),
            h: dp(21.0),
        },
        color_str,
        [248, 250, 252],
        fpx_main,
    ));
    text_items.push(UiTextItem::centered(
        ScreenRect {
            x: lx + pad,
            y: ly + pad + grid_px + dp(29.0),
            w: card_w - pad * 2,
            h: dp(20.0),
        },
        "Shift 切色制 · C 复制色号",
        [186, 196, 214],
        fpx_sub,
    ));
    text_items.push(UiTextItem::centered(
        ScreenRect {
            x: lx + pad,
            y: ly + pad + grid_px + dp(50.0),
            w: card_w - pad * 2,
            h: dp(20.0),
        },
        "滚轮切层级 · L 长截屏",
        [186, 196, 214],
        fpx_sub,
    ));

    composite_pixmap_onto_bgra(dst_bgra, desk_w, desk_h, &pm, ox, oy);
}

fn draw_glass_panel(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32) {
    fill_rounded_rect(pm, x - 3.5, y + 4.5, w + 7.0, h + 7.0, r + 3.5, [0, 0, 0, 28]);
    fill_rounded_rect(pm, x - 1.8, y + 2.8, w + 3.6, h + 3.6, r + 1.8, [0, 0, 0, 44]);
    fill_rounded_rect(pm, x, y + 1.5, w, h + 1.2, r, [0, 0, 0, 64]);
    fill_rounded_rect(pm, x, y, w, h, r, [22, 26, 35, 242]);
    stroke_rounded_rect(pm, x + 0.5, y + 0.5, w - 1.0, h - 1.0, r, [255, 255, 255, 42], 1.1);
}

/// Draw crisp vector icons centered at `(cx, cy)` scaled cleanly by `scale` via tiny-skia Transform!
fn draw_vector_icon_scaled(
    pm: &mut Pixmap,
    action: UiAction,
    cx: f32,
    cy: f32,
    scale: f32,
    col: [u8; 4],
) {
    let tf = Transform::from_scale(scale, scale).post_translate(cx, cy);
    let sw = 1.75;

    let stroke_t = |pm: &mut Pixmap, p: &Path, c: [u8; 4], width: f32| {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(c[0], c[1], c[2], c[3]));
        paint.anti_alias = true;
        let st = Stroke {
            width,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Default::default()
        };
        pm.stroke_path(p, &paint, &st, tf, None);
    };
    let fill_t = |pm: &mut Pixmap, p: &Path, c: [u8; 4]| {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(c[0], c[1], c[2], c[3]));
        paint.anti_alias = true;
        pm.fill_path(p, &paint, FillRule::Winding, tf, None);
    };
    let line_t = |pm: &mut Pixmap, x0: f32, y0: f32, x1: f32, y1: f32, c: [u8; 4], w: f32| {
        let mut pb = PathBuilder::new();
        pb.move_to(x0, y0);
        pb.line_to(x1, y1);
        if let Some(p) = pb.finish() {
            stroke_t(pm, &p, c, w);
        }
    };
    let rrect_t = |pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, c: [u8; 4], lw: f32| {
        if let Some(p) = rounded_rect_path(x, y, w, h, r) {
            stroke_t(pm, &p, c, lw);
        }
    };
    let sparkle_t = |pm: &mut Pixmap, sx: f32, sy: f32, r: f32, c: [u8; 4]| {
        let k = r * 0.24;
        let mut pb = PathBuilder::new();
        pb.move_to(sx, sy - r);
        pb.quad_to(sx + k, sy - k, sx + r, sy);
        pb.quad_to(sx + k, sy + k, sx, sy + r);
        pb.quad_to(sx - k, sy + k, sx - r, sy);
        pb.quad_to(sx - k, sy - k, sx, sy - r);
        pb.close();
        if let Some(p) = pb.finish() {
            fill_t(pm, &p, c);
        }
    };

    match action {
        UiAction::Tool(ToolKind::Rect) => {
            rrect_t(pm, -7.5, -5.8, 15.0, 11.6, 2.2, col, sw);
        }
        UiAction::Tool(ToolKind::Ellipse) => {
            if let Some(rect) = tiny_skia::Rect::from_xywh(-7.8, -5.8, 15.6, 11.6) {
                if let Some(p) = PathBuilder::from_oval(rect) {
                    stroke_t(pm, &p, col, sw);
                }
            }
        }
        UiAction::Tool(ToolKind::Arrow) => {
            line_t(pm, -6.5, 6.0, 6.0, -6.0, col, sw);
            let mut pb = PathBuilder::new();
            pb.move_to(-0.5, -6.0);
            pb.line_to(6.2, -6.0);
            pb.line_to(6.2, 0.7);
            if let Some(p) = pb.finish() {
                stroke_t(pm, &p, col, sw);
            }
        }
        UiAction::Tool(ToolKind::Pen) => {
            let mut pb = PathBuilder::new();
            pb.move_to(-6.8, 6.8);
            pb.line_to(-5.2, 2.0);
            pb.line_to(3.4, -6.6);
            pb.line_to(6.8, -3.2);
            pb.line_to(-1.8, 5.4);
            pb.close();
            if let Some(p) = pb.finish() {
                stroke_t(pm, &p, col, 1.55);
            }
            line_t(pm, 1.2, -4.4, 4.6, -1.0, col, 1.3);
        }
        UiAction::Tool(ToolKind::Highlighter) => {
            let mut pb = PathBuilder::new();
            pb.move_to(-4.2, 3.0);
            pb.line_to(2.5, -6.2);
            pb.line_to(6.2, -3.4);
            pb.line_to(-0.4, 5.4);
            pb.close();
            if let Some(p) = pb.finish() {
                stroke_t(pm, &p, col, 1.55);
            }
            line_t(pm, -7.0, 6.6, 6.8, 6.6, [250, 204, 21, 245], 2.4);
        }
        UiAction::Tool(ToolKind::Mosaic) => {
            let sz = 4.2;
            for r in 0..3 {
                for c in 0..3 {
                    let alpha = if (r + c) % 2 == 0 { col[3] } else { col[3] / 3 };
                    if let Some(p) = rounded_rect_path(-6.5 + c as f32 * 4.5, -6.5 + r as f32 * 4.5, sz, sz, 0.8) {
                        fill_t(pm, &p, [col[0], col[1], col[2], alpha]);
                    }
                }
            }
        }
        UiAction::Tool(ToolKind::Blur) => {
            let mut pb = PathBuilder::new();
            pb.move_to(0.0, -7.5);
            pb.cubic_to(5.8, -0.8, 6.4, 2.8, 4.8, 5.2);
            pb.cubic_to(3.2, 7.4, -3.2, 7.4, -4.8, 5.2);
            pb.cubic_to(-6.4, 2.8, -5.8, -0.8, 0.0, -7.5);
            pb.close();
            if let Some(p) = pb.finish() {
                stroke_t(pm, &p, col, 1.65);
            }
            if let Some(c) = PathBuilder::from_circle(-1.6, 2.5, 1.4) {
                fill_t(pm, &c, [col[0], col[1], col[2], 145]);
            }
        }
        UiAction::Tool(ToolKind::SmartErase) => {
            let mut pb = PathBuilder::new();
            pb.move_to(-2.0, 6.0);
            pb.line_to(-6.5, 1.5);
            pb.line_to(0.5, -5.5);
            pb.line_to(5.5, -0.5);
            pb.line_to(-0.8, 6.0);
            pb.close();
            if let Some(p) = pb.finish() {
                stroke_t(pm, &p, col, 1.55);
            }
            line_t(pm, -6.5, 6.2, 6.0, 6.2, col, 1.5);
            sparkle_t(pm, 5.5, -5.5, 3.2, [250, 204, 21, 255]);
        }
        UiAction::Tool(ToolKind::StepBadge) => {
            if let Some(c) = PathBuilder::from_circle(0.0, 0.0, 7.2) {
                stroke_t(pm, &c, col, 1.65);
            }
            line_t(pm, 0.3, -3.6, 0.3, 3.8, col, 1.7);
            line_t(pm, -2.0, -2.0, 0.3, -3.6, col, 1.5);
            line_t(pm, -2.0, 3.8, 2.5, 3.8, col, 1.5);
        }
        UiAction::Tool(ToolKind::Text) => {
            line_t(pm, -6.0, -6.0, 6.0, -6.0, col, 1.9);
            line_t(pm, -6.0, -6.0, -6.0, -3.8, col, 1.6);
            line_t(pm, 6.0, -6.0, 6.0, -3.8, col, 1.6);
            line_t(pm, 0.0, -6.0, 0.0, 6.5, col, 1.9);
            line_t(pm, -2.8, 6.5, 2.8, 6.5, col, 1.6);
        }
        UiAction::Undo => {
            let mut pb = PathBuilder::new();
            pb.move_to(-5.8, -1.5);
            pb.line_to(1.5, -1.5);
            pb.cubic_to(6.8, -1.5, 6.8, 5.8, 1.2, 5.8);
            pb.line_to(-2.8, 5.8);
            if let Some(p) = pb.finish() {
                stroke_t(pm, &p, col, 1.65);
            }
            let mut head = PathBuilder::new();
            head.move_to(-2.2, -5.0);
            head.line_to(-6.0, -1.5);
            head.line_to(-2.2, 2.0);
            if let Some(p) = head.finish() {
                stroke_t(pm, &p, col, 1.65);
            }
        }
        UiAction::Redo => {
            let mut pb = PathBuilder::new();
            pb.move_to(5.8, -1.5);
            pb.line_to(-1.5, -1.5);
            pb.cubic_to(-6.8, -1.5, -6.8, 5.8, -1.2, 5.8);
            pb.line_to(2.8, 5.8);
            if let Some(p) = pb.finish() {
                stroke_t(pm, &p, col, 1.65);
            }
            let mut head = PathBuilder::new();
            head.move_to(2.2, -5.0);
            head.line_to(6.0, -1.5);
            head.line_to(2.2, 2.0);
            if let Some(p) = head.finish() {
                stroke_t(pm, &p, col, 1.65);
            }
        }
        UiAction::Scroll => {
            rrect_t(pm, -5.8, -7.2, 11.6, 14.4, 2.0, col, 1.55);
            line_t(pm, 0.0, -3.6, 0.0, 3.8, col, 1.6);
            let mut head = PathBuilder::new();
            head.move_to(-2.8, 1.2);
            head.line_to(0.0, 4.0);
            head.line_to(2.8, 1.2);
            if let Some(p) = head.finish() {
                stroke_t(pm, &p, col, 1.55);
            }
        }
        UiAction::Gif => {
            rrect_t(pm, -7.5, -5.2, 11.2, 10.4, 2.2, col, 1.6);
            let mut lens = PathBuilder::new();
            lens.move_to(3.8, -2.0);
            lens.line_to(7.8, -4.4);
            lens.line_to(7.8, 4.4);
            lens.line_to(3.8, 2.0);
            lens.close();
            if let Some(p) = lens.finish() {
                stroke_t(pm, &p, col, 1.5);
            }
            if let Some(c) = PathBuilder::from_circle(-2.0, 0.0, 2.4) {
                fill_t(pm, &c, [239, 68, 68, 255]);
            }
        }
        UiAction::Ocr => {
            for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                let mut pb = PathBuilder::new();
                pb.move_to(sx * 3.4, sy * 7.2);
                pb.line_to(sx * 7.2, sy * 7.2);
                pb.line_to(sx * 7.2, sy * 3.4);
                if let Some(p) = pb.finish() {
                    stroke_t(pm, &p, col, 1.6);
                }
            }
            line_t(pm, -3.8, -2.5, 3.8, -2.5, col, 1.45);
            line_t(pm, -3.8, 0.2, 3.8, 0.2, col, 1.45);
            line_t(pm, -3.8, 2.9, 1.6, 2.9, col, 1.45);
        }
        UiAction::Qr => {
            rrect_t(pm, -6.8, -6.8, 5.4, 5.4, 0.8, col, 1.45);
            rrect_t(pm, 1.4, -6.8, 5.4, 5.4, 0.8, col, 1.45);
            rrect_t(pm, -6.8, 1.4, 5.4, 5.4, 0.8, col, 1.45);
            for (rx, ry) in [(1.6, 1.6), (4.6, 4.6), (4.6, 1.6)] {
                if let Some(r) = tiny_skia::Rect::from_xywh(rx, ry, 2.3, 2.3) {
                    fill_t(pm, &PathBuilder::from_rect(r), col);
                }
            }
        }
        UiAction::AiMenu => {
            sparkle_t(pm, -1.2, 0.5, 6.8, col);
            sparkle_t(pm, 5.4, -5.2, 3.0, [56, 189, 248, 255]);
        }
        UiAction::Beautify => {
            // Presentation frame + sparkle corner (CleanShot X / Xnip beautify!)
            rrect_t(pm, -7.2, -5.8, 14.4, 11.6, 2.4, col, 1.55);
            rrect_t(pm, -4.4, -2.8, 8.8, 5.8, 1.2, [255, 255, 255, 190], 1.2);
            sparkle_t(pm, 5.8, -5.4, 3.1, [251, 146, 60, 255]);
        }
        UiAction::Pin => {
            let mut pb = PathBuilder::new();
            pb.move_to(-1.0, -6.8);
            pb.line_to(6.5, 0.7);
            pb.line_to(4.2, 3.0);
            pb.line_to(1.8, 1.2);
            pb.line_to(-1.2, 4.2);
            pb.line_to(-4.2, 1.2);
            pb.line_to(-1.2, -1.8);
            pb.line_to(-3.2, -4.4);
            pb.close();
            if let Some(p) = pb.finish() {
                stroke_t(pm, &p, col, 1.55);
            }
            line_t(pm, -2.8, 2.8, -6.8, 6.8, col, 1.75);
        }
        UiAction::Save => {
            line_t(pm, 0.0, -6.8, 0.0, 2.8, col, 1.75);
            let mut head = PathBuilder::new();
            head.move_to(-3.6, -0.6);
            head.line_to(0.0, 3.2);
            head.line_to(3.6, -0.6);
            if let Some(p) = head.finish() {
                stroke_t(pm, &p, col, 1.75);
            }
            let mut tray = PathBuilder::new();
            tray.move_to(-6.8, 2.8);
            tray.line_to(-6.8, 6.5);
            tray.line_to(6.8, 6.5);
            tray.line_to(6.8, 2.8);
            if let Some(p) = tray.finish() {
                stroke_t(pm, &p, col, 1.7);
            }
        }
        UiAction::Cancel => {
            line_t(pm, -5.2, -5.2, 5.2, 5.2, col, 1.9);
            line_t(pm, 5.2, -5.2, -5.2, 5.2, col, 1.9);
        }
        UiAction::Copy => {
            let mut pb = PathBuilder::new();
            pb.move_to(-6.2, 0.4);
            pb.line_to(-1.8, 4.8);
            pb.line_to(6.6, -4.6);
            if let Some(p) = pb.finish() {
                stroke_t(pm, &p, col, 2.35);
            }
        }
        _ => {}
    }
}

fn rounded_rect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<Path> {
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let rad = r.min(w * 0.5).min(h * 0.5).max(0.0);
    let mut pb = PathBuilder::new();
    if rad < 0.5 {
        return Some(PathBuilder::from_rect(tiny_skia::Rect::from_xywh(x, y, w, h)?));
    }
    let k = rad * 0.55228475;
    pb.move_to(x + rad, y);
    pb.line_to(x + w - rad, y);
    pb.cubic_to(x + w - rad + k, y, x + w, y + rad - k, x + w, y + rad);
    pb.line_to(x + w, y + h - rad);
    pb.cubic_to(x + w, y + h - rad + k, x + w - rad + k, y + h, x + w - rad, y + h);
    pb.line_to(x + rad, y + h);
    pb.cubic_to(x + rad - k, y + h, x, y + h - rad + k, x, y + h - rad);
    pb.line_to(x, y + rad);
    pb.cubic_to(x, y + rad - k, x + rad - k, y, x + rad, y);
    pb.close();
    pb.finish()
}

fn fill_rounded_rect(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, col: [u8; 4]) {
    if let Some(path) = rounded_rect_path(x, y, w, h, r) {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(col[0], col[1], col[2], col[3]));
        paint.anti_alias = true;
        pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }
}

fn stroke_rounded_rect(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, col: [u8; 4], width: f32) {
    if let Some(path) = rounded_rect_path(x, y, w, h, r) {
        stroke_path(pm, &path, col, width);
    }
}

fn fill_rect(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, col: [u8; 4]) {
    if let Some(rect) = tiny_skia::Rect::from_xywh(x, y, w, h) {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(col[0], col[1], col[2], col[3]));
        pm.fill_rect(rect, &paint, Transform::identity(), None);
    }
}

fn fill_circle(pm: &mut Pixmap, cx: f32, cy: f32, r: f32, col: [u8; 4]) {
    if let Some(path) = PathBuilder::from_circle(cx, cy, r) {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(col[0], col[1], col[2], col[3]));
        paint.anti_alias = true;
        pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }
}

fn stroke_circle(pm: &mut Pixmap, cx: f32, cy: f32, r: f32, col: [u8; 4], width: f32) {
    if let Some(path) = PathBuilder::from_circle(cx, cy, r) {
        stroke_path(pm, &path, col, width);
    }
}

fn draw_line(pm: &mut Pixmap, x0: f32, y0: f32, x1: f32, y1: f32, col: [u8; 4], width: f32) {
    let mut pb = PathBuilder::new();
    pb.move_to(x0, y0);
    pb.line_to(x1, y1);
    if let Some(p) = pb.finish() {
        stroke_path(pm, &p, col, width);
    }
}

fn stroke_path(pm: &mut Pixmap, path: &Path, col: [u8; 4], width: f32) {
    let mut paint = Paint::default();
    paint.set_color(Color::from_rgba8(col[0], col[1], col[2], col[3]));
    paint.anti_alias = true;
    let stroke = Stroke {
        width,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Default::default()
    };
    pm.stroke_path(path, &paint, &stroke, Transform::identity(), None);
}

fn composite_pixmap_onto_bgra(
    dst_bgra: &mut [u8],
    desk_w: u32,
    desk_h: u32,
    src: &Pixmap,
    ox: i32,
    oy: i32,
) {
    let sw = src.width() as i32;
    let sh = src.height() as i32;
    let sdata = src.data();
    let dw = desk_w as i32;
    let dh = desk_h as i32;

    for sy in 0..sh {
        let dy = oy + sy;
        if dy < 0 || dy >= dh {
            continue;
        }
        let srow = (sy * sw * 4) as usize;
        let drow = (dy * dw * 4) as usize;
        for sx in 0..sw {
            let dx = ox + sx;
            if dx < 0 || dx >= dw {
                continue;
            }
            let si = srow + (sx * 4) as usize;
            let sa = sdata[si + 3];
            if sa == 0 {
                continue;
            }
            let di = drow + (dx * 4) as usize;
            if sa == 255 {
                dst_bgra[di] = sdata[si + 2];
                dst_bgra[di + 1] = sdata[si + 1];
                dst_bgra[di + 2] = sdata[si];
                dst_bgra[di + 3] = 255;
            } else {
                let inv = (255 - sa) as u32;
                dst_bgra[di] = (sdata[si + 2] as u32 + (dst_bgra[di] as u32 * inv) / 255).min(255) as u8;
                dst_bgra[di + 1] = (sdata[si + 1] as u32 + (dst_bgra[di + 1] as u32 * inv) / 255).min(255) as u8;
                dst_bgra[di + 2] = (sdata[si] as u32 + (dst_bgra[di + 2] as u32 * inv) / 255).min(255) as u8;
                dst_bgra[di + 3] = 255;
            }
        }
    }
}

fn draw_annotation_handles(
    dst_bgra: &mut [u8],
    desk_w: u32,
    desk_h: u32,
    handles: &[(f32, f32)],
    accent: [u8; 4],
    s: f32,
) {
    let mut min_x = f32::MAX;
    let mut min_y = f32::MAX;
    let mut max_x = f32::MIN;
    let mut max_y = f32::MIN;
    for &(hx, hy) in handles {
        min_x = min_x.min(hx);
        min_y = min_y.min(hy);
        max_x = max_x.max(hx);
        max_y = max_y.max(hy);
    }
    let pad = (14.0 * s).ceil() as i32;
    let ox = (min_x.floor() as i32 - pad).max(0);
    let oy = (min_y.floor() as i32 - pad).max(0);
    let ex = (max_x.ceil() as i32 + pad).min(desk_w as i32);
    let ey = (max_y.ceil() as i32 + pad).min(desk_h as i32);
    let pw = (ex - ox).max(1) as u32;
    let ph = (ey - oy).max(1) as u32;
    let Some(mut pm) = Pixmap::new(pw, ph) else { return };

    let hr = 5.4 * s;
    for &(hx, hy) in handles {
        let lx = hx - ox as f32;
        let ly = hy - oy as f32;
        fill_circle(&mut pm, lx, ly + 1.0 * s, hr + 1.0 * s, [0, 0, 0, 110]);
        fill_circle(&mut pm, lx, ly, hr, [255, 255, 255, 255]);
        stroke_circle(&mut pm, lx, ly, hr, accent, 2.0 * s);
    }
    composite_pixmap_onto_bgra(dst_bgra, desk_w, desk_h, &pm, ox, oy);
}

fn draw_dashed_selection_box(
    dst_bgra: &mut [u8],
    desk_w: u32,
    desk_h: u32,
    r: ScreenRect,
    col: [u8; 4],
    subtle_fill: bool,
    s: f32,
) {
    let pad = (10.0 * s).round() as i32;
    let ox = (r.x - pad).max(0);
    let oy = (r.y - pad).max(0);
    let ex = (r.right() + pad).min(desk_w as i32);
    let ey = (r.bottom() + pad).min(desk_h as i32);
    let pw = (ex - ox).max(1) as u32;
    let ph = (ey - oy).max(1) as u32;
    let Some(mut pm) = Pixmap::new(pw, ph) else { return };

    let lx = (r.x - ox) as f32;
    let ty = (r.y - oy) as f32;
    let rw = r.w.max(8) as f32;
    let rh = r.h.max(8) as f32;

    if subtle_fill {
        fill_rounded_rect(&mut pm, lx, ty, rw, rh, 5.0 * s, [15, 23, 42, 68]);
    }
    if let Some(path) = rounded_rect_path(lx, ty, rw, rh, 5.0 * s) {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(col[0], col[1], col[2], col[3]));
        paint.anti_alias = true;
        let stroke = Stroke {
            width: 1.7 * s,
            dash: tiny_skia::StrokeDash::new(vec![5.5 * s, 3.5 * s], 0.0),
            line_cap: LineCap::Round,
            ..Default::default()
        };
        pm.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }

    for (cx, cy) in [(lx, ty), (lx + rw, ty), (lx + rw, ty + rh), (lx, ty + rh)] {
        fill_circle(&mut pm, cx, cy, 3.2 * s, [255, 255, 255, 240]);
        stroke_circle(&mut pm, cx, cy, 3.2 * s, col, 1.3 * s);
    }

    composite_pixmap_onto_bgra(dst_bgra, desk_w, desk_h, &pm, ox, oy);
}

fn draw_inline_text_chrome(
    dst_bgra: &mut [u8],
    desk_w: u32,
    desk_h: u32,
    it: InlineTextChrome,
    s: f32,
    text_items: &mut Vec<UiTextItem>,
) {
    let dp = |v: f32| -> i32 { (v * s).round() as i32 };
    let r = it.box_rect;
    draw_dashed_selection_box(dst_bgra, desk_w, desk_h, r, [249, 115, 22, 245], it.is_empty, s);

    let hint = "拖动框线移位 · Enter 换行 · 滚轮调字号 · Esc 完成";
    let fpx = dp(12.5);
    let hw = (crate::annotate::measure_gdi_text(hint, fpx as f32).0 + dp(24.0)).max(dp(300.0));
    let hh = dp(26.0);
    let hx = r.x.max(dp(8.0)).min((desk_w as i32 - hw - dp(8.0)).max(dp(8.0)));
    let hy = if r.y >= hh + dp(8.0) {
        r.y - hh - dp(6.0)
    } else {
        r.bottom() + dp(6.0)
    };
    let ox = (hx - dp(8.0)).max(0);
    let oy = (hy - dp(8.0)).max(0);
    let pw = ((hx + hw + dp(8.0)).min(desk_w as i32) - ox).max(1) as u32;
    let ph = ((hy + hh + dp(8.0)).min(desk_h as i32) - oy).max(1) as u32;
    if let Some(mut pm) = Pixmap::new(pw, ph) {
        draw_glass_panel(&mut pm, (hx - ox) as f32, (hy - oy) as f32, hw as f32, hh as f32, 7.0 * s);
        composite_pixmap_onto_bgra(dst_bgra, desk_w, desk_h, &pm, ox, oy);
    }
    text_items.push(UiTextItem::centered(ScreenRect { x: hx, y: hy, w: hw, h: hh }, hint, [226, 232, 240], fpx));

    if it.is_empty {
        text_items.push(UiTextItem::centered(
            ScreenRect {
                x: r.x + dp(8.0),
                y: r.y + dp(4.0),
                w: (r.w - dp(16.0)).max(dp(80.0)),
                h: (r.h - dp(8.0)).max(dp(22.0)),
            },
            "在此输入文字…",
            [203, 213, 225],
            dp(15.0),
        ));
    }

    if it.caret_visible {
        let cx = it.caret_x;
        let cy = it.caret_y;
        let ch = it.caret_h.max(dp(18.0));
        let pad = dp(5.0);
        let cox = (cx - pad).max(0);
        let coy = (cy - pad).max(0);
        let cpw = ((cx + pad + 2).min(desk_w as i32) - cox).max(1) as u32;
        let cph = ((cy + ch + pad).min(desk_h as i32) - coy).max(1) as u32;
        if let Some(mut pm) = Pixmap::new(cpw, cph) {
            let lx = (cx - cox) as f32;
            let ly = (cy - coy) as f32;
            draw_line(&mut pm, lx, ly, lx, ly + ch as f32, [0, 0, 0, 175], 3.4 * s);
            draw_line(&mut pm, lx, ly, lx, ly + ch as f32, [it.color[0], it.color[1], it.color[2], 255], 1.8 * s);
            composite_pixmap_onto_bgra(dst_bgra, desk_w, desk_h, &pm, cox, coy);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::annotate::{render_gdi_text_rich, render_styled_text_rich};
    use crate::capture::bgra_to_rgba;

    #[test]
    fn test_render_toolbar_preview_png() {
        // Test at 1.5x HiDPI (exact 2.5K laptop scale!) with open Font Family dropdown
        let w = 1640u32;
        let h = 900u32;
        let mut bgra = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let idx = ((y * w + x) * 4) as usize;
                bgra[idx] = (55 + (x * 40 / w)) as u8;
                bgra[idx + 1] = (48 + (y * 30 / h)) as u8;
                bgra[idx + 2] = (44 + (x * 20 / w)) as u8;
                bgra[idx + 3] = 255;
            }
        }
        let sel = ScreenRect { x: 60, y: 18, w: 1520, h: 170 };
        let tstyle = TextStyleUi {
            font_size: 28.0,
            font_family: "SimSun".to_string(),
            bold: true,
            italic: false,
            outline: true,
            bg_fill: false,
            active_color: PALETTE[0],
            show_font_dropdown: true,
            show_size_dropdown: false,
            font_scroll: 0,
        };
        let layout = compute_toolbar_layout(
            sel,
            ScreenRect { x: 0, y: 0, w: w as i32, h: h as i32 },
            ToolKind::Text,
            0,
            1,
            &tstyle,
            false,
            1.5,
            None,
        );
        let mut texts = Vec::new();
        let tx = 140;
        let ty = 80;
        let sample = "高清 1.5x 升级文字批注工具栏预览";
        let (tw, th) = crate::annotate::measure_gdi_text_rich(sample, 28.0, "SimSun", true, false);
        let mut tmp_rgba = bgra_to_rgba(&bgra, w, h);
        render_styled_text_rich(
            &mut tmp_rgba,
            tx as f32,
            ty as f32,
            sample,
            PALETTE[0],
            28.0,
            "SimSun",
            true,
            false,
            true,
            false,
        );
        bgra = crate::capture::rgba_to_bgra(&tmp_rgba);

        let it = InlineTextChrome {
            box_rect: ScreenRect { x: tx - 10, y: ty - 6, w: tw + 22, h: th + 12 },
            caret_x: tx + tw - 2,
            caret_y: ty,
            caret_h: th,
            caret_visible: true,
            is_empty: false,
            color: PALETTE[0],
        };
        draw_inline_text_chrome(&mut bgra, w, h, it, 1.5, &mut texts);
        render_toolbar_onto_bgra(&mut bgra, w, h, &layout, Some(26), &mut texts);
        draw_shortcut_hud(
            &mut bgra,
            w,
            h,
            ScreenRect { x: 0, y: 0, w: w as i32, h: h as i32 },
            true,
            (900, 100),
            Some(sel),
            Some(&layout),
            1.5,
            [249, 115, 22],
            &mut texts,
        );

        let mut rgba = bgra_to_rgba(&bgra, w, h);
        for item in &texts {
            if !item.is_overlay {
                if let Some(dd) = layout.dropdown_panel {
                    let cx = item.rect.x + item.rect.w / 2;
                    let cy = item.rect.y + item.rect.h / 2;
                    if dd.contains(cx, cy) {
                        continue;
                    }
                }
            }
            let face = item.font_face.as_deref().unwrap_or("Microsoft YaHei UI");
            render_gdi_text_rich(
                &mut rgba,
                item.rect.x as f32 + 4.0,
                item.rect.y as f32 + 6.0,
                &item.text,
                [item.rgb[0], item.rgb[1], item.rgb[2], 255],
                item.font_px as f32,
                face,
                false,
                false,
            );
        }
        if let Ok(dir) = std::env::var("RUSTSHOT_DUMP_UI_DIR") {
            let _ = std::fs::create_dir_all(&dir);
            let _ = rgba.save(format!("{}/hidpi_text_toolbar_v08.png", dir));
        }
        assert!(layout.dropdown_panel.is_some());
        assert!(layout.buttons.len() >= 35);
    }

    #[test]
    fn test_toolbar_clamps_inside_multi_monitor_and_mixed_dpi_bounds() {
        let tstyle = TextStyleUi {
            font_size: 20.0,
            font_family: "Microsoft YaHei UI".to_string(),
            bold: false,
            italic: false,
            outline: true,
            bg_fill: false,
            active_color: PALETTE[0],
            show_font_dropdown: true,
            show_size_dropdown: false,
            font_scroll: 0,
        };
        // Secondary right monitor in a dual-monitor virtual desktop: x = 1920..4480, y = 0..1600
        let right_mon = ScreenRect { x: 1920, y: 0, w: 2560, h: 1600 };
        for scale in [1.0f32, 1.5, 2.0] {
            // Selection touching bottom-left seam of the right monitor
            let sel = ScreenRect { x: 1925, y: 1320, w: 420, h: 260 };
            let lay = compute_toolbar_layout(
                sel,
                right_mon,
                ToolKind::Text,
                0,
                1,
                &tstyle,
                false,
                scale,
                None,
            );
            assert!(
                lay.main_panel.x >= right_mon.x,
                "Toolbar straddled left monitor seam at scale {}: x={} < {}",
                scale,
                lay.main_panel.x,
                right_mon.x
            );
            assert!(
                lay.main_panel.y >= right_mon.y && lay.main_panel.bottom() <= right_mon.bottom(),
                "Toolbar escaped vertical monitor bounds at scale {}",
                scale
            );
        }
    }
}

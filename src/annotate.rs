use crate::capture::ScreenRect;
use crate::inpaint;
use image::{Rgba, RgbaImage};
use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolKind {
    Select,
    Rect,
    Ellipse,
    Arrow,
    Pen,
    Highlighter,
    Mosaic,
    Blur,
    SmartErase,
    StepBadge,
    Text,
}

#[derive(Debug, Clone)]
pub enum Annotation {
    Rect {
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        color: [u8; 4],
        width: f32,
    },
    Ellipse {
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        color: [u8; 4],
        width: f32,
    },
    Arrow {
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        color: [u8; 4],
        width: f32,
    },
    Pen {
        points: Vec<(f32, f32)>,
        color: [u8; 4],
        width: f32,
    },
    Highlighter {
        points: Vec<(f32, f32)>,
        color: [u8; 4],
        width: f32,
    },
    Mosaic {
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        block_size: u32,
    },
    Blur {
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        radius: u32,
    },
    SmartErase {
        points: Vec<(f32, f32)>,
        radius: f32,
    },
    StepBadge {
        cx: f32,
        cy: f32,
        number: u32,
        color: [u8; 4],
        radius: f32,
    },
    Text {
        x: f32,
        y: f32,
        text: String,
        color: [u8; 4],
        font_size: f32,
        font_family: String,
        bold: bool,
        italic: bool,
        outline: bool,
        bg_fill: bool,
    },
}

impl Annotation {
    /// Bounding rectangle in overlay coordinates (used for hit testing, drag-to-move, and selection chrome).
    pub fn bounding_rect(&self) -> ScreenRect {
        match self {
            Annotation::Rect { x0, y0, x1, y1, .. }
            | Annotation::Ellipse { x0, y0, x1, y1, .. }
            | Annotation::Arrow { x0, y0, x1, y1, .. }
            | Annotation::Mosaic { x0, y0, x1, y1, .. }
            | Annotation::Blur { x0, y0, x1, y1, .. } => {
                ScreenRect::normalized(x0.round() as i32, y0.round() as i32, x1.round() as i32, y1.round() as i32)
            }
            Annotation::Pen { points, width, .. }
            | Annotation::Highlighter { points, width, .. } => {
                let pad = (*width).max(6.0);
                points_bounds(points, pad)
            }
            Annotation::SmartErase { points, radius } => points_bounds(points, *radius),
            Annotation::StepBadge { cx, cy, radius, .. } => ScreenRect {
                x: (*cx - *radius).round() as i32,
                y: (*cy - *radius).round() as i32,
                w: (*radius * 2.0).round() as i32,
                h: (*radius * 2.0).round() as i32,
            },
            Annotation::Text {
                x,
                y,
                text,
                font_size,
                font_family,
                bold,
                italic,
                ..
            } => {
                let (tw, th) = measure_gdi_text_rich(text, *font_size, font_family, *bold, *italic);
                ScreenRect {
                    x: x.round() as i32 - 6,
                    y: y.round() as i32 - 4,
                    w: tw + 12,
                    h: th + 8,
                }
            }
        }
    }

    pub fn hit_test(&self, px: i32, py: i32) -> bool {
        if let Annotation::Arrow { x0, y0, x1, y1, width, .. } = self {
            let pxf = px as f32;
            let pyf = py as f32;
            let dx = x1 - x0;
            let dy = y1 - y0;
            let len_sq = dx * dx + dy * dy;
            let dist = if len_sq < 1.0 {
                (pxf - x0).hypot(pyf - y0)
            } else {
                let t = (((pxf - x0) * dx + (pyf - y0) * dy) / len_sq).clamp(0.0, 1.0);
                let cx = x0 + t * dx;
                let cy = y0 + t * dy;
                (pxf - cx).hypot(pyf - cy)
            };
            return dist <= width.max(8.0) + 8.0;
        }
        let r = self.bounding_rect();
        let pad = 6;
        px >= r.x - pad && px <= r.right() + pad && py >= r.y - pad && py <= r.bottom() + pad
    }

    /// Interactive endpoint / corner handles for live secondary resizing of vector annotations.
    pub fn control_handles(&self) -> Vec<(f32, f32)> {
        match self {
            Annotation::Arrow { x0, y0, x1, y1, .. } => vec![(*x0, *y0), (*x1, *y1)],
            Annotation::Rect { x0, y0, x1, y1, .. }
            | Annotation::Ellipse { x0, y0, x1, y1, .. }
            | Annotation::Mosaic { x0, y0, x1, y1, .. }
            | Annotation::Blur { x0, y0, x1, y1, .. } => {
                vec![(*x0, *y0), (*x1, *y0), (*x1, *y1), (*x0, *y1)]
            }
            _ => Vec::new(),
        }
    }

    pub fn hit_control_handle(&self, px: i32, py: i32, hit_r: f32) -> Option<usize> {
        let pxf = px as f32;
        let pyf = py as f32;
        self.control_handles()
            .into_iter()
            .position(|(hx, hy)| (pxf - hx).hypot(pyf - hy) <= hit_r)
    }

    /// Reposition an endpoint (Arrow) or corner (Rect/Ellipse/Mosaic/Blur) with optional Shift snap.
    pub fn drag_control_handle(&mut self, handle_idx: usize, mut nx: f32, mut ny: f32, snap_shift: bool) {
        match self {
            Annotation::Arrow { x0, y0, x1, y1, .. } => {
                let (ax, ay) = if handle_idx == 0 { (*x1, *y1) } else { (*x0, *y0) };
                if snap_shift {
                    let dx = nx - ax;
                    let dy = ny - ay;
                    let len = dx.hypot(dy);
                    let ang = (dy.atan2(dx) / std::f32::consts::FRAC_PI_4).round()
                        * std::f32::consts::FRAC_PI_4;
                    nx = ax + len * ang.cos();
                    ny = ay + len * ang.sin();
                }
                if handle_idx == 0 {
                    *x0 = nx;
                    *y0 = ny;
                } else {
                    *x1 = nx;
                    *y1 = ny;
                }
            }
            Annotation::Rect { x0, y0, x1, y1, .. }
            | Annotation::Ellipse { x0, y0, x1, y1, .. }
            | Annotation::Mosaic { x0, y0, x1, y1, .. }
            | Annotation::Blur { x0, y0, x1, y1, .. } => {
                if snap_shift {
                    let (ax, ay) = match handle_idx {
                        0 => (*x1, *y1),
                        1 => (*x0, *y1),
                        2 => (*x0, *y0),
                        _ => (*x1, *y0),
                    };
                    let side = (nx - ax).abs().max((ny - ay).abs());
                    nx = ax + side * (nx - ax).signum();
                    ny = ay + side * (ny - ay).signum();
                }
                match handle_idx {
                    0 => { *x0 = nx; *y0 = ny; }
                    1 => { *x1 = nx; *y0 = ny; }
                    2 => { *x1 = nx; *y1 = ny; }
                    3 => { *x0 = nx; *y1 = ny; }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    /// Fine-tune selected annotation thickness/radius via mouse wheel.
    pub fn adjust_size(&mut self, delta: f32) -> bool {
        match self {
            Annotation::Rect { width, .. }
            | Annotation::Ellipse { width, .. }
            | Annotation::Arrow { width, .. }
            | Annotation::Pen { width, .. }
            | Annotation::Highlighter { width, .. } => {
                *width = (*width + delta).clamp(1.5, 18.0);
                true
            }
            Annotation::StepBadge { radius, .. } => {
                *radius = (*radius + delta * 1.5).clamp(10.0, 28.0);
                true
            }
            Annotation::Mosaic { block_size, .. } => {
                *block_size = (*block_size as f32 + delta * 2.0).clamp(4.0, 32.0) as u32;
                true
            }
            Annotation::Blur { radius, .. } => {
                *radius = (*radius as f32 + delta * 2.0).clamp(2.0, 24.0) as u32;
                true
            }
            _ => false,
        }
    }

    pub fn translate(&mut self, dx: f32, dy: f32) {
        match self {
            Annotation::Rect { x0, y0, x1, y1, .. }
            | Annotation::Ellipse { x0, y0, x1, y1, .. }
            | Annotation::Arrow { x0, y0, x1, y1, .. }
            | Annotation::Mosaic { x0, y0, x1, y1, .. }
            | Annotation::Blur { x0, y0, x1, y1, .. } => {
                *x0 += dx;
                *y0 += dy;
                *x1 += dx;
                *y1 += dy;
            }
            Annotation::Pen { points, .. }
            | Annotation::Highlighter { points, .. }
            | Annotation::SmartErase { points, .. } => {
                for p in points {
                    p.0 += dx;
                    p.1 += dy;
                }
            }
            Annotation::StepBadge { cx, cy, .. } => {
                *cx += dx;
                *cy += dy;
            }
            Annotation::Text { x, y, .. } => {
                *x += dx;
                *y += dy;
            }
        }
    }

    pub fn set_color(&mut self, new_color: [u8; 4]) {
        match self {
            Annotation::Rect { color, .. }
            | Annotation::Ellipse { color, .. }
            | Annotation::Arrow { color, .. }
            | Annotation::Pen { color, .. }
            | Annotation::Highlighter { color, .. }
            | Annotation::StepBadge { color, .. }
            | Annotation::Text { color, .. } => *color = new_color,
            _ => {}
        }
    }
}

fn points_bounds(pts: &[(f32, f32)], pad: f32) -> ScreenRect {
    if pts.is_empty() {
        return ScreenRect { x: 0, y: 0, w: 0, h: 0 };
    }
    let mut min_x = f32::MAX;
    let mut min_y = f32::MAX;
    let mut max_x = f32::MIN;
    let mut max_y = f32::MIN;
    for &(x, y) in pts {
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
    }
    ScreenRect {
        x: (min_x - pad).floor() as i32,
        y: (min_y - pad).floor() as i32,
        w: ((max_x - min_x) + pad * 2.0).ceil().max(1.0) as i32,
        h: ((max_y - min_y) + pad * 2.0).ceil().max(1.0) as i32,
    }
}

pub const PALETTE: [[u8; 4]; 8] = [
    [239, 68, 68, 255],   // Red
    [249, 115, 22, 255],  // Orange
    [234, 179, 8, 255],   // Yellow
    [34, 197, 94, 255],   // Green
    [59, 130, 246, 255],  // Blue
    [168, 85, 247, 255],  // Purple
    [28, 28, 32, 255],    // Dark Charcoal
    [255, 255, 255, 255], // Crisp White
];

pub const DEFAULT_TEXT_FONT: &str = "Microsoft YaHei UI";
pub const TEXT_FONT_SIZES: [u16; 12] = [12, 14, 16, 18, 20, 24, 28, 32, 36, 48, 64, 72];

/// Enumerate installed Windows fonts and return a curated, friendly-named `(display_label, gdi_face)` list.
pub fn list_available_text_fonts() -> &'static [(String, String)] {
    use std::collections::HashSet;
    use std::sync::OnceLock;
    use windows::Win32::Foundation::LPARAM;
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleDC, DeleteDC, EnumFontFamiliesExW, DEFAULT_CHARSET, ENUMLOGFONTEXW,
        LOGFONTW, TEXTMETRICW,
    };

    static FONTS: OnceLock<Vec<(String, String)>> = OnceLock::new();
    FONTS.get_or_init(|| {
        let mut installed: HashSet<String> = HashSet::new();

        unsafe extern "system" fn enum_proc(
            elf: *const LOGFONTW,
            _tm: *const TEXTMETRICW,
            _font_type: u32,
            lparam: LPARAM,
        ) -> i32 {
            if !elf.is_null() && lparam.0 != 0 {
                let set = &mut *(lparam.0 as *mut HashSet<String>);
                let elfex = &*(elf as *const ENUMLOGFONTEXW);
                let face_slice = &elfex.elfLogFont.lfFaceName;
                let len = face_slice.iter().position(|&c| c == 0).unwrap_or(face_slice.len());
                let name = String::from_utf16_lossy(&face_slice[..len]);
                if !name.is_empty() && !name.starts_with('@') {
                    set.insert(name);
                }
            }
            1
        }

        unsafe {
            let hdc = CreateCompatibleDC(None);
            if !hdc.is_invalid() {
                let mut lf = LOGFONTW::default();
                lf.lfCharSet = DEFAULT_CHARSET;
                let ptr = &mut installed as *mut HashSet<String> as isize;
                let _ = EnumFontFamiliesExW(hdc, &mut lf, Some(enum_proc), LPARAM(ptr), 0);
                let _ = DeleteDC(hdc);
            }
        }

        // Priority curated fonts (friendly Chinese display name + possible installed GDI face names)
        let curated: &[(&str, &[&str])] = &[
            ("微软雅黑", &["Microsoft YaHei UI", "Microsoft YaHei", "微软雅黑"]),
            ("宋体", &["SimSun", "宋体"]),
            ("黑体", &["SimHei", "黑体"]),
            ("楷体", &["KaiTi", "楷体"]),
            ("仿宋", &["FangSong", "仿宋"]),
            ("华文仿宋", &["STFangsong", "华文仿宋"]),
            ("华文宋体", &["STSong", "华文宋体"]),
            ("华文彩云", &["STCaiyun", "华文彩云"]),
            ("华文新魏", &["STXinwei", "华文新魏"]),
            ("华文楷体", &["STKaiti", "华文楷体"]),
            ("华文琥珀", &["STHupo", "华文琥珀"]),
            ("华文细黑", &["STXihei", "华文细黑"]),
            ("华文行楷", &["STXingkai", "华文行楷"]),
            ("华文隶书", &["STLiti", "华文隶书"]),
            ("华文中宋", &["STZhongsong", "华文中宋"]),
            ("隶书", &["LiSu", "隶书"]),
            ("幼圆", &["YouYuan", "幼圆"]),
            ("等线", &["DengXian", "等线"]),
            ("新宋体", &["NSimSun", "新宋体"]),
            ("Consolas", &["Consolas"]),
            ("Segoe UI", &["Segoe UI"]),
            ("Arial", &["Arial"]),
            ("Times New Roman", &["Times New Roman"]),
        ];

        let mut out = Vec::new();
        for &(label, candidates) in curated {
            if let Some(found) = candidates.iter().find(|&&c| installed.contains(c)) {
                out.push((label.to_string(), (*found).to_string()));
            }
        }
        if out.is_empty() {
            out.push(("微软雅黑".to_string(), DEFAULT_TEXT_FONT.to_string()));
        }
        out
    })
}

pub fn font_display_name(face: &str) -> String {
    let fonts = list_available_text_fonts();
    if let Some((label, _)) = fonts
        .iter()
        .find(|(lbl, f)| f.eq_ignore_ascii_case(face) || lbl == face)
    {
        return label.clone();
    }
    match face.to_ascii_lowercase().as_str() {
        "" | "microsoft yahei ui" | "microsoft yahei" => "微软雅黑".to_string(),
        "simsun" => "宋体".to_string(),
        "simhei" => "黑体".to_string(),
        "kaiti" => "楷体".to_string(),
        "fangsong" => "仿宋".to_string(),
        "stfangsong" => "华文仿宋".to_string(),
        "stsong" => "华文宋体".to_string(),
        "stcaiyun" => "华文彩云".to_string(),
        "stxinwei" => "华文新魏".to_string(),
        "stkaiti" => "华文楷体".to_string(),
        "sthupo" => "华文琥珀".to_string(),
        "stxihei" => "华文细黑".to_string(),
        "stxingkai" => "华文行楷".to_string(),
        "stliti" => "华文隶书".to_string(),
        "stzhongsong" => "华文中宋".to_string(),
        "lisu" => "隶书".to_string(),
        "youyuan" => "幼圆".to_string(),
        "dengxian" => "等线".to_string(),
        "nsimsun" => "新宋体".to_string(),
        _ => face.to_string(),
    }
}

#[derive(Debug, Default, Clone)]
pub struct AnnotationStack {
    pub items: Vec<Annotation>,
    pub redo: Vec<Annotation>,
    pub next_step_number: u32,
}

impl AnnotationStack {
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            redo: Vec::new(),
            next_step_number: 1,
        }
    }

    pub fn push(&mut self, ann: Annotation) {
        if matches!(ann, Annotation::StepBadge { .. }) {
            self.next_step_number += 1;
        }
        self.items.push(ann);
        self.redo.clear();
    }

    pub fn remove_at(&mut self, idx: usize) -> Option<Annotation> {
        if idx < self.items.len() {
            let item = self.items.remove(idx);
            self.redo.clear();
            Some(item)
        } else {
            None
        }
    }

    pub fn undo(&mut self) -> bool {
        if let Some(item) = self.items.pop() {
            if matches!(item, Annotation::StepBadge { .. }) && self.next_step_number > 1 {
                self.next_step_number -= 1;
            }
            self.redo.push(item);
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self) -> bool {
        if let Some(item) = self.redo.pop() {
            if matches!(item, Annotation::StepBadge { .. }) {
                self.next_step_number += 1;
            }
            self.items.push(item);
            true
        } else {
            false
        }
    }
}

/// Apply all annotations (coordinates relative to the cropped image origin) onto a copy of `base`.
pub fn render_annotations(
    base: &RgbaImage,
    anns: &[Annotation],
    offset_x: f32,
    offset_y: f32,
) -> RgbaImage {
    let mut img = base.clone();
    if anns.is_empty() {
        return img;
    }

    for ann in anns {
        match ann {
            Annotation::Mosaic {
                x0,
                y0,
                x1,
                y1,
                block_size,
            } => {
                apply_mosaic(
                    &mut img,
                    *x0 - offset_x,
                    *y0 - offset_y,
                    *x1 - offset_x,
                    *y1 - offset_y,
                    (*block_size).max(4),
                );
            }
            Annotation::Blur {
                x0,
                y0,
                x1,
                y1,
                radius,
            } => {
                apply_box_blur(
                    &mut img,
                    *x0 - offset_x,
                    *y0 - offset_y,
                    *x1 - offset_x,
                    *y1 - offset_y,
                    (*radius).clamp(2, 24),
                );
            }
            Annotation::SmartErase { points, radius } => {
                let shifted: Vec<(f32, f32)> = points
                    .iter()
                    .map(|&(px, py)| (px - offset_x, py - offset_y))
                    .collect();
                inpaint::smart_erase_polyline(&mut img, &shifted, *radius);
            }
            Annotation::Text {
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
            } => {
                render_styled_text_rich(
                    &mut img,
                    *x - offset_x,
                    *y - offset_y,
                    text,
                    *color,
                    *font_size,
                    font_family,
                    *bold,
                    *italic,
                    *outline,
                    *bg_fill,
                );
            }
            other => {
                render_vector_annotation(&mut img, other, offset_x, offset_y);
            }
        }
    }
    img
}

fn render_vector_annotation(img: &mut RgbaImage, ann: &Annotation, ox: f32, oy: f32) {
    let w = img.width();
    let h = img.height();
    let Some(mut pixmap) = Pixmap::new(w, h) else {
        return;
    };

    match ann {
        Annotation::Rect {
            x0,
            y0,
            x1,
            y1,
            color,
            width,
        } => {
            let lx = (*x0 - ox).min(*x1 - ox);
            let ty = (*y0 - oy).min(*y1 - oy);
            let rw = (*x1 - *x0).abs().max(1.0);
            let rh = (*y1 - *y0).abs().max(1.0);
            if let Some(rect) = tiny_skia::Rect::from_xywh(lx, ty, rw, rh) {
                let path = PathBuilder::from_rect(rect);
                let mut paint = Paint::default();
                paint.set_color(Color::from_rgba8(color[0], color[1], color[2], color[3]));
                paint.anti_alias = true;
                let stroke = Stroke {
                    width: *width,
                    line_join: LineJoin::Round,
                    ..Default::default()
                };
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        Annotation::Ellipse {
            x0,
            y0,
            x1,
            y1,
            color,
            width,
        } => {
            let lx = (*x0 - ox).min(*x1 - ox);
            let ty = (*y0 - oy).min(*y1 - oy);
            let rw = (*x1 - *x0).abs().max(1.0);
            let rh = (*y1 - *y0).abs().max(1.0);
            if let Some(rect) = tiny_skia::Rect::from_xywh(lx, ty, rw, rh) {
                if let Some(path) = PathBuilder::from_oval(rect) {
                    let mut paint = Paint::default();
                    paint.set_color(Color::from_rgba8(color[0], color[1], color[2], color[3]));
                    paint.anti_alias = true;
                    let stroke = Stroke {
                        width: *width,
                        ..Default::default()
                    };
                    pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
                }
            }
        }
        Annotation::Arrow {
            x0,
            y0,
            x1,
            y1,
            color,
            width,
        } => {
            let sx = *x0 - ox;
            let sy = *y0 - oy;
            let ex = *x1 - ox;
            let ey = *y1 - oy;
            let dx = ex - sx;
            let dy = ey - sy;
            let len = dx.hypot(dy);
            if len >= 2.0 {
                let ux = dx / len;
                let uy = dy / len;
                let px = -uy;
                let py = ux;

                let head_len = (width * 4.2).max(14.0).min(len * 0.65);
                let head_half_w = head_len * 0.45;
                let shaft_half_end = (width * 0.68).max(1.8);
                let shaft_half_start = (width * 0.25).max(0.8);

                let bx = ex - ux * head_len;
                let by = ey - uy * head_len;

                let mut pb = PathBuilder::new();
                pb.move_to(sx + px * shaft_half_start, sy + py * shaft_half_start);
                pb.line_to(bx + px * shaft_half_end, by + py * shaft_half_end);
                pb.line_to(bx + px * head_half_w, by + py * head_half_w);
                pb.line_to(ex, ey);
                pb.line_to(bx - px * head_half_w, by - py * head_half_w);
                pb.line_to(bx - px * shaft_half_end, by - py * shaft_half_end);
                pb.line_to(sx - px * shaft_half_start, sy - py * shaft_half_start);
                pb.close();

                if let Some(path) = pb.finish() {
                    let mut paint = Paint::default();
                    paint.set_color(Color::from_rgba8(color[0], color[1], color[2], color[3]));
                    paint.anti_alias = true;
                    pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
                }
            }
        }
        Annotation::Pen {
            points,
            color,
            width,
        } => {
            stroke_polyline(&mut pixmap, points, ox, oy, *color, *width);
        }
        Annotation::Highlighter {
            points,
            color,
            width,
        } => {
            let hi_col = [color[0], color[1], color[2], 105];
            stroke_polyline(&mut pixmap, points, ox, oy, hi_col, (*width * 3.8).max(14.0));
        }
        Annotation::StepBadge {
            cx,
            cy,
            number,
            color,
            radius,
        } => {
            let x = *cx - ox;
            let y = *cy - oy;
            if let Some(path) = PathBuilder::from_circle(x, y, *radius) {
                let mut paint = Paint::default();
                paint.set_color(Color::from_rgba8(color[0], color[1], color[2], color[3]));
                paint.anti_alias = true;
                pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);

                let mut border = Paint::default();
                border.set_color(Color::from_rgba8(255, 255, 255, 235));
                border.anti_alias = true;
                let st = Stroke {
                    width: 2.0,
                    ..Default::default()
                };
                pixmap.stroke_path(&path, &border, &st, Transform::identity(), None);
            }
            blend_pixmap_onto_rgba(img, &pixmap);
            let label = number.to_string();
            let font_sz = (*radius * 1.25).max(13.0);
            let (tw, th) = measure_gdi_text(&label, font_sz);
            render_gdi_text(
                img,
                x - tw as f32 * 0.5,
                y - th as f32 * 0.5,
                &label,
                [255, 255, 255, 255],
                font_sz,
            );
            return;
        }
        _ => return,
    }

    blend_pixmap_onto_rgba(img, &pixmap);
}

fn stroke_polyline(
    pixmap: &mut Pixmap,
    points: &[(f32, f32)],
    ox: f32,
    oy: f32,
    color: [u8; 4],
    width: f32,
) {
    if points.is_empty() {
        return;
    }
    let mut pb = PathBuilder::new();
    pb.move_to(points[0].0 - ox, points[0].1 - oy);
    if points.len() == 1 {
        pb.line_to(points[0].0 - ox + 0.5, points[0].1 - oy + 0.5);
    } else {
        for &(px, py) in &points[1..] {
            pb.line_to(px - ox, py - oy);
        }
    }
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(color[0], color[1], color[2], color[3]));
        paint.anti_alias = true;
        let stroke = Stroke {
            width,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Default::default()
        };
        pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}

fn blend_pixmap_onto_rgba(dst: &mut RgbaImage, src: &Pixmap) {
    let sp = src.data();
    let dp = dst.as_mut();
    for (s_chunk, d_chunk) in sp.chunks_exact(4).zip(dp.chunks_exact_mut(4)) {
        let sa = s_chunk[3];
        if sa == 0 {
            continue;
        }
        if sa == 255 {
            d_chunk[0] = s_chunk[0];
            d_chunk[1] = s_chunk[1];
            d_chunk[2] = s_chunk[2];
            d_chunk[3] = 255;
        } else {
            let inv_a = (255 - sa) as u32;
            d_chunk[0] = (s_chunk[0] as u32 + (d_chunk[0] as u32 * inv_a) / 255).min(255) as u8;
            d_chunk[1] = (s_chunk[1] as u32 + (d_chunk[1] as u32 * inv_a) / 255).min(255) as u8;
            d_chunk[2] = (s_chunk[2] as u32 + (d_chunk[2] as u32 * inv_a) / 255).min(255) as u8;
            d_chunk[3] = 255;
        }
    }
}

pub fn apply_mosaic(img: &mut RgbaImage, x0: f32, y0: f32, x1: f32, y1: f32, block: u32) {
    let w = img.width() as i32;
    let h = img.height() as i32;
    let lx = x0.min(x1).floor().clamp(0.0, (w - 1).max(0) as f32) as u32;
    let ty = y0.min(y1).floor().clamp(0.0, (h - 1).max(0) as f32) as u32;
    let rx = x0.max(x1).ceil().clamp(0.0, w as f32) as u32;
    let by = y0.max(y1).ceil().clamp(0.0, h as f32) as u32;
    let b = block.max(4);

    let mut y = ty;
    while y < by {
        let y_end = (y + b).min(by);
        let mut x = lx;
        while x < rx {
            let x_end = (x + b).min(rx);
            let mut sr = 0u64;
            let mut sg = 0u64;
            let mut sb = 0u64;
            let mut cnt = 0u64;
            for py in y..y_end {
                for px in x..x_end {
                    let p = img.get_pixel(px, py);
                    sr += p[0] as u64;
                    sg += p[1] as u64;
                    sb += p[2] as u64;
                    cnt += 1;
                }
            }
            if cnt > 0 {
                let col = Rgba([(sr / cnt) as u8, (sg / cnt) as u8, (sb / cnt) as u8, 255]);
                for py in y..y_end {
                    for px in x..x_end {
                        img.put_pixel(px, py, col);
                    }
                }
            }
            x += b;
        }
        y += b;
    }
}

pub fn apply_box_blur(img: &mut RgbaImage, x0: f32, y0: f32, x1: f32, y1: f32, radius: u32) {
    let w = img.width() as i32;
    let h = img.height() as i32;
    let lx = x0.min(x1).floor().clamp(0.0, (w - 1).max(0) as f32) as usize;
    let ty = y0.min(y1).floor().clamp(0.0, (h - 1).max(0) as f32) as usize;
    let rx = x0.max(x1).ceil().clamp(0.0, w as f32) as usize;
    let by = y0.max(y1).ceil().clamp(0.0, h as f32) as usize;
    if rx <= lx + 1 || by <= ty + 1 {
        return;
    }
    let rw = rx - lx;
    let rh = by - ty;
    let r = radius as isize;

    let mut cur = vec![[0u8; 3]; rw * rh];
    for y in 0..rh {
        for x in 0..rw {
            let p = img.get_pixel((lx + x) as u32, (ty + y) as u32);
            cur[y * rw + x] = [p[0], p[1], p[2]];
        }
    }
    let mut tmp = vec![[0u8; 3]; rw * rh];

    for _ in 0..2 {
        for y in 0..rh {
            for x in 0..rw {
                let mut sr = 0u32;
                let mut sg = 0u32;
                let mut sb = 0u32;
                let mut cnt = 0u32;
                for dx in -r..=r {
                    let nx = (x as isize + dx).clamp(0, rw as isize - 1) as usize;
                    let c = cur[y * rw + nx];
                    sr += c[0] as u32;
                    sg += c[1] as u32;
                    sb += c[2] as u32;
                    cnt += 1;
                }
                tmp[y * rw + x] = [(sr / cnt) as u8, (sg / cnt) as u8, (sb / cnt) as u8];
            }
        }
        for y in 0..rh {
            for x in 0..rw {
                let mut sr = 0u32;
                let mut sg = 0u32;
                let mut sb = 0u32;
                let mut cnt = 0u32;
                for dy in -r..=r {
                    let ny = (y as isize + dy).clamp(0, rh as isize - 1) as usize;
                    let c = tmp[ny * rw + x];
                    sr += c[0] as u32;
                    sg += c[1] as u32;
                    sb += c[2] as u32;
                    cnt += 1;
                }
                cur[y * rw + x] = [(sr / cnt) as u8, (sg / cnt) as u8, (sb / cnt) as u8];
            }
        }
    }

    for y in 0..rh {
        for x in 0..rw {
            let c = cur[y * rw + x];
            img.put_pixel((lx + x) as u32, (ty + y) as u32, Rgba([c[0], c[1], c[2], 255]));
        }
    }
}

/// Measure pixel `(width, height)` of multi-line text using default bold Microsoft YaHei UI.
pub fn measure_gdi_text(text: &str, font_size: f32) -> (i32, i32) {
    measure_gdi_text_rich(text, font_size, DEFAULT_TEXT_FONT, true, false)
}

/// Measure pixel `(width, height)` of multi-line text with custom font family, bold, and italic flags.
pub fn measure_gdi_text_rich(
    text: &str,
    font_size: f32,
    font_family: &str,
    bold: bool,
    italic: bool,
) -> (i32, i32) {
    let line_h = (font_size * 1.28).round().max(16.0) as i32;
    if text.is_empty() {
        return (12, line_h);
    }
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateFontW, DeleteDC, DeleteObject, DrawTextW, SelectObject,
        ANTIALIASED_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DT_CALCRECT, DT_LEFT,
        DT_NOCLIP, DT_TOP, FF_DONTCARE, FW_BOLD, FW_NORMAL, OUT_DEFAULT_PRECIS,
    };

    let face_str = if font_family.is_empty() {
        DEFAULT_TEXT_FONT
    } else {
        font_family
    };
    let face: Vec<u16> = face_str.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let hdc = CreateCompatibleDC(None);
        if hdc.is_invalid() {
            return (60, line_h);
        }
        let hfont = CreateFontW(
            -(font_size.round() as i32).max(12),
            0,
            0,
            0,
            if bold { FW_BOLD.0 as i32 } else { FW_NORMAL.0 as i32 },
            if italic { 1 } else { 0 },
            0,
            0,
            DEFAULT_CHARSET.0 as u32,
            OUT_DEFAULT_PRECIS.0 as u32,
            CLIP_DEFAULT_PRECIS.0 as u32,
            ANTIALIASED_QUALITY.0 as u32,
            FF_DONTCARE.0 as u32,
            PCWSTR(face.as_ptr()),
        );
        let old = SelectObject(hdc, hfont);
        let mut max_w = 12i32;
        let lines: Vec<&str> = text.split('\n').collect();
        for line in &lines {
            if !line.is_empty() {
                let mut wide: Vec<u16> = line.encode_utf16().collect();
                let mut rc = RECT::default();
                DrawTextW(hdc, &mut wide, &mut rc, DT_CALCRECT | DT_LEFT | DT_TOP | DT_NOCLIP);
                max_w = max_w.max(rc.right - rc.left);
            }
        }
        SelectObject(hdc, old);
        let _ = DeleteObject(hfont);
        let _ = DeleteDC(hdc);
        let italic_pad = if italic { (font_size * 0.16).ceil() as i32 } else { 0 };
        (max_w + 4 + italic_pad, (lines.len() as i32 * line_h).max(line_h))
    }
}

pub fn measure_caret_pos_rich(
    text: &str,
    char_idx: usize,
    font_size: f32,
    font_family: &str,
    bold: bool,
    italic: bool,
) -> (i32, i32, i32) {
    let line_h = (font_size * 1.28).round().max(16.0) as i32;
    let prefix: String = text.chars().take(char_idx).collect();
    let lines: Vec<&str> = prefix.split('\n').collect();
    let row = (lines.len().saturating_sub(1)) as i32;
    let cur_line = lines.last().copied().unwrap_or("");
    let cx = if cur_line.is_empty() {
        0
    } else {
        let italic_pad = if italic { (font_size * 0.16).ceil() as i32 } else { 0 };
        (measure_gdi_text_rich(cur_line, font_size, font_family, bold, italic).0 - 4 - italic_pad).max(0)
    };
    (cx, row * line_h, line_h)
}

/// Render styled multi-line text with custom font family, bold, italic, optional background pill (`底色`), and crisp outline (`描边`).
pub fn render_styled_text_rich(
    img: &mut RgbaImage,
    x: f32,
    y: f32,
    text: &str,
    color: [u8; 4],
    font_size: f32,
    font_family: &str,
    bold: bool,
    italic: bool,
    outline: bool,
    bg_fill: bool,
) {
    if text.is_empty() {
        return;
    }
    let (tw, th) = measure_gdi_text_rich(text, font_size, font_family, bold, italic);
    let line_h = (font_size * 1.28).round().max(16.0);

    // Optional rounded background pill (contrasting cleanly with text color)
    if bg_fill {
        let w = img.width();
        let h = img.height();
        if let Some(mut pm) = Pixmap::new(w, h) {
            let luma = (color[0] as u32 * 299 + color[1] as u32 * 587 + color[2] as u32 * 114) / 1000;
            let bg_col = if luma > 150 {
                [18, 22, 30, 210] // dark translucent pill behind light/yellow/orange text
            } else {
                [255, 255, 255, 225] // crisp white pill behind dark/red/blue text
            };
            let px = x - 7.0;
            let py = y - 4.0;
            let pw = tw as f32 + 14.0;
            let ph = th as f32 + 8.0;
            if let Some(rect) = tiny_skia::Rect::from_xywh(px, py, pw, ph) {
                let mut pb = PathBuilder::new();
                let r = 6.0f32.min(pw * 0.5).min(ph * 0.5);
                let k = r * 0.55228475;
                pb.move_to(px + r, py);
                pb.line_to(px + pw - r, py);
                pb.cubic_to(px + pw - r + k, py, px + pw, py + r - k, px + pw, py + r);
                pb.line_to(px + pw, py + ph - r);
                pb.cubic_to(px + pw, py + ph - r + k, px + pw - r + k, py + ph, px + pw - r, py + ph);
                pb.line_to(px + r, py + ph);
                pb.cubic_to(px + r - k, py + ph, px, py + ph - r + k, px, py + ph - r);
                pb.line_to(px, py + r);
                pb.cubic_to(px, py + r - k, px + r - k, py, px + r, py);
                pb.close();
                let _ = rect;
                if let Some(path) = pb.finish() {
                    let mut paint = Paint::default();
                    paint.set_color(Color::from_rgba8(bg_col[0], bg_col[1], bg_col[2], bg_col[3]));
                    paint.anti_alias = true;
                    pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
                    blend_pixmap_onto_rgba(img, &pm);
                }
            }
        }
    }

    let luma = (color[0] as u32 * 299 + color[1] as u32 * 587 + color[2] as u32 * 114) / 1000;
    let stroke_col = if luma > 155 {
        [15, 18, 24, 240]
    } else {
        [255, 255, 255, 245]
    };

    for (row, line) in text.split('\n').enumerate() {
        if line.is_empty() {
            continue;
        }
        let ly = y + row as f32 * line_h;
        if outline {
            let d = (font_size * 0.08).clamp(1.2, 2.5);
            let offsets = [
                (-d, 0.0),
                (d, 0.0),
                (0.0, -d),
                (0.0, d),
                (-d * 0.75, -d * 0.75),
                (d * 0.75, -d * 0.75),
                (-d * 0.75, d * 0.75),
                (d * 0.75, d * 0.75),
            ];
            for (ox, oy) in offsets {
                render_gdi_text_rich(img, x + ox, ly + oy, line, stroke_col, font_size, font_family, bold, italic);
            }
        }
        render_gdi_text_rich(img, x, ly, line, color, font_size, font_family, bold, italic);
    }
}

/// Crisp native Windows Antialiased Chinese & English single-line text rendering directly onto RgbaImage.
pub fn render_gdi_text(
    img: &mut RgbaImage,
    x: f32,
    y: f32,
    text: &str,
    color: [u8; 4],
    font_size: f32,
) {
    render_gdi_text_rich(img, x, y, text, color, font_size, DEFAULT_TEXT_FONT, true, false);
}

pub fn render_gdi_text_rich(
    img: &mut RgbaImage,
    x: f32,
    y: f32,
    text: &str,
    color: [u8; 4],
    font_size: f32,
    font_family: &str,
    bold: bool,
    italic: bool,
) {
    if text.is_empty() {
        return;
    }
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{COLORREF, RECT};
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, DrawTextW,
        SelectObject, SetBkMode, SetTextColor, ANTIALIASED_QUALITY, BITMAPINFO, BITMAPINFOHEADER,
        BI_RGB, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DIB_RGB_COLORS, DT_CALCRECT, DT_LEFT,
        DT_NOCLIP, DT_TOP, FF_DONTCARE, FW_BOLD, FW_NORMAL, OUT_DEFAULT_PRECIS, TRANSPARENT,
    };

    let mut wide: Vec<u16> = text.encode_utf16().collect();
    let face_str = if font_family.is_empty() {
        DEFAULT_TEXT_FONT
    } else {
        font_family
    };
    let face: Vec<u16> = face_str.encode_utf16().chain(std::iter::once(0)).collect();

    unsafe {
        let hdc = CreateCompatibleDC(None);
        if hdc.is_invalid() {
            return;
        }
        let hfont = CreateFontW(
            -(font_size.round() as i32).max(12),
            0,
            0,
            0,
            if bold { FW_BOLD.0 as i32 } else { FW_NORMAL.0 as i32 },
            if italic { 1 } else { 0 },
            0,
            0,
            DEFAULT_CHARSET.0 as u32,
            OUT_DEFAULT_PRECIS.0 as u32,
            CLIP_DEFAULT_PRECIS.0 as u32,
            ANTIALIASED_QUALITY.0 as u32,
            FF_DONTCARE.0 as u32,
            PCWSTR(face.as_ptr()),
        );
        let old_font = SelectObject(hdc, hfont);

        let mut rc = RECT::default();
        DrawTextW(hdc, &mut wide, &mut rc, DT_CALCRECT | DT_LEFT | DT_TOP | DT_NOCLIP);
        let italic_pad = if italic { (font_size * 0.28).ceil() as i32 } else { 0 };
        let tw = (rc.right - rc.left + 8 + italic_pad).max(4);
        let th = (rc.bottom - rc.top + 8).max(4);

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: tw,
                biHeight: -th,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            bmiColors: [Default::default(); 1],
        };
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        if let Ok(hbm) = CreateDIBSection(hdc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
            if !bits.is_null() {
                let old_bm = SelectObject(hdc, hbm);
                std::ptr::write_bytes(bits as *mut u8, 0, (tw * th * 4) as usize);
                SetBkMode(hdc, TRANSPARENT);
                SetTextColor(hdc, COLORREF(0x00FFFFFF));
                let mut draw_rc = RECT {
                    left: 2,
                    top: 2,
                    right: tw,
                    bottom: th,
                };
                DrawTextW(hdc, &mut wide, &mut draw_rc, DT_LEFT | DT_TOP | DT_NOCLIP);

                let slice = std::slice::from_raw_parts(bits as *const u8, (tw * th * 4) as usize);
                let ix0 = x.round() as i32 - 2;
                let iy0 = y.round() as i32 - 2;
                let iw = img.width() as i32;
                let ih = img.height() as i32;

                for py in 0..th {
                    let dy = iy0 + py;
                    if dy < 0 || dy >= ih {
                        continue;
                    }
                    for px in 0..tw {
                        let dx = ix0 + px;
                        if dx < 0 || dx >= iw {
                            continue;
                        }
                        let off = ((py * tw + px) * 4) as usize;
                        let alpha = slice[off].max(slice[off + 1]).max(slice[off + 2]);
                        if alpha == 0 {
                            continue;
                        }
                        let a = (alpha as u32 * color[3] as u32) / 255;
                        if a == 0 {
                            continue;
                        }
                        let inv = 255 - a;
                        let dst_px = img.get_pixel_mut(dx as u32, dy as u32);
                        dst_px[0] = ((color[0] as u32 * a + dst_px[0] as u32 * inv) / 255) as u8;
                        dst_px[1] = ((color[1] as u32 * a + dst_px[1] as u32 * inv) / 255) as u8;
                        dst_px[2] = ((color[2] as u32 * a + dst_px[2] as u32 * inv) / 255) as u8;
                        dst_px[3] = 255;
                    }
                }
                SelectObject(hdc, old_bm);
            }
            let _ = DeleteObject(hbm);
        }

        SelectObject(hdc, old_font);
        let _ = DeleteObject(hfont);
        let _ = DeleteDC(hdc);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_annotations_and_undo_redo() {
        let mut stack = AnnotationStack::new();
        stack.push(Annotation::Rect {
            x0: 10.0,
            y0: 10.0,
            x1: 50.0,
            y1: 50.0,
            color: PALETTE[0],
            width: 3.0,
        });
        stack.push(Annotation::Text {
            x: 15.0,
            y: 20.0,
            text: "第一行\n第二行".to_string(),
            color: PALETTE[0],
            font_size: 20.0,
            font_family: DEFAULT_TEXT_FONT.to_string(),
            bold: true,
            italic: true,
            outline: true,
            bg_fill: true,
        });
        stack.push(Annotation::StepBadge {
            cx: 40.0,
            cy: 40.0,
            number: 1,
            color: PALETTE[0],
            radius: 12.0,
        });
        assert_eq!(stack.next_step_number, 2);
        assert!(stack.undo());
        assert_eq!(stack.next_step_number, 1);
        assert!(stack.redo());
        assert_eq!(stack.next_step_number, 2);

        let base = RgbaImage::from_pixel(140, 100, Rgba([240, 240, 240, 255]));
        let rendered = render_annotations(&base, &stack.items, 0.0, 0.0);
        assert_ne!(rendered.as_raw(), base.as_raw());
    }

    #[test]
    fn test_arrow_short_and_zero_lengths_never_panic() {
        let base = RgbaImage::from_pixel(120, 120, Rgba([20, 20, 24, 255]));
        for width in [2.5f32, 4.5, 8.0] {
            for len in [0.0f32, 0.5, 1.9, 2.0, 3.0, 8.0, 14.0, 21.0, 22.0, 80.0] {
                let ann = Annotation::Arrow {
                    x0: 20.0,
                    y0: 20.0,
                    x1: 20.0 + len,
                    y1: 20.0 + len * 0.3,
                    color: PALETTE[0],
                    width,
                };
                let out = render_annotations(&base, &[ann], 0.0, 0.0);
                assert_eq!(out.dimensions(), (120, 120));
            }
        }
    }

    #[test]
    fn test_annotation_endpoint_and_corner_drag() {
        let mut arrow = Annotation::Arrow {
            x0: 10.0,
            y0: 10.0,
            x1: 90.0,
            y1: 90.0,
            color: PALETTE[0],
            width: 3.0,
        };
        assert!(arrow.hit_test(50, 50));
        assert!(!arrow.hit_test(90, 10)); // off-diagonal corner must not steal click
        assert_eq!(arrow.hit_control_handle(90, 90, 10.0), Some(1));
        arrow.drag_control_handle(1, 120.0, 18.0, true);
        let handles = arrow.control_handles();
        assert_eq!(handles.len(), 2);
        assert!((handles[1].1 - 10.0).abs() < 1.0, "Shift should snap arrow cleanly to horizontal");

        let mut rect = Annotation::Rect {
            x0: 10.0,
            y0: 20.0,
            x1: 110.0,
            y1: 80.0,
            color: PALETTE[1],
            width: 3.0,
        };
        assert_eq!(rect.hit_control_handle(110, 80, 10.0), Some(2));
        rect.drag_control_handle(2, 160.0, 120.0, false);
        assert_eq!(rect.bounding_rect(), ScreenRect { x: 10, y: 20, w: 150, h: 100 });
    }
}

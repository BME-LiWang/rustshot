use super::*;

/// Draw a thumbnail `RgbaImage` aspect-ratio-fitted and centered inside `well` on `pm`!
pub(super) fn blit_rgba_thumb_into_pixmap(pm: &mut Pixmap, thumb: &RgbaImage, well: ScreenRect) {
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

// ============================================================================
// Signature RustShot Vector Graphics (`tiny-skia`)
// ============================================================================

/// Signature RustShot Logo: Forge-Amber squircle + precision white viewfinder + optical-teal shutter dot.
pub(super) fn draw_brand_logo(pm: &mut Pixmap, x: f32, y: f32, sz: f32) {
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

pub(super) fn draw_subtle_grid_accent(pm: &mut Pixmap, x: i32, y: i32, w: i32, h: i32, accent: [u8; 4]) {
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

pub(super) fn draw_nav_icon(pm: &mut Pixmap, tab: NavTab, x: f32, y: f32, sz: f32, rgba: [u8; 4]) {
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

pub(super) fn draw_checkmark(pm: &mut Pixmap, x: f32, y: f32, scale: f32, rgba: [u8; 4]) {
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

pub(super) fn draw_dropdown_chevron(pm: &mut Pixmap, cx: f32, cy: f32, scale: f32, up: bool, rgba: [u8; 4]) {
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
pub(super) fn draw_trash_icon(pm: &mut Pixmap, cx: f32, cy: f32, scale: f32, rgba: [u8; 4]) {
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

pub(super) fn fill_circle(pm: &mut Pixmap, cx: f32, cy: f32, r: f32, rgba: [u8; 4]) {
    if let Some(path) = PathBuilder::from_circle(cx, cy, r) {
        let mut paint = Paint::default();
        paint.anti_alias = true;
        paint.set_color(Color::from_rgba8(rgba[0], rgba[1], rgba[2], rgba[3]));
        pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }
}

pub(super) fn rrect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<SkiaPath> {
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

pub(super) fn fill_rrect(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, rgba: [u8; 4]) {
    if let Some(path) = rrect_path(x, y, w, h, r) {
        let mut paint = Paint::default();
        paint.anti_alias = true;
        paint.set_color(Color::from_rgba8(rgba[0], rgba[1], rgba[2], rgba[3]));
        pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }
}

pub(super) fn stroke_rrect(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, rgba: [u8; 4], width: f32) {
    if let Some(path) = rrect_path(x + 0.5, y + 0.5, (w - 1.0).max(0.0), (h - 1.0).max(0.0), r) {
        let mut paint = Paint::default();
        paint.anti_alias = true;
        paint.set_color(Color::from_rgba8(rgba[0], rgba[1], rgba[2], rgba[3]));
        let mut st = Stroke::default();
        st.width = width;
        pm.stroke_path(&path, &paint, &st, Transform::identity(), None);
    }
}

pub(super) unsafe fn composite_pixmap_with_gdi_text(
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

pub(super) unsafe fn draw_gdi_label(hdc: HDC, fonts: &FontCache, td: &TextDraw) {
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

pub(super) unsafe fn blit_bgra_to_hdc(hdc: HDC, bgra: &[u8], w: i32, h: i32) {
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

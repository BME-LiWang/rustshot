use crate::capture::{bgra_to_rgba, capture_region_bgra, rgba_to_bgra, ScreenRect};
use crate::config::ScrollConfig;
use crate::overlay::to_wide;
use image::{ImageBuffer, RgbaImage};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreatePen, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint,
    FillRect, GetStockObject, InvalidateRect, Rectangle, SelectObject, SetBkMode,
    SetStretchBltMode, SetTextColor, StretchDIBits, ANTIALIASED_QUALITY, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DIB_RGB_COLORS, DT_CENTER,
    DT_SINGLELINE, DT_VCENTER, FF_SWISS, FW_SEMIBOLD, HALFTONE, NULL_BRUSH, OUT_DEFAULT_PRECIS,
    PAINTSTRUCT, PS_SOLID, SRCCOPY, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_WHEEL, MOUSEINPUT, VK_ESCAPE, VK_RETURN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW,
    GetSystemMetrics, GetWindowLongPtrW, LoadCursorW, PeekMessageW, PostMessageW, PostQuitMessage,
    RegisterClassW, SendMessageW, SetCursorPos, SetLayeredWindowAttributes, SetWindowLongPtrW,
    ShowWindow, TranslateMessage, CREATESTRUCTW, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, HMENU,
    IDC_ARROW, LWA_COLORKEY, MSG, PM_REMOVE, SM_CXVIRTUALSCREEN, SM_XVIRTUALSCREEN, SW_SHOW,
    SW_SHOWNOACTIVATE, WM_COMMAND, WM_CREATE, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_PAINT,
    WM_SETFONT, WM_USER, WNDCLASSW, WS_CHILD, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP, WS_VISIBLE,
};

const WM_SCROLL_UPDATED: u32 = WM_USER + 205;

#[derive(Debug)]
pub enum ScrollOutcome {
    Copy(RgbaImage),
    Save(RgbaImage),
    Pin(RgbaImage),
    Cancelled,
}

/// Production-grade bidirectional live scroll stitcher modeled after PixPin:
/// 1. Automatically detects sticky top headers & sticky bottom footers (e.g. title bar + chat input box)
///    so they appear ONLY ONCE at the very top and very bottom of the final image.
/// 2. Uses Zero-Mean Normalized Cross-Correlation (ZNCC) on active scrolling rows (immune to 90% solid
///    dark-mode backgrounds where naive RGB SAD hallucinates false matches!).
/// 3. Splices overlapping frames at the VERTICAL MIDPOINT of the overlap — automatically erasing
///    floating top/bottom buttons (like `↑` / `↓` scroll badges) from the stitched interior!
/// 4. Tracks a virtual scroll viewport (`view_top`) so scrolling up and back down produces ZERO duplicates.
#[derive(Debug, Clone)]
pub struct LiveScrollStitcher {
    /// Stored frames + their global Y position (can be negative before normalization)
    frames: Vec<(i32, RgbaImage)>,
    /// Anchor frame (the most recently committed frame we match against)
    anchor_idx: usize,
    /// Detected sticky top header height & bottom footer height (in pixels)
    header_h: u32,
    footer_h: u32,
    chrome_samples: u32,
    /// Cached composed stitched image for live preview & final export
    pub canvas: RgbaImage,
    max_height: u32,
}

impl LiveScrollStitcher {
    pub fn new(first_frame: RgbaImage, max_height: u32) -> Self {
        Self {
            canvas: first_frame.clone(),
            frames: vec![(0, first_frame)],
            anchor_idx: 0,
            header_h: 0,
            footer_h: 0,
            chrome_samples: 0,
            max_height,
        }
    }

    /// Feed a new captured frame from the scrolling viewport.
    /// Returns `true` if a genuine scroll shift was matched and the stitched canvas updated.
    pub fn push_frame(&mut self, curr: RgbaImage) -> bool {
        let anchor_y = self.frames[self.anchor_idx].0;
        let anchor_img = &self.frames[self.anchor_idx].1;
        let fh = curr.height();

        // 1. Estimate sticky header/footer when the middle actually moved.
        //    First confirmed motion initializes estimates; subsequent motions refine via MIN
        //    so a coincidental blank gap on one frame never permanently inflates header/footer!
        if let Some((det_hdr, det_ftr)) = detect_sticky_chrome(anchor_img, &curr) {
            if self.chrome_samples == 0 {
                self.header_h = det_hdr.min(fh / 3);
                self.footer_h = det_ftr.min(fh / 3);
            } else {
                self.header_h = self.header_h.min(det_hdr);
                self.footer_h = self.footer_h.min(det_ftr);
            }
            self.chrome_samples = self.chrome_samples.saturating_add(1);
        }

        // 2. Compute robust ZNCC scroll shift exclusively inside the clean central scrolling interior
        //    (generous top/bottom margin avoids floating `↑` / `↓` badges!)
        let margin_top = (self.header_h as usize + 10).max(fh as usize / 8);
        let margin_bot = (self.footer_h as usize + 10).max(fh as usize / 8);
        let (match_top, match_bot) = if margin_top + margin_bot + 48 < fh as usize {
            (margin_top, fh as usize - margin_bot)
        } else {
            (
                self.header_h as usize,
                (fh as usize).saturating_sub(self.footer_h as usize),
            )
        };
        if match_bot <= match_top + 36 {
            return false;
        }

        let Some(dy) = find_zncc_scroll_shift(anchor_img, &curr, match_top, match_bot) else {
            return false;
        };
        if dy.abs() < 6 {
            return false;
        }

        let new_y = anchor_y + dy;

        let cur_min_y = self.frames.iter().map(|(y, _)| *y).min().unwrap_or(0);
        let cur_max_y = self.frames.iter().map(|(y, _)| *y).max().unwrap_or(0);
        let extends_top = new_y < cur_min_y;
        let extends_bot = new_y > cur_max_y;

        // Check max height bound
        let next_min_y = cur_min_y.min(new_y);
        let next_max_y = cur_max_y.max(new_y);
        let projected_h = (next_max_y - next_min_y) as u32 + fh;
        if projected_h > self.max_height {
            return false;
        }

        // If scrolling back over already-captured interior, snap anchor without duplicating keyframes
        if !extends_top && !extends_bot {
            if let Some(near_idx) = self
                .frames
                .iter()
                .position(|(y, _)| (*y - new_y).abs() <= 28)
            {
                self.anchor_idx = near_idx;
                return false;
            }
        }

        // Compact tiny incremental boundary steps (e.g. smooth trackpad 10px/tick) in-place
        // while keeping >= 55% overlap with neighbor so mid-overlap seams still erase floating badges!
        let body_h = (fh as i32 - self.header_h as i32 - self.footer_h as i32).max(48);
        let max_compact_gap = (body_h / 3).clamp(32, 120);
        if (extends_bot || extends_top) && self.frames.len() >= 2 {
            let ext_idx = if extends_bot {
                self.frames
                    .iter()
                    .enumerate()
                    .max_by_key(|(_, (y, _))| *y)
                    .map(|(i, _)| i)
            } else {
                self.frames
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, (y, _))| *y)
                    .map(|(i, _)| i)
            };
            if let Some(ei) = ext_idx {
                let ext_y = self.frames[ei].0;
                // Find the closest other keyframe to `ext_y`
                let neighbor_dist = self
                    .frames
                    .iter()
                    .enumerate()
                    .filter(|&(i, _)| i != ei)
                    .map(|(_, (y, _))| (new_y - *y).abs())
                    .min()
                    .unwrap_or(i32::MAX);
                if (new_y - ext_y).abs() <= 28 && neighbor_dist <= max_compact_gap {
                    self.frames[ei] = (new_y, curr);
                    self.anchor_idx = ei;
                    self.rebuild_canvas();
                    return true;
                }
            }
        }

        self.frames.push((new_y, curr));
        self.anchor_idx = self.frames.len() - 1;
        self.rebuild_canvas();
        true
    }

    /// Recompose the stitched canvas cleanly from all captured keyframes sorted top-to-bottom:
    /// - Sticky top header is taken ONCE from the topmost frame;
    /// - Sticky bottom footer is taken ONCE from the bottommost frame;
    /// - Each consecutive pair of frames is spliced at the VERTICAL MIDPOINT of their overlap,
    ///   automatically eliminating floating top/bottom overlay badges (like `↑` / `↓`) from the body!
    fn rebuild_canvas(&mut self) {
        if self.frames.is_empty() {
            return;
        }
        let mut order: Vec<usize> = (0..self.frames.len()).collect();
        order.sort_by_key(|&i| self.frames[i].0);

        let w = self.frames[0].1.width();
        let fh = self.frames[0].1.height() as i32;
        let min_y = self.frames[order[0]].0;
        let max_y = self.frames[*order.last().unwrap()].0;
        let total_h = ((max_y - min_y) + fh).max(fh) as u32;

        let mut out: RgbaImage = ImageBuffer::new(w, total_h);
        let row_bytes = (w * 4) as usize;

        let hdr = (self.header_h as i32).min((fh / 2).max(0));
        let ftr = (self.footer_h as i32).min((fh - hdr).max(0));
        let body_bot_rel = (fh - ftr).max(hdr);

        // 1. Copy body strips using mid-overlap seams between consecutive frames in vertical order!
        for pos in 0..order.len() {
            let (fy, ref img) = self.frames[order[pos]];
            let local_top = fy - min_y; // top of this frame in `out`

            // Determine valid vertical slice [cut_top .. cut_bot) of `img` to write into `out`:
            let cut_top = if pos == 0 {
                0 // Topmost frame contributes from its very top (includes header!)
            } else {
                let prev_y = self.frames[order[pos - 1]].0;
                let prev_body_bot = (prev_y - min_y) + body_bot_rel;
                let curr_body_top = local_top + hdr;
                if prev_body_bot > curr_body_top {
                    // Midpoint of the overlapping body region!
                    let seam_out_y = (curr_body_top + prev_body_bot) / 2;
                    (seam_out_y - local_top).clamp(hdr, body_bot_rel)
                } else {
                    hdr
                }
            };

            let cut_bot = if pos + 1 == order.len() {
                fh // Bottommost frame contributes all the way to its bottom (includes footer!)
            } else {
                let next_y = self.frames[order[pos + 1]].0;
                let curr_body_bot = local_top + body_bot_rel;
                let next_body_top = (next_y - min_y) + hdr;
                if curr_body_bot > next_body_top {
                    let seam_out_y = (next_body_top + curr_body_bot) / 2;
                    (seam_out_y - local_top).clamp(cut_top.min(body_bot_rel), body_bot_rel)
                } else {
                    body_bot_rel.max(cut_top)
                }
            };

            let src_raw = img.as_raw();
            let dst_raw = out.as_mut();
            for sy in cut_top..cut_bot {
                let dy = local_top + sy;
                if dy >= 0 && (dy as u32) < total_h && sy >= 0 && sy < fh {
                    let s_off = (sy as usize) * row_bytes;
                    let d_off = (dy as usize) * row_bytes;
                    dst_raw[d_off..d_off + row_bytes]
                        .copy_from_slice(&src_raw[s_off..s_off + row_bytes]);
                }
            }
        }

        // 2. Guarantee clean top header (from topmost frame) and clean bottom footer (from bottommost frame)
        if hdr > 0 {
            let top_raw = self.frames[order[0]].1.as_raw();
            let dst_raw = out.as_mut();
            let copy_rows = (hdr as u32).min(total_h) as usize;
            dst_raw[..copy_rows * row_bytes].copy_from_slice(&top_raw[..copy_rows * row_bytes]);
        }
        if ftr > 0 {
            let bot_img = &self.frames[*order.last().unwrap()].1;
            let bot_raw = bot_img.as_raw();
            let dst_raw = out.as_mut();
            let copy_rows = (ftr as u32).min(total_h).min(bot_img.height()) as usize;
            let src_start = (bot_img.height() as usize - copy_rows) * row_bytes;
            let dst_start = (total_h as usize - copy_rows) * row_bytes;
            dst_raw[dst_start..dst_start + copy_rows * row_bytes]
                .copy_from_slice(&bot_raw[src_start..src_start + copy_rows * row_bytes]);
        }

        self.canvas = out;
    }
}

/// Detect contiguous static top header and static bottom footer rows between two frames.
/// Returns `None` if the middle did not move (stationary frame), or `Some((hdr, ftr))` after
/// trimming plain scrolling-body background rows off the inner edges so blank dark-mode gaps
/// between chat messages are never misclassified as sticky headers/footers.
fn detect_sticky_chrome(a: &RgbaImage, b: &RgbaImage) -> Option<(u32, u32)> {
    let w = a.width().min(b.width()) as usize;
    let h = a.height().min(b.height()) as usize;
    if w < 16 || h < 64 {
        return None;
    }
    let a_raw = a.as_raw();
    let b_raw = b.as_raw();
    let stride_x = (w / 64).max(1);
    let x0 = w / 16;
    let x1 = w - w / 16;

    // 1. Verify the middle actually changed (otherwise whole frame is identical)
    let mut mid_diff = 0u64;
    let mut mid_cnt = 0u64;
    let mut bg_r_samples = Vec::with_capacity(64);
    let mut bg_g_samples = Vec::with_capacity(64);
    let mut bg_b_samples = Vec::with_capacity(64);
    for y in (h / 4)..(h * 3 / 4) {
        if y % 4 != 0 {
            continue;
        }
        let row_off = y * w * 4;
        let mut x = x0;
        let mut col_i = 0usize;
        while x < x1 {
            let i = row_off + x * 4;
            mid_diff += (a_raw[i] as i32 - b_raw[i] as i32).unsigned_abs() as u64
                + (a_raw[i + 1] as i32 - b_raw[i + 1] as i32).unsigned_abs() as u64
                + (a_raw[i + 2] as i32 - b_raw[i + 2] as i32).unsigned_abs() as u64;
            mid_cnt += 3;
            if y % 16 == 0 && col_i % 8 == 0 && bg_r_samples.len() < 128 {
                bg_r_samples.push(a_raw[i]);
                bg_g_samples.push(a_raw[i + 1]);
                bg_b_samples.push(a_raw[i + 2]);
            }
            x += stride_x;
            col_i += 1;
        }
    }
    if mid_cnt == 0 || (mid_diff as f32 / mid_cnt as f32) < 1.8 {
        return None;
    }

    // Dominant scrolling-body background color (per-channel median)
    let bg_rgb = if !bg_r_samples.is_empty() {
        bg_r_samples.sort_unstable();
        bg_g_samples.sort_unstable();
        bg_b_samples.sort_unstable();
        let m = bg_r_samples.len() / 2;
        [bg_r_samples[m] as i32, bg_g_samples[m] as i32, bg_b_samples[m] as i32]
    } else {
        [20, 20, 24]
    };

    // A row is "static" if < 3.5% of sampled columns changed by > 18 (tolerates a 2px blinking caret
    // in a sticky input box, while rejecting any scrolling text line even if short!)
    let row_static = |y: usize| -> bool {
        let row_off = y * w * 4;
        let mut changed_cols = 0usize;
        let mut total_cols = 0usize;
        let mut x = x0;
        while x < x1 {
            let i = row_off + x * 4;
            let d = (a_raw[i] as i32 - b_raw[i] as i32).abs()
                + (a_raw[i + 1] as i32 - b_raw[i + 1] as i32).abs()
                + (a_raw[i + 2] as i32 - b_raw[i + 2] as i32).abs();
            if d > 18 {
                changed_cols += 1;
            }
            total_cols += 1;
            x += stride_x;
        }
        total_cols > 0 && (changed_cols * 1000) <= (total_cols * 35)
    };

    // A row is "plain body background" if virtually all pixels match `bg_rgb` (no header fill/text/border)
    let row_is_plain_bg = |y: usize| -> bool {
        let row_off = y * w * 4;
        let mut non_bg = 0usize;
        let mut total = 0usize;
        let mut x = x0;
        while x < x1 {
            let i = row_off + x * 4;
            let d = (a_raw[i] as i32 - bg_rgb[0]).abs()
                + (a_raw[i + 1] as i32 - bg_rgb[1]).abs()
                + (a_raw[i + 2] as i32 - bg_rgb[2]).abs();
            if d > 15 {
                non_bg += 1;
            }
            total += 1;
            x += stride_x;
        }
        total > 0 && (non_bg * 100) <= (total * 2)
    };

    let max_chrome = h / 4;

    // Scan from top down while static, then trim plain body-bg rows off the inner edge
    let mut raw_hdr = 0usize;
    while raw_hdr < max_chrome && row_static(raw_hdr) {
        raw_hdr += 1;
    }
    let mut hdr = raw_hdr;
    while hdr > 0 && row_is_plain_bg(hdr - 1) {
        hdr -= 1;
    }
    if hdr > 0 {
        hdr = (hdr + 2).min(raw_hdr);
    }
    if hdr < 12 {
        hdr = 0;
    }

    // Scan from bottom up while static, then trim plain body-bg rows off the inner edge
    let mut raw_ftr = 0usize;
    while raw_ftr < max_chrome && row_static(h - 1 - raw_ftr) {
        raw_ftr += 1;
    }
    let mut ftr = raw_ftr;
    while ftr > 0 && row_is_plain_bg(h - ftr) {
        ftr -= 1;
    }
    if ftr > 0 {
        ftr = (ftr + 2).min(raw_ftr);
    }
    if ftr < 12 {
        ftr = 0;
    }

    Some((hdr as u32, ftr as u32))
}

/// Find signed vertical scroll displacement `dy` using a 2-level vertical pyramid +
/// Zero-Mean Normalized Cross-Correlation (ZNCC) inside `[match_top .. match_bot]`:
/// - Masks out static non-background overlays (e.g. floating `↑` / `↓` buttons) so they cannot bias ZNCC;
/// - Stage 1: 4x vertically box-averaged coarse search collects top-5 local ZNCC peaks (never skips
///   razor-sharp 1px ClearType text strokes and handles periodic repeated line prefixes);
/// - Stage 2: Exact 1px full-resolution ZNCC refinement around every coarse peak picks the true shift.
/// Returns:
/// - `Some(0)`: identical frame
/// - `Some(+d)`: scrolled DOWN (`prev[y + d] == curr[y]`)
/// - `Some(-d)`: scrolled UP (`prev[y] == curr[y + d]`)
/// - `None`: no confident overlap (rejects false dark-mode matches)
pub fn find_zncc_scroll_shift(
    prev: &RgbaImage,
    curr: &RgbaImage,
    match_top: usize,
    match_bot: usize,
) -> Option<i32> {
    let w = prev.width().min(curr.width()) as usize;
    let h = prev.height().min(curr.height()) as usize;
    if w < 16 || match_bot <= match_top + 32 || match_bot > h {
        return None;
    }

    // Horizontal sampling columns (skip 6% scrollbar margins on left/right)
    let x0 = (w * 6 / 100).min(w - 8);
    let x1 = (w - w * 6 / 100).max(x0 + 8);
    let cols = 72usize.min(x1 - x0);
    let step_x = ((x1 - x0) as f32 / cols as f32).max(1.0);

    // Precompute luma grid for [match_top .. match_bot] x [cols]
    let mh = match_bot - match_top;
    let mut lp = vec![0.0f32; mh * cols];
    let mut lc = vec![0.0f32; mh * cols];
    let p_raw = prev.as_raw();
    let c_raw = curr.as_raw();

    let mut zero_sad = 0.0f32;
    let mut bg_samples = Vec::with_capacity(256);
    for ry in 0..mh {
        let y = match_top + ry;
        let row_off = y * w * 4;
        for cx in 0..cols {
            let x = (x0 as f32 + cx as f32 * step_x) as usize;
            let i = row_off + x * 4;
            let vp = 0.299 * p_raw[i] as f32 + 0.587 * p_raw[i + 1] as f32 + 0.114 * p_raw[i + 2] as f32;
            let vc = 0.299 * c_raw[i] as f32 + 0.587 * c_raw[i + 1] as f32 + 0.114 * c_raw[i + 2] as f32;
            lp[ry * cols + cx] = vp;
            lc[ry * cols + cx] = vc;
            zero_sad += (vp - vc).abs();
            if ry % 8 == 0 && cx % 4 == 0 && bg_samples.len() < 256 {
                bg_samples.push(vp);
            }
        }
    }
    if zero_sad / ((mh * cols) as f32) < 1.2 {
        return Some(0);
    }

    // Dominant background luma (median) to detect static non-background floating UI badges (`↑`/`↓`)
    bg_samples.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let bg_luma = if !bg_samples.is_empty() {
        bg_samples[bg_samples.len() / 2]
    } else {
        20.0
    };

    let mut static_fg = vec![false; mh * cols];
    for idx in 0..(mh * cols) {
        if (lp[idx] - lc[idx]).abs() < 2.0 && (lp[idx] - bg_luma).abs() > 14.0 {
            static_fg[idx] = true;
        }
    }

    // Stage 1: Zero-aliasing 5-row vertical box-blur (keeps exact 1px vertical indexing so NO bin-phase
    // aliasing ever occurs, while widening 1px ClearType text strokes so step-2 coarse search NEVER misses!)
    let mut bp = vec![0.0f32; mh * cols];
    let mut bc = vec![0.0f32; mh * cols];
    for ry in 0..mh {
        let y0 = ry.saturating_sub(2);
        let y1 = (ry + 2).min(mh - 1);
        let inv = 1.0 / ((y1 - y0 + 1) as f32);
        for cx in 0..cols {
            let mut sp = 0.0f32;
            let mut sc = 0.0f32;
            for yy in y0..=y1 {
                let idx = yy * cols + cx;
                sp += lp[idx];
                sc += lc[idx];
            }
            bp[ry * cols + cx] = sp * inv;
            bc[ry * cols + cx] = sc * inv;
        }
    }

    let eval_grid_zncc = |gp: &[f32],
                          gc: &[f32],
                          gstat: &[bool],
                          dy: i32,
                          stride_y: usize,
                          stride_x: usize|
     -> (f32, f32) {
        let abs_dy = dy.unsigned_abs() as usize;
        let min_ov = (mh / 4).max(24);
        if abs_dy + min_ov > mh {
            return (-1.0, 255.0);
        }
        let overlap = mh - abs_dy;
        let mut sum_p = 0.0f64;
        let mut sum_c = 0.0f64;
        let mut sum_pp = 0.0f64;
        let mut sum_cc = 0.0f64;
        let mut sum_pc = 0.0f64;
        let mut sum_abs = 0.0f64;
        let mut n = 0usize;

        let mut k = 0usize;
        while k < overlap {
            let (py, cy) = if dy >= 0 { (k + abs_dy, k) } else { (k, k + abs_dy) };
            let poff = py * cols;
            let coff = cy * cols;
            let mut cx = 0usize;
            while cx < cols {
                if !gstat[poff + cx] && !gstat[coff + cx] {
                    let a = gp[poff + cx] as f64;
                    let b = gc[coff + cx] as f64;
                    sum_p += a;
                    sum_c += b;
                    sum_pp += a * a;
                    sum_cc += b * b;
                    sum_pc += a * b;
                    sum_abs += (a - b).abs();
                    n += 1;
                }
                cx += stride_x;
            }
            k += stride_y;
        }
        if n < 48 {
            return (-1.0, 255.0);
        }
        let nf = n as f64;
        let mp = sum_p / nf;
        let mc = sum_c / nf;
        let var_p = (sum_pp - nf * mp * mp).max(0.0);
        let var_c = (sum_cc - nf * mc * mc).max(0.0);
        let denom = (var_p * var_c).sqrt();
        if denom < 1e-3 {
            return (-1.0, 255.0);
        }
        let zncc = ((sum_pc - nf * mp * mc) / denom) as f32;
        let mad = (sum_abs / nf) as f32;
        (zncc, mad)
    };

    let max_dy = ((mh * 74) / 100).min(mh.saturating_sub(32)) as i32;
    if max_dy < 4 {
        return None;
    }

    // Evaluate step-2 shifts across [-max_dy ..= max_dy] on the 5-row blurred grid (stride_y=3, stride_x=2)
    let mut coarse_scores: Vec<(i32, f32)> = Vec::with_capacity((max_dy + 2) as usize);
    let mut d = 4i32;
    while d <= max_dy {
        for cand in [d, -d] {
            let (z, mad) = eval_grid_zncc(&bp, &bc, &static_fg, cand, 3, 2);
            coarse_scores.push((cand, z - mad * 0.012));
        }
        d += 2;
    }
    coarse_scores.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));

    // Pick up to 6 well-separated coarse peaks
    let mut seeds: Vec<i32> = Vec::with_capacity(8);
    for (cd, sc) in &coarse_scores {
        if *sc < 0.25 && !seeds.is_empty() {
            break;
        }
        if seeds.iter().all(|&s| (s - *cd).abs() >= 6) {
            seeds.push(*cd);
            if seeds.len() >= 6 {
                break;
            }
        }
    }

    // Stage 2: Exact 1px full-resolution unblurred ZNCC refinement around every coarse peak
    let mut tested = vec![false; (max_dy * 2 + 1) as usize];
    let mut fine_dy = 0i32;
    let mut fine_zncc = -2.0f32;
    let mut fine_mad = 255.0f32;
    let mut fine_score = -2.0f32;

    for seed in seeds {
        let lo = (seed - 3).max(-max_dy);
        let hi = (seed + 3).min(max_dy);
        for cand in lo..=hi {
            if cand.abs() < 4 {
                continue;
            }
            let tidx = (cand + max_dy) as usize;
            if tested[tidx] {
                continue;
            }
            tested[tidx] = true;
            let (z, mad) = eval_grid_zncc(&lp, &lc, &static_fg, cand, 1, 1);
            // Tiny tie-breaker favoring smaller |dy| when periodic rows have near-equal correlation
            let sc = z - mad * 0.015 - (cand.abs() as f32) * 0.00015;
            if sc > fine_score {
                fine_score = sc;
                fine_dy = cand;
                fine_zncc = z;
                fine_mad = mad;
            }
        }
    }

    // Strict acceptance threshold: ZNCC >= 0.78 AND MAD < 14.0 prevents any false match on dark backgrounds!
    if fine_zncc >= 0.78 && fine_mad < 14.0 && fine_dy != 0 {
        Some(fine_dy)
    } else {
        None
    }
}

/// Interactive PixPin-style manual long-scroll capture:
/// - Click-through sky-blue border wraps `rect` so the user scrolls freely with their own mouse wheel;
/// - A side preview & control panel displays the real-time stitched image + buttons:
///   [完成复制] [另存为] [贴图] [自动滚] [取消].
pub fn run_interactive_scroll_capture(
    rect: ScreenRect,
    cfg: &ScrollConfig,
) -> Result<ScrollOutcome, String> {
    if rect.w < 16 || rect.h < 32 {
        return Err("长截屏选区过小".to_string());
    }

    thread::sleep(Duration::from_millis(80));
    let first = capture_region_bgra(rect.x, rect.y, rect.w, rect.h)?;
    let first_rgba = bgra_to_rgba(&first.bgra, first.width, first.height);
    let stitcher = Arc::new(Mutex::new(LiveScrollStitcher::new(first_rgba, cfg.max_height)));

    let stop_flag = Arc::new(AtomicBool::new(false));
    let auto_scroll_flag = Arc::new(AtomicBool::new(false));
    // 0 = running, 1 = copy, 2 = save, 3 = pin, 4 = cancel
    let decision = Arc::new(AtomicU8::new(0));

    let border_stop = stop_flag.clone();
    let border_thread = thread::spawn(move || {
        show_scroll_frame_border(rect, border_stop);
    });

    let preview_hwnd_holder = Arc::new(Mutex::new(0usize));

    let cap_stop = stop_flag.clone();
    let cap_auto = auto_scroll_flag.clone();
    let cap_stitcher = stitcher.clone();
    let cap_hwnd = preview_hwnd_holder.clone();
    let wheel_notches = cfg.wheel_notches;
    let auto_delay_ms = cfg.delay_ms;

    let capture_thread = thread::spawn(move || {
        let mut last_auto = std::time::Instant::now();
        while !cap_stop.load(Ordering::Relaxed) {
            if cap_auto.load(Ordering::Relaxed)
                && last_auto.elapsed() >= Duration::from_millis(auto_delay_ms)
            {
                unsafe {
                    let _ = SetCursorPos(rect.x + rect.w / 2, rect.y + rect.h / 2);
                }
                send_wheel_down(wheel_notches);
                last_auto = std::time::Instant::now();
            }

            if let Ok(cap) = capture_region_bgra(rect.x, rect.y, rect.w, rect.h) {
                let curr = bgra_to_rgba(&cap.bgra, cap.width, cap.height);
                let grew = if let Ok(mut st) = cap_stitcher.lock() {
                    st.push_frame(curr)
                } else {
                    false
                };
                if grew {
                    if let Ok(h) = cap_hwnd.lock() {
                        if *h != 0 {
                            unsafe {
                                let _ = PostMessageW(HWND(*h as _), WM_SCROLL_UPDATED, WPARAM(0), LPARAM(0));
                            }
                        }
                    }
                }
            }
            thread::sleep(Duration::from_millis(50));
        }
    });

    run_preview_control_window(
        rect,
        stitcher.clone(),
        auto_scroll_flag.clone(),
        decision.clone(),
        preview_hwnd_holder,
    );

    stop_flag.store(true, Ordering::Relaxed);
    let _ = capture_thread.join();
    let _ = border_thread.join();

    let final_img = stitcher.lock().unwrap().canvas.clone();
    let outcome = match decision.load(Ordering::Relaxed) {
        1 => ScrollOutcome::Copy(final_img),
        2 => ScrollOutcome::Save(final_img),
        3 => ScrollOutcome::Pin(final_img),
        _ => ScrollOutcome::Cancelled,
    };
    Ok(outcome)
}

fn run_preview_control_window(
    target_rect: ScreenRect,
    stitcher: Arc<Mutex<LiveScrollStitcher>>,
    auto_scroll: Arc<AtomicBool>,
    decision: Arc<AtomicU8>,
    hwnd_holder: Arc<Mutex<usize>>,
) {
    struct PanelState {
        stitcher: Arc<Mutex<LiveScrollStitcher>>,
        auto_scroll: Arc<AtomicBool>,
        decision: Arc<AtomicU8>,
        auto_btn: HWND,
    }

    let panel_w = 248i32;
    let panel_h = (target_rect.h).clamp(360, 620);

    let (vx, vw) = unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
        )
    };
    let panel_x = if target_rect.right() + 14 + panel_w <= vx + vw {
        target_rect.right() + 14
    } else if target_rect.x - 14 - panel_w >= vx {
        target_rect.x - 14 - panel_w
    } else {
        (vx + vw - panel_w - 12).max(vx + 8)
    };
    let panel_y = target_rect.y.max(16);

    let raw_ptr = Box::into_raw(Box::new(PanelState {
        stitcher,
        auto_scroll,
        decision,
        auto_btn: HWND::default(),
    }));

    unsafe extern "system" fn panel_proc(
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
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut PanelState;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let ps = &mut *ptr;

        match msg {
            WM_ERASEBKGND => LRESULT(1),
            WM_SCROLL_UPDATED => {
                let _ = InvalidateRect(hwnd, None, false);
                LRESULT(0)
            }
            WM_KEYDOWN => {
                let vk = wparam.0 as u16;
                if vk == VK_RETURN.0 {
                    ps.decision.store(1, Ordering::Relaxed);
                    let _ = DestroyWindow(hwnd);
                } else if vk == VK_ESCAPE.0 {
                    ps.decision.store(4, Ordering::Relaxed);
                    let _ = DestroyWindow(hwnd);
                }
                LRESULT(0)
            }
            WM_COMMAND => {
                let id = (wparam.0 & 0xFFFF) as u16;
                match id {
                    1 => {
                        ps.decision.store(1, Ordering::Relaxed);
                        let _ = DestroyWindow(hwnd);
                    }
                    2 => {
                        ps.decision.store(2, Ordering::Relaxed);
                        let _ = DestroyWindow(hwnd);
                    }
                    3 => {
                        ps.decision.store(3, Ordering::Relaxed);
                        let _ = DestroyWindow(hwnd);
                    }
                    4 => {
                        let next = !ps.auto_scroll.load(Ordering::Relaxed);
                        ps.auto_scroll.store(next, Ordering::Relaxed);
                        let lbl = to_wide(if next { "停滚" } else { "自动滚" });
                        let _ = windows::Win32::UI::WindowsAndMessaging::SetWindowTextW(
                            ps.auto_btn,
                            PCWSTR(lbl.as_ptr()),
                        );
                    }
                    5 => {
                        ps.decision.store(4, Ordering::Relaxed);
                        let _ = DestroyWindow(hwnd);
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            WM_PAINT => {
                let mut paint = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut paint);
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                let cw = rc.right;
                let ch = rc.bottom;

                let bg = CreateSolidBrush(COLORREF(0x00221B18));
                let _ = FillRect(hdc, &rc, bg);
                let _ = DeleteObject(bg);

                let (iw, ih, bgra) = if let Ok(st) = ps.stitcher.lock() {
                    (st.canvas.width(), st.canvas.height(), rgba_to_bgra(&st.canvas))
                } else {
                    (1, 1, vec![0, 0, 0, 255])
                };

                let face = to_wide("Microsoft YaHei UI");
                let font = CreateFontW(
                    -13,
                    0,
                    0,
                    0,
                    FW_SEMIBOLD.0 as i32,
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
                let old_f = SelectObject(hdc, font);
                SetBkMode(hdc, TRANSPARENT);
                SetTextColor(hdc, COLORREF(0x00F8FAFC));
                let mut hdr_rc = RECT { left: 8, top: 6, right: cw - 8, bottom: 26 };
                let mut hdr_txt: Vec<u16> = format!("长截屏预览 · {} × {} px", iw, ih)
                    .encode_utf16()
                    .collect();
                DrawTextW(hdc, &mut hdr_txt, &mut hdr_rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

                SetTextColor(hdc, COLORREF(0x00B8A394));
                let mut sub_rc = RECT { left: 8, top: 25, right: cw - 8, bottom: 43 };
                let mut sub_txt: Vec<u16> = "匀速滑动滚轮（支持上下双向）".encode_utf16().collect();
                DrawTextW(hdc, &mut sub_txt, &mut sub_rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                SelectObject(hdc, old_f);
                let _ = DeleteObject(font);

                let px0 = 10;
                let py0 = 48;
                let pw = (cw - 20).max(20);
                let ph = (ch - 122).max(60);
                let well_rc = RECT { left: px0, top: py0, right: px0 + pw, bottom: py0 + ph };
                let well_br = CreateSolidBrush(COLORREF(0x0014110F));
                let _ = FillRect(hdc, &well_rc, well_br);
                let _ = DeleteObject(well_br);

                let scale = (pw as f32 / iw as f32).min(ph as f32 / ih as f32).min(1.0);
                let dw = ((iw as f32 * scale).round() as i32).max(1);
                let dh = ((ih as f32 * scale).round() as i32).max(1);
                let dx = px0 + (pw - dw) / 2;
                let dy = py0 + (ph - dh) / 2;

                let bmi = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: iw as i32,
                        biHeight: -(ih as i32),
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB.0,
                        ..Default::default()
                    },
                    bmiColors: [Default::default(); 1],
                };
                SetStretchBltMode(hdc, HALFTONE);
                StretchDIBits(
                    hdc,
                    dx,
                    dy,
                    dw,
                    dh,
                    0,
                    0,
                    iw as i32,
                    ih as i32,
                    Some(bgra.as_ptr() as *const _),
                    &bmi,
                    DIB_RGB_COLORS,
                    SRCCOPY,
                );

                let pen = CreatePen(PS_SOLID, 1, COLORREF(0x00F8BD38));
                let op = SelectObject(hdc, pen);
                let ob = SelectObject(hdc, GetStockObject(NULL_BRUSH));
                let _ = Rectangle(hdc, 0, 0, cw, ch);
                SelectObject(hdc, ob);
                SelectObject(hdc, op);
                let _ = DeleteObject(pen);

                let _ = EndPaint(hwnd, &paint);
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
        let cls = to_wide("RustShotScrollPreviewPanel");
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(panel_proc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: PCWSTR(cls.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            PCWSTR(cls.as_ptr()),
            PCWSTR(to_wide("RustShot 长截屏").as_ptr()),
            WS_POPUP | WS_VISIBLE,
            panel_x,
            panel_y,
            panel_w,
            panel_h,
            None,
            None,
            hinst,
            Some(raw_ptr as *const _),
        ) else {
            let _ = Box::from_raw(raw_ptr);
            return;
        };

        if let Ok(mut h) = hwnd_holder.lock() {
            *h = hwnd.0 as usize;
        }

        let face = to_wide("Microsoft YaHei UI");
        let btn_font = CreateFontW(
            -13,
            0,
            0,
            0,
            FW_SEMIBOLD.0 as i32,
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

        let make_btn = |id: usize, text: &str, x: i32, y: i32, w: i32, h: i32| -> HWND {
            if let Ok(b) = CreateWindowExW(
                Default::default(),
                PCWSTR(to_wide("BUTTON").as_ptr()),
                PCWSTR(to_wide(text).as_ptr()),
                WS_CHILD | WS_VISIBLE,
                x,
                y,
                w,
                h,
                hwnd,
                HMENU(id as _),
                hinst,
                None,
            ) {
                SendMessageW(b, WM_SETFONT, WPARAM(btn_font.0 as usize), LPARAM(1));
                b
            } else {
                HWND::default()
            }
        };

        let y1 = panel_h - 66;
        let y2 = panel_h - 34;
        make_btn(1, "完成复制", 10, y1, 74, 26);
        make_btn(2, "另存为", 88, y1, 72, 26);
        make_btn(3, "贴图", 164, y1, 74, 26);
        let auto_btn = make_btn(4, "自动滚", 10, y2, 112, 26);
        make_btn(5, "取消 (Esc)", 126, y2, 112, 26);
        (*raw_ptr).auto_btn = auto_btn;

        let _ = ShowWindow(hwnd, SW_SHOW);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        if let Ok(mut h) = hwnd_holder.lock() {
            *h = 0;
        }
        let _ = DeleteObject(btn_font);
        let _ = Box::from_raw(raw_ptr);
    }
}

fn show_scroll_frame_border(rect: ScreenRect, stop: Arc<AtomicBool>) {
    const CHROMA_KEY: u32 = 0x00FF00FF;
    unsafe extern "system" fn border_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_PAINT {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            let key_br = CreateSolidBrush(COLORREF(CHROMA_KEY));
            let _ = FillRect(hdc, &rc, key_br);
            let _ = DeleteObject(key_br);

            let pen = CreatePen(PS_SOLID, 3, COLORREF(0x00F8BD38));
            let op = SelectObject(hdc, pen);
            let ob = SelectObject(hdc, GetStockObject(NULL_BRUSH));
            let _ = Rectangle(hdc, 1, 1, rc.right - 1, rc.bottom - 1);
            SelectObject(hdc, ob);
            SelectObject(hdc, op);
            let _ = DeleteObject(pen);

            let _ = EndPaint(hwnd, &ps);
            return LRESULT(0);
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    unsafe {
        let cls = to_wide("RustShotScrollBorder");
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(border_proc),
            hInstance: hinst.into(),
            lpszClassName: PCWSTR(cls.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        let pad = 4;
        if let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TRANSPARENT,
            PCWSTR(cls.as_ptr()),
            PCWSTR(to_wide("ScrollFrame").as_ptr()),
            WS_POPUP | WS_VISIBLE,
            rect.x - pad,
            rect.y - pad,
            rect.w + pad * 2,
            rect.h + pad * 2,
            None,
            None,
            hinst,
            None,
        ) {
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(CHROMA_KEY), 0, LWA_COLORKEY);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let mut msg = MSG::default();
            while !stop.load(Ordering::Relaxed) {
                while PeekMessageW(&mut msg, hwnd, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                thread::sleep(Duration::from_millis(30));
            }
            let _ = DestroyWindow(hwnd);
        }
    }
}

fn send_wheel_down(notches: i32) {
    let delta = (-120 * notches.max(1)) as u32;
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: delta,
                dwFlags: MOUSEEVENTF_WHEEL,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    unsafe {
        let _ = SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::annotate::render_gdi_text;
    use image::Rgba;

    /// Adversarial dark-mode chat test:
    /// - 90% solid dark `#141418` background
    /// - Fixed 32px top header bar + floating `↑` circle at y=40..56
    /// - Fixed 44px bottom input box
    /// - Scrolls UP and DOWN across unique numbered lines
    /// Verifies exact height, zero duplicated header/footer, and zero ghost `↑` badges in the middle!
    #[test]
    fn test_dark_mode_sticky_header_footer_and_floating_badge() {
        let w = 260u32;
        let full_body_h = 620u32;
        let view_h = 260u32;
        let hdr_h = 32u32;
        let ftr_h = 44u32;

        // Build ground-truth dark-mode scrolling chat content
        let mut content = RgbaImage::from_pixel(w, full_body_h, Rgba([20, 20, 24, 255]));
        for i in 0..22 {
            let y = 12 + i * 27;
            let line = format!("Message #{:02} - RustShot ZNCC {}", i + 1, (i * 37) % 99);
            render_gdi_text(&mut content, 16.0, y as f32, &line, [232, 236, 242, 255], 15.0);
        }

        // Helper that renders a realistic viewport frame at scroll offset `scroll_y`
        // complete with fixed top header, floating `↑` button at y=42..58, and fixed bottom input bar!
        let render_viewport = |scroll_y: u32| -> RgbaImage {
            let mut frame = RgbaImage::from_pixel(w, view_h, Rgba([20, 20, 24, 255]));
            // Copy scrolling content
            for y in hdr_h..(view_h - ftr_h) {
                let sy = scroll_y + (y - hdr_h);
                if sy < full_body_h {
                    for x in 0..w {
                        frame.put_pixel(x, y, *content.get_pixel(x, sy));
                    }
                }
            }
            // Fixed top header (0..hdr_h)
            for y in 0..hdr_h {
                for x in 0..w {
                    frame.put_pixel(x, y, Rgba([32, 34, 42, 255]));
                }
            }
            render_gdi_text(&mut frame, 12.0, 8.0, "Chat Header Title", [220, 224, 232, 255], 13.0);

            // Floating `↑` badge just below header (y = 38..54, x = 122..138)
            for y in 38..54 {
                for x in 122..138 {
                    frame.put_pixel(x, y, Rgba([72, 76, 92, 255]));
                }
            }

            // Floating `↓` badge just above bottom input bar (y = view_h - ftr_h - 22 .. view_h - ftr_h - 6)
            for y in (view_h - ftr_h - 22)..(view_h - ftr_h - 6) {
                for x in 122..138 {
                    frame.put_pixel(x, y, Rgba([72, 76, 92, 255]));
                }
            }

            // Fixed bottom input bar (view_h - ftr_h .. view_h)
            for y in (view_h - ftr_h)..view_h {
                for x in 0..w {
                    frame.put_pixel(x, y, Rgba([36, 38, 46, 255]));
                }
            }
            render_gdi_text(&mut frame, 14.0, (view_h - ftr_h + 12) as f32, "Type message...", [160, 165, 175, 255], 13.0);
            frame
        };

        // Start at scroll_y = 140, scroll UP to 40, then scroll DOWN through 280 -> 350!
        let mut st = LiveScrollStitcher::new(render_viewport(140), 4000);
        assert!(st.push_frame(render_viewport(90)));
        assert!(st.push_frame(render_viewport(40)));
        // Back over already-seen area (should NOT grow!)
        let _ = st.push_frame(render_viewport(140));
        assert!(st.push_frame(render_viewport(210)));
        assert!(st.push_frame(render_viewport(280)));
        assert!(st.push_frame(render_viewport(350)));

        if let Ok(path) = std::env::var("RUSTSHOT_DUMP_TEST_PNG") {
            let _ = st.canvas.save(path);
        }

        // Expected total height = (350 - 40) + view_h = 310 + 260 = 570 px!
        assert!(
            (st.canvas.height() as i32 - 570).abs() <= 2,
            "Expected stitched height ~570, got {}",
            st.canvas.height()
        );
        // Header & footer must have been auto-detected!
        assert!(st.header_h >= 28 && st.header_h <= 36, "header_h={}", st.header_h);
        assert!(st.footer_h >= 40 && st.footer_h <= 48, "footer_h={}", st.footer_h);

        // Verify neither floating `↑` nor `↓` badge [72,76,92] gets stamped in the interior body (y = 110..460)!
        let mut ghost_badge_pixels = 0usize;
        for y in 110..460 {
            let p = st.canvas.get_pixel(130, y);
            if p[0] == 72 && p[1] == 76 && p[2] == 92 {
                ghost_badge_pixels += 1;
            }
        }
        assert_eq!(
            ghost_badge_pixels, 0,
            "Floating badges should be completely erased from stitched body!"
        );
    }

    /// Seamless dark-mode header (same background color as body!) + smooth small-step scrolling (14px/step)
    /// + large blank dark gap between chat blocks: ensures header does not over-grow into blank gaps
    /// and smooth scrolling produces exact height without keyframe bloat.
    #[test]
    fn test_seamless_dark_header_and_smooth_scroll() {
        let w = 280u32;
        let full_body_h = 700u32;
        let view_h = 300u32;
        let hdr_h = 34u32;
        let ftr_h = 46u32;

        let mut content = RgbaImage::from_pixel(w, full_body_h, Rgba([18, 18, 22, 255]));
        for i in 0..20 {
            // Insert a wide 55px blank dark gap between messages #4 and #5!
            let y = 16 + i * 28 + if i >= 5 { 55 } else { 0 };
            if y + 20 < full_body_h {
                let line = format!("Seamless Line {:02} [id={}]", i + 1, i * 19 + 7);
                render_gdi_text(&mut content, 14.0, y as f32, &line, [228, 232, 240, 255], 15.0);
            }
        }

        let render_vp = |scroll_y: u32| -> RgbaImage {
            let mut f = RgbaImage::from_pixel(w, view_h, Rgba([18, 18, 22, 255]));
            for y in hdr_h..(view_h - ftr_h) {
                let sy = scroll_y + (y - hdr_h);
                if sy < full_body_h {
                    for x in 0..w {
                        f.put_pixel(x, y, *content.get_pixel(x, sy));
                    }
                }
            }
            // Seamless top header: SAME dark bg [18,18,22], only text at y=8..24!
            for y in 0..hdr_h {
                for x in 0..w {
                    f.put_pixel(x, y, Rgba([18, 18, 22, 255]));
                }
            }
            render_gdi_text(&mut f, 12.0, 8.0, "anti-gravity / chat", [210, 215, 225, 255], 14.0);
            // Bottom rounded-ish input box
            for y in (view_h - ftr_h)..view_h {
                for x in 0..w {
                    f.put_pixel(x, y, Rgba([34, 36, 44, 255]));
                }
            }
            render_gdi_text(&mut f, 16.0, (view_h - ftr_h + 14) as f32, "Ask anything...", [150, 155, 168, 255], 13.0);
            f
        };

        let mut st = LiveScrollStitcher::new(render_vp(0), 4000);
        // Smooth 14px increments from 0 -> 280 (20 ticks)
        for step in 1..=20 {
            let _ = st.push_frame(render_vp(step * 14));
        }

        // Exact expected height = 280 + 300 = 580 px!
        assert!(
            (st.canvas.height() as i32 - 580).abs() <= 3,
            "Expected ~580px, got {}",
            st.canvas.height()
        );
        // Header must be detected cleanly (~26..36px) and NOT inflated by the 55px blank gap!
        assert!(
            st.header_h >= 20 && st.header_h <= 38,
            "Seamless header_h={}",
            st.header_h
        );
        // Boundary compaction should keep frame count compact (well below 21 raw ticks)
        assert!(st.frames.len() <= 14, "Expected compacted frames, got {}", st.frames.len());
    }

    #[test]
    fn test_scroll_stitcher_benchmark_24_frames_hd() {
        use crate::annotate::render_gdi_text;
        let w = 960u32;
        let view_h = 640u32;
        let hdr_h = 44u32;
        let step_px = 96u32;
        let n_steps = 24u32;
        let full_body_h = view_h + step_px * n_steps + 64;

        let mut content = RgbaImage::from_pixel(w, full_body_h, Rgba([22, 25, 34, 255]));
        for row in 0..(full_body_h / 36) {
            let y = 14 + row * 36;
            if y + 20 < full_body_h {
                let line = format!(
                    "RustShot Benchmark Row #{:03} — ZNCC bidirectional scroll capture verification [hash={:04X}]",
                    row,
                    (row * 7919 + 131) & 0xFFFF
                );
                render_gdi_text(&mut content, 24.0, y as f32, &line, [226, 232, 240, 255], 16.0);
            }
        }

        let make_frame = |scroll_y: u32| -> RgbaImage {
            let mut f = RgbaImage::from_pixel(w, view_h, Rgba([22, 25, 34, 255]));
            for y in hdr_h..view_h {
                let sy = scroll_y + (y - hdr_h);
                if sy < full_body_h {
                    let dst_off = (y * w * 4) as usize;
                    let src_off = (sy * w * 4) as usize;
                    let row_bytes = (w * 4) as usize;
                    f.as_mut()[dst_off..dst_off + row_bytes]
                        .copy_from_slice(&content.as_raw()[src_off..src_off + row_bytes]);
                }
            }
            for y in 0..hdr_h {
                for x in 0..w {
                    f.put_pixel(x, y, Rgba([15, 17, 23, 255]));
                }
            }
            render_gdi_text(&mut f, 20.0, 12.0, "RustShot Benchmark Header", [248, 250, 252, 255], 16.0);
            f
        };

        let frames: Vec<RgbaImage> = (0..=n_steps).map(|i| make_frame(i * step_px)).collect();
        let t0 = std::time::Instant::now();
        let mut st = LiveScrollStitcher::new(frames[0].clone(), 8000);
        for f in frames.into_iter().skip(1) {
            let _ = st.push_frame(f);
        }
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let ms_per_frame = elapsed_ms / n_steps as f64;
        let expected_h = (view_h + step_px * n_steps) as i32;
        println!(
            "Scroll benchmark (960x640 x {} frames): total={:.1}ms, avg={:.2}ms/frame, stitched={}x{}",
            n_steps,
            elapsed_ms,
            ms_per_frame,
            st.canvas.width(),
            st.canvas.height()
        );
        assert!(
            (st.canvas.height() as i32 - expected_h).abs() <= 8,
            "Expected stitched height ~{}, got {}",
            expected_h,
            st.canvas.height()
        );
    }
}

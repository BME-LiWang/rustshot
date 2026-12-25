use image::RgbaImage;
use std::collections::VecDeque;

/// Fast, offline pure-Rust smart erase (inpainting) for removing text, watermarks, or UI clutter.
/// Combines onion-layer boundary propagation (FMM-style) with multi-pass harmonic diffusion inside
/// the local bounding box so gradients blend seamlessly without external AI models.
pub fn smart_erase_polyline(img: &mut RgbaImage, points: &[(f32, f32)], radius: f32) {
    if points.is_empty() {
        return;
    }
    let w = img.width() as i32;
    let h = img.height() as i32;
    if w < 3 || h < 3 {
        return;
    }

    let r = radius.clamp(4.0, 60.0);
    let r2 = r * r;

    // Compute local bounding box with margin for boundary pixels
    let mut min_x = w;
    let mut min_y = h;
    let mut max_x = 0;
    let mut max_y = 0;
    for &(px, py) in points {
        min_x = min_x.min((px - r - 3.0).floor() as i32);
        min_y = min_y.min((py - r - 3.0).floor() as i32);
        max_x = max_x.max((px + r + 3.0).ceil() as i32);
        max_y = max_y.max((py + r + 3.0).ceil() as i32);
    }
    let bx0 = min_x.clamp(0, w - 1);
    let by0 = min_y.clamp(0, h - 1);
    let bx1 = max_x.clamp(0, w - 1);
    let by1 = max_y.clamp(0, h - 1);
    let bw = (bx1 - bx0 + 1) as usize;
    let bh = (by1 - by0 + 1) as usize;
    if bw < 3 || bh < 3 {
        return;
    }

    // Build mask: 1 = masked (to erase), 0 = known background
    let mut mask = vec![0u8; bw * bh];
    let mut stamp = |cx: f32, cy: f32| {
        let x0 = ((cx - r).floor() as i32).max(bx0);
        let x1 = ((cx + r).ceil() as i32).min(bx1);
        let y0 = ((cy - r).floor() as i32).max(by0);
        let y1 = ((cy + r).ceil() as i32).min(by1);
        for y in y0..=y1 {
            let dy = y as f32 - cy;
            for x in x0..=x1 {
                let dx = x as f32 - cx;
                if dx * dx + dy * dy <= r2 {
                    mask[(y - by0) as usize * bw + (x - bx0) as usize] = 1;
                }
            }
        }
    };

    if points.len() == 1 {
        stamp(points[0].0, points[0].1);
    } else {
        for seg in points.windows(2) {
            let (x0, y0) = seg[0];
            let (x1, y1) = seg[1];
            let dist = ((x1 - x0).hypot(y1 - y0)).max(1.0);
            let steps = (dist / (r * 0.35).max(1.0)).ceil() as usize;
            for s in 0..=steps {
                let t = s as f32 / steps.max(1) as f32;
                stamp(x0 + (x1 - x0) * t, y0 + (y1 - y0) * t);
            }
        }
    }

    // Working float RGB buffer
    let mut buf_r = vec![0.0f32; bw * bh];
    let mut buf_g = vec![0.0f32; bw * bh];
    let mut buf_b = vec![0.0f32; bw * bh];
    for y in 0..bh {
        for x in 0..bw {
            let p = img.get_pixel((bx0 + x as i32) as u32, (by0 + y as i32) as u32);
            let idx = y * bw + x;
            buf_r[idx] = p[0] as f32;
            buf_g[idx] = p[1] as f32;
            buf_b[idx] = p[2] as f32;
        }
    }

    // Phase 1: Onion-peel inward fill from known boundary pixels
    let mut known = vec![0u8; bw * bh];
    let mut queue: VecDeque<(usize, usize)> = VecDeque::new();
    let dirs: [(isize, isize); 8] = [
        (-1, 0),
        (1, 0),
        (0, -1),
        (0, 1),
        (-1, -1),
        (1, -1),
        (-1, 1),
        (1, 1),
    ];

    for y in 0..bh {
        for x in 0..bw {
            let idx = y * bw + x;
            if mask[idx] == 0 {
                known[idx] = 1;
            }
        }
    }

    let mut queued = vec![0u8; bw * bh];
    for y in 0..bh {
        for x in 0..bw {
            let idx = y * bw + x;
            if mask[idx] == 1 {
                let has_known_nb = dirs.iter().any(|&(dx, dy)| {
                    let nx = x as isize + dx;
                    let ny = y as isize + dy;
                    nx >= 0
                        && ny >= 0
                        && (nx as usize) < bw
                        && (ny as usize) < bh
                        && known[ny as usize * bw + nx as usize] == 1
                });
                if has_known_nb {
                    queued[idx] = 1;
                    queue.push_back((x, y));
                }
            }
        }
    }

    while let Some((x, y)) = queue.pop_front() {
        let idx = y * bw + x;
        let mut sr = 0.0f32;
        let mut sg = 0.0f32;
        let mut sb = 0.0f32;
        let mut sw = 0.0f32;
        for &(dx, dy) in &dirs {
            let nx = x as isize + dx;
            let ny = y as isize + dy;
            if nx >= 0 && ny >= 0 && (nx as usize) < bw && (ny as usize) < bh {
                let nidx = ny as usize * bw + nx as usize;
                if known[nidx] == 1 {
                    let wt = if dx == 0 || dy == 0 { 1.0 } else { 0.7 };
                    sr += buf_r[nidx] * wt;
                    sg += buf_g[nidx] * wt;
                    sb += buf_b[nidx] * wt;
                    sw += wt;
                } else if mask[nidx] == 1 && queued[nidx] == 0 {
                    queued[nidx] = 1;
                    queue.push_back((nx as usize, ny as usize));
                }
            }
        }
        if sw > 0.0 {
            buf_r[idx] = sr / sw;
            buf_g[idx] = sg / sw;
            buf_b[idx] = sb / sw;
        }
        known[idx] = 1;
    }

    // Phase 2: Iterative Laplace harmonic diffusion inside the mask for seamless gradient blending
    let mut masked_coords = Vec::new();
    for y in 1..(bh - 1) {
        for x in 1..(bw - 1) {
            if mask[y * bw + x] == 1 {
                masked_coords.push((x, y));
            }
        }
    }
    let omega = 1.45f32; // Successive Over-Relaxation (SOR) converges 3x faster than Gauss-Seidel
    for _ in 0..20 {
        for &(x, y) in &masked_coords {
            let idx = y * bw + x;
            let avg_r = 0.25 * (buf_r[idx - 1] + buf_r[idx + 1] + buf_r[idx - bw] + buf_r[idx + bw]);
            let avg_g = 0.25 * (buf_g[idx - 1] + buf_g[idx + 1] + buf_g[idx - bw] + buf_g[idx + bw]);
            let avg_b = 0.25 * (buf_b[idx - 1] + buf_b[idx + 1] + buf_b[idx - bw] + buf_b[idx + bw]);
            buf_r[idx] = (buf_r[idx] + omega * (avg_r - buf_r[idx])).clamp(0.0, 255.0);
            buf_g[idx] = (buf_g[idx] + omega * (avg_g - buf_g[idx])).clamp(0.0, 255.0);
            buf_b[idx] = (buf_b[idx] + omega * (avg_b - buf_b[idx])).clamp(0.0, 255.0);
        }
    }

    // Write back masked pixels
    for y in 0..bh {
        for x in 0..bw {
            let idx = y * bw + x;
            if mask[idx] == 1 {
                let p = img.get_pixel_mut((bx0 + x as i32) as u32, (by0 + y as i32) as u32);
                p[0] = buf_r[idx].round().clamp(0.0, 255.0) as u8;
                p[1] = buf_g[idx].round().clamp(0.0, 255.0) as u8;
                p[2] = buf_b[idx].round().clamp(0.0, 255.0) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn test_smart_erase_removes_dot_on_solid_bg() {
        let mut img = RgbaImage::from_pixel(60, 60, Rgba([240, 240, 240, 255]));
        // Draw a red clutter blotch in center
        for y in 26..34 {
            for x in 26..34 {
                img.put_pixel(x, y, Rgba([220, 20, 20, 255]));
            }
        }
        smart_erase_polyline(&mut img, &[(30.0, 30.0)], 9.0);
        let center = img.get_pixel(30, 30);
        assert!(
            center[0] > 230 && center[1] > 230 && center[2] > 230,
            "Expected center to blend into white background, got {:?}",
            center
        );
    }
}

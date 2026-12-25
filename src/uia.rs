use crate::capture::ScreenRect;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Accessibility::{CUIAutomation, IUIAutomation, IUIAutomationElement};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowLongW, IsIconic, IsWindowVisible, GWL_EXSTYLE, WS_EX_TOOLWINDOW,
};

/// Visible top-level window handle + its overlay-relative DWM rect.
#[derive(Debug, Clone, Copy)]
pub struct TopWindowInfo {
    pub hwnd_raw: isize,
    pub rect: ScreenRect,
}

/// Enumerate visible top-level windows in Z-order (front-to-back) with both HWND and bounds.
pub fn enumerate_top_windows(origin_x: i32, origin_y: i32) -> Vec<TopWindowInfo> {
    struct State {
        ox: i32,
        oy: i32,
        out: Vec<TopWindowInfo>,
    }

    unsafe extern "system" fn cb(
        hwnd: HWND,
        lparam: LPARAM,
    ) -> windows::Win32::Foundation::BOOL {
        let st = &mut *(lparam.0 as *mut State);
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return windows::Win32::Foundation::BOOL(1);
        }
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if (ex & WS_EX_TOOLWINDOW.0) != 0 {
            return windows::Win32::Foundation::BOOL(1);
        }
        let mut cloaked: u32 = 0;
        let _ = DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut _,
            std::mem::size_of::<u32>() as u32,
        );
        if cloaked != 0 {
            return windows::Win32::Foundation::BOOL(1);
        }
        let mut rc = RECT::default();
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut rc as *mut RECT as *mut _,
            std::mem::size_of::<RECT>() as u32,
        )
        .is_ok()
        {
            let w = rc.right - rc.left;
            let h = rc.bottom - rc.top;
            if w >= 24 && h >= 24 {
                st.out.push(TopWindowInfo {
                    hwnd_raw: hwnd.0 as isize,
                    rect: ScreenRect {
                        x: rc.left - st.ox,
                        y: rc.top - st.oy,
                        w,
                        h,
                    },
                });
            }
        }
        windows::Win32::Foundation::BOOL(1)
    }

    let mut st = State {
        ox: origin_x,
        oy: origin_y,
        out: Vec::with_capacity(64),
    };
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut st as *mut State as isize));
    }
    st.out
}

/// Spawn a background Windows UI Automation crawler that walks the Control View trees of the top
/// visible windows (buttons, tabs, paragraphs, input boxes, sidebars, panels — matching PixPin!)
/// and populates `target` asynchronously so the capture overlay opens in <20ms with zero lag.
pub fn spawn_uia_element_collector(
    windows_z: Vec<TopWindowInfo>,
    origin_x: i32,
    origin_y: i32,
    desk_bounds: ScreenRect,
    target: Arc<Mutex<Vec<ScreenRect>>>,
    overlay_hwnd_raw: usize,
) {
    std::thread::spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            if let Ok(uia) = CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER) {
                if let Ok(walker) = uia.ControlViewWalker() {
                    let mut collected: Vec<ScreenRect> = Vec::with_capacity(512);
                    // Track occluding rects of higher Z-order windows so we don't snap to hidden controls behind the foreground window!
                    let mut occluders: Vec<ScreenRect> = Vec::new();

                    // Inspect up to top 4 visible windows (covers active app + split screen + taskbar/secondary monitor)
                    for win in windows_z.iter().take(4) {
                        let hwnd = HWND(win.hwnd_raw as _);
                        let win_rect = win.rect.clamped_to(desk_bounds);
                        if win_rect.w < 24 || win_rect.h < 24 {
                            continue;
                        }
                        if let Ok(root) = uia.ElementFromHandle(hwnd) {
                            let mut queue: VecDeque<(IUIAutomationElement, u8)> = VecDeque::new();
                            queue.push_back((root, 0));
                            let mut visited = 0usize;

                            while let Some((elem, depth)) = queue.pop_front() {
                                if visited >= 380 {
                                    break;
                                }
                                visited += 1;

                                if let Ok(rc) = elem.CurrentBoundingRectangle() {
                                    let r = ScreenRect {
                                        x: rc.left - origin_x,
                                        y: rc.top - origin_y,
                                        w: rc.right - rc.left,
                                        h: rc.bottom - rc.top,
                                    }
                                    .clamped_to(win_rect);

                                    if r.w >= 14 && r.h >= 14 {
                                        let cx = r.x + r.w / 2;
                                        let cy = r.y + r.h / 2;
                                        let occluded = occluders.iter().any(|occ| occ.contains(cx, cy));
                                        if !occluded {
                                            collected.push(r);
                                        }
                                    }
                                }

                                if depth < 12 {
                                    if let Ok(mut child) = walker.GetFirstChildElement(&elem) {
                                        let mut sib_count = 0usize;
                                        loop {
                                            if sib_count >= 60 {
                                                break;
                                            }
                                            sib_count += 1;
                                            let next = walker.GetNextSiblingElement(&child);
                                            queue.push_back((child, depth + 1));
                                            match next {
                                                Ok(n) => child = n,
                                                Err(_) => break,
                                            }
                                        }
                                    }
                                }
                            }
                        }

                        occluders.push(win_rect);
                        // Stream partial results immediately after each window so foreground app snaps within ~60ms!
                        publish_sorted_unique(&target, &collected);
                        if overlay_hwnd_raw != 0 {
                            let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                                HWND(overlay_hwnd_raw as _),
                                None,
                                false,
                            );
                        }
                    }
                }
            }
            CoUninitialize();
        }
    });
}

fn publish_sorted_unique(target: &Arc<Mutex<Vec<ScreenRect>>>, rects: &[ScreenRect]) {
    let mut dedup: Vec<ScreenRect> = rects.to_vec();
    // Sort by area ascending so innermost UI control (button / tab / text block) is matched first!
    dedup.sort_by_key(|r| (r.w as i64 * r.h as i64, r.x, r.y));
    dedup.dedup();
    if let Ok(mut guard) = target.lock() {
        *guard = dedup;
    }
}

/// Find all candidate rectangles containing `(px, py)` ordered from smallest UI element up to
/// enclosing panels and top-level window. `depth_offset` lets the user scroll-wheel up/down the hierarchy!
pub fn pick_smart_hover_rect(
    element_rects: &[ScreenRect],
    window_rects: &[ScreenRect],
    px: i32,
    py: i32,
    depth_offset: usize,
) -> Option<ScreenRect> {
    let mut matches: Vec<ScreenRect> = Vec::with_capacity(16);
    for &r in element_rects {
        if r.contains(px, py) {
            // Skip near-duplicate rects (within 3px) so scrolling hierarchy feels crisp
            let dup = matches.iter().any(|m| {
                (m.x - r.x).abs() <= 3
                    && (m.y - r.y).abs() <= 3
                    && (m.w - r.w).abs() <= 6
                    && (m.h - r.h).abs() <= 6
            });
            if !dup {
                matches.push(r);
            }
        }
    }
    // Always append matching top-level window rect as outer fallback
    if let Some(&win) = window_rects.iter().find(|r| r.contains(px, py)) {
        let dup = matches.iter().any(|m| {
            (m.x - win.x).abs() <= 4
                && (m.y - win.y).abs() <= 4
                && (m.w - win.w).abs() <= 8
                && (m.h - win.h).abs() <= 8
        });
        if !dup {
            matches.push(win);
        }
    }
    if matches.is_empty() {
        return None;
    }
    let idx = depth_offset.min(matches.len() - 1);
    Some(matches[idx])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pick_smart_hover_rect_prefers_smallest_and_supports_depth() {
        let btn = ScreenRect { x: 20, y: 20, w: 40, h: 24 };
        let bar = ScreenRect { x: 10, y: 10, w: 200, h: 44 };
        let win = ScreenRect { x: 0, y: 0, w: 800, h: 600 };
        let elems = vec![btn, bar, win];
        assert_eq!(pick_smart_hover_rect(&elems, &[win], 30, 30, 0), Some(btn));
        assert_eq!(pick_smart_hover_rect(&elems, &[win], 30, 30, 1), Some(bar));
        assert_eq!(pick_smart_hover_rect(&elems, &[win], 30, 30, 2), Some(win));
        assert_eq!(pick_smart_hover_rect(&elems, &[win], 30, 30, 99), Some(win));
    }
}

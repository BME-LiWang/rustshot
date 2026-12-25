use crate::capture::{bgra_to_rgba, capture_region_bgra, ScreenRect};
use crate::config::{AppConfig, GifConfig};
use crate::overlay::to_wide;
use image::{Rgba, RgbaImage};
use std::fs::File;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreatePen, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint,
    FillRect, GetStockObject, InvalidateRect, Rectangle, SelectObject, SetBkMode, SetTextColor,
    CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DT_LEFT, DT_SINGLELINE, DT_VCENTER,
    FF_SWISS, FW_SEMIBOLD, NULL_BRUSH, OUT_DEFAULT_PRECIS, PAINTSTRUCT, PS_SOLID, TRANSPARENT,
};
use windows::Win32::Media::MediaFoundation::{
    MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample, MFCreateSinkWriterFromURL,
    MFShutdown, MFStartup, MFVideoFormat_H264, MFVideoFormat_RGB32, MFVideoInterlace_Progressive,
    MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE,
    MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE, MFMediaType_Video, MFSTARTUP_NOSOCKET, MF_VERSION,
};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::Dialogs::{
    GetSaveFileNameW, OFN_EXPLORER, OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST,
    OPENFILENAMEW,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_ESCAPE, VK_F9, VK_LBUTTON, VK_RBUTTON,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetCursorPos,
    GetMessageW, GetSystemMetrics, GetWindowLongPtrW, KillTimer, LoadCursorW, PeekMessageW,
    PostQuitMessage, RegisterClassW, SendMessageW, SetLayeredWindowAttributes, SetTimer,
    SetWindowLongPtrW, SetWindowTextW, ShowWindow, TranslateMessage, CREATESTRUCTW, CS_HREDRAW,
    CS_VREDRAW, GWLP_USERDATA, HMENU, IDC_ARROW, LWA_COLORKEY, MSG, PM_REMOVE, SM_CXVIRTUALSCREEN,
    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SW_SHOW, SW_SHOWNOACTIVATE,
    WM_COMMAND, WM_CREATE, WM_DESTROY, WM_ERASEBKGND, WM_PAINT, WM_SETFONT, WM_TIMER, WNDCLASSW,
    WS_CHILD, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    WS_VISIBLE,
};

const REC_TIMER_ID: usize = 55;

/// Interactive regional screen recorder supporting BOTH native H.264 MP4 (via Windows Media Foundation,
/// zero external ffmpeg required!) and animated GIF89a with a crisp HiDPI floating control HUD!
pub fn run_gif_record(rect: ScreenRect, cfg: &AppConfig) -> Result<String, String> {
    if rect.w < 16 || rect.h < 16 {
        return Err("录屏区域过小".to_string());
    }

    let stop_flag = Arc::new(AtomicBool::new(false));
    let paused_flag = Arc::new(AtomicBool::new(false));
    // 0 = recording, 1 = save MP4, 2 = save GIF, 3 = cancel
    let decision = Arc::new(AtomicU8::new(0));
    let elapsed_ms = Arc::new(AtomicU32::new(0));
    let frame_count = Arc::new(AtomicU32::new(0));

    let border_stop = stop_flag.clone();
    let border_handle = thread::spawn(move || {
        show_recording_border(rect, border_stop);
    });

    let hud_paused = paused_flag.clone();
    let hud_dec = decision.clone();
    let hud_ms = elapsed_ms.clone();
    let hud_cnt = frame_count.clone();
    let hud_handle = thread::spawn(move || {
        run_recording_hud_bar(rect, hud_paused, hud_dec, hud_ms, hud_cnt);
    });

    let fps = cfg.gif.fps.clamp(6, 24);
    let frame_interval = Duration::from_millis(1000 / fps as u64);
    let max_dur_ms = (cfg.gif.max_seconds.max(5) as u64) * 1000;

    let mut frames: Vec<RgbaImage> = Vec::new();
    let mut recorded_ms: u64 = 0;
    let mut click_ripples: Vec<(i32, i32, u8, bool)> = Vec::new();

    while decision.load(Ordering::Relaxed) == 0 && recorded_ms < max_dur_ms {
        let tick = Instant::now();

        unsafe {
            if (GetAsyncKeyState(VK_F9.0 as i32) as u16 & 0x8000) != 0 {
                decision.store(1, Ordering::Relaxed);
                break;
            }
            if (GetAsyncKeyState(VK_ESCAPE.0 as i32) as u16 & 0x8000) != 0 {
                decision.store(3, Ordering::Relaxed);
                break;
            }
        }

        if !paused_flag.load(Ordering::Relaxed) {
            if let Ok(cap) = capture_region_bgra(rect.x, rect.y, rect.w, rect.h) {
                let mut img = bgra_to_rgba(&cap.bgra, cap.width, cap.height);

                if cfg.gif.show_mouse_clicks {
                    let mut pt = POINT::default();
                    unsafe {
                        let _ = GetCursorPos(&mut pt);
                        let lx = pt.x - rect.x;
                        let ly = pt.y - rect.y;
                        let ldown = (GetAsyncKeyState(VK_LBUTTON.0 as i32) as u16 & 0x8000) != 0;
                        let rdown = (GetAsyncKeyState(VK_RBUTTON.0 as i32) as u16 & 0x8000) != 0;
                        if lx >= 0 && ly >= 0 && lx < rect.w && ly < rect.h {
                            if ldown {
                                click_ripples.push((lx, ly, 4, false));
                            } else if rdown {
                                click_ripples.push((lx, ly, 4, true));
                            }
                        }
                    }
                    for &(rx, ry, ttl, is_right) in &click_ripples {
                        let radius = 8 + (5 - ttl as i32) * 5;
                        let col = if is_right {
                            Rgba([56, 189, 248, 255])
                        } else {
                            Rgba([249, 115, 22, 255])
                        };
                        draw_circle_outline(&mut img, rx, ry, radius, col);
                        draw_circle_outline(&mut img, rx, ry, radius - 1, col);
                    }
                    click_ripples.retain_mut(|r| {
                        if r.2 > 1 {
                            r.2 -= 1;
                            true
                        } else {
                            false
                        }
                    });
                }

                frames.push(img);
                recorded_ms += frame_interval.as_millis() as u64;
                elapsed_ms.store(recorded_ms as u32, Ordering::Relaxed);
                frame_count.store(frames.len() as u32, Ordering::Relaxed);
            }
        }

        let elapsed = tick.elapsed();
        if elapsed < frame_interval {
            thread::sleep(frame_interval - elapsed);
        }
    }

    // If max duration reached while still recording, default to saving MP4
    if decision.load(Ordering::Relaxed) == 0 {
        decision.store(1, Ordering::Relaxed);
    }

    stop_flag.store(true, Ordering::Relaxed);
    let _ = border_handle.join();
    let _ = hud_handle.join();

    let choice = decision.load(Ordering::Relaxed);
    if choice == 3 {
        return Err("已取消录屏".to_string());
    }
    if frames.is_empty() {
        return Err("未录制到画面帧".to_string());
    }

    let _ = std::fs::create_dir_all(&cfg.save_dir);
    let ts = chrono::Local::now().format("%Y%m%d_%H%M%S");
    let want_mp4 = choice == 1;
    let default_name = if want_mp4 {
        format!("RustShot_{}.mp4", ts)
    } else {
        format!("RustShot_{}.gif", ts)
    };

    let Some(chosen) = save_video_dialog(&cfg.save_dir, &default_name, want_mp4) else {
        return Err("已取消保存录屏".to_string());
    };
    let out_path = std::path::PathBuf::from(&chosen);
    let ext = out_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or(if want_mp4 { "mp4" } else { "gif" })
        .to_ascii_lowercase();

    if ext == "mp4" {
        match encode_rgba_frames_to_mp4(&frames, &out_path, fps as u32) {
            Ok(()) => Ok(chosen),
            Err(mp4_err) => {
                // Clean fallback to GIF if Media Foundation H.264 is unavailable on stripped Windows N editions
                let gif_path = out_path.with_extension("gif");
                encode_rgba_frames_to_gif(&frames, &gif_path, &cfg.gif)
                    .map_err(|ge| format!("MP4 编码失败 ({mp4_err}) 且 GIF 回退失败 ({ge})"))?;
                Ok(gif_path.to_string_lossy().into_owned())
            }
        }
    } else {
        encode_rgba_frames_to_gif(&frames, &out_path, &cfg.gif)?;
        Ok(chosen)
    }
}

fn save_video_dialog(init_dir: &str, default_name: &str, prefer_mp4: bool) -> Option<String> {
    let mut file_buf = vec![0u16; 1024];
    let name_u16: Vec<u16> = default_name.encode_utf16().collect();
    file_buf[..name_u16.len()].copy_from_slice(&name_u16);

    let filter_u16: Vec<u16> = if prefer_mp4 {
        "MP4 高清视频 (*.mp4)\0*.mp4\0GIF 动图 (*.gif)\0*.gif\0所有文件 (*.*)\0*.*\0\0"
            .encode_utf16()
            .collect()
    } else {
        "GIF 动图 (*.gif)\0*.gif\0MP4 高清视频 (*.mp4)\0*.mp4\0所有文件 (*.*)\0*.*\0\0"
            .encode_utf16()
            .collect()
    };
    let init_dir_u16 = to_wide(init_dir);
    let title_u16 = to_wide("保存录屏 — RustShot");
    let def_ext_u16 = to_wide(if prefer_mp4 { "mp4" } else { "gif" });

    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        lpstrFilter: PCWSTR(filter_u16.as_ptr()),
        nFilterIndex: 1,
        lpstrFile: PWSTR(file_buf.as_mut_ptr()),
        nMaxFile: file_buf.len() as u32,
        lpstrInitialDir: PCWSTR(init_dir_u16.as_ptr()),
        lpstrTitle: PCWSTR(title_u16.as_ptr()),
        Flags: OFN_EXPLORER | OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        lpstrDefExt: PCWSTR(def_ext_u16.as_ptr()),
        ..Default::default()
    };
    if unsafe { GetSaveFileNameW(&mut ofn).as_bool() } {
        let end = file_buf.iter().position(|&c| c == 0).unwrap_or(file_buf.len());
        let s = String::from_utf16_lossy(&file_buf[..end]);
        if s.trim().is_empty() { None } else { Some(s) }
    } else {
        None
    }
}

/// Encode RGBA frames directly to a compact H.264 `.mp4` using native Windows Media Foundation (`IMFSinkWriter`).
/// Zero external `ffmpeg.exe` dependency; pads odd width/height by 1px for H.264 macroblock compliance.
pub fn encode_rgba_frames_to_mp4(
    frames: &[RgbaImage],
    out_path: &Path,
    fps: u32,
) -> Result<(), String> {
    if frames.is_empty() {
        return Err("空帧列表".to_string());
    }
    let src_w = frames[0].width();
    let src_h = frames[0].height();
    // H.264 requires even width & height (>= 16)
    let w = ((src_w + 1) & !1).max(16);
    let h = ((src_h + 1) & !1).max(16);
    let fps = fps.clamp(4, 60);

    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET).map_err(|e| format!("MFStartup: {e}"))?;

        let res = (|| -> Result<(), String> {
            let path_w = to_wide(&out_path.to_string_lossy());
            let writer = MFCreateSinkWriterFromURL(PCWSTR(path_w.as_ptr()), None, None)
                .map_err(|e| format!("MFCreateSinkWriterFromURL: {e}"))?;

            // Output media type: H.264
            let out_type = MFCreateMediaType().map_err(|e| format!("MFCreateMediaType out: {e}"))?;
            out_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).map_err(|e| e.to_string())?;
            out_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264).map_err(|e| e.to_string())?;
            let bitrate = ((w as u64 * h as u64 * fps as u64) / 4).clamp(1_200_000, 8_000_000) as u32;
            out_type.SetUINT32(&MF_MT_AVG_BITRATE, bitrate).map_err(|e| e.to_string())?;
            out_type.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32).map_err(|e| e.to_string())?;
            out_type.SetUINT64(&MF_MT_FRAME_SIZE, ((w as u64) << 32) | (h as u64)).map_err(|e| e.to_string())?;
            out_type.SetUINT64(&MF_MT_FRAME_RATE, ((fps as u64) << 32) | 1u64).map_err(|e| e.to_string())?;
            out_type.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1u64 << 32) | 1u64).map_err(|e| e.to_string())?;

            let stream_idx = writer.AddStream(&out_type).map_err(|e| format!("AddStream H264: {e}"))?;

            // Input media type: RGB32 (bottom-up BGRA32)
            let in_type = MFCreateMediaType().map_err(|e| format!("MFCreateMediaType in: {e}"))?;
            in_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).map_err(|e| e.to_string())?;
            in_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32).map_err(|e| e.to_string())?;
            in_type.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32).map_err(|e| e.to_string())?;
            in_type.SetUINT64(&MF_MT_FRAME_SIZE, ((w as u64) << 32) | (h as u64)).map_err(|e| e.to_string())?;
            in_type.SetUINT64(&MF_MT_FRAME_RATE, ((fps as u64) << 32) | 1u64).map_err(|e| e.to_string())?;
            in_type.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1u64 << 32) | 1u64).map_err(|e| e.to_string())?;

            writer
                .SetInputMediaType(stream_idx, &in_type, None)
                .map_err(|e| format!("SetInputMediaType RGB32: {e}"))?;
            writer.BeginWriting().map_err(|e| format!("BeginWriting: {e}"))?;

            let frame_dur_hns: i64 = (10_000_000 / fps as i64).max(1);
            let buf_bytes = (w * h * 4) as usize;
            let mut bgra_bottom_up = vec![0u8; buf_bytes];

            for (idx, img) in frames.iter().enumerate() {
                bgra_bottom_up.fill(0);
                let raw = img.as_raw();
                let copy_w = img.width().min(w) as usize;
                let copy_h = img.height().min(h) as usize;
                for sy in 0..copy_h {
                    // MFVideoFormat_RGB32 expects bottom-up row order!
                    let dy = (h as usize - 1) - sy;
                    let srow = sy * img.width() as usize * 4;
                    let drow = dy * w as usize * 4;
                    for sx in 0..copy_w {
                        let si = srow + sx * 4;
                        let di = drow + sx * 4;
                        bgra_bottom_up[di] = raw[si + 2];
                        bgra_bottom_up[di + 1] = raw[si + 1];
                        bgra_bottom_up[di + 2] = raw[si];
                        bgra_bottom_up[di + 3] = 255;
                    }
                }

                let media_buf = MFCreateMemoryBuffer(buf_bytes as u32)
                    .map_err(|e| format!("MFCreateMemoryBuffer: {e}"))?;
                let mut ptr: *mut u8 = std::ptr::null_mut();
                media_buf
                    .Lock(&mut ptr, None, None)
                    .map_err(|e| format!("Buffer Lock: {e}"))?;
                std::ptr::copy_nonoverlapping(bgra_bottom_up.as_ptr(), ptr, buf_bytes);
                let _ = media_buf.Unlock();
                media_buf
                    .SetCurrentLength(buf_bytes as u32)
                    .map_err(|e| e.to_string())?;

                let sample = MFCreateSample().map_err(|e| format!("MFCreateSample: {e}"))?;
                sample.AddBuffer(&media_buf).map_err(|e| e.to_string())?;
                sample
                    .SetSampleTime(idx as i64 * frame_dur_hns)
                    .map_err(|e| e.to_string())?;
                sample.SetSampleDuration(frame_dur_hns).map_err(|e| e.to_string())?;

                writer
                    .WriteSample(stream_idx, &sample)
                    .map_err(|e| format!("WriteSample: {e}"))?;
            }

            writer.Finalize().map_err(|e| format!("Finalize MP4: {e}"))?;
            Ok(())
        })();

        let _ = MFShutdown();
        CoUninitialize();
        res
    }
}

pub fn encode_rgba_frames_to_gif(
    frames: &[RgbaImage],
    out_path: &Path,
    cfg: &GifConfig,
) -> Result<(), String> {
    let w = frames[0].width() as u16;
    let h = frames[0].height() as u16;
    let mut file = File::create(out_path).map_err(|e| e.to_string())?;
    let mut encoder = gif::Encoder::new(&mut file, w, h, &[]).map_err(|e| e.to_string())?;
    encoder
        .set_repeat(gif::Repeat::Infinite)
        .map_err(|e| e.to_string())?;

    let delay_cs = (100u16 / cfg.fps.clamp(4, 24)).max(4);
    for img in frames {
        let mut raw = img.as_raw().clone();
        let mut frame = gif::Frame::from_rgba_speed(w, h, &mut raw, 10);
        frame.delay = delay_cs;
        encoder.write_frame(&frame).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Crisp HiDPI Floating Recording Control Bar (`暂停/继续` | `存为 MP4` | `存为 GIF` | `取消`).
fn run_recording_hud_bar(
    rect: ScreenRect,
    paused: Arc<AtomicBool>,
    decision: Arc<AtomicU8>,
    elapsed_ms: Arc<AtomicU32>,
    frame_count: Arc<AtomicU32>,
) {
    struct HudState {
        paused: Arc<AtomicBool>,
        decision: Arc<AtomicU8>,
        elapsed_ms: Arc<AtomicU32>,
        frame_count: Arc<AtomicU32>,
        btn_pause: HWND,
        scale: f32,
    }

    let raw = Box::into_raw(Box::new(HudState {
        paused,
        decision: decision.clone(),
        elapsed_ms,
        frame_count,
        btn_pause: HWND::default(),
        scale: 1.0,
    }));

    unsafe extern "system" fn hud_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_CREATE {
            let cs = &*(lparam.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
            SetTimer(hwnd, REC_TIMER_ID, 150, None);
            return LRESULT(0);
        }
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut HudState;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let hs = &mut *ptr;

        match msg {
            WM_ERASEBKGND => LRESULT(1),
            WM_TIMER => {
                if hs.decision.load(Ordering::Relaxed) != 0 {
                    let _ = DestroyWindow(hwnd);
                } else {
                    let _ = InvalidateRect(hwnd, None, false);
                }
                LRESULT(0)
            }
            WM_COMMAND => {
                let id = (wparam.0 & 0xFFFF) as u16;
                match id {
                    1 => {
                        let next = !hs.paused.load(Ordering::Relaxed);
                        hs.paused.store(next, Ordering::Relaxed);
                        let lbl = to_wide(if next { "继续" } else { "暂停" });
                        let _ = SetWindowTextW(hs.btn_pause, PCWSTR(lbl.as_ptr()));
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    2 => {
                        hs.decision.store(1, Ordering::Relaxed);
                        let _ = DestroyWindow(hwnd);
                    }
                    3 => {
                        hs.decision.store(2, Ordering::Relaxed);
                        let _ = DestroyWindow(hwnd);
                    }
                    4 => {
                        hs.decision.store(3, Ordering::Relaxed);
                        let _ = DestroyWindow(hwnd);
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                let cw = rc.right;
                let ch = rc.bottom;
                let s = hs.scale.max(1.0);

                let bg = CreateSolidBrush(COLORREF(0x00241C18));
                let _ = FillRect(hdc, &rc, bg);
                let _ = DeleteObject(bg);

                let ms = hs.elapsed_ms.load(Ordering::Relaxed);
                let secs = ms / 1000;
                let cnt = hs.frame_count.load(Ordering::Relaxed);
                let is_p = hs.paused.load(Ordering::Relaxed);
                let label = if is_p {
                    format!("❚❚ 已暂停  {:02}:{:02} · {}帧", secs / 60, secs % 60, cnt)
                } else {
                    format!("● REC  {:02}:{:02} · {}帧", secs / 60, secs % 60, cnt)
                };

                let face = to_wide("Microsoft YaHei UI");
                let hf = CreateFontW(
                    -(13.5 * s).round() as i32,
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
                    CLEARTYPE_QUALITY.0 as u32,
                    FF_SWISS.0 as u32,
                    PCWSTR(face.as_ptr()),
                );
                let of = SelectObject(hdc, hf);
                SetBkMode(hdc, TRANSPARENT);
                SetTextColor(hdc, if is_p { COLORREF(0x000B9EF5) } else { COLORREF(0x004444EF) });
                let mut tr = RECT { left: (12.0 * s).round() as i32, top: 0, right: (190.0 * s).round() as i32, bottom: ch };
                let mut wide: Vec<u16> = label.encode_utf16().collect();
                DrawTextW(hdc, &mut wide, &mut tr, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
                SelectObject(hdc, of);
                let _ = DeleteObject(hf);

                let pen = CreatePen(PS_SOLID, 1, COLORREF(0x001673F9));
                let op = SelectObject(hdc, pen);
                let ob = SelectObject(hdc, GetStockObject(NULL_BRUSH));
                let _ = Rectangle(hdc, 0, 0, cw, ch);
                SelectObject(hdc, ob);
                SelectObject(hdc, op);
                let _ = DeleteObject(pen);

                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_DESTROY => {
                let _ = KillTimer(hwnd, REC_TIMER_ID);
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    unsafe {
        let cls = to_wide("RustShotRecHudBar");
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(hud_proc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: PCWSTR(cls.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1024);
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(700);
        let est_s: f32 = if vw >= 2400 { 1.5 } else { 1.0 };
        let bw = (486.0 * est_s).round() as i32;
        let bh = (44.0 * est_s).round() as i32;
        let bx = rect.x.clamp(vx + 8, (vx + vw - bw - 8).max(vx + 8));
        let by = if rect.bottom() + 10 + bh < vy + vh - 36 {
            rect.bottom() + 10
        } else {
            (rect.y - bh - 10).max(vy + 8)
        };

        if let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            PCWSTR(cls.as_ptr()),
            PCWSTR(to_wide("RustShot 录屏控制条").as_ptr()),
            WS_POPUP | WS_VISIBLE,
            bx,
            by,
            bw,
            bh,
            None,
            None,
            hinst,
            Some(raw as *const _),
        ) {
            let dpi = GetDpiForWindow(hwnd);
            let s = if dpi >= 96 { dpi as f32 / 96.0 } else { 1.0 };
            (*raw).scale = s;

            let face = to_wide("Microsoft YaHei UI");
            let font = CreateFontW(
                -(12.5 * s).round() as i32,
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
                CLEARTYPE_QUALITY.0 as u32,
                FF_SWISS.0 as u32,
                PCWSTR(face.as_ptr()),
            );

            let make_b = |id: usize, txt: &str, x_dp: f32, w_dp: f32| -> HWND {
                if let Ok(b) = CreateWindowExW(
                    Default::default(),
                    PCWSTR(to_wide("BUTTON").as_ptr()),
                    PCWSTR(to_wide(txt).as_ptr()),
                    WS_CHILD | WS_VISIBLE,
                    (x_dp * s).round() as i32,
                    (7.0 * s).round() as i32,
                    (w_dp * s).round() as i32,
                    (30.0 * s).round() as i32,
                    hwnd,
                    HMENU(id as _),
                    hinst,
                    None,
                ) {
                    SendMessageW(b, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));
                    b
                } else {
                    HWND::default()
                }
            };

            (*raw).btn_pause = make_b(1, "暂停", 192.0, 56.0);
            let _ = make_b(2, "存为 MP4", 254.0, 78.0);
            let _ = make_b(3, "存为 GIF", 338.0, 74.0);
            let _ = make_b(4, "取消", 418.0, 58.0);

            let _ = ShowWindow(hwnd, SW_SHOW);
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let _ = DeleteObject(font);
        }
        let _ = Box::from_raw(raw);
    }
}

fn draw_circle_outline(img: &mut RgbaImage, cx: i32, cy: i32, r: i32, color: Rgba<u8>) {
    if r <= 0 {
        return;
    }
    let w = img.width() as i32;
    let h = img.height() as i32;
    let mut x = r;
    let mut y = 0;
    let mut err = 1 - r;
    let mut plot = |px: i32, py: i32| {
        if px >= 0 && py >= 0 && px < w && py < h {
            img.put_pixel(px as u32, py as u32, color);
        }
    };
    while x >= y {
        plot(cx + x, cy + y);
        plot(cx + y, cy + x);
        plot(cx - y, cy + x);
        plot(cx - x, cy + y);
        plot(cx - x, cy - y);
        plot(cx - y, cy - x);
        plot(cx + y, cy - x);
        plot(cx + x, cy - y);
        y += 1;
        if err < 0 {
            err += 2 * y + 1;
        } else {
            x -= 1;
            err += 2 * (y - x) + 1;
        }
    }
}

fn show_recording_border(rect: ScreenRect, stop: Arc<AtomicBool>) {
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

            let pen = CreatePen(PS_SOLID, 3, COLORREF(0x003333EF));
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
        let cls = to_wide("RustShotRecBorderFrame");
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
            PCWSTR(to_wide("REC").as_ptr()),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn test_temp_path(filename: &str) -> std::path::PathBuf {
        let d_temp = std::path::PathBuf::from(r"D:\Temp");
        if d_temp.exists() {
            d_temp.join(filename)
        } else {
            std::env::temp_dir().join(filename)
        }
    }

    #[test]
    fn test_gif_encoding_produces_valid_gif() {
        let f1 = RgbaImage::from_pixel(32, 32, Rgba([255, 0, 0, 255]));
        let f2 = RgbaImage::from_pixel(32, 32, Rgba([0, 128, 255, 255]));
        let out = test_temp_path("rustshot_test.gif");
        let cfg = GifConfig {
            fps: 10,
            max_seconds: 5,
            show_mouse_clicks: true,
            show_keystrokes: false,
        };
        encode_rgba_frames_to_gif(&[f1, f2], &out, &cfg).unwrap();
        let bytes = std::fs::read(&out).unwrap();
        assert!(bytes.starts_with(b"GIF89a"));
        let _ = std::fs::remove_file(&out);
    }

    #[test]
    fn test_mp4_encoding_via_media_foundation() {
        let f1 = RgbaImage::from_pixel(64, 48, Rgba([249, 115, 22, 255]));
        let f2 = RgbaImage::from_pixel(64, 48, Rgba([6, 182, 212, 255]));
        let out = test_temp_path("rustshot_test.mp4");
        match encode_rgba_frames_to_mp4(&[f1, f2], &out, 12) {
            Ok(()) => {
                let meta = std::fs::metadata(&out).unwrap();
                assert!(meta.len() > 500, "Expected non-trivial MP4 file, got {} bytes", meta.len());
                let _ = std::fs::remove_file(&out);
            }
            Err(e) if std::env::var("CI").is_ok() => {
                println!("Skipping Media Foundation H.264 assertion on headless CI runner: {e}");
            }
            Err(e) => panic!("Windows MF MP4 encoding failed: {e}"),
        }
    }
}

use super::*;

/// Composite a sleek 4-step interactive onboarding modal directly over the dimmed live Studio frame.
pub(super) unsafe fn render_onboarding_modal_onto_bgra(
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

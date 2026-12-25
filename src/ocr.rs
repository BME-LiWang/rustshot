use crate::clipboard;
use crate::config::AppConfig;
use crate::tray;
use image::RgbaImage;
use windows::core::HSTRING;
use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;

#[derive(Debug, Clone)]
pub struct OcrWordBox {
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub line_idx: usize,
}

/// Extract word-level bounding rectangles using Windows native offline OCR
/// (powers direct drag-to-select text copy right on pinned screenshots!).
pub fn recognize_words_offline(
    img: &RgbaImage,
    preferred_lang: &str,
) -> Result<Vec<OcrWordBox>, String> {
    let w = img.width();
    let h = img.height();
    if w == 0 || h == 0 {
        return Err("图片尺寸为空".to_string());
    }

    let mut bgra = Vec::with_capacity((w * h * 4) as usize);
    for px in img.as_raw().chunks_exact(4) {
        bgra.push(px[2]);
        bgra.push(px[1]);
        bgra.push(px[0]);
        bgra.push(px[3]);
    }

    let writer = DataWriter::new().map_err(|e| format!("DataWriter failed: {e}"))?;
    writer
        .WriteBytes(&bgra)
        .map_err(|e| format!("WriteBytes failed: {e}"))?;
    let ibuf = writer
        .DetachBuffer()
        .map_err(|e| format!("DetachBuffer failed: {e}"))?;

    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
        &ibuf,
        BitmapPixelFormat::Bgra8,
        w as i32,
        h as i32,
    )
    .map_err(|e| format!("CreateCopyFromBuffer failed: {e}"))?;

    let engine = Language::CreateLanguage(&HSTRING::from(preferred_lang))
        .ok()
        .and_then(|lang| {
            if OcrEngine::IsLanguageSupported(&lang).unwrap_or(false) {
                OcrEngine::TryCreateFromLanguage(&lang).ok()
            } else {
                None
            }
        })
        .or_else(|| OcrEngine::TryCreateFromUserProfileLanguages().ok())
        .or_else(|| {
            OcrEngine::AvailableRecognizerLanguages()
                .ok()
                .and_then(|langs| langs.GetAt(0).ok())
                .and_then(|lang| OcrEngine::TryCreateFromLanguage(&lang).ok())
        })
        .ok_or_else(|| "未找到 Windows 系统 OCR 语言包".to_string())?;

    let async_op = engine
        .RecognizeAsync(&bitmap)
        .map_err(|e| format!("RecognizeAsync failed: {e}"))?;
    let result = async_op
        .get()
        .map_err(|e| format!("OCR 识别执行失败: {e}"))?;

    let lines = result.Lines().map_err(|e| e.to_string())?;
    let line_count = lines.Size().unwrap_or(0);
    let mut words_out = Vec::new();
    for li in 0..line_count {
        let Ok(line) = lines.GetAt(li) else { continue };
        let Ok(words) = line.Words() else { continue };
        let wc = words.Size().unwrap_or(0);
        for wi in 0..wc {
            let Ok(word) = words.GetAt(wi) else { continue };
            let text = word.Text().map(|t| t.to_string()).unwrap_or_default();
            if text.is_empty() {
                continue;
            }
            if let Ok(rect) = word.BoundingRect() {
                words_out.push(OcrWordBox {
                    text,
                    x: rect.X,
                    y: rect.Y,
                    w: rect.Width,
                    h: rect.Height,
                    line_idx: li as usize,
                });
            }
        }
    }
    Ok(words_out)
}

/// Join selected OCR words cleanly (inserting spaces between ASCII words, joining CJK directly, and newlines across lines).
pub fn join_selected_ocr_words(words: &[&OcrWordBox]) -> String {
    let mut out = String::new();
    let mut prev_line: Option<usize> = None;
    let mut prev_ascii = false;
    for w in words {
        let cur_ascii = w.text.chars().next().map(|c| c.is_ascii_alphanumeric()).unwrap_or(false);
        if let Some(pl) = prev_line {
            if pl != w.line_idx {
                out.push_str("\r\n");
            } else if prev_ascii && cur_ascii {
                out.push(' ');
            }
        }
        out.push_str(&w.text);
        prev_line = Some(w.line_idx);
        prev_ascii = w.text.chars().last().map(|c| c.is_ascii_alphanumeric()).unwrap_or(false);
    }
    out
}

/// Perform 100% offline OCR using Windows 10/11 built-in WinRT `Windows.Media.Ocr` engine.
/// Zero external models needed; automatically uses `zh-Hans-CN` or system user profile languages.
pub fn recognize_text_offline(img: &RgbaImage, preferred_lang: &str) -> Result<String, String> {
    let w = img.width();
    let h = img.height();
    if w == 0 || h == 0 {
        return Err("图片尺寸为空".to_string());
    }

    // WinRT SoftwareBitmap expects BGRA8 buffer
    let mut bgra = Vec::with_capacity((w * h * 4) as usize);
    for px in img.as_raw().chunks_exact(4) {
        bgra.push(px[2]);
        bgra.push(px[1]);
        bgra.push(px[0]);
        bgra.push(px[3]);
    }

    let writer = DataWriter::new().map_err(|e| format!("DataWriter failed: {e}"))?;
    writer
        .WriteBytes(&bgra)
        .map_err(|e| format!("WriteBytes failed: {e}"))?;
    let ibuf = writer
        .DetachBuffer()
        .map_err(|e| format!("DetachBuffer failed: {e}"))?;

    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
        &ibuf,
        BitmapPixelFormat::Bgra8,
        w as i32,
        h as i32,
    )
    .map_err(|e| format!("CreateCopyFromBuffer failed: {e}"))?;

    // Try preferred language (e.g. zh-Hans-CN), then user profile languages, then first available recognizer
    let engine = Language::CreateLanguage(&HSTRING::from(preferred_lang))
        .ok()
        .and_then(|lang| {
            if OcrEngine::IsLanguageSupported(&lang).unwrap_or(false) {
                OcrEngine::TryCreateFromLanguage(&lang).ok()
            } else {
                None
            }
        })
        .or_else(|| OcrEngine::TryCreateFromUserProfileLanguages().ok())
        .or_else(|| {
            OcrEngine::AvailableRecognizerLanguages()
                .ok()
                .and_then(|langs| langs.GetAt(0).ok())
                .and_then(|lang| OcrEngine::TryCreateFromLanguage(&lang).ok())
        })
        .ok_or_else(|| {
            "未找到 Windows 系统 OCR 语言包，请在 Windows 设置 -> 时间和语言 -> 语言 中确认已安装中文或英文语言包。".to_string()
        })?;

    let async_op = engine
        .RecognizeAsync(&bitmap)
        .map_err(|e| format!("RecognizeAsync failed: {e}"))?;
    let result = async_op
        .get()
        .map_err(|e| format!("OCR 识别执行失败: {e}"))?;

    let lines = result.Lines().map_err(|e| e.to_string())?;
    let count = lines.Size().unwrap_or(0);
    let mut out_lines = Vec::with_capacity(count as usize);
    for i in 0..count {
        if let Ok(line) = lines.GetAt(i) {
            if let Ok(t) = line.Text() {
                let s = t.to_string();
                if !s.trim().is_empty() {
                    out_lines.push(s);
                }
            }
        }
    }
    if out_lines.is_empty() {
        let fallback = result.Text().map(|t| t.to_string()).unwrap_or_default();
        Ok(fallback)
    } else {
        Ok(out_lines.join("\r\n"))
    }
}

pub fn run_ocr_and_show(img: RgbaImage, cfg: &AppConfig) {
    match recognize_text_offline(&img, &cfg.ocr_language) {
        Ok(text) => {
            if text.trim().is_empty() {
                tray::show_text_popup("离线 OCR 结果", "未在选区内识别到文字。");
            } else {
                if cfg.auto_copy_after_ocr {
                    let _ = clipboard::copy_text_to_clipboard(&text);
                }
                let title = if cfg.auto_copy_after_ocr {
                    "离线 OCR 识别结果（已自动复制到剪贴板）"
                } else {
                    "离线 OCR 识别结果"
                };
                tray::show_text_popup(title, &text);
            }
        }
        Err(err) => {
            tray::show_text_popup("离线 OCR 失败", &err);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::annotate::render_gdi_text;
    use image::Rgba;

    #[test]
    fn test_windows_native_offline_ocr_end_to_end() {
        let mut img = RgbaImage::from_pixel(360, 100, Rgba([255, 255, 255, 255]));
        render_gdi_text(&mut img, 24.0, 26.0, "RustShot 2026 OCR", [15, 15, 15, 255], 34.0);
        match recognize_text_offline(&img, "zh-Hans-CN") {
            Ok(text) => {
                println!("Offline Windows OCR recognized: {:?}", text);
                assert!(
                    text.contains("2026") || text.to_ascii_lowercase().contains("rust"),
                    "Unexpected OCR result: {text}"
                );
            }
            Err(e) if std::env::var("CI").is_ok() => {
                println!("Skipping OS OCR assertion on headless CI runner: {e}");
            }
            Err(e) => panic!("Windows OCR failed: {e}"),
        }
    }
}

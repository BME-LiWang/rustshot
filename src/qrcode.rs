use crate::clipboard;
use crate::tray;
use image::{DynamicImage, RgbaImage};

/// Decode all QR codes found in an RGBA image purely offline via `rqrr`.
pub fn decode_qr_codes(img: &RgbaImage) -> Vec<String> {
    let gray = DynamicImage::ImageRgba8(img.clone()).to_luma8();
    let mut prepared = rqrr::PreparedImage::prepare(gray);
    let grids = prepared.detect_grids();
    let mut results = Vec::new();
    for grid in grids {
        if let Ok((_meta, content)) = grid.decode() {
            if !content.is_empty() {
                results.push(content);
            }
        }
    }
    results
}

pub fn run_qr_and_show(img: &RgbaImage) {
    let codes = decode_qr_codes(img);
    if codes.is_empty() {
        tray::show_text_popup("二维码识别", "未在选区内检测到有效二维码。");
    } else {
        let joined = codes.join("\r\n---\r\n");
        let _ = clipboard::copy_text_to_clipboard(&joined);
        tray::show_text_popup("二维码识别结果（已自动复制到剪贴板）", &joined);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn test_decode_blank_returns_empty() {
        let img = RgbaImage::from_pixel(64, 64, Rgba([255, 255, 255, 255]));
        assert!(decode_qr_codes(&img).is_empty());
    }
}

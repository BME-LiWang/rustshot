use crate::capture::ScreenRect;
use crate::clipboard;
use crate::config::AppConfig;
use crate::ocr;
use crate::overlay::to_wide;
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use image::{DynamicImage, RgbaImage};
use serde_json::json;
use std::io::{BufRead, BufReader, Cursor};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{BOOL, COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint, FillRect,
    InvalidateRect, SelectObject, SetBkColor, SetBkMode, SetTextColor, ANTIALIASED_QUALITY,
    CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT,
    DT_SINGLELINE, DT_VCENTER, FF_SWISS, FW_NORMAL, FW_SEMIBOLD, HBRUSH, HDC, HFONT,
    OUT_DEFAULT_PRECIS, PAINTSTRUCT, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW,
    GetSystemMetrics, GetWindowLongPtrW, KillTimer, LoadCursorW, MoveWindow, PostMessageW,
    PostQuitMessage, RegisterClassW, SendMessageW, SetForegroundWindow, SetTimer,
    SetWindowLongPtrW, SetWindowTextW, ShowWindow, TranslateMessage, CREATESTRUCTW, CS_HREDRAW,
    CS_VREDRAW, ES_AUTOVSCROLL, ES_MULTILINE, ES_READONLY, GWLP_USERDATA, HMENU, ICON_BIG,
    ICON_SMALL, IDC_ARROW, MSG, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
    SM_YVIRTUALSCREEN, SW_HIDE, SW_SHOW, WINDOW_STYLE, WM_COMMAND, WM_CREATE, WM_CTLCOLORSTATIC, WM_DESTROY,
    WM_KEYDOWN, WM_PAINT, WM_SETFONT, WM_SETICON, WM_SIZE, WM_TIMER, WM_USER, WNDCLASSW,
    WS_BORDER, WS_CAPTION, WS_CHILD, WS_EX_TOPMOST, WS_OVERLAPPEDWINDOW, WS_SYSMENU, WS_TABSTOP,
    WS_VISIBLE, WS_VSCROLL,
};

const WM_AI_UPDATE: u32 = WM_USER + 240;
const TIMER_ANIM: usize = 91;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiTask {
    Translate,
    FormulaLatex,
    TableCsv,
}

impl AiTask {
    pub fn title(&self) -> &'static str {
        match self {
            AiTask::Translate => "AI 截图翻译",
            AiTask::FormulaLatex => "AI 数学公式 → LaTeX",
            AiTask::TableCsv => "AI 表格 → Markdown & CSV",
        }
    }

    pub fn prompt(&self, target_lang: &str) -> String {
        let lower = target_lang.trim().to_ascii_lowercase();
        match self {
            AiTask::Translate => {
                if lower.contains("english") || lower.contains("英") {
                    "Extract all text from this screenshot and translate it accurately and naturally into English. Preserve the original paragraph structure and use standard English punctuation. Output only the translation without extra commentary.".to_string()
                } else if lower.contains("日本") || lower.contains("日") || lower.contains("japanese") {
                    "このスクリーンショット内のすべてのテキストを抽出し、自然で正確な日本語に翻訳してください。元の段落構成を保ち、余計な前置きや解説は出力せず翻訳結果のみを出力してください。".to_string()
                } else {
                    format!(
                        "请提取这张截图中的所有文字，并将其准确、自然地翻译为{}。按原文段落排版输出，使用规范中文双引号“”，不要添加多余客套话。",
                        target_lang
                    )
                }
            }
            AiTask::FormulaLatex => {
                "请精准识别图片中的数学/化学公式，严格遵守以下排版与输出规则：\n1. 仅输出纯 LaTeX 公式主体，严禁包含任何外层定界符（不要加 $$...$$、$...$、\\[...\\]、\\(...\\)）或 Markdown 代码块标记（```latex）。\n2. 严格还原字形正斜体：图中若微分算子 d、自然常数 e、虚数单位 i、单位、化学元素或下标呈正体（非斜体），请使用 \\mathrm{d}、\\mathrm{e}、\\mathrm{i} 等标准命令；粗体/黑板粗体/花体分别用 \\mathbf、\\mathbb、\\mathcal 准确还原。\n3. 若包含多行公式，请使用 aligned / cases 等标准环境或逐行纯公式输出，不要输出任何额外解释或前缀。".to_string()
            }
            AiTask::TableCsv => {
                "请精准识别图片中的表格数据，先输出一份标准 Markdown 表格，再空两行输出一份可直接粘贴进 Excel 的 CSV（逗号分隔）文本。务必保持所有数字、单位和表头准确无误。".to_string()
            }
        }
    }
}

fn is_local_endpoint(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    let host_part = lower
        .split("://")
        .nth(1)
        .unwrap_or(&lower)
        .split('/')
        .next()
        .unwrap_or("")
        .split(':')
        .next()
        .unwrap_or("");
    host_part == "localhost"
        || host_part == "127.0.0.1"
        || host_part == "[::1]"
        || host_part.starts_with("192.168.")
        || host_part.starts_with("10.")
}

/// Normalize Windows `ProxyServer` registry value (`"127.0.0.1:7897"` or `"http=a:1;https=b:2"`) into a proxy URL.
pub fn parse_windows_proxy_server(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let chosen = if trimmed.contains('=') {
        let mut https_val = None;
        let mut http_val = None;
        for part in trimmed.split(';') {
            if let Some((k, v)) = part.split_once('=') {
                let k = k.trim().to_ascii_lowercase();
                let v = v.trim();
                if k == "https" && !v.is_empty() {
                    https_val = Some(v);
                } else if k == "http" && !v.is_empty() {
                    http_val = Some(v);
                }
            }
        }
        https_val.or(http_val)?
    } else {
        trimmed
    };

    if chosen.contains("://") {
        Some(chosen.to_string())
    } else {
        Some(format!("http://{}", chosen))
    }
}

/// Read Windows system proxy from `HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings`
/// (supports Clash / Clash Verge / V2Ray / system HTTP proxy automatically!).
fn read_windows_registry_proxy() -> Option<String> {
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, REG_DWORD,
        REG_SZ, REG_VALUE_TYPE,
    };

    let subkey: Vec<u16> = "Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings\0"
        .encode_utf16()
        .collect();
    let enable_name: Vec<u16> = "ProxyEnable\0".encode_utf16().collect();
    let server_name: Vec<u16> = "ProxyServer\0".encode_utf16().collect();

    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            0,
            KEY_READ,
            &mut hkey,
        )
        .is_err()
        {
            return None;
        }

        let mut enabled: u32 = 0;
        let mut ty = REG_VALUE_TYPE::default();
        let mut sz = std::mem::size_of::<u32>() as u32;
        let ok_en = RegQueryValueExW(
            hkey,
            PCWSTR(enable_name.as_ptr()),
            None,
            Some(&mut ty),
            Some(&mut enabled as *mut u32 as *mut u8),
            Some(&mut sz),
        )
        .is_ok()
            && ty == REG_DWORD
            && enabled == 1;

        let mut result = None;
        if ok_en {
            let mut buf = [0u16; 512];
            let mut bsz = (buf.len() * 2) as u32;
            let mut sty = REG_VALUE_TYPE::default();
            if RegQueryValueExW(
                hkey,
                PCWSTR(server_name.as_ptr()),
                None,
                Some(&mut sty),
                Some(buf.as_mut_ptr() as *mut u8),
                Some(&mut bsz),
            )
            .is_ok()
                && sty == REG_SZ
            {
                let u16_len = (bsz as usize / 2).min(buf.len());
                let end = buf[..u16_len]
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(u16_len);
                let raw = String::from_utf16_lossy(&buf[..end]);
                result = parse_windows_proxy_server(&raw);
            }
        }

        let _ = RegCloseKey(hkey);
        result
    }
}

/// Shared keep-alive `ureq::Agent` pool so repeat AI calls reuse warm TLS sockets!
fn get_shared_http_agent(target_url: &str) -> ureq::Agent {
    static POOL: OnceLock<Mutex<Option<(Option<String>, ureq::Agent)>>> = OnceLock::new();

    let desired_proxy = if is_local_endpoint(target_url) {
        None
    } else {
        std::env::var("HTTPS_PROXY")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                std::env::var("HTTP_PROXY")
                    .ok()
                    .filter(|s| !s.trim().is_empty())
            })
            .or_else(read_windows_registry_proxy)
    };

    let cell = POOL.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = cell.lock() {
        if let Some((cached_proxy, agent)) = guard.as_ref() {
            if cached_proxy == &desired_proxy {
                return agent.clone();
            }
        }
        let mut builder = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(20))
            .timeout_read(Duration::from_secs(120))
            .timeout_write(Duration::from_secs(45));
        if let Some(ref p) = desired_proxy {
            if let Ok(proxy) = ureq::Proxy::new(p) {
                builder = builder.proxy(proxy);
            }
        }
        let agent = builder.build();
        *guard = Some((desired_proxy, agent.clone()));
        agent
    } else {
        ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(20))
            .timeout_read(Duration::from_secs(120))
            .build()
    }
}

/// Optimize screenshot payload for fast vision API upload:
/// downscales >1280px images and encodes as crisp JPEG q=86 when PNG > 100 KB.
fn encode_vision_image(img: &RgbaImage) -> Result<(&'static str, String), String> {
    let (w, h) = img.dimensions();
    let max_side = 1280u32;
    let work: DynamicImage = if w > max_side || h > max_side {
        DynamicImage::ImageRgba8(img.clone()).resize(
            max_side,
            max_side,
            image::imageops::FilterType::Triangle,
        )
    } else {
        DynamicImage::ImageRgba8(img.clone())
    };

    let mut png_bytes = Vec::new();
    work.write_to(&mut Cursor::new(&mut png_bytes), image::ImageFormat::Png)
        .map_err(|e| format!("PNG 编码失败: {e}"))?;

    if png_bytes.len() <= 100 * 1024 {
        Ok(("image/png", BASE64.encode(&png_bytes)))
    } else {
        let rgb = work.to_rgb8();
        let mut jpg_bytes = Vec::new();
        let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpg_bytes, 86);
        enc.encode_image(&rgb)
            .map_err(|e| format!("JPEG 编码失败: {e}"))?;
        if jpg_bytes.len() < png_bytes.len() {
            Ok(("image/jpeg", BASE64.encode(&jpg_bytes)))
        } else {
            Ok(("image/png", BASE64.encode(&png_bytes)))
        }
    }
}

fn extract_responses_json_text(val: &serde_json::Value) -> String {
    if let Some(s) = val.get("output_text").and_then(|v| v.as_str()) {
        if !s.trim().is_empty() {
            return s.to_string();
        }
    }
    let mut parts = Vec::new();
    if let Some(arr) = val.get("output").and_then(|v| v.as_array()) {
        for item in arr {
            if let Some(contents) = item.get("content").and_then(|v| v.as_array()) {
                for c in contents {
                    if let Some(txt) = c.get("text").and_then(|v| v.as_str()) {
                        if !txt.is_empty() {
                            parts.push(txt.to_string());
                        }
                    }
                }
            }
        }
    }
    parts.join("\n")
}

/// Extract text from either raw JSON or SSE (`text/event-stream`) returned by `/v1/responses` relays.
pub fn parse_responses_body(raw_body: &str) -> Result<String, String> {
    let trimmed = raw_body.trim();
    if trimmed.starts_with('{') {
        let val: serde_json::Value =
            serde_json::from_str(trimmed).map_err(|e| format!("JSON 解析失败: {e}"))?;
        let text = extract_responses_json_text(&val);
        if !text.is_empty() {
            return Ok(text);
        }
        return Err(format!("模型返回内容为空：\r\n{}", val));
    }

    let mut deltas = String::new();
    let mut completed_text = String::new();
    for line in raw_body.lines() {
        if let Some(d) = parse_sse_delta_line(line) {
            deltas.push_str(&d);
        } else if let Some(c) = parse_sse_completed_line(line) {
            completed_text = c;
        }
    }

    if !deltas.trim().is_empty() {
        Ok(deltas)
    } else if !completed_text.trim().is_empty() {
        Ok(completed_text)
    } else {
        Err(format!(
            "未能从 Responses 流中提取正文：\r\n{}",
            raw_body.chars().take(600).collect::<String>()
        ))
    }
}

/// Parse a single SSE `data: ...` line for an incremental text delta across Responses / Chat / Gemini.
fn parse_sse_delta_line(line: &str) -> Option<String> {
    let payload = line.trim().strip_prefix("data:")?.trim();
    if payload.is_empty() || payload == "[DONE]" {
        return None;
    }
    let ev: serde_json::Value = serde_json::from_str(payload).ok()?;
    let ty = ev.get("type").and_then(|v| v.as_str()).unwrap_or("");
    if ty == "response.output_text.delta" {
        return ev.get("delta").and_then(|v| v.as_str()).map(|s| s.to_string());
    }
    if let Some(d) = ev["choices"][0]["delta"]["content"].as_str() {
        if !d.is_empty() {
            return Some(d.to_string());
        }
    }
    if let Some(t) = ev["candidates"][0]["content"]["parts"][0]["text"].as_str() {
        if !t.is_empty() {
            return Some(t.to_string());
        }
    }
    None
}

fn parse_sse_completed_line(line: &str) -> Option<String> {
    let payload = line.trim().strip_prefix("data:")?.trim();
    if payload.is_empty() || payload == "[DONE]" {
        return None;
    }
    let ev: serde_json::Value = serde_json::from_str(payload).ok()?;
    let ty = ev.get("type").and_then(|v| v.as_str()).unwrap_or("");
    if ty == "response.output_text.done" {
        return ev.get("text").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).map(|s| s.to_string());
    }
    if ty == "response.completed" {
        if let Some(resp) = ev.get("response") {
            let t = extract_responses_json_text(resp);
            if !t.is_empty() {
                return Some(t);
            }
        }
    }
    None
}

/// Build a text-only prompt when falling back to local Windows OCR + text-only LLM (e.g. llama.cpp / Qwen3.5 without mmproj).
fn build_text_fallback_prompt(task: AiTask, target_lang: &str, ocr_text: &str) -> String {
    let lower = target_lang.trim().to_ascii_lowercase();
    match task {
        AiTask::Translate => {
            if lower.contains("english") || lower.contains("英") {
                format!(
                    "Translate the following OCR-extracted text accurately and naturally into English. Preserve paragraphs and output only the translation without commentary or reasoning:\n\n{}",
                    ocr_text
                )
            } else if lower.contains("日本") || lower.contains("日") || lower.contains("japanese") {
                format!(
                    "以下のOCR抽出テキストを自然で正確な日本語に翻訳してください。元の段落を保ち、前置きや思考過程を含めず翻訳文のみを出力してください：\n\n{}",
                    ocr_text
                )
            } else {
                format!(
                    "请将以下 OCR 提取的原文准确、自然地翻译为{}，保持原有段落结构，使用规范中文双引号“”，不要输出任何思考过程或客套话：\n\n{}",
                    target_lang, ocr_text
                )
            }
        }
        AiTask::FormulaLatex => format!(
            "请将以下 OCR 提取的公式文本整理还原为纯 LaTeX 公式主体（不要加 $$...$$、$...$ 或 ```latex 代码块标记；微分算子 d / 自然常数 e / 虚数单位 i 等正体符号请规范使用 \\mathrm{{d}} 等命令；不要输出无关解释）：\n\n{}",
            ocr_text
        ),
        AiTask::TableCsv => format!(
            "请将以下 OCR 提取的表格文本整理为标准 Markdown 表格，并空两行输出 CSV（逗号分隔）格式：\n\n{}",
            ocr_text
        ),
    }
}

/// Fetch available model IDs from an OpenAI-compatible (`/models`) or Gemini (`/models?key=...`) endpoint.
/// Automatically respects Windows system proxy (and bypasses proxy for local Ollama / LM Studio).
pub fn fetch_available_models(
    protocol: &str,
    endpoint: &str,
    raw_api_key: &str,
) -> Result<Vec<String>, String> {
    let ep = endpoint.trim();
    if ep.is_empty() {
        return Err("请先选择提供商或填写 API 地址".to_string());
    }
    let resolved_key = if let Some(env_name) = raw_api_key.trim().strip_prefix('$') {
        std::env::var(env_name).unwrap_or_default()
    } else {
        raw_api_key.trim().to_string()
    };

    let agent = get_shared_http_agent(ep);
    let resp = if protocol.eq_ignore_ascii_case("gemini") {
        let base = ep.trim_end_matches('/');
        let url = if resolved_key.is_empty() {
            format!("{}/models", base)
        } else {
            format!("{}/models?key={}", base, resolved_key)
        };
        agent
            .get(&url)
            .timeout(Duration::from_secs(10))
            .call()
    } else {
        let trimmed = ep.trim_end_matches('/');
        let models_url = if let Some(base) = trimmed.strip_suffix("/chat/completions") {
            format!("{}/models", base)
        } else if let Some(base) = trimmed.strip_suffix("/responses") {
            format!("{}/models", base)
        } else if let Some(base) = trimmed.strip_suffix("/text/chatcompletion_v2") {
            format!("{}/models", base)
        } else if trimmed.ends_with("/models") {
            trimmed.to_string()
        } else if trimmed.ends_with("/v1") {
            format!("{}/models", trimmed)
        } else {
            format!("{}/v1/models", trimmed)
        };
        let mut req = agent.get(&models_url).timeout(Duration::from_secs(10));
        if !resolved_key.is_empty() {
            req = req.set("Authorization", &format!("Bearer {}", resolved_key));
        }
        req.call()
    };

    let body_str = match resp {
        Ok(r) => r.into_string().map_err(|e| format!("读取模型列表失败: {e}"))?,
        Err(ureq::Error::Status(code, _)) => {
            return Err(format!("获取模型失败（HTTP {}），请检查密钥或接口地址", code));
        }
        Err(e) => return Err(format!("连接模型接口失败: {e}")),
    };

    let val: serde_json::Value =
        serde_json::from_str(&body_str).map_err(|_| "接口返回的不是有效 JSON".to_string())?;
    let mut out: Vec<String> = Vec::new();
    if let Some(arr) = val["data"].as_array() {
        for item in arr {
            if let Some(id) = item["id"].as_str() {
                if !id.is_empty() && !out.iter().any(|x| x == id) {
                    out.push(id.to_string());
                }
            }
        }
    } else if let Some(arr) = val["models"].as_array() {
        for item in arr {
            if let Some(name) = item["name"].as_str().or_else(|| item["id"].as_str()) {
                let clean = name.strip_prefix("models/").unwrap_or(name);
                if !clean.is_empty() && !out.iter().any(|x| x == clean) {
                    out.push(clean.to_string());
                }
            }
        }
    }
    if out.is_empty() {
        return Err("接口未返回可用模型列表，可手动输入模型名称".to_string());
    }
    out.truncate(18);
    Ok(out)
}

fn is_vision_unsupported_error(code: u16, body: &str) -> bool {
    if code != 400 && code != 422 && code != 500 {
        return false;
    }
    let lower = body.to_ascii_lowercase();
    lower.contains("image input is not supported")
        || lower.contains("mmproj")
        || lower.contains("does not support image")
        || lower.contains("vision is not supported")
        || lower.contains("not a multimodal")
        || lower.contains("unknown variant `image_url`")
}

/// Strip `<think>...</think>` reasoning tags during streaming if a local thinking model (like Qwen3/DeepSeek-R1) emits them.
struct ThinkFilter {
    in_think: bool,
    pending: String,
}

impl ThinkFilter {
    fn new() -> Self {
        Self {
            in_think: false,
            pending: String::new(),
        }
    }

    fn push(&mut self, chunk: &str) -> String {
        self.pending.push_str(chunk);
        let mut out = String::new();
        loop {
            if self.in_think {
                if let Some(end) = self.pending.find("</think>") {
                    self.pending.drain(..end + 8);
                    self.in_think = false;
                    // Trim leading newlines right after </think>
                    let trimmed_len = self.pending.len() - self.pending.trim_start_matches(['\r', '\n']).len();
                    if trimmed_len > 0 {
                        self.pending.drain(..trimmed_len);
                    }
                } else {
                    // Keep only last 8 bytes in case `</think>` spans two chunks
                    if self.pending.len() > 8 {
                        let keep_from = self.pending.len() - 8;
                        let mut safe = keep_from;
                        while safe < self.pending.len() && !self.pending.is_char_boundary(safe) {
                            safe += 1;
                        }
                        self.pending.drain(..safe);
                    }
                    break;
                }
            } else if let Some(start) = self.pending.find("<think>") {
                out.push_str(&self.pending[..start]);
                self.pending.drain(..start + 7);
                self.in_think = true;
            } else {
                // Keep tail up to 6 bytes in case `<think>` is split across chunks
                if self.pending.len() > 6 {
                    let flush_to = self.pending.len() - 6;
                    let mut safe = flush_to;
                    while safe > 0 && !self.pending.is_char_boundary(safe) {
                        safe -= 1;
                    }
                    out.push_str(&self.pending[..safe]);
                    self.pending.drain(..safe);
                }
                break;
            }
        }
        out
    }

    fn flush(&mut self) -> String {
        if self.in_think {
            self.pending.clear();
            String::new()
        } else {
            std::mem::take(&mut self.pending)
        }
    }
}

fn read_streaming_or_json_response<F>(
    resp: ureq::Response,
    cancel: &AtomicBool,
    on_delta: &mut F,
) -> Result<String, String>
where
    F: FnMut(&str),
{
    let ctype = resp.content_type().to_ascii_lowercase();
    if ctype.contains("event-stream") {
        let reader = BufReader::new(resp.into_reader());
        let mut filter = ThinkFilter::new();
        let mut accumulated = String::new();
        let mut completed_fallback = String::new();
        for line_res in reader.lines() {
            if cancel.load(Ordering::Relaxed) {
                return Err("已取消".to_string());
            }
            let Ok(line) = line_res else { break };
            if let Some(delta) = parse_sse_delta_line(&line) {
                let clean = filter.push(&delta);
                if !clean.is_empty() {
                    accumulated.push_str(&clean);
                    on_delta(&clean);
                }
            } else if let Some(done_txt) = parse_sse_completed_line(&line) {
                completed_fallback = done_txt;
            }
        }
        let tail = filter.flush();
        if !tail.is_empty() {
            accumulated.push_str(&tail);
            on_delta(&tail);
        }
        let final_txt = if !accumulated.trim().is_empty() {
            accumulated
        } else if !completed_fallback.trim().is_empty() {
            on_delta(&completed_fallback);
            completed_fallback
        } else {
            return Err("模型流式响应未返回正文。".to_string());
        };
        Ok(final_txt.replace("\r\n", "\n").replace('\n', "\r\n"))
    } else {
        let raw = resp.into_string().map_err(|e| format!("读取响应失败: {e}"))?;
        let text = if let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) {
            if let Some(s) = v["choices"][0]["message"]["content"].as_str() {
                s.to_string()
            } else if let Some(s) = v["candidates"][0]["content"]["parts"][0]["text"].as_str() {
                s.to_string()
            } else {
                parse_responses_body(&raw)?
            }
        } else {
            parse_responses_body(&raw)?
        };
        let mut f = ThinkFilter::new();
        let mut clean = f.push(&text);
        clean.push_str(&f.flush());
        on_delta(&clean);
        Ok(clean.replace("\r\n", "\n").replace('\n', "\r\n"))
    }
}

/// Stream vision AI output in real time via SSE (`stream: true`), invoking `on_delta` for every token.
/// Automatically falls back to **Windows Offline OCR + Text-Only Streaming** when connected to a
/// text-only local model (e.g. llama.cpp / Ollama Qwen3.5 without `mmproj`), enabling sub-second
/// 100% free local AI translation!
pub fn stream_vision_ai<F>(
    img: &RgbaImage,
    task: AiTask,
    cfg: &AppConfig,
    cancel: &AtomicBool,
    mut on_delta: F,
) -> Result<String, String>
where
    F: FnMut(&str),
{
    let (mime, b64) = encode_vision_image(img)?;
    let prompt = task.prompt(&cfg.ai.translate_target);
    let api_key = cfg.resolved_api_key();
    let agent = get_shared_http_agent(&cfg.ai.endpoint);

    let resp = if cfg.ai.provider.eq_ignore_ascii_case("gemini") {
        let base = cfg.ai.endpoint.trim_end_matches('/');
        let url = if cfg.ai.endpoint.contains("key=") || api_key.is_empty() {
            cfg.ai.endpoint.clone()
        } else {
            format!(
                "{}/models/{}:streamGenerateContent?alt=sse&key={}",
                base, cfg.ai.model, api_key
            )
        };
        let body = json!({
            "contents": [{
                "parts": [
                    { "text": prompt },
                    { "inline_data": { "mime_type": mime, "data": b64 } }
                ]
            }]
        });
        agent.post(&url).send_json(body)
    } else if cfg.ai.endpoint.trim_end_matches('/').ends_with("/responses")
        || cfg.ai.provider.eq_ignore_ascii_case("responses")
        || cfg.ai.provider.eq_ignore_ascii_case("codex")
    {
        let mut req = agent
            .post(&cfg.ai.endpoint)
            .set("Content-Type", "application/json")
            .set("Accept", "text/event-stream");
        if !api_key.is_empty() {
            req = req.set("Authorization", &format!("Bearer {}", api_key));
        }
        let body = json!({
            "model": cfg.ai.model,
            "reasoning": { "effort": "low" },
            "input": [{
                "role": "user",
                "content": [
                    { "type": "input_text", "text": prompt },
                    { "type": "input_image", "image_url": format!("data:{};base64,{}", mime, b64) }
                ]
            }],
            "stream": true
        });
        req.send_json(body)
    } else {
        let mut req = agent
            .post(&cfg.ai.endpoint)
            .set("Content-Type", "application/json")
            .set("Accept", "text/event-stream");
        if !api_key.is_empty() {
            req = req.set("Authorization", &format!("Bearer {}", api_key));
        }
        let mut body = json!({
            "model": cfg.ai.model,
            "messages": [{
                "role": "user",
                "content": [
                    { "type": "text", "text": prompt },
                    { "type": "image_url", "image_url": { "url": format!("data:{};base64,{}", mime, b64) } }
                ]
            }],
            "temperature": 0.1,
            "stream": true
        });
        if is_local_endpoint(&cfg.ai.endpoint) {
            body["chat_template_kwargs"] = json!({ "enable_thinking": false });
        }
        req.send_json(body)
    };

    let resp = match resp {
        Ok(r) => r,
        Err(ureq::Error::Status(code, r)) => {
            let err_body = r.into_string().unwrap_or_default();
            // Seamless automatic fallback for text-only local models (e.g. llama.cpp / Qwen3.5 without mmproj)!
            if is_vision_unsupported_error(code, &err_body)
                && !cfg.ai.provider.eq_ignore_ascii_case("gemini")
            {
                let ocr_text = ocr::recognize_text_offline(img, &cfg.ocr_language).map_err(|oe| {
                    format!(
                        "当前模型不支持图片直传（缺少 mmproj），且本地 OCR 提取失败：{oe}\r\n\r\n原始接口报错：{err_body}"
                    )
                })?;
                let text_prompt =
                    build_text_fallback_prompt(task, &cfg.ai.translate_target, ocr_text.trim());
                let mut req = agent
                    .post(&cfg.ai.endpoint)
                    .set("Content-Type", "application/json")
                    .set("Accept", "text/event-stream");
                if !api_key.is_empty() {
                    req = req.set("Authorization", &format!("Bearer {}", api_key));
                }
                let mut fb_body = json!({
                    "model": cfg.ai.model,
                    "messages": [{
                        "role": "user",
                        "content": text_prompt
                    }],
                    "temperature": 0.1,
                    "stream": true
                });
                if is_local_endpoint(&cfg.ai.endpoint) {
                    fb_body["chat_template_kwargs"] = json!({ "enable_thinking": false });
                }
                let fb_resp = match req.send_json(fb_body) {
                    Ok(fr) => fr,
                    Err(ureq::Error::Status(fc, fr)) => {
                        let fb = fr.into_string().unwrap_or_default();
                        return Err(format!("本地 OCR + 纯文本回退请求返回 HTTP {}：\r\n{}", fc, fb));
                    }
                    Err(fe) => {
                        return Err(format!("本地 OCR + 纯文本回退请求失败：{fe}"));
                    }
                };
                return read_streaming_or_json_response(fb_resp, cancel, &mut on_delta);
            }
            return Err(format!("AI 接口返回 HTTP {}：\r\n{}", code, err_body));
        }
        Err(e) => {
            return Err(format!("AI 接口请求失败：{e}"));
        }
    };

    read_streaming_or_json_response(resp, cancel, &mut on_delta)
}

// ============================================================================
// Instant 0ms Studio Streaming Popup Window (zero dead air!)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StreamPhase {
    Connecting,
    Streaming,
    Done,
    Error,
}

struct SharedStreamBuffer {
    generation: u64,
    phase: StreamPhase,
    task: AiTask,
    ocr_preview: Option<String>,
    ai_text: String,
    error_text: Option<String>,
    started_at: Instant,
    finished_secs: Option<f32>,
}

/// Compatibility wrapper (used by Pin window right-click AI actions) — opens the same instant streaming popup!
pub fn run_ai_and_show(img: RgbaImage, task: AiTask, cfg: &AppConfig) {
    let anchor = ScreenRect { x: 180, y: 120, w: img.width() as i32, h: 40 };
    run_ai_streaming_popup(img, anchor, task, Arc::new(cfg.clone()));
}

/// Strip accidental Markdown code fences (` ```latex ... ``` `) and a single outer math delimiter
/// (`$$...$$`, `\[...\]`, `\(...\)`, `$...$`) so FormulaLatex always yields clean, paste-ready LaTeX body.
pub fn sanitize_latex_output(raw: &str) -> String {
    let mut s = raw.trim();

    // 1. Strip outer Markdown fenced code block (```latex ... ``` or ``` ... ```)
    if let Some(rest) = s.strip_prefix("```") {
        if let Some(body) = rest.strip_suffix("```") {
            let body = if let Some(nl) = body.find('\n') {
                let first_line = body[..nl].trim();
                if first_line.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
                    &body[nl + 1..]
                } else {
                    body
                }
            } else {
                body
            };
            s = body.trim();
        }
    }

    // 2. Strip a single balanced outer math delimiter pair (never mangling multi-span text)
    loop {
        let stripped = if let Some(inner) = s.strip_prefix("$$").and_then(|t| t.strip_suffix("$$")) {
            let inner = inner.trim();
            if !inner.contains("$$") { Some(inner) } else { None }
        } else if let Some(inner) = s.strip_prefix("\\[").and_then(|t| t.strip_suffix("\\]")) {
            let inner = inner.trim();
            if !inner.contains("\\[") && !inner.contains("\\]") { Some(inner) } else { None }
        } else if let Some(inner) = s.strip_prefix("\\(").and_then(|t| t.strip_suffix("\\)")) {
            let inner = inner.trim();
            if !inner.contains("\\(") && !inner.contains("\\)") { Some(inner) } else { None }
        } else if s.len() >= 2 && s.starts_with('$') && s.ends_with('$') && !s.starts_with("$$") {
            let inner = s[1..s.len() - 1].trim();
            if !inner.contains('$') { Some(inner) } else { None }
        } else {
            None
        };
        match stripped {
            Some(next) if !next.is_empty() => s = next,
            _ => break,
        }
    }

    s.to_string()
}

/// Wrap pure LaTeX body in display math `$$...$$` for Markdown editors on demand.
pub fn wrap_latex_display_block(raw: &str) -> String {
    let clean = sanitize_latex_output(raw);
    if clean.is_empty() {
        return String::new();
    }
    if clean.contains('\n') {
        format!("$$\n{}\n$$", clean)
    } else {
        format!("$${}$$", clean)
    }
}

/// Immediately open a sleek RustShot Studio streaming window right beside `anchor_rect` (`0 ms` delay!),
/// show ~100ms local OCR preview while connecting, and stream AI tokens word-by-word as they arrive.
pub fn spawn_ai_streaming_popup(
    img: RgbaImage,
    anchor_rect: ScreenRect,
    initial_task: AiTask,
    cfg: Arc<AppConfig>,
) {
    std::thread::spawn(move || {
        run_ai_streaming_popup(img, anchor_rect, initial_task, cfg);
    });
}

fn run_ai_streaming_popup(
    img: RgbaImage,
    anchor_rect: ScreenRect,
    initial_task: AiTask,
    cfg: Arc<AppConfig>,
) {
    struct PopupState {
        img: Arc<RgbaImage>,
        cfg: Arc<AppConfig>,
        shared: Arc<Mutex<SharedStreamBuffer>>,
        gen_counter: Arc<AtomicU64>,
        cancel_flag: Arc<AtomicBool>,
        dark: bool,
        scale: f32,
        anim_tick: u32,
        copied_flash: Option<(Instant, &'static str)>,
        last_rendered_len: usize,
        last_rendered_preview: bool,
        edit: HWND,
        btn_trans: HWND,
        btn_formula: HWND,
        btn_table: HWND,
        btn_copy_dollar: HWND,
        btn_copy: HWND,
        btn_close: HWND,
        font_body: HFONT,
        font_hdr: HFONT,
        font_small: HFONT,
        edit_bg_brush: HBRUSH,
    }

    let img_arc = Arc::new(img);
    let shared = Arc::new(Mutex::new(SharedStreamBuffer {
        generation: 1,
        phase: StreamPhase::Connecting,
        task: initial_task,
        ocr_preview: None,
        ai_text: String::new(),
        error_text: None,
        started_at: Instant::now(),
        finished_secs: None,
    }));
    let gen_counter = Arc::new(AtomicU64::new(1));
    let cancel_flag = Arc::new(AtomicBool::new(false));
    let dark = cfg.general.dark_theme;

    let st = Box::into_raw(Box::new(PopupState {
        img: img_arc,
        cfg: cfg.clone(),
        shared,
        gen_counter,
        cancel_flag,
        dark,
        scale: 1.0,
        anim_tick: 0,
        copied_flash: None,
        last_rendered_len: 0,
        last_rendered_preview: false,
        edit: HWND::default(),
        btn_trans: HWND::default(),
        btn_formula: HWND::default(),
        btn_table: HWND::default(),
        btn_copy_dollar: HWND::default(),
        btn_copy: HWND::default(),
        btn_close: HWND::default(),
        font_body: HFONT::default(),
        font_hdr: HFONT::default(),
        font_small: HFONT::default(),
        edit_bg_brush: HBRUSH::default(),
    }));

    fn start_worker_task(hwnd: HWND, ps: &mut PopupState, task: AiTask) {
        let next_gen = ps.gen_counter.fetch_add(1, Ordering::SeqCst) + 1;
        ps.cancel_flag.store(true, Ordering::Relaxed);
        let new_cancel = Arc::new(AtomicBool::new(false));
        ps.cancel_flag = new_cancel.clone();
        ps.last_rendered_len = 0;
        ps.last_rendered_preview = false;
        ps.copied_flash = None;

        if let Ok(mut buf) = ps.shared.lock() {
            buf.generation = next_gen;
            buf.phase = StreamPhase::Connecting;
            buf.task = task;
            buf.ai_text.clear();
            buf.error_text = None;
            buf.started_at = Instant::now();
            buf.finished_secs = None;
        }

        let hwnd_raw = hwnd.0 as usize;
        let title_w = to_wide(&format!("{} · RustShot", task.title()));
        unsafe {
            let _ = SetWindowTextW(hwnd, PCWSTR(title_w.as_ptr()));
            let init_txt = to_wide("正在提取图像并连接视觉模型，请稍候...");
            let _ = SetWindowTextW(ps.edit, PCWSTR(init_txt.as_ptr()));
            if !ps.btn_copy_dollar.is_invalid() {
                let _ = ShowWindow(
                    ps.btn_copy_dollar,
                    if task == AiTask::FormulaLatex { SW_SHOW } else { SW_HIDE },
                );
            }
            layout_children(hwnd, ps);
            SetTimer(hwnd, TIMER_ANIM, 85, None);
            let _ = InvalidateRect(hwnd, None, true);
        }

        // 1. Parallel ~100ms offline Windows OCR instant preview for Translate (eliminates dead air!)
        if task == AiTask::Translate {
            let img_ocr = ps.img.clone();
            let lang = ps.cfg.ocr_language.clone();
            let shared_ocr = ps.shared.clone();
            let gen_check = ps.gen_counter.clone();
            std::thread::spawn(move || {
                if let Ok(text) = ocr::recognize_text_offline(&img_ocr, &lang) {
                    let clean = text.trim().to_string();
                    if !clean.is_empty() && gen_check.load(Ordering::SeqCst) == next_gen {
                        if let Ok(mut b) = shared_ocr.lock() {
                            if b.generation == next_gen && b.phase == StreamPhase::Connecting {
                                b.ocr_preview = Some(clean);
                                unsafe {
                                    let _ = PostMessageW(HWND(hwnd_raw as _), WM_AI_UPDATE, WPARAM(0), LPARAM(0));
                                }
                            }
                        }
                    }
                }
            });
        }

        // 2. Real-time SSE Vision AI streaming worker thread
        let img_ai = ps.img.clone();
        let cfg_ai = ps.cfg.clone();
        let shared_ai = ps.shared.clone();
        let gen_check = ps.gen_counter.clone();
        std::thread::spawn(move || {
            let res = stream_vision_ai(&img_ai, task, &cfg_ai, &new_cancel, |delta| {
                if gen_check.load(Ordering::SeqCst) != next_gen {
                    return;
                }
                if let Ok(mut b) = shared_ai.lock() {
                    if b.generation == next_gen {
                        b.phase = StreamPhase::Streaming;
                        b.ai_text.push_str(delta);
                    }
                }
                unsafe {
                    let _ = PostMessageW(HWND(hwnd_raw as _), WM_AI_UPDATE, WPARAM(0), LPARAM(0));
                }
            });

            if gen_check.load(Ordering::SeqCst) != next_gen || new_cancel.load(Ordering::Relaxed) {
                return;
            }
            if let Ok(mut b) = shared_ai.lock() {
                if b.generation == next_gen {
                    b.finished_secs = Some(b.started_at.elapsed().as_secs_f32());
                    match res {
                        Ok(full) => {
                            let final_text = if task == AiTask::FormulaLatex {
                                sanitize_latex_output(&full)
                            } else {
                                full
                            };
                            b.ai_text = final_text.clone();
                            b.phase = StreamPhase::Done;
                            let _ = clipboard::copy_text_to_clipboard(&final_text);
                        }
                        Err(e) => {
                            b.error_text = Some(e);
                            b.phase = StreamPhase::Error;
                        }
                    }
                }
            }
            unsafe {
                let _ = PostMessageW(HWND(hwnd_raw as _), WM_AI_UPDATE, WPARAM(1), LPARAM(0));
            }
        });
    }

    unsafe fn layout_children(hwnd: HWND, ps: &PopupState) {
        let mut rc = RECT::default();
        let _ = GetClientRect(hwnd, &mut rc);
        let cw = (rc.right - rc.left).max(320);
        let ch = (rc.bottom - rc.top).max(240);
        let s = ps.scale.max(1.0);
        let pad = (14.0 * s).round() as i32;
        let hdr_h = (48.0 * s).round() as i32;
        let btn_h = (32.0 * s).round() as i32;
        let gap = (8.0 * s).round() as i32;

        let edit_y = hdr_h + pad / 2;
        let edit_h = (ch - edit_y - pad * 2 - btn_h).max(80);
        if !ps.edit.is_invalid() {
            let _ = MoveWindow(ps.edit, pad, edit_y, (cw - pad * 2).max(120), edit_h, true);
        }

        let by = edit_y + edit_h + pad;
        let w_sm = (78.0 * s).round() as i32;
        let w_md = (94.0 * s).round() as i32;

        // Left: quick task switcher (`翻译` / `公式` / `表格`)
        if !ps.btn_trans.is_invalid() {
            let _ = MoveWindow(ps.btn_trans, pad, by, w_sm, btn_h, true);
        }
        if !ps.btn_formula.is_invalid() {
            let _ = MoveWindow(ps.btn_formula, pad + w_sm + gap, by, w_md, btn_h, true);
        }
        if !ps.btn_table.is_invalid() {
            let _ = MoveWindow(ps.btn_table, pad + w_sm + w_md + gap * 2, by, w_md, btn_h, true);
        }

        // Right: optional `复制 $$` (Formula mode only) + `重新复制` + `关闭 (Esc)`
        let close_w = (84.0 * s).round() as i32;
        let copy_w = (88.0 * s).round() as i32;
        let dollar_w = (76.0 * s).round() as i32;
        if !ps.btn_close.is_invalid() {
            let _ = MoveWindow(ps.btn_close, cw - pad - close_w, by, close_w, btn_h, true);
        }
        if !ps.btn_copy.is_invalid() {
            let _ = MoveWindow(ps.btn_copy, cw - pad - close_w - copy_w - gap, by, copy_w, btn_h, true);
        }
        if !ps.btn_copy_dollar.is_invalid() {
            let _ = MoveWindow(
                ps.btn_copy_dollar,
                cw - pad - close_w - copy_w - dollar_w - gap * 2,
                by,
                dollar_w,
                btn_h,
                true,
            );
        }
    }

    unsafe fn sync_edit_content(hwnd: HWND, ps: &mut PopupState) {
        let snapshot = if let Ok(b) = ps.shared.lock() {
            (
                b.phase,
                b.ai_text.clone(),
                b.ocr_preview.clone(),
                b.error_text.clone(),
                ps.cfg.ai.model.clone(),
            )
        } else {
            return;
        };

        let (phase, ai_text, ocr_preview, err, model) = snapshot;
        match phase {
            StreamPhase::Connecting => {
                if let Some(preview) = ocr_preview {
                    if !ps.last_rendered_preview {
                        let msg = format!(
                            "【本地 OCR 已秒提原文 · 正在等待 {} 流式精译...】\r\n\r\n{}",
                            model,
                            preview.replace("\r\n", "\n").replace('\n', "\r\n")
                        );
                        let w = to_wide(&msg);
                        let _ = SetWindowTextW(ps.edit, PCWSTR(w.as_ptr()));
                        ps.last_rendered_preview = true;
                    }
                }
            }
            StreamPhase::Streaming | StreamPhase::Done => {
                if ai_text.len() != ps.last_rendered_len || phase == StreamPhase::Done {
                    let display = ai_text.replace("\r\n", "\n").replace('\n', "\r\n");
                    let w = to_wide(&display);
                    let _ = SetWindowTextW(ps.edit, PCWSTR(w.as_ptr()));
                    ps.last_rendered_len = ai_text.len();
                }
                if phase == StreamPhase::Done {
                    let _ = KillTimer(hwnd, TIMER_ANIM);
                }
            }
            StreamPhase::Error => {
                if let Some(e) = err {
                    let w = to_wide(&e);
                    let _ = SetWindowTextW(ps.edit, PCWSTR(w.as_ptr()));
                }
                let _ = KillTimer(hwnd, TIMER_ANIM);
            }
        }
        let _ = InvalidateRect(hwnd, None, false);
    }

    unsafe extern "system" fn stream_proc(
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
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut PopupState;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let ps = &mut *ptr;

        match msg {
            WM_SIZE => {
                layout_children(hwnd, ps);
                let _ = InvalidateRect(hwnd, None, true);
                LRESULT(0)
            }
            WM_AI_UPDATE => {
                sync_edit_content(hwnd, ps);
                LRESULT(0)
            }
            WM_TIMER => {
                if wparam.0 == TIMER_ANIM {
                    ps.anim_tick = ps.anim_tick.wrapping_add(1);
                    let mut rc = RECT::default();
                    let _ = GetClientRect(hwnd, &mut rc);
                    let hdr_rc = RECT {
                        left: 0,
                        top: 0,
                        right: rc.right,
                        bottom: (52.0 * ps.scale).round() as i32,
                    };
                    let _ = InvalidateRect(hwnd, Some(&hdr_rc), false);
                }
                LRESULT(0)
            }
            WM_CTLCOLORSTATIC => {
                let hdc = HDC(wparam.0 as _);
                if ps.dark {
                    SetTextColor(hdc, COLORREF(0x00FCF6F3)); // #F3F6FC
                    SetBkColor(hdc, COLORREF(0x0017110F));   // #0F1117
                } else {
                    SetTextColor(hdc, COLORREF(0x001B1818)); // #18181B
                    SetBkColor(hdc, COLORREF(0x00FFFFFF));
                }
                LRESULT(ps.edit_bg_brush.0 as isize)
            }
            WM_PAINT => {
                let mut paint = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut paint);
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                let cw = rc.right;
                let s = ps.scale.max(1.0);
                let hdr_h = (48.0 * s).round() as i32;
                let pad = (14.0 * s).round() as i32;

                let bg_col = if ps.dark { COLORREF(0x00261C18) } else { COLORREF(0x00F4F7F8) };
                let bg_br = CreateSolidBrush(bg_col);
                let _ = FillRect(hdc, &rc, bg_br);
                let _ = DeleteObject(bg_br);

                let (phase, elapsed_s) = if let Ok(b) = ps.shared.lock() {
                    let secs = b.finished_secs.unwrap_or_else(|| b.started_at.elapsed().as_secs_f32());
                    (b.phase, secs)
                } else {
                    (StreamPhase::Connecting, 0.0)
                };

                let status_text = if let Some((cf, msg)) = ps.copied_flash {
                    if cf.elapsed().as_secs_f32() < 2.0 {
                        msg.to_string()
                    } else {
                        ps.copied_flash = None;
                        format!("✓ 已完成并自动复制 · {:.1}s", elapsed_s)
                    }
                } else {
                    match phase {
                        StreamPhase::Connecting => format!("● 正在连接并思考中...  {:.1}s", elapsed_s),
                        StreamPhase::Streaming => format!("● 正在流式输出...  {:.1}s", elapsed_s),
                        StreamPhase::Done => format!("✓ 已完成并自动复制 · {:.1}s", elapsed_s),
                        StreamPhase::Error => "✕ 请求异常".to_string(),
                    }
                };

                let status_col = match phase {
                    StreamPhase::Connecting | StreamPhase::Streaming => COLORREF(0x001673F9), // #F97316 Rust Amber
                    StreamPhase::Done => COLORREF(0x0081B910), // #10B981 Emerald
                    StreamPhase::Error => COLORREF(0x004444EF), // #EF4444 Red
                };

                SetBkMode(hdc, TRANSPARENT);
                let old_f = SelectObject(hdc, ps.font_hdr);
                SetTextColor(hdc, status_col);
                let mut st_rc = RECT {
                    left: pad,
                    top: (8.0 * s).round() as i32,
                    right: cw - (160.0 * s).round() as i32,
                    bottom: hdr_h - (8.0 * s).round() as i32,
                };
                let mut st_w: Vec<u16> = status_text.encode_utf16().collect();
                DrawTextW(hdc, &mut st_w, &mut st_rc, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS);

                // Model badge on right
                SelectObject(hdc, ps.font_small);
                SetTextColor(hdc, if ps.dark { COLORREF(0x00A0897C) } else { COLORREF(0x008A807E) });
                let mut md_rc = RECT {
                    left: cw - (180.0 * s).round() as i32,
                    top: (8.0 * s).round() as i32,
                    right: cw - pad,
                    bottom: hdr_h - (8.0 * s).round() as i32,
                };
                let mut md_w: Vec<u16> = ps.cfg.ai.model.encode_utf16().collect();
                DrawTextW(hdc, &mut md_w, &mut md_rc, DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
                SelectObject(hdc, old_f);

                // Animated sliding amber progress bar under header while Connecting / Streaming!
                let bar_y = hdr_h - (4.0 * s).round() as i32;
                let bar_h = (3.0 * s).round().max(2.0) as i32;
                let track_rc = RECT { left: pad, top: bar_y, right: cw - pad, bottom: bar_y + bar_h };
                let tr_br = CreateSolidBrush(if ps.dark { COLORREF(0x00362822) } else { COLORREF(0x00E2E5E8) });
                let _ = FillRect(hdc, &track_rc, tr_br);
                let _ = DeleteObject(tr_br);

                if matches!(phase, StreamPhase::Connecting | StreamPhase::Streaming) {
                    let span = (cw - pad * 2).max(40);
                    let seg_w = (span / 3).max(40);
                    let pos = ((ps.anim_tick as i32 * 14) % (span + seg_w)) - seg_w;
                    let sx0 = (pad + pos).max(pad);
                    let sx1 = (pad + pos + seg_w).min(cw - pad);
                    if sx1 > sx0 {
                        let ac_br = CreateSolidBrush(COLORREF(0x001673F9));
                        let _ = FillRect(hdc, &RECT { left: sx0, top: bar_y, right: sx1, bottom: bar_y + bar_h }, ac_br);
                        let _ = DeleteObject(ac_br);
                    }
                } else if phase == StreamPhase::Done {
                    let ok_br = CreateSolidBrush(COLORREF(0x0081B910));
                    let _ = FillRect(hdc, &track_rc, ok_br);
                    let _ = DeleteObject(ok_br);
                }

                let _ = EndPaint(hwnd, &paint);
                LRESULT(0)
            }
            WM_KEYDOWN => {
                if wparam.0 as u16 == VK_ESCAPE.0 {
                    let _ = DestroyWindow(hwnd);
                    return LRESULT(0);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_COMMAND => {
                let id = (wparam.0 & 0xFFFF) as u16;
                match id {
                    101 => {
                        if let Ok(b) = ps.shared.lock() {
                            let to_copy = if !b.ai_text.is_empty() {
                                b.ai_text.clone()
                            } else {
                                b.ocr_preview.clone().unwrap_or_default()
                            };
                            if !to_copy.is_empty() {
                                let _ = clipboard::copy_text_to_clipboard(&to_copy);
                                ps.copied_flash = Some((Instant::now(), "✓ 已重新复制到剪贴板"));
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                        }
                    }
                    103 => {
                        if let Ok(b) = ps.shared.lock() {
                            let wrapped = wrap_latex_display_block(&b.ai_text);
                            if !wrapped.is_empty() {
                                let _ = clipboard::copy_text_to_clipboard(&wrapped);
                                ps.copied_flash = Some((Instant::now(), "✓ 已复制 $$...$$ 公式块"));
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                        }
                    }
                    102 => {
                        let _ = DestroyWindow(hwnd);
                    }
                    201 => start_worker_task(hwnd, ps, AiTask::Translate),
                    202 => start_worker_task(hwnd, ps, AiTask::FormulaLatex),
                    203 => start_worker_task(hwnd, ps, AiTask::TableCsv),
                    _ => {}
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                ps.cancel_flag.store(true, Ordering::Relaxed);
                let _ = KillTimer(hwnd, TIMER_ANIM);
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    unsafe {
        let cls = to_wide("RustShotAiStreamPopupClass");
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(stream_proc),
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
        let ww = (640.0 * est_s).round() as i32;
        let wh = (420.0 * est_s).round() as i32;

        // Smart anchor directly below (or above/beside) the screenshot selection!
        let mut wx = anchor_rect.x;
        let mut wy = anchor_rect.bottom() + 14;
        if wy + wh > vy + vh - 48 {
            wy = (anchor_rect.y - wh - 14).max(vy + 24);
        }
        if wx + ww > vx + vw - 20 {
            wx = (vx + vw - ww - 20).max(vx + 20);
        }
        wx = wx.max(vx + 20);

        if let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOPMOST,
            PCWSTR(cls.as_ptr()),
            PCWSTR(to_wide(&format!("{} · RustShot", initial_task.title())).as_ptr()),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE | WS_CAPTION | WS_SYSMENU,
            wx,
            wy,
            ww,
            wh,
            None,
            None,
            hinst,
            Some(st as *const _),
        ) {
            let dpi = GetDpiForWindow(hwnd);
            let scale = if dpi >= 96 { dpi as f32 / 96.0 } else { 1.0 };
            (*st).scale = scale;

            let dm: BOOL = if dark { BOOL(1) } else { BOOL(0) };
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                &dm as *const _ as *const _,
                std::mem::size_of::<BOOL>() as u32,
            );

            if let Some(icon) = crate::settings_ui::create_app_hicon() {
                SendMessageW(hwnd, WM_SETICON, WPARAM(ICON_BIG as usize), LPARAM(icon.0 as isize));
                SendMessageW(hwnd, WM_SETICON, WPARAM(ICON_SMALL as usize), LPARAM(icon.0 as isize));
            }

            let face = to_wide("Microsoft YaHei UI");
            let make_f = |dip: f32, weight: u32| {
                CreateFontW(
                    -(dip * scale).round() as i32,
                    0,
                    0,
                    0,
                    weight as i32,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET.0 as u32,
                    OUT_DEFAULT_PRECIS.0 as u32,
                    CLIP_DEFAULT_PRECIS.0 as u32,
                    ANTIALIASED_QUALITY.0 as u32,
                    FF_SWISS.0 as u32,
                    PCWSTR(face.as_ptr()),
                )
            };
            (*st).font_body = make_f(15.5, FW_NORMAL.0);
            (*st).font_hdr = make_f(14.5, FW_SEMIBOLD.0);
            (*st).font_small = make_f(12.5, FW_NORMAL.0);
            (*st).edit_bg_brush = CreateSolidBrush(if dark { COLORREF(0x0017110F) } else { COLORREF(0x00FFFFFF) });

            let edit_style = WS_CHILD
                | WS_VISIBLE
                | WS_BORDER
                | WS_VSCROLL
                | WINDOW_STYLE((ES_MULTILINE | ES_AUTOVSCROLL | ES_READONLY) as u32);
            if let Ok(edit) = CreateWindowExW(
                Default::default(),
                PCWSTR(to_wide("EDIT").as_ptr()),
                PCWSTR(to_wide("").as_ptr()),
                edit_style,
                14,
                56,
                500,
                280,
                hwnd,
                None,
                hinst,
                None,
            ) {
                SendMessageW(edit, WM_SETFONT, WPARAM((*st).font_body.0 as usize), LPARAM(1));
                (*st).edit = edit;
            }

            let btn_font = (*st).font_small;
            let make_btn = |id: usize, text: &str| -> HWND {
                if let Ok(b) = CreateWindowExW(
                    Default::default(),
                    PCWSTR(to_wide("BUTTON").as_ptr()),
                    PCWSTR(to_wide(text).as_ptr()),
                    WS_CHILD | WS_VISIBLE | WS_TABSTOP,
                    0,
                    0,
                    80,
                    30,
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

            (*st).btn_trans = make_btn(201, "翻译");
            (*st).btn_formula = make_btn(202, "公式 LaTeX");
            (*st).btn_table = make_btn(203, "表格 CSV");
            (*st).btn_copy_dollar = make_btn(103, "复制 $$");
            (*st).btn_copy = make_btn(101, "重新复制");
            (*st).btn_close = make_btn(102, "关闭 (Esc)");
            if initial_task != AiTask::FormulaLatex && !(*st).btn_copy_dollar.is_invalid() {
                let _ = ShowWindow((*st).btn_copy_dollar, SW_HIDE);
            }

            layout_children(hwnd, &*st);
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);

            // Launch local OCR + real-time SSE AI stream immediately!
            start_worker_task(hwnd, &mut *st, initial_task);

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                if msg.message == WM_KEYDOWN && msg.wParam.0 as u16 == VK_ESCAPE.0 {
                    let _ = DestroyWindow(hwnd);
                    continue;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            let _ = DeleteObject((*st).font_body);
            let _ = DeleteObject((*st).font_hdr);
            let _ = DeleteObject((*st).font_small);
            let _ = DeleteObject((*st).edit_bg_brush);
        }
        let _ = Box::from_raw(st);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_responses_json_and_sse() {
        let j = r#"{"output":[{"type":"message","content":[{"type":"output_text","text":"E = mc^2"}]}]}"#;
        assert_eq!(parse_responses_body(j).unwrap(), "E = mc^2");

        let sse = "event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"你好\"}\n\nevent: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"世界\"}\n\ndata: [DONE]\n";
        assert_eq!(parse_responses_body(sse).unwrap(), "你好世界");
    }

    #[test]
    fn test_windows_proxy_parsing_and_local_bypass() {
        assert_eq!(
            parse_windows_proxy_server("127.0.0.1:7897").as_deref(),
            Some("http://127.0.0.1:7897")
        );
        assert_eq!(
            parse_windows_proxy_server("http=127.0.0.1:7890;https=127.0.0.1:7891").as_deref(),
            Some("http://127.0.0.1:7891")
        );
        assert!(is_local_endpoint("http://127.0.0.1:11434/v1/chat/completions"));
        assert!(!is_local_endpoint("https://api.example.com/v1/responses"));
        assert!(is_vision_unsupported_error(
            500,
            r#"{"error":{"code":500,"message":"image input is not supported - hint: you may need to provide the mmproj"}}"#
        ));
        let mut f = ThinkFilter::new();
        let mut out = f.push("<thi");
        out.push_str(&f.push("nk>secret thought</th"));
        out.push_str(&f.push("ink>\n你好世界"));
        out.push_str(&f.flush());
        assert_eq!(out, "你好世界");
    }

    #[test]
    fn test_sanitize_latex_output_and_display_wrap() {
        assert_eq!(
            sanitize_latex_output("$$\\frac{\\mathrm{d}}{\\mathrm{d}x}x^n=nx^{n-1}$$"),
            "\\frac{\\mathrm{d}}{\\mathrm{d}x}x^n=nx^{n-1}"
        );
        assert_eq!(
            sanitize_latex_output("```latex\n\\[E = mc^2\\]\n```"),
            "E = mc^2"
        );
        assert_eq!(
            sanitize_latex_output("$a^2 + b^2 = c^2$"),
            "a^2 + b^2 = c^2"
        );
        // Must not strip delimiters across two separate inline spans
        assert_eq!(
            sanitize_latex_output("$a$ and $b$"),
            "$a$ and $b$"
        );
        assert_eq!(
            wrap_latex_display_block("$$x^2$$"),
            "$$x^2$$"
        );
        assert_eq!(
            wrap_latex_display_block("a = 1\nb = 2"),
            "$$\na = 1\nb = 2\n$$"
        );
    }
}

/// Built-in mainstream AI provider catalog (inspired by dsh's clean provider picker).
#[derive(Debug, Clone, Copy)]
pub(super) struct AiVendorSpec {
    pub(super) id: &'static str,
    pub(super) label: &'static str,
    pub(super) tag: &'static str,
    pub(super) protocol: &'static str,
    pub(super) default_endpoint: &'static str,
    pub(super) default_model: &'static str,
    pub(super) key_hint: &'static str,
    pub(super) dot_rgb: [u8; 3],
}

pub(super) const AI_VENDOR_CATALOG: &[AiVendorSpec] = &[
    AiVendorSpec {
        id: "openai",
        label: "OpenAI",
        tag: "GPT-4o / GPT-4.1",
        protocol: "openai",
        default_endpoint: "https://api.openai.com/v1/chat/completions",
        default_model: "gpt-4o-mini",
        key_hint: "输入 API 密钥，或填 $OPENAI_API_KEY",
        dot_rgb: [16, 163, 127],
    },
    AiVendorSpec {
        id: "gemini",
        label: "Google Gemini",
        tag: "Gemini 2.5 Flash",
        protocol: "gemini",
        default_endpoint: "https://generativelanguage.googleapis.com/v1beta",
        default_model: "gemini-2.5-flash",
        key_hint: "输入 API 密钥，或填 $GEMINI_API_KEY",
        dot_rgb: [66, 133, 244],
    },
    AiVendorSpec {
        id: "deepseek",
        label: "DeepSeek",
        tag: "DeepSeek API",
        protocol: "openai",
        default_endpoint: "https://api.deepseek.com/v1/chat/completions",
        default_model: "deepseek-chat",
        key_hint: "输入 API 密钥，或填 $DEEPSEEK_API_KEY",
        dot_rgb: [77, 107, 254],
    },
    AiVendorSpec {
        id: "qwen",
        label: "通义千问 (Qwen)",
        tag: "阿里云百炼",
        protocol: "openai",
        default_endpoint: "https://dashscope.aliyuncs.com/compatible-mode/v1/chat/completions",
        default_model: "qwen-vl-max-latest",
        key_hint: "输入 API 密钥，或填 $DASHSCOPE_API_KEY",
        dot_rgb: [115, 103, 240],
    },
    AiVendorSpec {
        id: "kimi",
        label: "Kimi (Moonshot)",
        tag: "月之暗面",
        protocol: "openai",
        default_endpoint: "https://api.moonshot.cn/v1/chat/completions",
        default_model: "moonshot-v1-8k-vision-preview",
        key_hint: "输入 API 密钥，或填 $MOONSHOT_API_KEY",
        dot_rgb: [56, 189, 248],
    },
    AiVendorSpec {
        id: "zhipu",
        label: "智谱清言 (GLM)",
        tag: "GLM-4V 视觉",
        protocol: "openai",
        default_endpoint: "https://open.bigmodel.cn/api/paas/v4/chat/completions",
        default_model: "glm-4v-flash",
        key_hint: "输入 API 密钥，或填 $ZHIPU_API_KEY",
        dot_rgb: [99, 102, 241],
    },
    AiVendorSpec {
        id: "openrouter",
        label: "OpenRouter",
        tag: "多模型聚合网关",
        protocol: "openai",
        default_endpoint: "https://openrouter.ai/api/v1/chat/completions",
        default_model: "google/gemini-2.5-flash",
        key_hint: "输入 API 密钥，或填 $OPENROUTER_API_KEY",
        dot_rgb: [168, 85, 247],
    },
    AiVendorSpec {
        id: "siliconflow",
        label: "硅基流动 (SiliconFlow)",
        tag: "国内高速视觉模型",
        protocol: "openai",
        default_endpoint: "https://api.siliconflow.cn/v1/chat/completions",
        default_model: "Qwen/Qwen2.5-VL-72B-Instruct",
        key_hint: "输入 API 密钥，或填 $SILICONFLOW_API_KEY",
        dot_rgb: [236, 72, 153],
    },
    AiVendorSpec {
        id: "groq",
        label: "Groq",
        tag: "Llama 4 极速推理",
        protocol: "openai",
        default_endpoint: "https://api.groq.com/openai/v1/chat/completions",
        default_model: "meta-llama/llama-4-scout-17b-16e-instruct",
        key_hint: "输入 API 密钥，或填 $GROQ_API_KEY",
        dot_rgb: [249, 115, 22],
    },
    AiVendorSpec {
        id: "minimax",
        label: "MiniMax",
        tag: "MiniMax 开放平台",
        protocol: "openai",
        default_endpoint: "https://api.minimax.chat/v1/text/chatcompletion_v2",
        default_model: "MiniMax-Text-01",
        key_hint: "输入 API 密钥，或填 $MINIMAX_API_KEY",
        dot_rgb: [234, 179, 8],
    },
    AiVendorSpec {
        id: "ollama",
        label: "Ollama / 本地服务",
        tag: "本机私有部署",
        protocol: "openai",
        default_endpoint: "http://127.0.0.1:11434/v1/chat/completions",
        default_model: "qwen2.5vl",
        key_hint: "本地服务可留空（如设置了鉴权则填入密钥）",
        dot_rgb: [34, 197, 94],
    },
];

pub(super) fn detect_ai_vendor_from_config(ai: &crate::config::AiConfig) -> (u8, usize, String) {
    let ep = ai.endpoint.to_ascii_lowercase();
    if ai.provider.eq_ignore_ascii_case("gemini") || ep.contains("generativelanguage.googleapis.com") {
        return (0, 1, "Google Gemini".to_string());
    }
    let host_checks: &[(&str, usize)] = &[
        ("api.openai.com", 0),
        ("api.deepseek.com", 2),
        ("dashscope.aliyuncs.com", 3),
        ("api.moonshot.cn", 4),
        ("open.bigmodel.cn", 5),
        ("openrouter.ai", 6),
        ("api.siliconflow.cn", 7),
        ("api.groq.com", 8),
        ("api.minimax.chat", 9),
        ("127.0.0.1:11434", 10),
        ("localhost:11434", 10),
    ];
    for &(needle, idx) in host_checks {
        if ep.contains(needle) {
            return (0, idx, AI_VENDOR_CATALOG[idx].label.to_string());
        }
    }
    if ep.is_empty() {
        (0, 0, "OpenAI".to_string())
    } else {
        let host = ep
            .split("://")
            .nth(1)
            .unwrap_or(&ep)
            .split('/')
            .next()
            .unwrap_or("自定义 API");
        (1, 0, format!("自定义 · {}", host))
    }
}

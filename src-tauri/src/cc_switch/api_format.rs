// Adapted from CC Switch v4.0.63 · src-tauri/src/deeplink/provider.rs:225–294 · MIT © 2025 Jason Young
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) enum ApiFormat {
    #[serde(rename = "anthropic")]
    Anthropic,
    #[serde(rename = "openai_chat", alias = "chat", alias = "openai")]
    OpenAiChat,
    #[serde(
        rename = "openai_responses",
        alias = "response",
        alias = "responses",
        alias = "openai-response"
    )]
    OpenAiResponses,
    #[serde(rename = "gemini_native", alias = "gemini")]
    GeminiNative,
}

impl ApiFormat {
    pub(crate) fn parse(value: &str) -> Result<Self, String> {
        serde_json::from_value(serde_json::Value::String(value.trim().to_owned()))
            .map_err(|_| "无法识别的 API 端点，请为该模型选择接口".to_owned())
    }

    // CC Switch native_value, restricted to unconverted wire protocols. CodeBuddy's
    // models.json uses the same complete Chat Completions URL as WorkBuddy.
    pub(crate) const fn native_value(self, app_type: super::apps::AppType) -> Option<&'static str> {
        use super::apps::AppType;
        use ApiFormat::{Anthropic, GeminiNative, OpenAiChat, OpenAiResponses};
        match (app_type, self) {
            (
                AppType::Claude
                | AppType::ClaudeDesktop
                | AppType::Qoder
                | AppType::Kimi
                | AppType::Copilot
                | AppType::ZCode,
                Anthropic,
            ) => Some("anthropic"),
            (AppType::Codex | AppType::GrokBuild | AppType::Kimi, OpenAiResponses) => {
                Some("openai_responses")
            }
            (AppType::Gemini, GeminiNative) => Some("gemini_native"),
            (AppType::Agy, GeminiNative) => Some("genai"),
            (AppType::Agy | AppType::Kimi | AppType::Qoder, OpenAiChat)
            | (AppType::ZCode, OpenAiResponses) => Some("openai"),
            (AppType::Opencode, _) => Some(self.open_code(false)),
            (AppType::OpenClaw | AppType::Pi | AppType::Omp, _)
            | (AppType::Mcode | AppType::Dsh, Anthropic | OpenAiChat | OpenAiResponses)
            | (AppType::WorkBuddy | AppType::Codebuddy, OpenAiChat)
            | (AppType::Qoder, OpenAiResponses) => Some(self.pi()),
            (AppType::Kimi, GeminiNative) => Some("google-genai"),
            (AppType::Hermes, Anthropic) => Some("anthropic_messages"),
            (AppType::Hermes, OpenAiChat) => Some("chat_completions"),
            (AppType::Hermes, OpenAiResponses) => Some("codex_responses"),
            (AppType::Copilot, OpenAiChat) => Some("completions"),
            (AppType::Copilot, OpenAiResponses) => Some("responses"),
            // ZCode 卡片的 `kind` 是 CC Switch 自己的取值（anthropic / openai-compatible /
            // openai），写盘时再由 zcode_config 换成 ZCode 原生的 api.type。
            (AppType::ZCode, OpenAiChat) => Some("openai-compatible"),
            _ => None,
        }
    }

    pub(crate) const fn pi(self) -> &'static str {
        match self {
            Self::Anthropic => "anthropic-messages",
            Self::OpenAiChat => "openai-completions",
            Self::OpenAiResponses => "openai-responses",
            Self::GeminiNative => "google-generative-ai",
        }
    }

    pub(crate) const fn open_code(self, native: bool) -> &'static str {
        match (native, self) {
            (false, Self::Anthropic) => "@ai-sdk/anthropic",
            (false, Self::OpenAiChat) => "@ai-sdk/openai-compatible",
            (false, Self::OpenAiResponses) => "@ai-sdk/openai",
            (false, Self::GeminiNative) => "@ai-sdk/google",
            (true, Self::Anthropic) => "@opencode/ai/providers/anthropic-compatible",
            (true, Self::OpenAiChat) => "@opencode/ai/providers/openai-compatible",
            (true, Self::OpenAiResponses) => "@opencode/ai/providers/openai-compatible/responses",
            (true, Self::GeminiNative) => "@opencode/ai/providers/google",
        }
    }

    pub(crate) fn accepts_model(self, model: &str) -> bool {
        !model.is_empty()
            && !matches!(model, "." | "..")
            && (self != Self::GeminiNative
                || model
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)))
    }

    pub(crate) fn endpoint(self, model: &str) -> String {
        match self {
            Self::OpenAiResponses => "/v1/responses".to_owned(),
            Self::OpenAiChat => "/v1/chat/completions".to_owned(),
            Self::Anthropic => "/v1/messages".to_owned(),
            Self::GeminiNative => format!("/v1beta/models/{model}:generateContent"),
        }
    }
}

#[test]
fn endpoint_contract_rejects_unknown_or_transport_only() {
    for value in [
        "websocket",
        "openai-response-compact",
        "http",
        "unsupported",
    ] {
        assert!(ApiFormat::parse(value).is_err());
    }
    assert_eq!(
        ApiFormat::parse("openai-response"),
        Ok(ApiFormat::OpenAiResponses)
    );
    assert_eq!(ApiFormat::parse("chat"), Ok(ApiFormat::OpenAiChat));
}

//! Native provider validators ported from CC Switch 4.0.63. MIT © 2025 Jason Young.
//! These functions validate only the new provider. Native user settings are never passed to them.
use serde_json::Value;
use std::collections::HashSet;

// mcode_config.rs
pub(crate) fn mcode(id: &str, config: &Value) -> Result<(), String> {
    if id.is_empty()
        || id
            .chars()
            .any(|c| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_'))
    {
        return Err("MCode provider key must contain letters, digits, '-' or '_'".into());
    }
    if !matches!(
        config
            .get("api")
            .map_or(Some("anthropic-messages"), Value::as_str),
        Some("anthropic-messages" | "openai-completions" | "openai-responses")
    ) {
        return Err("Select a supported MCode API format".into());
    }
    let base_url = config
        .pointer("/options/baseURL")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !url::Url::parse(base_url)
        .is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.host_str().is_some())
    {
        return Err("Enter a valid MCode endpoint URL".into());
    }
    if config
        .pointer("/options/apiKey")
        .and_then(Value::as_str)
        .is_none_or(|key| key.trim().is_empty())
    {
        return Err("Enter an API key".into());
    }
    if config
        .get("models")
        .and_then(Value::as_object)
        .is_none_or(|models| models.is_empty() || models.keys().any(|id| id.trim().is_empty()))
    {
        return Err("Add at least one MCode model".into());
    }
    Ok(())
}

// dsh_config.rs
pub(crate) fn dsh(id: &str, config: &Value) -> Result<(), String> {
    if id.is_empty()
        || id == "deepseek-official"
        || id.starts_with('-')
        || id.ends_with('-')
        || id.contains("--")
        || id
            .chars()
            .any(|c| !c.is_ascii_lowercase() && !c.is_ascii_digit() && c != '-')
    {
        return Err("DeepSeek Harness provider ids must be lowercase hyphenated identifiers; deepseek-official is reserved".into());
    }
    if !matches!(
        config["api"].as_str(),
        Some("openai-completions" | "openai-responses" | "anthropic-messages")
    ) {
        return Err("Select a supported DeepSeek Harness API protocol".into());
    }
    if !config
        .pointer("/options/baseURL")
        .and_then(Value::as_str)
        .and_then(|url| url::Url::parse(url).ok())
        .is_some_and(|url| matches!(url.scheme(), "http" | "https") && url.host_str().is_some())
    {
        return Err("Enter a valid DeepSeek Harness endpoint URL".into());
    }
    if config
        .pointer("/options/apiKey")
        .and_then(Value::as_str)
        .is_none_or(|key| key.trim().is_empty())
        && config
            .get("apiKeyEnv")
            .and_then(Value::as_str)
            .is_none_or(str::is_empty)
    {
        return Err("Enter an API key or retain a native credential reference".into());
    }
    let Some(models) = config["models"]
        .as_object()
        .filter(|models| !models.is_empty())
    else {
        return Err("Add at least one DeepSeek Harness model".into());
    };
    for (id, model) in models {
        if id.trim().is_empty() || !model.is_object() {
            return Err("Invalid DeepSeek Harness model".into());
        }
        for field in ["context", "output"] {
            if model
                .pointer(&format!("/limit/{field}"))
                .is_some_and(|value| !value.is_null() && value.as_u64().is_none_or(|n| n == 0))
            {
                return Err("Model capacities must be positive integers".into());
            }
        }
    }
    Ok(())
}

// kimi_config.rs
pub(crate) fn kimi(id: &str, config: &Value) -> Result<(), String> {
    if id.trim().is_empty() || id.chars().any(char::is_control) {
        return Err("Enter a Kimi Code provider key".into());
    }
    let provider = &config["provider"];
    if !matches!(
        provider.get("type").and_then(Value::as_str),
        Some("kimi" | "openai" | "openai_responses" | "anthropic" | "google-genai" | "vertexai")
    ) {
        return Err("Select a supported Kimi Code provider type".into());
    }
    if provider.get("base_url").is_some_and(|base| {
        !base.as_str().is_some_and(|base| {
            url::Url::parse(base).is_ok_and(|url| {
                matches!(url.scheme(), "http" | "https") && url.host_str().is_some()
            })
        })
    }) {
        return Err("Enter a valid Kimi Code endpoint URL".into());
    }
    // Kimi refreshes native OAuth credentials; references must survive provider edits.
    if provider
        .get("api_key")
        .and_then(Value::as_str)
        .is_none_or(|key| key.trim().is_empty())
        && provider
            .pointer("/oauth/key")
            .and_then(Value::as_str)
            .is_none_or(str::is_empty)
        && provider
            .get("api_key_env")
            .and_then(Value::as_str)
            .is_none_or(|value| value.trim().is_empty())
        && provider
            .get("env")
            .and_then(Value::as_object)
            .is_none_or(|env| {
                ![
                    "KIMI_API_KEY",
                    "ANTHROPIC_API_KEY",
                    "OPENAI_API_KEY",
                    "GOOGLE_API_KEY",
                    "VERTEXAI_API_KEY",
                ]
                .iter()
                .any(|key| {
                    env.get(*key)
                        .and_then(Value::as_str)
                        .is_some_and(|value| !value.trim().is_empty())
                })
            })
    {
        return Err("Enter an API key or keep the existing Kimi OAuth reference".into());
    }
    if provider.get("api_key_env").is_some()
        && (provider.get("oauth").is_some()
            || provider
                .get("api_key")
                .and_then(Value::as_str)
                .is_some_and(|key| !key.is_empty()))
    {
        return Err("api_key_env cannot be combined with api_key or OAuth".into());
    }
    let models = config
        .get("models")
        .and_then(Value::as_object)
        .filter(|models| !models.is_empty())
        .ok_or("Kimi Code 至少需要一个模型")?;
    for (key, model) in models {
        if key.trim().is_empty()
            || model
                .get("model")
                .and_then(Value::as_str)
                .is_none_or(|name| name.trim().is_empty())
            || model
                .get("max_context_size")
                .and_then(Value::as_u64)
                .is_none_or(|size| size == 0 || size > i64::MAX as u64)
            || model
                .get("provider")
                .is_some_and(|value| value.as_str() != Some(id))
        {
            return Err("Kimi Code models need a key, model ID, positive context size and matching provider".into());
        }
        // Validate the shape, not Kimi's evolving capability vocabulary. Capabilities
        // outside the editor (such as audio/video) are passed through without changes.
        for pointer in ["/capabilities", "/overrides/capabilities"] {
            if model.pointer(pointer).is_some_and(|caps| {
                caps.as_array()
                    .is_none_or(|caps| caps.iter().any(|cap| !cap.is_string()))
            }) {
                return Err("Invalid Kimi Code model capabilities".into());
            }
        }
    }
    Ok(())
}

// qoder_models.rs
fn default_model(provider: &Value) -> Option<&str> {
    provider
        .get("model")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .or_else(|| {
            provider
                .get("models")?
                .as_array()?
                .first()?
                .get("model")?
                .as_str()
        })
}
pub(crate) fn qoder(id: &str, provider: &Value) -> Result<(), String> {
    let invalid = |message: &str| message.to_owned();
    if id.is_empty()
        || !id.starts_with(|character: char| character.is_ascii_alphanumeric())
        || !id.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | '-')
        })
        || matches!(id, "qoder" | "constructor" | "prototype")
    {
        return Err(invalid(
            "Provider ID must start with a letter or digit and contain only letters, digits, '.', '_' or '-'; reserved IDs are not allowed",
        ));
    }
    let object = provider
        .as_object()
        .ok_or_else(|| invalid("Qoder provider must be an object"))?;
    for (field, options) in [
        (
            "type",
            &["openai-compatible", "alibaba", "aliyun-bailian"][..],
        ),
        ("protocol", &["openai", "openai-responses", "anthropic"][..]),
        ("authType", &["bearer", "api-key"][..]),
    ] {
        if object
            .get(field)
            .is_some_and(|value| !value.as_str().is_some_and(|value| options.contains(&value)))
        {
            return Err(invalid(&format!("Select a supported Qoder {field}")));
        }
    }
    let url = object
        .get("baseUrl")
        .and_then(Value::as_str)
        .and_then(|value| url::Url::parse(value).ok());
    if !url.is_some_and(|url| {
        matches!(url.scheme(), "http" | "https")
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
    }) {
        return Err(invalid(
            "Enter an HTTP(S) base URL without credentials, query parameters or a fragment",
        ));
    }
    let key = object
        .get("apiKey")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            invalid(
                "Enter an API key, an environment reference, or an empty key for a local service",
            )
        })?;
    if key.chars().any(char::is_control)
        || (matches!(
            object.get("type").and_then(Value::as_str),
            Some("alibaba" | "aliyun-bailian")
        ) && key.trim().is_empty())
    {
        return Err(invalid("Enter a valid API key"));
    }
    for field in [
        "image",
        "contextWindow",
        "maxOutputTokens",
        "temperature",
        "top_p",
        "topP",
        "top_k",
        "topK",
        "thinking",
        "reasoning",
        "generation",
        "preserve_thinking",
        "preserveThinking",
    ] {
        if object.contains_key(field) {
            return Err(invalid(&format!(
                "Qoder does not support provider-level '{field}'; configure model capabilities and token limits on each model"
            )));
        }
    }
    let mut ids = HashSet::new();
    if let Some(models) = object.get("models") {
        for model in models
            .as_array()
            .ok_or_else(|| invalid("Qoder models must be an array"))?
        {
            let model_object = model
                .as_object()
                .ok_or_else(|| invalid("Each Qoder model must be an object"))?;
            let id = model
                .get("model")
                .and_then(Value::as_str)
                .filter(|value| {
                    !value.trim().is_empty()
                        && value.trim() == *value
                        && !value.chars().any(char::is_control)
                })
                .ok_or_else(|| invalid("Enter a model ID"))?;
            if !ids.insert(id) {
                return Err(invalid("Model IDs must be unique within a provider"));
            }
            for field in ["contextWindow", "maxOutputTokens"] {
                if model_object.get(field).is_some_and(|value| {
                    !value
                        .as_u64()
                        .is_some_and(|value| value > 0 && value <= 9_007_199_254_740_991)
                }) {
                    return Err(invalid("Model token limits must be positive integers"));
                }
            }
            for field in [
                "maxTokens",
                "temperature",
                "top_p",
                "topP",
                "top_k",
                "topK",
                "thinking",
                "reasoning",
                "generation",
                "preserve_thinking",
                "preserveThinking",
            ] {
                if model_object.contains_key(field) {
                    return Err(invalid(&format!(
                        "Qoder does not support model-level '{field}'; use maxOutputTokens and capabilities instead"
                    )));
                }
            }
            if let Some(capabilities) = model.get("capabilities") {
                let capabilities = capabilities
                    .as_object()
                    .ok_or_else(|| invalid("Model capabilities must be an object"))?;
                for field in ["tools", "vision", "cacheControl"] {
                    if capabilities
                        .get(field)
                        .is_some_and(|value| !value.is_boolean())
                    {
                        return Err(invalid("Model capability switches must be boolean"));
                    }
                }
                if let Some(thinking) = capabilities.get("thinking") {
                    let thinking = thinking
                        .as_object()
                        .ok_or_else(|| invalid("Thinking capabilities must be an object"))?;
                    if !thinking
                        .get("modes")
                        .and_then(Value::as_array)
                        .is_some_and(|modes| {
                            modes
                                .iter()
                                .all(|mode| matches!(mode.as_str(), Some("enabled" | "adaptive")))
                        })
                    {
                        return Err(invalid("Choose valid thinking modes: enabled or adaptive"));
                    }
                }
            }
        }
    }
    if default_model(provider)
        .is_none_or(|model| model.trim().is_empty() || model.chars().any(char::is_control))
    {
        return Err(invalid(
            "Add at least one model or specify a default model ID",
        ));
    }
    Ok(())
}

// codebuddy_config.rs
fn is_env_reference(value: &str) -> bool {
    value.contains("${")
}
pub(crate) fn codebuddy(id: &str, config: &Value) -> Result<(), String> {
    if id.trim().is_empty() || id.trim() != id || id.chars().any(char::is_control) {
        return Err("Enter a CodeBuddy model ID without leading or trailing spaces".into());
    }
    if !config.is_object() {
        return Err("CodeBuddy model configuration must be a JSON object".into());
    }
    let url = config
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default();
    let valid_url = is_env_reference(url)
        || url::Url::parse(url)
            .is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.host_str().is_some());
    if !valid_url {
        return Err("Enter a valid CodeBuddy endpoint URL".into());
    }
    for field in ["name", "vendor", "apiKey", "api"] {
        if config.get(field).is_some_and(|value| !value.is_string()) {
            return Err(format!(
                "CodeBuddy model field \"{field}\" must be a string"
            ));
        }
    }
    for field in ["maxInputTokens", "maxOutputTokens"] {
        if config
            .get(field)
            .is_some_and(|value| value.as_u64().is_none_or(|n| n == 0))
        {
            return Err(format!(
                "CodeBuddy model field \"{field}\" must be a positive integer"
            ));
        }
    }
    for field in ["supportsToolCall", "supportsImages", "supportsReasoning"] {
        if config.get(field).is_some_and(|value| !value.is_boolean()) {
            return Err(format!(
                "CodeBuddy model field \"{field}\" must be true or false"
            ));
        }
    }
    Ok(())
}

// workbuddy_config.rs
fn model_id(model: &Value) -> Option<&str> {
    model
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty())
}
pub(crate) fn workbuddy(config: &Value) -> Result<(), String> {
    let Some(models) = config.get("models").and_then(Value::as_array) else {
        return Err("Add at least one WorkBuddy model".into());
    };
    if models.is_empty() {
        return Err("Add at least one WorkBuddy model".into());
    }
    let mut seen = std::collections::HashSet::new();
    for model in models {
        let Some(id) = model_id(model) else {
            return Err("Every WorkBuddy model needs a model ID".into());
        };
        if !seen.insert(id) {
            return Err(format!("Duplicate WorkBuddy model ID '{id}'"));
        }
        let url = model
            .get("url")
            .or_else(|| config.get("url"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim();
        // `${VAR}` 形式由 WorkBuddy 启动时展开，这里放行。
        if !url.contains("${")
            && !url::Url::parse(url).is_ok_and(|url| {
                matches!(url.scheme(), "http" | "https") && url.host_str().is_some()
            })
        {
            return Err("Enter a valid WorkBuddy endpoint URL".into());
        }
    }
    Ok(())
}

// omp_config.rs
const APIS: &[&str] = &[
    "openai-completions",
    "openai-responses",
    "openai-codex-responses",
    "azure-openai-responses",
    "anthropic-messages",
    "bedrock-converse-stream",
    "google-generative-ai",
    "google-gemini-cli",
    "google-vertex",
    "openrouter-decisions",
    "openai-decisions",
    "workers-ai-systemone",
    "typesafe",
];

/// Runner APIs a single model may also name (omp's `RUNNER_API_KINDS`, minus web search).
const MODEL_ONLY_APIS: &[&str] = &[
    "openai-images",
    "openrouter-images",
    "xai-tts",
    "openai-speech",
    "openai-embeddings",
    "openrouter-rerank",
    "openrouter-video",
    "openai-transcriptions",
];

fn invalid_provider() -> String {
    "Oh My Pi 供应商或模型字段格式无效".into()
}

fn check_type(node: &Value, keys: &[&str], check: impl Fn(&Value) -> bool) -> Result<(), String> {
    for key in keys {
        if node.get(key).is_some_and(|v| !check(v)) {
            return Err(invalid_provider());
        }
    }
    Ok(())
}

fn string_map(v: &Value) -> bool {
    v.as_object()
        .is_some_and(|m| m.values().all(Value::is_string))
}

fn check_common(node: &Value, apis: &[&[&str]]) -> Result<(), String> {
    if !node.is_object() {
        return Err(invalid_provider());
    }
    check_type(node, &["baseUrl", "apiKey"], |v| {
        v.as_str().is_some_and(|s| !s.is_empty())
    })?;
    check_type(node, &["api"], |v| {
        v.as_str()
            .is_some_and(|s| apis.iter().any(|list| list.contains(&s)))
    })?;
    check_type(node, &["headers"], string_map)?;
    if let Some(compat) = node.get("compat") {
        check_compat(compat)?;
        if let Some(when_thinking) = compat.get("whenThinking") {
            check_compat(when_thinking)?;
        }
    }
    Ok(())
}

/// Enumerated `compat` fields, as omp v18.12's models.yml schema lists them. A Pi value
/// such as `thinkingFormat: deepseek` would make omp drop every custom provider.
const COMPAT_ENUMS: &[(&str, &[&str])] = &[
    ("maxTokensField", &["max_completion_tokens", "max_tokens"]),
    (
        "reasoningContentField",
        &["reasoning_content", "reasoning", "reasoning_text"],
    ),
    (
        "thinkingFormat",
        &["openai", "openrouter", "zai", "qwen", "qwen-chat-template"],
    ),
    ("cacheControlFormat", &["anthropic"]),
    ("toolStrictMode", &["all_strict", "none"]),
    (
        "streamMarkupHealingPattern",
        &["kimi", "dsml", "qwen", "thinking"],
    ),
    ("promptCacheMode", &["none", "automatic", "explicit"]),
];

fn check_compat(compat: &Value) -> Result<(), String> {
    if !compat.is_object() {
        return Err(invalid_provider());
    }
    check_type(
        compat,
        &[
            "supportsStore",
            "supportsDeveloperRole",
            "supportsReasoningEffort",
            "supportsUsageInStreaming",
            "requiresToolResultName",
            "requiresMistralToolIds",
            "requiresAssistantAfterToolResult",
            "requiresThinkingAsText",
            "supportsStrictMode",
        ],
        Value::is_boolean,
    )?;
    for (key, allowed) in COMPAT_ENUMS {
        check_type(compat, &[key], |v| {
            v.as_str().is_some_and(|s| allowed.contains(&s))
        })?;
    }
    if let Some(map) = compat.get("reasoningEffortMap") {
        if !map.is_object() {
            return Err(invalid_provider());
        }
        // omp declares these six levels and keeps any other key as is.
        check_type(
            map,
            &["minimal", "low", "medium", "high", "xhigh", "max"],
            Value::is_string,
        )?;
    }
    Ok(())
}

/// `discovery.type` values omp v18.12 accepts.
const DISCOVERY_TYPES: &[&str] = &[
    "ollama",
    "llama.cpp",
    "lm-studio",
    "openai-models-list",
    "proxy",
    "litellm",
    "apple-foundation-models",
];

/// Validate the one node CC Switch writes. Other providers in the file are never judged.
pub(crate) fn omp(id: &str, node: &Value) -> Result<(), String> {
    if id.trim().is_empty() {
        return Err(invalid_provider());
    }
    check_common(node, &[APIS])?;
    check_type(node, &["auth"], |v| {
        matches!(v.as_str(), Some("apiKey" | "none" | "oauth"))
    })?;
    check_type(
        node,
        &["authHeader", "disableStrictTools"],
        Value::is_boolean,
    )?;
    let models = match node.get("models") {
        None => &[] as &[Value],
        Some(v) => v.as_array().ok_or_else(invalid_provider)?.as_slice(),
    };
    if models.is_empty() {
        // An override-only node must still override something (omp's own rule).
        let overrides = [
            "baseUrl",
            "headers",
            "apiKey",
            "compat",
            "disableStrictTools",
            "guardrailIdentifier",
            "requestMetadata",
            "remoteCompaction",
            "discovery",
        ];
        if !overrides.iter().any(|k| {
            node.get(k).is_some_and(|value| match value {
                Value::Bool(b) => *b,
                Value::String(s) => !s.is_empty(),
                _ => !value.is_null(),
            })
        }) && node.get("auth").and_then(Value::as_str) != Some("none")
            && node
                .get("modelOverrides")
                .and_then(Value::as_object)
                .is_none_or(serde_json::Map::is_empty)
        {
            return Err(invalid_provider());
        }
    } else if node.get("baseUrl").is_none()
        || (node.get("apiKey").is_none()
            && !matches!(
                node.get("auth").and_then(Value::as_str),
                Some("none" | "oauth")
            ))
    {
        return Err(invalid_provider());
    }
    for model in models {
        check_common(model, &[APIS, MODEL_ONLY_APIS])?;
        if model
            .get("id")
            .and_then(Value::as_str)
            .is_none_or(str::is_empty)
            || (model.get("api").is_none() && node.get("api").is_none())
        {
            return Err(invalid_provider());
        }
        check_type(model, &["input"], |v| {
            v.as_array().is_some_and(|a| {
                a.iter()
                    .all(|v| matches!(v.as_str(), Some("text" | "image")))
            })
        })?;
        check_type(model, &["contextWindow", "maxTokens"], |v| {
            v.as_f64().is_some_and(|n| n > 0.0)
        })?;
        if let Some(cost) = model.get("cost") {
            if !cost.is_object()
                || ["input", "output", "cacheRead", "cacheWrite"]
                    .iter()
                    .any(|k| cost.get(k).is_none_or(|v| !v.is_number()))
            {
                return Err(invalid_provider());
            }
        }
    }
    // Proxy discovery supplies its API at runtime, as in omp's native validator.
    if let Some(discovery) = node.get("discovery") {
        let kind = discovery.get("type").and_then(Value::as_str);
        if !kind.is_some_and(|kind| DISCOVERY_TYPES.contains(&kind))
            || (kind != Some("proxy") && node.get("api").is_none())
            || (discovery.get("injectV1").is_some() && kind != Some("openai-models-list"))
        {
            return Err(invalid_provider());
        }
        check_type(discovery, &["injectV1"], Value::is_boolean)?;
        check_type(discovery, &["timeoutMs"], |v| {
            v.as_f64().is_some_and(|n| n > 0.0 && n.is_finite())
        })?;
    }
    Ok(())
}

// claude_desktop_config.rs
pub(crate) fn is_claude_safe_model_id(model: &str) -> bool {
    let normalized = model.trim().to_ascii_lowercase();
    if normalized.contains("[1m]") {
        return false;
    }

    let Some(route_tail) = normalized
        .strip_prefix("anthropic/claude-")
        .or_else(|| normalized.strip_prefix("claude-"))
    else {
        return false;
    };

    // 角色前缀后必须还有实际模型标识，拒绝 claude-sonnet- 这类退化值
    // （否则会写入 profile 并触发 Claude Desktop fail-all 拒收整组）。
    // Claude Desktop 1.12603.1+ 的 fail-all validator 角色白名单已纳入 fable
    // （app.asar 内 ["sonnet","opus","haiku","fable","mythos"]），故 claude-fable-*
    // 可安全写入 profile。mythos 官方未公开发布，暂不暴露给用户。
    ["sonnet-", "opus-", "haiku-", "fable-"]
        .iter()
        .any(|prefix| {
            route_tail
                .strip_prefix(prefix)
                .is_some_and(|rest| !rest.is_empty())
        })
}

// zcode_config.rs
pub(crate) fn api_type_for_kind(kind: &str) -> &'static str {
    match kind {
        "openai-compatible" => "openai-chat-completions",
        "openai" => "openai-responses",
        // anthropic 是 ZCode 预设的默认 kind；未知值也按 anthropic 处理
        _ => "anthropic-messages",
    }
}

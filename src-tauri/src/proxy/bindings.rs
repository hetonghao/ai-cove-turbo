use super::{
    AxumRequest, HeaderMap, Method, ProxyState, StatusCode, Uri, header, is_responses_path,
    is_websocket_upgrade,
};
use crate::routing::{ApiFormat, LOCAL_PREFIX};
use std::sync::Arc;

pub(super) type Rejection = (StatusCode, &'static str);
const AUTH_ERROR: Rejection = (
    StatusCode::UNAUTHORIZED,
    "Invalid or expired Turbo binding. 本机接入验证失败。请在 Turbo「配置 → 智能体」中检查接入状态，确认已接管后重启对应客户端。",
);
const WRONG_ENDPOINT: Rejection = (
    StatusCode::BAD_REQUEST,
    "Model is not assigned to this API endpoint",
);
const CREDENTIALS: [&str; 3] = ["authorization", "x-api-key", "x-goog-api-key"];

fn credential_parameter(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "key"
            | "api_key"
            | "api-key"
            | "apikey"
            | "token"
            | "access_token"
            | "authorization"
            | "x-api-key"
            | "x-goog-api-key"
    )
}

fn remove_client_credentials(headers: &mut HeaderMap) {
    for name in CREDENTIALS.into_iter().chain([
        "api-key",
        "openai-api-key",
        "x-openai-api-key",
        "proxy-authorization",
        "cookie",
        "x-forwarded-authorization",
        "x-auth-token",
    ]) {
        headers.remove(name);
    }
}

fn prepare_local_request(state: &ProxyState, request: &mut AxumRequest) -> Result<(), Rejection> {
    let uri = request.uri();
    let target = super::resolve_target(&state.upstream, uri);
    if !state.is_cove()
        || !matches!(target.path(), "/v1" | "/v1beta")
            && !target.path().starts_with("/v1/")
            && !target.path().starts_with("/v1beta/")
    {
        return Err(WRONG_ENDPOINT);
    }
    if let Some(query) = uri.query() {
        // Keep unrelated parameters byte-for-byte, including Gemini's alt=sse.
        let filtered = query
            .split('&')
            .filter(|field| {
                !url::form_urlencoded::parse(field.as_bytes())
                    .any(|(k, _)| credential_parameter(&k))
            })
            .collect::<Vec<_>>()
            .join("&");
        if filtered != query {
            let path = uri.path();
            let next = if filtered.is_empty() {
                path.to_owned()
            } else {
                format!("{path}?{filtered}")
            };
            *request.uri_mut() = next.parse::<Uri>().map_err(|_| WRONG_ENDPOINT)?;
        }
    }
    remove_client_credentials(request.headers_mut());
    Ok(())
}

fn credentials(headers: &HeaderMap) -> impl Iterator<Item = &str> {
    CREDENTIALS
        .into_iter()
        .flat_map(|name| headers.get_all(name).iter())
        .map(|v| v.to_str().unwrap_or(""))
        .map(|v| v.strip_prefix("Bearer ").unwrap_or(v))
}

pub(super) fn path_format(path: &str) -> Option<(ApiFormat, Option<&str>)> {
    match path {
        p if is_responses_path(p) || p == "/v1/responses/compact" => {
            Some((ApiFormat::OpenAiResponses, None))
        }
        "/v1/chat/completions" => Some((ApiFormat::OpenAiChat, None)),
        "/v1/messages" | "/v1/messages/count_tokens" => Some((ApiFormat::Anthropic, None)),
        _ => {
            let (model, operation) = path.strip_prefix("/v1beta/models/")?.rsplit_once(':')?;
            if !matches!(
                operation,
                "generateContent" | "streamGenerateContent" | "countTokens"
            ) || !ApiFormat::GeminiNative.accepts_model(model)
            {
                return None;
            }
            Some((ApiFormat::GeminiNative, Some(model)))
        }
    }
}

// A URL prefix selects a binding, but only its local credential authorizes use.
pub(super) fn resolve(state: &mut ProxyState, request: &mut AxumRequest) -> Result<(), Rejection> {
    let uri = request.uri();
    let query = uri.query().unwrap_or_default();
    let mut auth = credentials(request.headers());
    let first = auth.next();
    let Some(rest) = uri.path().strip_prefix("/t/") else {
        if first
            .into_iter()
            .chain(auth)
            .any(|v| v.contains(LOCAL_PREFIX))
            || url::form_urlencoded::parse(query.as_bytes()).any(|(_, v)| v.contains(LOCAL_PREFIX))
        {
            return Err(AUTH_ERROR);
        }
        if state.registry.has_key_store() {
            prepare_local_request(state, request)?;
        }
        return Ok(());
    };
    if state.registry.transitioning() {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            "Turbo 正在切换接入，请稍后重试",
        ));
    }
    let (id, suffix) = rest.split_once('/').ok_or(AUTH_ERROR)?;
    let binding = state.registry.find(id).ok_or(AUTH_ERROR)?;
    if auth.next().is_some() || !binding.accepts(first.unwrap_or_default()) {
        return Err(AUTH_ERROR);
    }
    drop(auth);
    let path = format!("/{suffix}");
    let is_ws = is_websocket_upgrade(request.headers());
    if is_ws {
        if !is_responses_path(&path)
            || request.method() != Method::GET
            || !binding.websockets
            || !binding.source.is_preset()
            || !binding.native
                && !binding
                    .models
                    .iter()
                    .any(|(_, f)| *f == ApiFormat::OpenAiResponses)
        {
            return Err(WRONG_ENDPOINT);
        }
    } else if !(request.method() == Method::GET
        && (path == "/v1/models"
            || (path == "/v1beta/models" && (binding.native || !binding.genai_models.is_empty())))
        || request.method() == Method::POST && path_format(&path).is_some())
    {
        return Err(WRONG_ENDPOINT);
    }
    if request.headers().contains_key(header::CONTENT_ENCODING) {
        return Err((
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Managed requests require an unencoded body",
        ));
    }
    if url::form_urlencoded::parse(query.as_bytes())
        .any(|(k, v)| credential_parameter(&k) || v.contains(LOCAL_PREFIX))
    {
        return Err(AUTH_ERROR);
    }
    let next = if query.is_empty() {
        path
    } else {
        format!("{path}?{query}")
    };
    *request.uri_mut() = next.parse::<Uri>().map_err(|_| WRONG_ENDPOINT)?;
    let headers = request.headers_mut();
    headers.insert(
        header::ACCEPT_ENCODING,
        header::HeaderValue::from_static("identity"),
    );
    remove_client_credentials(headers);
    for key in ["x-ai-cove-client", "x-ai-cove-client-version"] {
        headers.remove(key);
    }
    if headers
        .values()
        .any(|v| v.to_str().is_ok_and(|v| v.contains(LOCAL_PREFIX)))
    {
        return Err(AUTH_ERROR);
    }
    state.upstream = format!("{}/v1", binding.source.root)
        .parse()
        .map_err(|_| WRONG_ENDPOINT)?;
    state.ai_cove_private_websocket_zstd = binding.source.is_preset();
    state.capability_probe.enabled = state.ai_cove_private_websocket_zstd;
    state.capability_probe.identity.clone_from(&binding.version);
    state.binding = Some(Arc::clone(&binding));
    Ok(())
}

// Deriving a typed envelope also rejects duplicate model or continuation keys.
#[derive(serde::Deserialize)]
struct Envelope {
    model: Option<String>,
    previous_response_id: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
}

pub(super) fn valid_frame(
    binding: &crate::routing::Binding,
    bytes: &[u8],
    previous_model: Option<&str>,
) -> bool {
    let Ok(frame) = serde_json::from_slice::<Envelope>(bytes) else {
        return false;
    };
    let previous = frame.previous_response_id.as_deref();
    let Some(model) = frame
        .model
        .as_deref()
        .or_else(|| previous.and(previous_model))
    else {
        return false;
    };
    frame.kind.as_deref() == Some("response.create")
        && binding.allows(model, ApiFormat::OpenAiResponses)
        && previous.is_none_or(|id| {
            binding.can_resume(model, id) && previous_model.is_none_or(|old| old == model)
        })
}

pub(super) fn validate(
    state: &ProxyState,
    path: &str,
    model: &mut Option<String>,
    body: &[u8],
) -> Result<(), Rejection> {
    let Some(binding) = &state.binding else {
        return Ok(());
    };
    if binding.native && matches!(path, "/v1/models" | "/v1beta/models") {
        return Ok(());
    }
    let (api, from_path) = path_format(path).ok_or(WRONG_ENDPOINT)?;
    let envelope = serde_json::from_slice::<Envelope>(body).map_err(|_| WRONG_ENDPOINT)?;
    if envelope.model.as_deref() != model.as_deref() {
        return Err(WRONG_ENDPOINT);
    }
    if let Some(id) = from_path {
        if model.as_deref().is_some_and(|v| v != id) {
            return Err(WRONG_ENDPOINT);
        }
        *model = Some(id.to_owned());
    }
    if !model.as_deref().is_some_and(|m| binding.allows(m, api)) {
        return Err(WRONG_ENDPOINT);
    }
    if let Some(id) = envelope.previous_response_id
        && !(api == ApiFormat::OpenAiResponses
            && model.as_deref().is_some_and(|m| binding.can_resume(m, &id)))
    {
        return Err((
            StatusCode::BAD_REQUEST,
            "Unknown response for this model and binding",
        ));
    }
    Ok(())
}

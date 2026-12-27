//! Inspect the same native sections we edit. Paths into documents and credentials
//! never cross IPC. A provider's label alone is not evidence that it uses AI Cove.
use super::{Agent, ApiFormat, BTreeMap, Document, Kind, Path, PathBuf, Result, Serialize, Value};
use crate::routing::{LOCAL_PREFIX, document::YamlFile};
use std::collections::BTreeSet;
mod references;
mod removal;

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::routing) enum Route {
    Direct,
    Turbo,
}

#[derive(PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Reasoning {
    reasoning_levels: Vec<String>,
    reasoning: Option<String>,
}

impl Reasoning {
    fn read(app: Agent, model: &Value) -> Option<Self> {
        // Native documents can contain secrets. Return only known effort names,
        // never map values, descriptions, or the original configuration.
        let mut levels = Vec::new();
        let mut push = |name: &str| {
            if matches!(
                name,
                "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max" | "ultra"
            ) && !levels.iter().any(|e| e == name)
            {
                levels.push(name.to_owned());
            }
        };
        let declared = [
            "supported_reasoning_levels",
            "supportedReasoningLevels",
            "reasoningLevels",
            "reasoningEfforts",
        ]
        .iter()
        .find_map(|key| model.get(*key));
        match declared {
            Some(Value::Array(rows)) => {
                for row in rows {
                    if let Some(level) = row.as_str().or_else(|| row.get("effort")?.as_str()) {
                        push(level);
                    }
                }
            }
            Some(Value::Object(map)) => {
                for (level, value) in map {
                    if value.is_string() {
                        push(level);
                    }
                }
            }
            None if app == Agent::Pi => levels = super::pi::reasoning_levels(model),
            _ => return None,
        }
        if levels.is_empty() {
            return None;
        }
        let reasoning = text(
            model,
            &[
                "/default_reasoning_level",
                "/defaultReasoningLevel",
                "/defaultReasoningEffort",
                "/reasoning",
            ],
        )
        .filter(|default| levels.iter().any(|e| e == default))
        .map(str::to_owned);
        Some(Self {
            reasoning_levels: levels,
            reasoning,
        })
    }
}

#[derive(Serialize)]
pub(crate) struct ProviderSummary {
    name: String,
    origin: Option<String>,
    pub(in crate::routing) models: Vec<String>,
    profiles: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(in crate::routing) route: Option<Route>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub(in crate::routing) formats: BTreeMap<String, ApiFormat>,
    #[serde(
        rename = "reasoningByModel",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    reasoning_by_model: BTreeMap<String, Reasoning>,
    #[serde(skip)]
    id: String,
    #[serde(skip)]
    locations: Vec<(PathBuf, Vec<String>)>,
}

impl ProviderSummary {
    pub(in crate::routing) fn candidate(&self, name: &str, source: &str) -> super::Candidate {
        let mut item =
            super::Candidate::from_entry(crate::routing::PRESET, name, &Value::Null, source);
        item.api_format = self.formats.get(name).copied();
        if let Some(efforts) = self.reasoning_by_model.get(name) {
            item.reasoning_levels.clone_from(&efforts.reasoning_levels);
            item.reasoning.clone_from(&efforts.reasoning);
        }
        item
    }
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct DefaultOptions {
    missing_default: bool,
    default_choices: Vec<String>,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::routing) struct Inspection {
    pub providers: Vec<ProviderSummary>,
    pub default_model: Option<String>,
    // Used only to disclose an explicit change of provider in the default
    // preview. Never treat this as an AI Cove model or removal candidate.
    #[serde(skip)]
    pub other_default: Option<String>,
    #[serde(flatten)]
    defaults: DefaultOptions,
    pub official_login: bool,
    pub external_key: bool,
    #[serde(skip)]
    pub mixed_auth: bool,
    #[serde(skip)]
    pub links: Vec<Link>,
    #[serde(skip)]
    pub keys: BTreeSet<String>,
}

// A saved credential requires the URL and its authentication field to move together.
pub(in crate::routing) struct Link {
    pub file: PathBuf,
    pub field: Vec<String>,
    pub route: Route,
    pub suffix: String,
    pub auth: Option<Vec<String>>,
}

fn text<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|key| {
        value
            .pointer(key)?
            .as_str()
            .map(str::trim)
            .map(|s| s.trim_matches(['\'', '"']))
            .filter(|s| !s.is_empty())
    })
}
fn safe_label(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 512
        && !value.contains(LOCAL_PREFIX)
        && !value.starts_with("sk-")
        && !value.contains("://")
        && !value.chars().any(char::is_control)
}
fn entries<'a>(root: &'a Value, pointer: &str) -> impl Iterator<Item = (&'a String, &'a Value)> {
    root.pointer(pointer)
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
}
fn model_entries(value: Option<&Value>) -> Vec<(&str, &Value)> {
    match value {
        Some(Value::Object(map)) => map.iter().map(|(k, v)| (k.as_str(), v)).collect(),
        Some(Value::Array(values)) => values
            .iter()
            .filter_map(|v| {
                Some((
                    v.as_str()
                        .or_else(|| text(v, &["/id", "/modelId", "/model", "/name"]))?,
                    v,
                ))
            })
            .collect(),
        Some(v @ Value::String(s)) => vec![(s.as_str(), v)],
        _ => vec![],
    }
}

pub(crate) fn is_cove_address(raw: &str) -> bool {
    endpoint(raw, "http://127.0.0.1:44175", Agent::Codex)
        .is_some_and(|(route, _)| route == Route::Direct)
}

fn endpoint(raw: &str, local: &str, app: Agent) -> Option<(Route, String)> {
    if raw.contains(['%', '\\', '?', '#']) || raw.split('/').any(|c| matches!(c, "." | "..")) {
        return None;
    }
    let url = url::Url::parse(raw).ok()?;
    if !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    let mut suffix = url.path();
    let route = if url.scheme() == "https"
        && url.port().is_none()
        && matches!(
            url.host_str()?.trim_end_matches('.'),
            "api.ai-cove.com" | "long-api.ai-cove.com" | "ai-cove.com"
        ) {
        Route::Direct
    } else {
        let listener = url::Url::parse(local).ok()?;
        if url.scheme() != "http"
            || !matches!(url.host_str()?, "localhost" | "127.0.0.1" | "[::1]")
            || url.port() != listener.port()
        {
            return None;
        }
        suffix = suffix
            .strip_prefix(&format!("/t/{}", app.native_id()))
            .unwrap_or(suffix);
        Route::Turbo
    };
    let suffix = suffix.trim_end_matches('/');
    matches!(
        suffix,
        "" | "/v1" | "/v1beta" | "/v1/chat/completions" | "/v1/messages" | "/v1/responses"
    )
    .then(|| (route, suffix.to_owned()))
}

fn format_for(app: Agent, value: &Value) -> Option<ApiFormat> {
    use ApiFormat::{Anthropic, GeminiNative, OpenAiChat, OpenAiResponses};
    let raw = text(
        value,
        &[
            "/config/api/type",
            "/wireApi",
            "/wire_api",
            "/wireProtocol",
            "/api_backend",
            "/api_mode",
            "/api",
            "/protocol",
            "/package",
            "/npm",
            "/type",
        ],
    );
    if let Some(raw) = raw {
        for api in [OpenAiResponses, OpenAiChat, Anthropic, GeminiNative] {
            if api.native_value(app) == Some(raw)
                || api.pi() == raw
                || (app == Agent::Opencode && api.open_code(true) == raw)
            {
                return Some(api);
            }
        }
        if raw == "openai-chat-completions" {
            return Some(OpenAiChat);
        }
        if let Ok(api) = ApiFormat::parse(raw) {
            return Some(api);
        }
    }
    match app {
        Agent::Claude | Agent::ClaudeDesktop => Some(Anthropic),
        Agent::WorkBuddy | Agent::Codebuddy => Some(OpenAiChat),
        Agent::Gemini => Some(GeminiNative),
        Agent::Codex | Agent::GrokBuild => Some(OpenAiResponses),
        _ => None,
    }
}

const BASES: &[&str] = &[
    "/baseUrl",
    "/baseURL",
    "/base_url",
    "/options/baseURL",
    "/settings/baseURL",
];
const KEYS: &[&str] = &[
    "/apiKey",
    "/api_key",
    "/experimental_bearer_token",
    "/options/apiKey",
    "/settings/apiKey",
    "/apiKeyEnv",
    "/env_key",
];

fn path(prefix: &[&str], pointer: &str) -> Vec<String> {
    prefix
        .iter()
        .copied()
        .chain(pointer.split('/').skip(1))
        .map(str::to_owned)
        .collect()
}

struct Reader<'a> {
    app: Agent,
    local: &'a str,
    output: Inspection,
    credentials: Option<Value>,
    read_keys: bool,
    selected: Option<(String, String)>,
}

impl Reader<'_> {
    fn note_key(&mut self, pointer: &str, raw: &str) {
        if !self.read_keys {
            return;
        }
        let resolved = match (self.app, pointer) {
            (Agent::Dsh, "/apiKeyEnv") => self
                .credentials
                .as_ref()
                .and_then(|c| c.get("refs"))
                .and_then(|r| r.get(raw))
                .and_then(Value::as_str)
                .map(str::to_owned),
            (Agent::Codex, "/env_key")
                if !raw.is_empty()
                    && raw.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') =>
            {
                std::env::var(raw).ok()
            }
            _ => Some(raw.to_owned()),
        };
        if let Some(key) = resolved.filter(|key| {
            key.starts_with("sk-")
                && key.len() > 6
                && key.len() <= 2048
                && key.bytes().all(|c| c.is_ascii_graphic())
                && !key.contains(LOCAL_PREFIX)
        }) {
            self.output.keys.insert(key);
        } else if !raw.starts_with(LOCAL_PREFIX) {
            self.output.external_key = true;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn provider(
        &mut self,
        file: &Path,
        prefix: &[&str],
        id: &str,
        label: &str,
        node: &Value,
        bases: &[&str],
        keys: &[&str],
        entries: Vec<(&str, &Value)>,
    ) {
        if node.get("enabled") == Some(&Value::Bool(false)) {
            return;
        }
        let base_pointer = bases.iter().find(|p| text(node, &[p]).is_some()).copied();
        let base = base_pointer.and_then(|p| text(node, &[p]));
        let origin = base
            .and_then(|b| url::Url::parse(b).ok())
            .filter(|u| matches!(u.scheme(), "http" | "https"))
            .map(|u| u.origin().ascii_serialization());
        let detected = base.and_then(|raw| endpoint(raw, self.local, self.app));
        let route = detected.as_ref().map(|(route, _)| *route);
        let auth = keys.iter().find(|p| text(node, &[p]).is_some()).copied();
        if let (Some((route, suffix)), Some(pointer)) = (detected, base_pointer) {
            if let Some(p) = auth
                && let Some(raw) = text(node, &[p])
            {
                self.note_key(p, raw);
            }
            self.output.links.push(Link {
                file: file.to_path_buf(),
                field: path(prefix, pointer),
                route,
                suffix,
                auth: auth.map(|p| path(prefix, p)),
            });
        }
        let mut models = vec![];
        let mut formats = BTreeMap::new();
        let mut reasoning_by_model = BTreeMap::new();
        for (name, model) in entries {
            if !safe_label(name) || models.iter().any(|m| m == name) {
                continue;
            }
            // Pi and OpenCode v2 resolve the model URL before the provider URL.
            if matches!(self.app, Agent::Pi | Agent::Opencode)
                && let [group, provider] = prefix
                && let Some(pointer) = BASES.iter().find(|p| text(model, &[p]).is_some())
            {
                let Some((model_route, suffix)) =
                    text(model, &[pointer]).and_then(|v| endpoint(v, self.local, self.app))
                else {
                    if route.is_some() {
                        self.output.mixed_auth = true;
                    }
                    continue;
                };
                let nested = [*group, *provider, "models", name];
                if route.is_none() {
                    self.provider(
                        file,
                        &nested,
                        id,
                        label,
                        model,
                        BASES,
                        KEYS,
                        vec![(name, model)],
                    );
                    continue;
                }
                let credential = KEYS
                    .iter()
                    .find(|key| text(model, &[key]).is_some())
                    .map_or_else(
                        || auth.map(|p| path(prefix, p)),
                        |pointer| {
                            if let Some(raw) = text(model, &[pointer]) {
                                self.note_key(pointer, raw);
                            }
                            Some(path(&nested, pointer))
                        },
                    );
                self.output.links.push(Link {
                    file: file.to_path_buf(),
                    field: path(&nested, pointer),
                    route: model_route,
                    suffix,
                    auth: credential,
                });
            }
            if let Some(api) = format_for(self.app, model)
                .or_else(|| format_for(self.app, node))
                .or_else(|| (self.app == Agent::Agy).then_some(ApiFormat::GeminiNative))
            {
                formats.insert(name.to_owned(), api);
            }
            if let Some(reasoning) = Reasoning::read(self.app, model) {
                reasoning_by_model.insert(name.to_owned(), reasoning);
            }
            models.push(name.to_owned());
        }
        self.merge(
            file,
            ProviderSummary {
                id: id.to_owned(),
                name: if safe_label(label) {
                    label
                } else {
                    self.app.name()
                }
                .to_owned(),
                origin,
                models,
                formats,
                reasoning_by_model,
                route,
                profiles: vec![],
                locations: vec![(file.to_path_buf(), path(prefix, ""))],
            },
        );
    }

    fn merge(&mut self, file: &Path, mut row: ProviderSummary) {
        if self.app == Agent::Dsh
            && let Some(profile) = file
                .parent()
                .and_then(Path::file_name)
                .and_then(|name| name.to_str())
        {
            row.profiles.push(profile.to_owned());
        }
        if let Some(existing) = self.output.providers.iter_mut().find(|r| {
            r.id == row.id
                && r.name == row.name
                && r.origin == row.origin
                && r.models == row.models
                && r.formats == row.formats
                && r.reasoning_by_model == row.reasoning_by_model
                && r.route == row.route
        }) {
            existing.profiles.extend(row.profiles);
            existing.locations.extend(row.locations);
        } else {
            self.output.providers.push(row);
        }
    }

    fn read(&mut self, file: &Path, root: &Value, catalog: Option<&Value>) {
        match self.app {
            Agent::Claude => {
                let models = [
                    "/model",
                    "/env/ANTHROPIC_MODEL",
                    "/env/ANTHROPIC_DEFAULT_SONNET_MODEL",
                    "/env/ANTHROPIC_DEFAULT_OPUS_MODEL",
                    "/env/ANTHROPIC_DEFAULT_HAIKU_MODEL",
                    "/env/ANTHROPIC_DEFAULT_FABLE_MODEL",
                    "/env/CLAUDE_CODE_SUBAGENT_MODEL",
                ]
                .into_iter()
                .filter_map(|k| text(root, &[k]).map(|v| (v, &Value::Null)))
                .collect::<Vec<_>>();
                if root.pointer("/env/ANTHROPIC_BASE_URL").is_some() || !models.is_empty() {
                    self.provider(
                        file,
                        &[],
                        "claude",
                        self.app.name(),
                        root,
                        &["/env/ANTHROPIC_BASE_URL"],
                        &["/env/ANTHROPIC_AUTH_TOKEN", "/env/ANTHROPIC_API_KEY"],
                        models,
                    );
                    self.select("claude", text(root, &["/model", "/env/ANTHROPIC_MODEL"]));
                }
            }
            Agent::ClaudeDesktop => {
                if root.get("inferenceGatewayBaseUrl").is_some() {
                    self.provider(
                        file,
                        &[],
                        "desktop",
                        self.app.name(),
                        root,
                        &["/inferenceGatewayBaseUrl"],
                        &["/inferenceGatewayApiKey"],
                        model_entries(root.get("inferenceModels")),
                    );
                }
            }
            Agent::Gemini => {
                if root.get("GOOGLE_GEMINI_BASE_URL").is_some() {
                    self.provider(
                        file,
                        &[],
                        "gemini",
                        self.app.name(),
                        root,
                        &["/GOOGLE_GEMINI_BASE_URL"],
                        &["/GEMINI_API_KEY"],
                        model_entries(root.get("GEMINI_MODEL")),
                    );
                    self.select("gemini", text(root, &["/GEMINI_MODEL"]));
                }
            }
            Agent::Agy => self.antigravity(file, root),
            Agent::WorkBuddy | Agent::Codebuddy => {
                for (id, item) in entries(root, "/models") {
                    self.provider(
                        file,
                        &["models", id],
                        id,
                        text(item, &["/vendor", "/name"]).unwrap_or(id),
                        item,
                        &["/url"],
                        KEYS,
                        vec![(id, item)],
                    );
                }
            }
            Agent::ZCode => {
                for (id, rule) in entries(root, "/config/providerConfigRules/providerRules") {
                    self.provider(
                        file,
                        &["config", "providerConfigRules", "providerRules", id],
                        id,
                        text(rule, &["/providerName"]).unwrap_or(id),
                        rule,
                        &["/config/api/baseUrl"],
                        &["/config/access/apiKey"],
                        model_entries(rule.pointer("/config/personalModelIds")),
                    );
                }
            }
            Agent::Codex => self.codex(file, root, catalog),
            _ => self.grouped(file, root),
        }
    }

    fn antigravity(&mut self, file: &Path, root: &Value) {
        // CC Switch v4.0.63 agy_config.rs:324–360,445–457. An absent or
        // disabled enterprise gateway leaves the client in Google login mode.
        self.output.official_login =
            root.pointer("/gateway/enabled").and_then(Value::as_bool) != Some(true);
        if !self.output.official_login
            && let Some(gateway) = root.get("gateway")
            && text(gateway, &["/apiKey"]).is_some()
        {
            self.provider(
                file,
                &["gateway"],
                "agy",
                "Antigravity Gateway",
                gateway,
                &["/url"],
                &["/apiKey"],
                model_entries(root.pointer("/models/list")),
            );
            self.select("agy", text(root, &["/models/defaultModelId"]));
        }
    }

    fn select(&mut self, id: &str, model: Option<&str>) {
        if let Some(model) = model.filter(|s| safe_label(s)) {
            self.selected = Some((id.to_owned(), model.to_owned()));
        }
    }

    fn codex(&mut self, file: &Path, root: &Value, catalog: Option<&Value>) {
        let profile = text(root, &["/profile"]).and_then(|name| root.get("profiles")?.get(name));
        let value = |field: &str| {
            profile
                .and_then(|p| text(p, &[field]))
                .or_else(|| text(root, &[field]))
        };
        let active = value("/model_provider");
        let model = value("/model");
        let base = value("/openai_base_url");
        let mut models = vec![];
        for field in [
            model,
            value("/review_model"),
            value("/agents/default_subagent_model"),
        ]
        .into_iter()
        .flatten()
        {
            models.push((field, &Value::Null));
        }
        if let Some(rows) = catalog
            .and_then(|c| c.get("models"))
            .and_then(Value::as_array)
        {
            for row in rows
                .iter()
                .filter(|r| r.get("visibility").is_none_or(|v| v != "hide"))
            {
                if let Some(slug) = text(row, &["/slug"]) {
                    // Replace model and role placeholders with their catalog metadata.
                    if let Some((_, entry)) = models.iter_mut().find(|(name, _)| *name == slug) {
                        *entry = row;
                    } else {
                        models.push((slug, row));
                    }
                }
            }
        }
        if base.is_some() {
            let (prefix, node) = profile
                .filter(|v| v.get("openai_base_url").is_some())
                .map_or_else(
                    || (vec![], root),
                    |p| {
                        (
                            vec!["profiles", text(root, &["/profile"]).unwrap_or_default()],
                            p,
                        )
                    },
                );
            self.provider(
                file,
                &prefix,
                "codex",
                self.app.name(),
                node,
                &["/openai_base_url"],
                KEYS,
                models,
            );
            self.select("codex", model);
        } else if let Some(id) = active
            && let Some(node) = root.get("model_providers").and_then(|p| p.get(id))
        {
            self.provider(
                file,
                &["model_providers", id],
                id,
                text(node, &["/name"]).unwrap_or(id),
                node,
                BASES,
                &["/env_key", "/api_key", "/experimental_bearer_token"],
                models,
            );
            self.select(id, model);
        }
    }

    fn grouped(&mut self, file: &Path, root: &Value) {
        let sections: &[&str] = match self.app {
            Agent::GrokBuild => &["/model"],
            Agent::Opencode => &["/provider", "/providers"],
            Agent::OpenClaw => &["/models/providers"],
            Agent::Dsh => &["/llm-pi-ai/config/providers"],
            Agent::Mcode => &["/custom_provider"],
            Agent::Hermes => &["/custom_providers", "/providers"],
            _ => &["/providers"],
        };
        if let Some(id) = text(root, &["/defaultProvider"]) {
            self.select(id, text(root, &["/defaultModel"]));
        }
        if let Some(default) = text(
            root,
            &[
                "/defaultModel",
                "/model",
                "/default_model",
                "/agents/defaults/model/primary",
                "/agents/defaults/model",
                "/model/name",
            ],
        ) && let Some((id, name)) = default
            .trim_start_matches("custom_provider:")
            .split_once('/')
        {
            self.select(id, Some(name));
        }
        if self.app == Agent::Kimi
            && let Some(key) = text(root, &["/default_model"])
            && let Some(model) = root.get("models").and_then(|m| m.get(key))
            && let Some(provider) = text(model, &["/provider"])
        {
            self.select(provider, text(model, &["/model", "/id"]));
        }
        for section in sections {
            for (id, node) in entries(root, section) {
                let mut prefix = section.split('/').skip(1).collect::<Vec<_>>();
                prefix.push(id);
                let models = match self.app {
                    Agent::Kimi | Agent::Copilot => entries(root, "/models")
                        .filter(|(_, m)| text(m, &["/provider"]) == Some(id))
                        .filter_map(|(_, m)| Some((text(m, &["/model", "/id"])?, m)))
                        .collect(),
                    _ => model_entries(node.get("models").or_else(|| node.get("model"))),
                };
                if text(root, &["/models/default"]) == Some(id) {
                    self.select(id, text(node, &["/model"]));
                }
                self.provider(
                    file,
                    &prefix,
                    id,
                    text(node, &["/displayName", "/name"]).unwrap_or(id),
                    node,
                    BASES,
                    KEYS,
                    models,
                );
            }
        }
    }
}

// Codex and CC Switch also write a file containing only OPENAI_API_KEY.
// Import that form only when the detected provider is its sole consumer.
fn codex_file_login(config: &Document, link: &Link) -> Option<Value> {
    let [section, name, field] = link.field.as_slice() else {
        return None;
    };
    if section != "model_providers" || field != "base_url" || link.auth.is_some() {
        return None;
    }
    let providers = config.value.get("model_providers")?.as_object()?;
    let provider = providers.get(name)?;
    if provider.get("requires_openai_auth") != Some(&Value::Bool(true))
        || provider.get("auth").is_some()
    {
        return None;
    }
    let auth: Value =
        crate::routing::read_json(&config.path.with_file_name("auth.json")).ok()??;
    if let Some(mode) = auth.get("auth_mode") {
        return mode
            .as_str()?
            .eq_ignore_ascii_case("apikey")
            .then_some(auth);
    }
    if auth.as_object()?.len() != 1
        || config
            .value
            .get("cli_auth_credentials_store")
            .is_some_and(|v| v != "file")
        || providers
            .iter()
            .any(|(id, other)| id != name && other["requires_openai_auth"] == true)
        || ["http_headers", "env_http_headers"]
            .iter()
            .any(|k| provider.get(k).is_some())
    {
        return None;
    }
    Some(auth)
}

impl Agent {
    pub(in crate::routing) fn inspect_documents(
        self,
        docs: &[Document],
        local: &str,
        read_keys: bool,
    ) -> Inspection {
        let mut reader = Reader {
            app: self,
            local,
            output: Inspection::default(),
            selected: None,
            credentials: None,
            read_keys,
        };
        let catalog = docs
            .iter()
            .find(|d| d.path.ends_with("model-catalogs/ai_cove_turbo.json"));
        let native_login = self == Self::Gemini
            && docs.iter().any(|d| {
                text(&d.value, &["/security/auth/selectedType"])
                    .is_some_and(|v| v != "gemini-api-key")
            });
        if native_login {
            reader.output.official_login = true;
            return reader.output;
        }
        if self == Self::ClaudeDesktop
            && !docs
                .iter()
                .any(|d| d.value.get("deploymentMode").is_some_and(|m| m == "3p"))
        {
            return reader.output;
        }
        for doc in docs {
            if doc.path.ends_with(".credentials.yaml") && self == Self::Dsh {
                if read_keys {
                    reader.credentials = Some(doc.value.clone());
                }
                continue;
            }
            if self == Self::Codex && !doc.path.ends_with("config.toml") {
                continue;
            }
            let catalog = catalog.filter(|c| {
                text(&doc.value, &["/model_catalog_json"]).is_some_and(|p| Path::new(p) == c.path)
            });
            reader.read(&doc.path, &doc.value, catalog.map(|doc| &doc.value));
        }
        if self == Self::Codex
            && read_keys
            && let [link] = reader.output.links.as_slice()
            && let Some(config) = docs.first()
            && let Some(auth) = codex_file_login(config, link)
            && let Some(key) = text(&auth, &["/OPENAI_API_KEY"])
        {
            reader.note_key("/OPENAI_API_KEY", key);
        }
        if let Some((id, model)) = reader.selected {
            if reader
                .output
                .providers
                .iter()
                .any(|p| p.id == id && p.route.is_some())
            {
                reader.output.default_model = Some(model);
            } else if matches!(self, Self::Pi | Self::Mcode) && safe_label(&id) {
                reader.output.other_default = Some(format!("{id}/{model}"));
            }
        }
        reader.output
    }
    pub(in crate::routing) fn native_files(self, home: &Path) -> Result<Vec<(PathBuf, Kind)>> {
        if self == Self::Agy && super::gateways::admin_gateway_enabled() {
            return Err("Antigravity 正在使用管理员设置的网关，已保留系统配置。".into());
        }
        let mut files = self.files(home)?;
        if self == Self::ClaudeDesktop
            && let Some((meta, kind)) = files.last()
        {
            let doc = Document::load(meta, *kind)?;
            if let Some(id) = text(&doc.value, &["/appliedId"])
                && !id.is_empty()
                && id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
                && let Some(parent) = meta.parent()
            {
                let active = parent.join(format!("{id}.json"));
                files.retain(|(p, _)| {
                    p.file_name().is_none_or(|n| {
                        n != format!("{}.json", super::inventory::DESKTOP_PROFILE).as_str()
                    })
                });
                files.push((active, Kind::Json));
            }
        }
        Ok(files)
    }
    pub(in crate::routing) fn native_documents(
        self,
        home: &Path,
        read_keys: bool,
    ) -> Result<Vec<Document>> {
        self.native_files(home)?
            .into_iter()
            .filter(|(_, kind)| read_keys || !matches!(kind, Kind::Yaml(YamlFile::DshCredentials)))
            .map(|(path, kind)| Document::load(&path, kind))
            .collect()
    }
    pub(in crate::routing) fn inspection(
        self,
        home: &Path,
        local: &str,
        read_keys: bool,
    ) -> Result<Inspection> {
        let docs = self.native_documents(home, read_keys)?;
        let mut view = self.inspect_documents(&docs, local, read_keys);
        view.providers.retain(|p| p.route.is_some());
        if let Some(field) = view
            .model_fields(self, &docs)
            .into_iter()
            .find(|f| f.name == "default")
        {
            view.defaults = DefaultOptions {
                missing_default: field.missing,
                default_choices: field.choices,
            };
        }
        Ok(view)
    }
    #[cfg(test)]
    pub(in crate::routing) fn providers(self, home: &Path) -> Result<Vec<ProviderSummary>> {
        let docs = self.native_documents(home, false)?;
        Ok(self
            .inspect_documents(&docs, "http://127.0.0.1:44175", false)
            .providers)
    }
}

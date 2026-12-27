//! Read-only view of the same native sections used by CC Switch 4.0.63.
//! Return only display names, URL origins, model IDs and public profile names.
//! Never resolve credential references or send a native configuration over IPC.
use super::{Agent, Document, Kind, Path, Result, Serialize, Value};
use crate::routing::document::YamlFile;

#[derive(Serialize)]
pub(crate) struct ProviderSummary {
    name: String,
    origin: Option<String>,
    models: Vec<String>,
    profiles: Vec<String>,
}

fn text<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|key| {
        value
            .pointer(key)?
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    })
}
fn origin(raw: Option<&str>) -> Option<String> {
    let parsed = url::Url::parse(raw?.trim_matches(['\'', '"'])).ok()?;
    matches!(parsed.scheme(), "http" | "https").then(|| parsed.origin().ascii_serialization())
}
fn names(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::Object(map)) => map.keys().cloned().collect(),
        Some(Value::Array(values)) => values
            .iter()
            .filter_map(|v| {
                v.as_str()
                    .or_else(|| text(v, &["/id", "/modelId", "/model", "/name"]))
            })
            .map(str::to_owned)
            .collect(),
        Some(Value::String(id)) => vec![id.clone()],
        _ => vec![],
    }
}
fn entries<'a>(root: &'a Value, pointer: &str) -> impl Iterator<Item = (&'a String, &'a Value)> {
    root.pointer(pointer)
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
}

impl Agent {
    pub(in crate::routing) fn providers(self, home: &Path) -> Result<Vec<ProviderSummary>> {
        let mut rows: Vec<(String, ProviderSummary)> = vec![];
        for (path, kind) in self.files(home)? {
            if matches!(kind, Kind::Yaml(YamlFile::DshCredentials))
                || !path.try_exists().map_err(|e| e.to_string())?
            {
                continue;
            }
            if self == Self::Codex && kind != Kind::Toml {
                continue;
            }
            let doc = Document::load(&path, kind)?;
            let root = &doc.value;
            let profile = (self == Self::Dsh)
                .then(|| path.parent()?.file_name()?.to_str())
                .flatten();
            let mut add = |key: &str, label: &str, base: Option<&str>, models: Vec<String>| {
                let endpoint = origin(base);
                let fields = rows.iter_mut().find(|(id, r)| {
                    id == key && r.name == label && r.origin == endpoint && r.models == models
                });
                if let Some((_, entry)) = fields {
                    if let Some(name) = profile {
                        entry.profiles.push(name.to_owned());
                    }
                } else {
                    rows.push((
                        key.to_owned(),
                        ProviderSummary {
                            name: label.to_owned(),
                            origin: endpoint,
                            models,
                            profiles: profile.into_iter().map(str::to_owned).collect(),
                        },
                    ));
                }
            };
            match self {
                Self::Claude => {
                    let base = text(root, &["/env/ANTHROPIC_BASE_URL"]);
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
                    .filter_map(|key| text(root, &[key]))
                    .map(str::to_owned)
                    .collect::<std::collections::BTreeSet<_>>();
                    if base.is_some() || !models.is_empty() {
                        add("claude", self.name(), base, models.into_iter().collect());
                    }
                }
                Self::ClaudeDesktop => {
                    for (id, entry) in entries(root, "/entries") {
                        if id != super::inventory::DESKTOP_PROFILE {
                            add(id, text(entry, &["/name"]).unwrap_or(id), None, vec![]);
                        }
                    }
                    if let Some(base) = text(root, &["/inferenceGatewayBaseUrl"]) {
                        add(
                            "desktop",
                            "AI Cove Turbo",
                            Some(base),
                            names(root.get("inferenceModels")),
                        );
                    }
                }
                Self::Gemini => {
                    if kind == Kind::Env {
                        add(
                            "gemini",
                            self.name(),
                            text(root, &["/GOOGLE_GEMINI_BASE_URL"]),
                            names(root.get("GEMINI_MODEL")),
                        );
                    }
                }
                Self::Agy => {
                    if let Some(base) = text(root, &["/gateway/url"]) {
                        add(
                            "agy",
                            "Antigravity Gateway",
                            Some(base),
                            names(root.pointer("/models/list")),
                        );
                    }
                }
                Self::WorkBuddy | Self::Codebuddy => {
                    for (id, item) in entries(root, "/models") {
                        let label = text(item, &["/vendor", "/name"]).unwrap_or(id);
                        add(id, label, text(item, &["/url"]), vec![id.clone()]);
                    }
                }
                Self::ZCode => {
                    for (id, rule) in entries(root, "/config/providerConfigRules/providerRules") {
                        add(
                            id,
                            text(rule, &["/providerName"]).unwrap_or(id),
                            text(rule, &["/config/api/baseUrl"]),
                            names(rule.pointer("/config/personalModelIds")),
                        );
                    }
                }
                _ => {
                    let sections: &[&str] = match self {
                        Self::Codex => &["/model_providers"],
                        Self::GrokBuild => &["/model"],
                        Self::Opencode => &["/provider", "/providers"],
                        Self::OpenClaw => &["/models/providers"],
                        Self::Dsh => &["/llm-pi-ai/config/providers"],
                        Self::Mcode => &["/custom_provider"],
                        Self::Hermes => &["/custom_providers", "/providers"],
                        _ => &["/providers"],
                    };
                    for (id, node) in sections.iter().flat_map(|part| entries(root, part)) {
                        let base = text(
                            node,
                            &[
                                "/baseUrl",
                                "/baseURL",
                                "/base_url",
                                "/options/baseURL",
                                "/settings/baseURL",
                            ],
                        );
                        let label = text(node, &["/displayName", "/name"]).unwrap_or(id);
                        let models = match self {
                            Self::Kimi | Self::Copilot => entries(root, "/models")
                                .filter(|(_, model)| text(model, &["/provider"]) == Some(id))
                                .filter_map(|(_, model)| {
                                    text(model, &["/model", "/id"]).map(str::to_owned)
                                })
                                .collect(),
                            Self::Codex if text(root, &["/model_provider"]) == Some(id) => {
                                names(root.get("model"))
                            }
                            _ => names(node.get("models").or_else(|| node.get("model"))),
                        };
                        add(id, label, base, models);
                    }
                }
            }
        }
        Ok(rows.into_iter().map(|(_, row)| row).collect())
    }
}

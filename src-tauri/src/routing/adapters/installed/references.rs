//! Writable defaults and roles are an explicit subset of the references we
//! guard. Neither provider names nor document paths come from the webview.
use super::{Agent, BTreeMap, Document, Inspection, Result, Value, entries, safe_label, text};
use serde_json::json;

pub(in crate::routing) struct NativeField {
    pub name: String,
    pub label: String,
    pub current: Option<String>,
    pub missing: bool,
    pub choices: Vec<String>,
    document: usize,
    path: Vec<String>,
    destinations: BTreeMap<String, String>,
}

impl NativeField {
    fn direct(name: &str, label: &str, path: &[&str], raw: Option<&str>, ids: &[String]) -> Self {
        let current = raw.filter(|s| safe_label(s)).map(str::to_owned);
        Self {
            name: name.into(),
            label: label.into(),
            missing: current.as_ref().is_some_and(|id| !ids.contains(id)),
            current,
            choices: ids.to_vec(),
            document: 0,
            path: path.iter().map(ToString::to_string).collect(),
            destinations: ids.iter().map(|id| (id.clone(), id.clone())).collect(),
        }
    }

    pub(in crate::routing) fn write(&self, docs: &mut [Document], id: &str) -> Result<()> {
        let value = self
            .destinations
            .get(id)
            .ok_or("模型已变化，请重新检测。")?;
        let doc = docs.get_mut(self.document).ok_or("配置文件已变化")?;
        let path = self.path.iter().map(String::as_str).collect::<Vec<_>>();
        if path == ["defaultModel"] && doc.path.ends_with("settings.json") {
            doc.set(&["defaultProvider"], json!(value))?;
            doc.set(&path, json!(id))
        } else {
            doc.set(&path, json!(value))
        }
    }
}

impl Inspection {
    fn direct_ids(&self) -> Vec<String> {
        self.providers
            .iter()
            .filter(|p| p.route.is_some())
            .flat_map(|p| p.models.iter().cloned())
            .collect()
    }

    fn claude_fields(&self, root: &Value) -> Vec<NativeField> {
        let ids = self.direct_ids();
        let mut fields = vec![];
        let top = text(root, &["/model"]);
        let env = text(root, &["/env/ANTHROPIC_MODEL"]);
        let primary = if top.is_some() {
            &["model"][..]
        } else {
            &["env", "ANTHROPIC_MODEL"][..]
        };
        fields.push(NativeField::direct(
            "default",
            "默认模型",
            primary,
            top.or(env),
            &ids,
        ));
        if top.is_some() && env.is_some() {
            fields.push(NativeField::direct(
                "env:primary",
                "环境默认模型",
                &["env", "ANTHROPIC_MODEL"],
                env,
                &ids,
            ));
        }
        for (role, key) in super::super::claude::ALIASES {
            if let Some(value) = root
                .get("env")
                .and_then(|e| e.get(key))
                .and_then(Value::as_str)
            {
                let label = if role == "subagent" {
                    "子智能体模型"
                } else {
                    role
                };
                fields.push(NativeField::direct(
                    &format!("role:{role}"),
                    label,
                    &["env", key],
                    Some(value),
                    &ids,
                ));
            }
        }
        fields
    }

    fn named_default(&self, agent: Agent, root: &Value) -> NativeField {
        let path = if agent == Agent::Kimi {
            &["default_model"][..]
        } else {
            &["models", "default"][..]
        };
        let mut field = NativeField::direct(
            "default",
            "默认模型",
            path,
            self.default_model.as_deref(),
            &[],
        );
        for source in self.providers.iter().filter(|p| p.route.is_some()) {
            for model in &source.models {
                let key = if agent == Agent::Kimi {
                    let Some((key, _)) = entries(root, "/models").find(|(_, m)| {
                        text(m, &["/provider"]) == Some(&source.id)
                            && text(m, &["/model", "/id"]) == Some(model)
                    }) else {
                        continue;
                    };
                    key
                } else {
                    &source.id
                };
                field.choices.push(model.clone());
                field.destinations.insert(model.clone(), key.clone());
            }
        }
        field.missing = field
            .current
            .as_ref()
            .is_some_and(|id| !field.destinations.contains_key(id));
        field
    }

    // A name can occur under multiple AI Cove providers. Prefer the current
    // provider and never offer entries belonging to a different upstream.
    fn provider_field(
        &self,
        name: &str,
        label: &str,
        path: &[&str],
        previous: Option<(&str, &str)>,
        pi: bool,
    ) -> NativeField {
        let mut choices = Vec::new();
        let mut destinations = BTreeMap::new();
        let mut missing = previous.is_some();
        for source in self
            .providers
            .iter()
            .filter(|p| p.route.is_some() && safe_label(&p.id))
        {
            let preferred = previous.is_some_and(|(provider, _)| provider == source.id);
            for id in &source.models {
                if preferred && previous.is_some_and(|(_, old)| old == id) {
                    missing = false;
                }
                if !destinations.contains_key(id) {
                    choices.push(id.clone());
                }
                if !destinations.contains_key(id) || preferred {
                    let value = if pi {
                        source.id.clone()
                    } else {
                        format!("{}/{id}", source.id)
                    };
                    destinations.insert(id.clone(), value);
                }
            }
        }
        NativeField {
            name: name.into(),
            label: label.into(),
            current: previous.map(|(_, m)| m.to_owned()),
            missing,
            choices,
            document: 0,
            path: path.iter().map(ToString::to_string).collect(),
            destinations,
        }
    }

    fn qualified_field(
        &self,
        name: &str,
        label: &str,
        path: &[&str],
        value: Option<&Value>,
    ) -> Option<NativeField> {
        let previous = if let Some(raw) = value {
            let (provider, id) = raw.as_str()?.split_once('/')?;
            if !safe_label(id)
                || !self
                    .providers
                    .iter()
                    .any(|p| p.route.is_some() && p.id == provider)
            {
                return None;
            }
            Some((provider, id))
        } else {
            None
        };
        Some(self.provider_field(name, label, path, previous, false))
    }

    fn mcode_fields(&self, root: &Value) -> Vec<NativeField> {
        let custom = |value: &Value| {
            value
                .as_str()?
                .strip_prefix("custom_provider:")?
                .split_once('/')
                .map(|(p, m)| (p.to_owned(), m.to_owned()))
        };
        let previous = root.get("defaultModel").and_then(custom);
        let previous = previous.as_ref().and_then(|(p, m)| {
            (self.default_model.as_ref() == Some(m)).then_some((p.as_str(), m.as_str()))
        });
        let mut fields =
            vec![self.provider_field("default", "默认模型", &["defaultModel"], previous, false)];
        for (role, value) in entries(root, "/roles") {
            if let Some((p, m)) = custom(value)
                && safe_label(role)
                && safe_label(&m)
                && self
                    .providers
                    .iter()
                    .any(|source| source.route.is_some() && source.id == p)
            {
                fields.push(self.provider_field(
                    &format!("role:{role}"),
                    role,
                    &["roles", role],
                    Some((&p, &m)),
                    false,
                ));
            }
        }
        for field in &mut fields {
            for value in field.destinations.values_mut() {
                value.insert_str(0, "custom_provider:");
            }
        }
        fields
    }

    fn codex_fields(&self, docs: &[Document]) -> Vec<NativeField> {
        let mut fields = Vec::new();
        if let Some(config) = docs.first() {
            let root = &config.value;
            let profile = text(root, &["/profile"]).filter(|id| safe_label(id));
            let active = profile.and_then(|id| root.get("profiles")?.get(id));
            if root.get("profile").is_some() && active.is_none() {
                return fields;
            }
            let mut choices = self.direct_ids();
            if let Some(rows) = docs
                .get(1)
                .filter(|d| {
                    text(root, &["/model_catalog_json"])
                        .is_some_and(|p| std::path::Path::new(p) == d.path)
                })
                .and_then(|d| d.value.get("models"))
                .and_then(Value::as_array)
            {
                choices.retain(|id| {
                    rows.iter()
                        .any(|m| m["slug"] == *id && m["visibility"] != "hide")
                });
            }
            for (name, label, path) in [
                ("default", "默认模型", &["model"][..]),
                ("review", "审查模型", &["review_model"][..]),
                (
                    "subagent",
                    "子智能体模型",
                    &["agents", "default_subagent_model"][..],
                ),
            ] {
                let pointer = format!("/{}", path.join("/"));
                let local = active.and_then(|p| p.pointer(&pointer));
                let raw = local
                    .or_else(|| root.pointer(&pointer))
                    .and_then(Value::as_str);
                if name != "default" && raw.is_none() {
                    continue;
                }
                let mut key = Vec::new();
                // Pin inherited choices to the active profile. The root may
                // be used by a different provider or by other profiles.
                if let Some(id) = profile {
                    key.extend(["profiles", id]);
                }
                key.extend_from_slice(path);
                fields.push(NativeField::direct(name, label, &key, raw, &choices));
            }
        }
        fields
    }

    pub(in crate::routing) fn model_fields(
        &self,
        agent: Agent,
        docs: &[Document],
    ) -> Vec<NativeField> {
        let Some(root) = docs.first().map(|d| &d.value) else {
            return vec![];
        };
        if !self.providers.iter().any(|p| p.route.is_some()) {
            return vec![];
        }
        let mut fields = Vec::new();
        match agent {
            Agent::Codex => return self.codex_fields(docs),
            Agent::Claude => return self.claude_fields(root),
            Agent::Mcode => return self.mcode_fields(root),
            Agent::Kimi | Agent::GrokBuild => fields.push(self.named_default(agent, root)),
            Agent::Agy if !self.official_login => fields.push(NativeField::direct(
                "default",
                "默认模型",
                &["models", "defaultModelId"],
                self.default_model.as_deref(),
                &self.direct_ids(),
            )),
            Agent::OpenClaw => {
                let path = if root
                    .pointer("/agents/defaults/model")
                    .is_some_and(Value::is_string)
                {
                    &["agents", "defaults", "model"][..]
                } else {
                    &["agents", "defaults", "model", "primary"][..]
                };
                fields.extend(self.qualified_field(
                    "default",
                    "默认模型",
                    path,
                    root.pointer(&format!("/{}", path.join("/"))),
                ));
            }
            Agent::Pi => {
                let Some((document, settings)) = docs
                    .iter()
                    .enumerate()
                    .find(|(_, d)| d.path.ends_with("settings.json"))
                else {
                    return fields;
                };
                let previous =
                    text(&settings.value, &["/defaultProvider"]).zip(self.default_model.as_deref());
                let mut field =
                    self.provider_field("default", "默认模型", &["defaultModel"], previous, true);
                field.document = document;
                fields.push(field);
            }
            Agent::Opencode => {
                fields.extend(self.qualified_field(
                    "default",
                    "默认模型",
                    &["model"],
                    root.get("model"),
                ));
                for group in ["agent", "agents"] {
                    for (role, node) in entries(root, &format!("/{group}")) {
                        let Some(value) = node.get("model") else {
                            continue;
                        };
                        if !safe_label(role) {
                            continue;
                        }
                        let label = match role.as_str() {
                            "plan" => "Plan",
                            "build" => "Build",
                            _ => role,
                        };
                        fields.extend(self.qualified_field(
                            &format!("{group}:{role}"),
                            label,
                            &[group, role, "model"],
                            Some(value),
                        ));
                    }
                }
            }
            _ => {}
        }
        fields
    }
}

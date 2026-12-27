//! CC Switch v4.0.63 deeplink/provider.rs and native client writers, MIT © 2025 Jason Young.
//! Split only when a client's protocol field belongs to the provider. Reuse the same
//! binding for the groups, with an independent model-to-endpoint check on the proxy.
use super::{
    Agent, ApiFormat, BTreeMap, Candidate, Document, Result, Selection, Value, api_base,
    ensure_free, json,
};
use crate::cc_switch::providers;
use serde_json::Map;

pub(super) fn project(s: &Selection, docs: &mut [Document], base: &str, token: &str) -> Result<()> {
    let mut groups: BTreeMap<ApiFormat, Vec<&Candidate>> = BTreeMap::new();
    for model in &s.models {
        groups
            .entry(model.api_format.ok_or("请先选择端点")?)
            .or_default()
            .push(model);
    }
    for (api, models) in groups {
        let key = s.protocol_provider_id(api);
        let format = api.native_value(s.agent).ok_or("客户端不支持此端点")?;
        let url = match (s.agent, api) {
            (Agent::WorkBuddy | Agent::Codebuddy, _) => format!("{base}/v1/chat/completions"),
            (Agent::Kimi, ApiFormat::GeminiNative) => base.to_owned(),
            _ => api_base(base, api, true),
        };
        let default = models
            .iter()
            .copied()
            .find(|m| Some(&m.candidate_id) == s.default_id.as_ref());
        let group = Group {
            key: &key,
            format,
            url: &url,
            token,
            models,
            default,
        };
        let doc = docs.first_mut().ok_or("缺少智能体配置")?;
        match s.agent {
            Agent::Kimi => group.kimi(doc)?,
            Agent::Qoder => group.qoder(doc)?,
            Agent::Hermes => group.hermes(doc)?,
            Agent::OpenClaw | Agent::Omp => group.pi_family(doc, s.agent)?,
            Agent::Mcode => group.mcode(doc)?,
            Agent::Dsh => group.dsh(docs)?,
            Agent::WorkBuddy | Agent::Codebuddy => group.buddy(doc, s.agent)?,
            Agent::Copilot => group.copilot(doc)?,
            Agent::ZCode => group.zcode(doc)?,
            _ => return Err("不支持追加供应商".into()),
        }
    }
    Ok(())
}

struct Group<'a> {
    key: &'a str,
    format: &'a str,
    url: &'a str,
    token: &'a str,
    models: Vec<&'a Candidate>,
    default: Option<&'a Candidate>,
}

impl Group<'_> {
    fn primary(&self) -> Result<&str> {
        self.default
            .or_else(|| self.models.first().copied())
            .map(|m| m.raw_model_id.as_str())
            .ok_or_else(|| "缺少模型".into())
    }
    fn name(&self) -> String {
        format!("Turbo · {}", self.format)
    }

    fn pi_family(&self, doc: &mut Document, app: Agent) -> Result<()> {
        let mut entries = Vec::new();
        for model in &self.models {
            let mut node = native_model_fields(model);
            if !model.reasoning_levels.is_empty() {
                node.insert("reasoning".into(), json!(true));
            }
            entries.push(node);
        }
        let provider =
            json!({"baseUrl":self.url,"apiKey":self.token,"api":self.format,"models":entries});
        if app == Agent::Omp {
            providers::omp(self.key, &provider)?;
            return doc.insert(&["providers", self.key], provider);
        }
        doc.insert(&["models", "providers", self.key], provider)?;
        for item in &self.models {
            let name = format!("{}/{}", self.key, item.raw_model_id);
            if doc
                .value
                .pointer("/agents/defaults/models")
                .and_then(Value::as_object)
                .is_some_and(|m| !m.is_empty())
            {
                doc.insert(&["agents", "defaults", "models", &name], json!({}))?;
            }
            if self.default == Some(*item) {
                doc.set(&["agents", "defaults", "model", "primary"], json!(name))?;
            }
        }
        Ok(())
    }

    fn custom_provider(&self) -> Value {
        let mut models = Map::new();
        for m in &self.models {
            let mut node = Map::new();
            node.insert("name".into(), json!(m.display_name));
            if let Some(window) = m.context_window {
                node.insert("limit".into(), json!({"context":window}));
            }
            models.insert(m.raw_model_id.clone(), Value::Object(node));
        }
        json!({"name":self.name(),"kind":"custom","enabled":true,"api":self.format,
            "options":{"baseURL":self.url,"apiKey":self.token},"models":models})
    }
    fn mcode(&self, doc: &mut Document) -> Result<()> {
        let config = self.custom_provider();
        providers::mcode(self.key, &config)?;
        if let Some(default) = self.default {
            doc.set(
                &["defaultModel"],
                json!(format!(
                    "custom_provider:{}/{}",
                    self.key, default.raw_model_id
                )),
            )?;
        }
        doc.insert(&["custom_provider", self.key], config)
    }
    fn dsh(&self, docs: &mut [Document]) -> Result<()> {
        let (credentials, profiles) = docs.split_first_mut().ok_or("缺少 DeepSeek Harness 配置")?;
        if profiles.is_empty() {
            return Err("缺少 DeepSeek Harness 的配置档案".into());
        }
        providers::dsh(self.key, &self.custom_provider())?;
        let reference = format!(
            "TURBO_DSH_{}",
            self.key.replace('-', "_").to_ascii_uppercase()
        );
        credentials.insert(&["refs", &reference], json!(self.token))?;
        let mut models = vec![];
        for item in &self.models {
            let mut model = native_model_fields(item);
            if !item.reasoning_levels.is_empty() {
                let mut efforts = Map::new();
                for level in &item.reasoning_levels {
                    if matches!(
                        level.as_str(),
                        "minimal" | "low" | "medium" | "high" | "xhigh" | "max"
                    ) {
                        efforts.insert(level.clone(), json!(level));
                    }
                }
                if !efforts.is_empty() {
                    model.insert("reasoningEfforts".into(), Value::Object(efforts));
                }
            }
            models.push(model);
        }
        let native = json!({"displayName":self.name(),"api":self.format,"baseURL":self.url,"apiKeyEnv":reference,"models":models});
        for doc in profiles {
            doc.insert(
                &["llm-pi-ai", "config", "providers", self.key],
                native.clone(),
            )?;
            // restore_headless_credentials in CC Switch. Leave an explicit user choice alone.
            if doc.path.ends_with("headless/cordis.patch.yml")
                && doc.value.get("credentials").is_none()
            {
                doc.insert(&["credentials"], json!({"disabled":false}))?;
            }
        }
        Ok(())
    }

    fn hermes(&self, doc: &mut Document) -> Result<()> {
        ensure_free(&doc.value, "providers", self.key)?;
        let models = self
            .models
            .iter()
            .map(|m| {
                let entry = m
                    .context_window
                    .map_or_else(|| json!({}), |window| json!({"context_length":window}));
                (m.raw_model_id.clone(), entry)
            })
            .collect::<Map<_, _>>();
        doc.insert(
            &["custom_providers", self.key],
            json!({"name":self.key,"base_url":self.url,"api_key":self.token,
            "api_mode":self.format,"model":self.primary()?,"models":models}),
        )
    }

    fn kimi(&self, doc: &mut Document) -> Result<()> {
        ensure_free(&doc.value, "providers", self.key)?;
        let provider = json!({"type":self.format,"base_url":self.url,"api_key":self.token});
        let mut models = Map::new();
        for item in &self.models {
            let key = format!("{}/{}", self.key, item.raw_model_id);
            ensure_free(&doc.value, "models", &key)?;
            let mut capabilities = vec![];
            if item.tools != Some(false) {
                capabilities.push("tool_use");
            }
            if item.input_modalities.iter().any(|v| v == "image") {
                capabilities.push("image_in");
            }
            let row = json!({"provider":self.key,"model":item.raw_model_id,
                "max_context_size":item.context_window.unwrap_or(131_072),"capabilities":capabilities});
            write_toml_table(doc, "models", &key, &row)?;
            if self.default == Some(*item) {
                doc.set(&["default_model"], json!(key))?;
            }
            models.insert(key, row);
        }
        providers::kimi(self.key, &json!({"provider":provider,"models":models}))
            .map_err(|e| format!("Kimi Code 配置无效　{e}"))?;
        write_toml_table(doc, "providers", self.key, &provider)
    }

    fn qoder(&self, doc: &mut Document) -> Result<()> {
        let mut models = vec![];
        for item in &self.models {
            let mut model = Map::new();
            model.insert("model".into(), json!(item.raw_model_id));
            if let Some(window) = item.context_window {
                model.insert("contextWindow".into(), json!(window));
            }
            models.push(model);
        }
        let provider = json!({"displayName":self.name(),"protocol":self.format,"baseUrl":self.url,
            "apiKey":self.token,"model":self.primary()?,"models":models});
        providers::qoder(self.key, &provider).map_err(|e| format!("Qoder 配置无效　{e}"))?;
        doc.insert(&["providers", self.key], provider)?;
        if let Some(model) = self.default {
            doc.set(
                &["model", "name"],
                json!(format!("{}/{}", self.key, model.raw_model_id)),
            )?;
        }
        Ok(())
    }

    fn copilot(&self, doc: &mut Document) -> Result<()> {
        let provider = if self.format == "anthropic" {
            json!({"name": self.key, "baseUrl": self.url, "apiKey": self.token, "type": "anthropic"})
        } else {
            json!({"name": self.key, "baseUrl": self.url, "apiKey": self.token, "type": "openai", "wireApi": self.format})
        };
        doc.insert(&["providers", self.key], provider)?;
        for item in &self.models {
            let key = format!("{}/{}", self.key, item.raw_model_id);
            let mut model = Map::new();
            model.insert("id".into(), json!(item.raw_model_id));
            model.insert("name".into(), json!(item.display_name));
            model.insert("provider".into(), json!(self.key));
            if let Some(window) = item.context_window {
                let limit = u32::try_from(window).map_err(|_| "Copilot CLI 上下文窗口超限")?;
                model.insert("maxContextWindowTokens".into(), json!(limit));
            }
            doc.insert(&["models", &key], Value::Object(model))?;
        }
        Ok(())
    }

    fn buddy(&self, doc: &mut Document, app: Agent) -> Result<()> {
        let mut entries = vec![];
        for item in &self.models {
            let id = &item.raw_model_id;
            let mut fields = Map::new();
            fields.insert("id".into(), json!(id));
            fields.insert("name".into(), json!(item.display_name));
            fields.insert("vendor".into(), json!("Turbo"));
            fields.insert("url".into(), json!(self.url));
            fields.insert("apiKey".into(), json!(self.token));
            fields.insert("supportsToolCall".into(), json!(item.tools.unwrap_or(true)));
            if let Some(limit) = item.context_window {
                fields.insert("maxInputTokens".into(), json!(limit));
            }
            if item.input_modalities.iter().any(|v| v == "image") {
                fields.insert("supportsImages".into(), json!(true));
            }
            let model = Value::Object(fields);
            if app == Agent::Codebuddy {
                providers::codebuddy(id, &model)?;
            }
            doc.insert(&["models", id], model.clone())?;
            if doc
                .value
                .get("availableModels")
                .and_then(Value::as_object)
                .is_some_and(|available| !available.is_empty() && !available.contains_key(id))
            {
                doc.insert(&["availableModels", id], json!(id))?;
            }
            entries.push(model);
        }
        if app == Agent::WorkBuddy {
            providers::workbuddy(&json!({"models":entries}))?;
        }
        Ok(())
    }

    fn zcode(&self, doc: &mut Document) -> Result<()> {
        if doc.value.get("schemaVersion").is_some_and(|v| v != 1) {
            return Err("ZCode 配置版本不兼容".into());
        }
        if doc.value.get("schemaVersion").is_none() {
            doc.set(&["schemaVersion"], json!(1))?;
        }
        for list in ["providerModelRules", "manualProviderModelRules"] {
            match doc
                .value
                .pointer(&format!("/config/modelConfigRules/{list}"))
            {
                None => doc.set(&["config", "modelConfigRules", list], json!([]))?,
                Some(Value::Array(_)) => (),
                Some(_) => return Err("ZCode 模型规则需要使用数组".into()),
            }
        }
        let ids = self
            .models
            .iter()
            .map(|m| &m.raw_model_id)
            .collect::<Vec<_>>();
        let rule = json!({"providerId":self.key,"providerName":self.name(),"enabled":true,"config":{
            "group":"standard-personal","access":{"type":"api-key","apiKey":self.token},
            "api":{"type":providers::api_type_for_kind(self.format),"baseUrl":self.url},
            "personalModelIds":ids,"modelOrder":ids}});
        doc.insert(
            &["config", "providerConfigRules", "providerRules", self.key],
            rule,
        )
    }
}

fn native_model_fields(item: &Candidate) -> Map<String, Value> {
    let mut node = Map::new();
    node.insert("id".into(), json!(item.raw_model_id));
    node.insert("name".into(), json!(item.display_name));
    if let Some(window) = item.context_window {
        node.insert("contextWindow".into(), json!(window));
    }
    let input = item
        .input_modalities
        .iter()
        .filter(|x| matches!(x.as_str(), "text" | "image"))
        .collect::<Vec<_>>();
    if !input.is_empty() {
        node.insert("input".into(), json!(input));
    }
    node
}

fn write_toml_table(doc: &mut Document, section: &str, id: &str, fields: &Value) -> Result<()> {
    for (key, value) in fields.as_object().ok_or("TOML 表格式不兼容")? {
        doc.set(&[section, id, key], value.clone())?;
    }
    Ok(())
}

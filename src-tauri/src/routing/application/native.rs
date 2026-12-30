//! Upgrade existing AI Cove routes in place. A native receipt owns just the
//! connection fields, never the user's providers, model lists or login accounts.
use super::{
    Agent, Binding, CatalogOption, Dialect, FileRevisions, Manager, PRESET, Result, Selection,
    VisibleApps, json, random_id, read_json, save_json,
};
use crate::routing::{
    adapters::{Inspection, Route},
    transaction,
};
use std::collections::BTreeSet;

impl Selection {
    pub(super) fn native(agent: Agent) -> Self {
        Self {
            native: true,
            custom_order: false,
            agent,
            upstream_id: PRESET.into(),
            models: vec![],
            catalog_options: vec![],
            default_id: None,
            roles: std::collections::BTreeMap::new(),
            websockets: agent == Agent::Codex,
            project: None,
            dialect: Dialect::Auto,
        }
    }
}

impl Manager {
    // Codex has one active catalog. Adding from the manager must carry the
    // previously active models into the first explicit binding, even if the
    // user removed one from the shared candidate list.
    pub(super) fn keep_codex_models(&self, choice: &mut Selection) -> Result<()> {
        if choice.agent != Agent::Codex
            || choice.upstream_id != PRESET
            || self
                .targets
                .get(&choice.id())
                .is_some_and(|r| !r.selection.native)
        {
            return Err("Codex 的接入配置已变化，请重新检测后再添加模型".into());
        }
        let docs = Agent::Codex.native_documents(&self.home, false)?;
        let local = self.endpoint.as_deref().ok_or("请先启动本机通道")?;
        let info = Agent::Codex.inspect_documents(&docs, local, false);
        let provider = info
            .providers
            .iter()
            .find(|p| p.route.is_some())
            .ok_or("Codex 的 AI Cove 地址已变化，请重新检测后再添加模型")?;
        let catalog = docs
            .iter()
            .find_map(|doc| doc.value.get("models")?.as_array());
        for name in &provider.models {
            if choice.models.iter().any(|m| m.raw_model_id == *name) {
                continue;
            }
            let model = provider.candidate(name, "codex-existing");
            if choice.default_id.is_none() && info.default_model.as_ref() == Some(name) {
                choice.default_id = Some(model.candidate_id.clone());
            }
            let row = catalog.and_then(|rows| rows.iter().find(|row| row["slug"] == *name));
            choice.catalog_options.push(CatalogOption {
                id: model.candidate_id.clone(),
                visible: row.is_none_or(|r| r["visibility"] != "hide"),
                window: None,
            });
            choice.models.push(model);
        }
        Ok(())
    }

    // The legacy integration only knows the root provider. A named profile or
    // an overridden config directory belongs to the native adapter instead.
    pub(crate) fn legacy_codex_allowed(&self, config: &std::path::Path) -> bool {
        let Ok(saved) = read_json::<VisibleApps>(&self.root.join("visible-apps.json")) else {
            return false;
        };
        let settings = crate::cc_switch::locations::Settings::read(&self.home);
        if saved
            .as_ref()
            .or(settings.visible_apps.as_ref())
            .is_some_and(|v| !v.is_visible(Agent::Codex))
        {
            return false;
        }
        if !settings
            .directory(&self.home, Agent::Codex)
            .is_ok_and(|dir| dir.join("config.toml") == config)
        {
            return false;
        }
        super::Document::load(config, crate::routing::document::Kind::Toml).is_ok_and(|doc| {
            doc.value.get("profile").is_none() && doc.value.get("openai_base_url").is_none()
        })
    }
    pub(crate) fn rescan(&mut self) {
        if self.registry.locked(&Agent::Codex.native_id())
            && let Err(error) = self.retry_locked_bindings(Some(Agent::Codex))
        {
            self.problems.insert(Agent::Codex.native_id(), error);
        }
        self.detect_agents();
    }

    pub(crate) fn detect_agents(&mut self) {
        if self.problems.contains_key("references") {
            self.recover();
            self.resume();
        }
        self.auto_connect(self.legacy_codex, self.skip_codex);
    }
    fn direct_agents(&self) -> Result<BTreeSet<Agent>> {
        Ok(read_json(&self.root.join("direct.json"))?.unwrap_or_default())
    }
    pub(crate) fn prefers_direct(&self, agent: Agent) -> bool {
        self.direct_agents()
            .map_or(true, |apps| apps.contains(&agent))
    }
    pub(super) fn remember_mode(&self, agent: Agent, managed: bool) -> Result<()> {
        let mut apps = self.direct_agents()?;
        let changed = if managed {
            apps.remove(&agent)
        } else {
            apps.insert(agent)
        };
        if changed {
            save_json(&self.root.join("direct.json"), &apps)?;
        }
        Ok(())
    }

    // Only replace a client's authentication field when it has a dedicated
    // key or an explicit choice. All upstream requests use saved credentials.
    fn manages_key_field(&self, agent: Agent) -> bool {
        self.sources.agent_keys.contains_key(&agent) || self.sources.key_choices.contains(&agent)
    }

    fn migrate_key(&mut self, agent: Agent, info: &Inspection) -> Result<()> {
        if self.manages_key_field(agent) {
            return Ok(());
        }
        if info.mixed_auth {
            return Err("同一密钥还用于其他地址，未自动导入。请在 Turbo 设置密钥。".into());
        }
        if info.keys.len() > 1 {
            return Err("检测到多把 AI Cove 密钥，未自动导入。可手动指定专属密钥。".into());
        }
        if info.external_key {
            return Err("未能导入客户端密钥。Turbo 不执行取密钥命令，请在此设置密钥。".into());
        }
        if let Some(key) = info.keys.first() {
            self.sources.set_key(
                &self.root.join("upstreams.json"),
                &self.vault,
                Some(agent),
                Some(key),
                false,
            )?;
            self.registry.sync_keys(&self.sources);
        }
        Ok(())
    }

    pub(crate) fn auto_connect(&mut self, legacy_codex: bool, skip_codex: bool) {
        if self.endpoint.is_none() {
            return;
        }
        self.legacy_codex = legacy_codex;
        self.skip_codex = skip_codex;
        let saved = match read_json::<VisibleApps>(&self.root.join("visible-apps.json")) {
            Ok(v) => v,
            Err(e) => {
                self.problems.insert("visibleApps".into(), e);
                return;
            }
        };
        let direct = match self.direct_agents() {
            Ok(v) => v,
            Err(e) => {
                self.problems.insert("direct".into(), e);
                return;
            }
        };
        for app in Agent::inventory(&self.home, saved.as_ref()) {
            let Some(agent) = app
                .get("id")
                .and_then(|value| serde_json::from_value::<Agent>(value.clone()).ok())
            else {
                continue;
            };
            if self.waiting_for_recovery.contains(&agent) {
                continue;
            }
            let id = agent.native_id();
            let journal = self.client_journal(agent);
            if journal.is_file()
                && let Err(error) = agent.native_files(&self.home).and_then(|files| {
                    let paths = files.into_iter().map(|(path, _)| path).collect::<Vec<_>>();
                    let _locks = super::native_locks::acquire(agent, paths.iter())?;
                    transaction::recover(&journal, &paths)
                })
            {
                self.problems.insert(id, error);
                continue;
            }
            if direct.contains(&agent) {
                continue;
            }
            if app.get("detected").and_then(serde_json::Value::as_bool) != Some(true)
                || (agent == Agent::Codex && skip_codex)
                || ((!agent.available_in_release()
                    || app.get("visible").and_then(serde_json::Value::as_bool) != Some(true))
                    && !self.targets.contains_key(&id))
                || (self.problems.contains_key(&id) && self.targets.contains_key(&id))
                || self
                    .targets
                    .get(&id)
                    .is_some_and(|r| !r.files.is_empty() || !r.resume)
                || (!agent.spec().additive
                    && self
                        .targets
                        .values()
                        .any(|r| r.selection.agent == agent && !r.selection.native))
            {
                continue;
            }
            self.problems.remove(&id);
            if let Err(error) = self.connect_native(agent, legacy_codex) {
                self.problems
                    .insert(id, format!("{}　{error}", agent.name()));
            }
        }
    }

    pub(crate) fn native_active(&self, agent: Agent) -> bool {
        self.targets
            .get(&agent.native_id())
            .is_some_and(|r| r.selection.native && !r.files.is_empty())
    }
    pub(super) fn refresh_key_routes(&mut self, owner: Option<Agent>) -> Result<()> {
        let mut issues = Vec::new();
        for app in Agent::ALL {
            if owner.is_some_and(|o| o != app)
                || (owner.is_none() && self.sources.agent_keys.contains_key(&app))
                || self.prefers_direct(app)
            {
                continue;
            }
            if !self.native_active(app)
                && (app != Agent::Codex || !self.legacy_codex || self.codex_bound())
            {
                continue;
            }
            let id = app.native_id();
            let result = if self.legacy_codex
                && app == Agent::Codex
                && self
                    .sources
                    .effective(PRESET, Some(app))?
                    .credential_version
                    .is_none()
            {
                if self.native_active(app) {
                    self.release(&id)
                } else {
                    Ok(())
                }
            } else {
                self.connect_native(app, self.legacy_codex).map(|_| ())
            };
            if let Err(error) = result {
                self.problems.insert(id.clone(), error.clone());
                self.registry.publish(&id, None);
                issues.push(format!("{}　{error}", app.name()));
            }
        }
        if issues.is_empty() {
            Ok(())
        } else {
            Err(format!("密钥已保存。{}", issues.join("，")))
        }
    }
    fn connect_native(&mut self, agent: Agent, legacy_codex: bool) -> Result<bool> {
        if self
            .targets
            .get(&agent.native_id())
            .is_some_and(|r| !r.selection.native)
        {
            return Err("请先在已分配模型中调整或解除接入".into());
        }
        let selection = Selection::native(agent);
        let local = self.endpoint.clone().ok_or("本机通道未启动")?;
        let docs = self.docs(&selection)?;
        let info = agent.inspect_documents(&docs, &local, !self.manages_key_field(agent));
        if info.links.is_empty() {
            return Ok(false);
        }
        if let Err(error) = self.migrate_key(agent, &info) {
            self.key_notes.insert(agent, error);
        } else {
            self.key_notes.remove(&agent);
        }
        let source = self.sources.effective(PRESET, Some(agent))?;
        let replace = self.manages_key_field(agent) && source.credential_version.is_some();
        // Codex can also use the shared listener with the global key.
        if agent == Agent::Codex && legacy_codex && !replace {
            return Ok(true);
        }
        if agent == Agent::Codex
            && replace
            && let Some(current) = self.registry.find(&agent.native_id())
            && current.native
            && current.source == source
            && current.websockets == self.websockets
            && let Some(receipt) = self.targets.get(&current.target_id)
            && receipt.version == current.version
            && source.credential_version.as_ref() == Some(&receipt.credential_version)
            && info.links.iter().all(|link| {
                receipt
                    .files
                    .iter()
                    .any(|file| file.path == link.file && file.keys().any(|key| key == link.field))
            })
            && current.matches_auth(&source.headers(&self.vault)?)
        {
            // docs() already verified the managed fields. Keep the running client's
            // token and continuation history when reconnecting the same provider.
            return Ok(true);
        }
        self.install_native(agent, docs, info, replace)?;
        Ok(true)
    }

    pub(super) fn install_native(
        &mut self,
        agent: Agent,
        mut docs: Vec<super::Document>,
        info: Inspection,
        replace: bool,
    ) -> Result<FileRevisions> {
        let mut selection = Selection::native(agent);
        let id = selection.id();
        let local = self.endpoint.as_deref().ok_or("本机通道未启动")?;
        let source = self.sources.effective(PRESET, Some(agent))?;
        let auth = if source.credential_version.is_some() {
            source.headers(&self.vault)?
        } else {
            axum::http::HeaderMap::default()
        };
        let credential_version = if replace {
            source.credential_version.clone().ok_or("请先设置密钥")?
        } else {
            String::new()
        };
        let mut seen = BTreeSet::new();
        for row in info.providers.iter().filter(|r| r.route.is_some()) {
            for name in &row.models {
                if seen.insert(name.clone()) {
                    selection.models.push(row.candidate(name, "client"));
                }
            }
        }
        selection.websockets = agent == Agent::Codex && self.websockets;
        let base = format!("{local}/t/{id}");
        let token = self.local_token(&selection, &credential_version, &docs)?;
        redirect(&mut docs, agent, &base, &token.value, info)?;
        let version = random_id()?;
        let binding = Binding::new(
            &selection,
            version,
            source,
            self.vault.clone(),
            &auth,
            &token.value,
        );
        self.commit_documents(selection, docs, token, credential_version, binding)
    }

    pub(crate) fn connect_existing(&mut self, agent: Agent, legacy_codex: bool) -> Result<()> {
        if !self.connect_native(agent, legacy_codex)? {
            return Err("未检测到 AI Cove 配置，请从候选里选择模型。".into());
        }
        self.remember_mode(agent, true)?;
        self.problems.remove(&agent.native_id());
        Ok(())
    }

    // A read-only fallback for MiniMax users who cannot safely patch their YAML.
    // Rebuild from recognized model IDs and formats only. Never export the source
    // provider, its headers or credentials, and never add these models to the catalog.
    pub(crate) fn export_mcode_models(&self) -> Result<Vec<serde_json::Value>> {
        let app = Agent::Mcode;
        let local = self.endpoint.as_deref().ok_or("请先启动本机通道")?;
        let info = app.inspection(&self.home, local, false)?;
        let mut selection = Selection::native(app);
        selection.native = false;
        let mut seen = std::collections::BTreeMap::new();
        for row in info.providers {
            for id in &row.models {
                let api = row
                    .formats
                    .get(id)
                    .copied()
                    .ok_or("部分模型未声明端点，请从模型候选中指定端点后仅导出")?;
                if let Some(previous) = seen.insert(id.clone(), api) {
                    if previous != api {
                        return Err("同一模型有多个端点，请从模型候选中指定端点后仅导出".into());
                    }
                    continue;
                }
                selection.models.push(row.candidate(id, "client"));
            }
        }
        if let Ok(catalog) = self.catalog() {
            catalog.sort_models(&mut selection.models);
        }
        selection.validate()?;
        self.export_selection(&selection)
    }

    pub(crate) fn disconnect(&mut self, agent: Agent) -> Result<()> {
        if agent == Agent::Codex {
            self.legacy_codex = false;
        }
        self.remember_mode(agent, false)?;
        let ids = self
            .targets
            .iter()
            .filter(|(_, r)| r.selection.agent == agent)
            .map(|(id, r)| (r.selection.native, id.clone()))
            .collect::<BTreeSet<_>>();
        for (_, id) in ids {
            self.release(&id)?;
        }
        self.problems.remove(&agent.native_id());
        Ok(())
    }

    // A manual pre-upgrade loopback URL has no recovery record. Only on an
    // explicit switch to direct do we restore the matching official API path.
    pub(crate) fn direct_manual_urls(&mut self, agent: Agent) -> Result<()> {
        let Some(local) = &self.endpoint else {
            return Ok(());
        };
        let mut docs = agent.native_documents(&self.home, false)?;
        let info = agent.inspect_documents(&docs, local, false);
        for link in info.links.into_iter().filter(|l| l.route == Route::Turbo) {
            let doc = docs
                .iter_mut()
                .find(|d| d.path == link.file)
                .ok_or("配置位置已变化")?;
            let field = link.field.iter().map(String::as_str).collect::<Vec<_>>();
            let original = field
                .iter()
                .try_fold(&doc.value, |v, k| v.get(*k))
                .and_then(serde_json::Value::as_str);
            if original.is_some_and(|v| v.contains("/t/")) {
                return Err("发现未归还的本机令牌，请先恢复接入".into());
            }
            doc.set(
                &field,
                json!(format!("https://api.ai-cove.com{}", link.suffix)),
            )?;
        }
        self.commit_client_edits(agent, docs).map(drop)
    }

    fn client_journal(&self, agent: Agent) -> std::path::PathBuf {
        self.root
            .join("direct")
            .join(format!("{}.json", agent.id()))
    }

    pub(super) fn commit_client_edits(
        &mut self,
        agent: Agent,
        docs: Vec<super::Document>,
    ) -> Result<FileRevisions> {
        self.require_recovered(agent)?;
        let plans = docs
            .into_iter()
            .map(|doc| doc.prepare(&self.vault, false).map(|p| p.0))
            .collect::<Result<Vec<_>>>()?;
        if plans.is_empty() {
            return Ok(FileRevisions::new());
        }
        if let Some(stage) = &mut self.staged_edits {
            let revisions = super::lifecycle::written_revisions(&plans);
            stage.add(agent, plans)?;
            return Ok(revisions);
        }
        let _locks = super::native_locks::acquire(
            agent,
            plans.iter().filter(|p| !p.is_noop()).map(|p| &p.path),
        )?;
        transaction::commit(&self.client_journal(agent), &plans)?;
        Ok(super::lifecycle::written_revisions(&plans))
    }
}

fn redirect(
    docs: &mut [super::Document],
    agent: Agent,
    base: &str,
    token: &str,
    info: Inspection,
) -> Result<()> {
    let replace = !token.is_empty();
    let reference = format!(
        "TURBO_DSH_{}",
        random_id()?.replace('-', "_").to_uppercase()
    );
    if replace && info.mixed_auth {
        return Err(
            "该供应商还有指向其他地址的模型，已保留原认证。请单独分配 AI Cove 模型。".into(),
        );
    }
    let mut dsh_ref = false;
    for link in info.links {
        let doc = docs
            .iter_mut()
            .find(|d| d.path == link.file)
            .ok_or("配置位置已变化")?;
        let field = link.field.iter().map(String::as_str).collect::<Vec<_>>();
        doc.set(&field, json!(format!("{base}{}", link.suffix)))?;
        if replace {
            if agent == Agent::Codex {
                let (_, parent) = field.split_last().ok_or("缺少 Codex 地址字段")?;
                let mut prefix = parent.to_vec();
                for key in ["env_key", "api_key"] {
                    prefix.push(key);
                    doc.remove(&prefix)?;
                    prefix.pop();
                }
                prefix.push("experimental_bearer_token");
                doc.set(&prefix, json!(token))?;
                crate::routing::adapters::bind_codex_proxy_placeholder(doc, base, token)?;
            } else {
                let path = link
                    .auth
                    .as_ref()
                    .ok_or("客户端没有可替换的 API 密钥字段，请在选择模型时使用专属密钥")?;
                let keys = path.iter().map(String::as_str).collect::<Vec<_>>();
                if agent == Agent::Dsh && keys.last() == Some(&"apiKeyEnv") {
                    doc.set(&keys, json!(reference))?;
                    dsh_ref = true;
                } else {
                    doc.set(&keys, json!(token))?;
                }
            }
        }
    }
    if dsh_ref {
        let doc = docs
            .iter_mut()
            .find(|doc| doc.path.ends_with(".credentials.yaml"))
            .ok_or("缺少凭据文件")?;
        doc.insert(&["refs", &reference], json!(token))?;
    }
    Ok(())
}

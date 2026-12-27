use super::{Agent, BTreeSet, Manager, Result, STALE, Selection, Serialize};
use crate::routing::digest;
use std::collections::BTreeMap;

pub(super) type Edits = BTreeMap<String, Edit>;

#[derive(Clone)]
pub(super) struct Edit {
    pub from: Option<String>,
    pub to: String,
    pub missing: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Reference {
    #[serde(skip)]
    slot: String,
    pub key: String,
    pub label: String,
    pub model_id: String,
    pub missing: bool,
    pub choices: Vec<String>,
    pub scope: String,
}

impl Reference {
    pub(super) fn selected(
        references: &[Self],
        choices: &BTreeMap<String, String>,
    ) -> Result<(Edits, BTreeSet<String>)> {
        let mut edits = Edits::new();
        let mut protected = BTreeSet::new();
        for reference in references {
            if let Some(to) = choices.get(&reference.key) {
                if !reference.choices.contains(to) {
                    return Err("请选择已配置且本次保留的模型。".into());
                }
                edits.insert(
                    reference.slot.clone(),
                    Edit {
                        from: Some(reference.model_id.clone()),
                        to: to.clone(),
                        missing: reference.missing,
                    },
                );
            } else {
                protected.insert(reference.model_id.clone());
            }
        }
        Ok((edits, protected))
    }
}

impl Selection {
    fn assigned_choices(&self) -> Vec<String> {
        self.models
            .iter()
            .filter(|m| {
                !self
                    .catalog_options
                    .iter()
                    .any(|o| o.id == m.candidate_id && !o.visible)
            })
            .map(|m| m.raw_model_id.clone())
            .collect()
    }

    pub(super) fn redirect_references(&mut self, edits: &Edits) -> Result<()> {
        for (slot, edit) in edits {
            let id = self
                .models
                .iter()
                .find(|m| m.raw_model_id == edit.to)
                .filter(|m| {
                    !self
                        .catalog_options
                        .iter()
                        .any(|o| o.id == m.candidate_id && !o.visible)
                })
                .ok_or(STALE)?
                .candidate_id
                .clone();
            let previous = if slot == "default" {
                self.default_id.replace(id)
            } else {
                self.roles
                    .insert(slot.strip_prefix("role:").ok_or(STALE)?.to_owned(), id)
            };
            if let Some(old) = &edit.from
                && self.model(previous.as_deref().ok_or(STALE)?)?.raw_model_id != *old
            {
                return Err(STALE.into());
            }
        }
        Ok(())
    }
}

impl Manager {
    pub(in crate::routing::application) fn assigned_default(
        &self,
        selection: &Selection,
    ) -> Result<Option<String>> {
        let mut effective = selection.clone();
        if effective.default_id.is_none() {
            self.include_inherited_codex(&mut effective, None)?;
        }
        effective
            .default_id
            .as_ref()
            .map(|id| effective.model(id).map(|m| m.raw_model_id.clone()))
            .transpose()
    }

    // A Codex assignment can inherit a root default or role. Resolve the live
    // reference for previews, but only claim fields explicitly being changed.
    pub(super) fn include_inherited_codex(
        &self,
        selection: &mut Selection,
        requested: Option<&Edits>,
    ) -> Result<()> {
        if selection.agent != Agent::Codex
            || selection.native
            || requested.is_some_and(Edits::is_empty)
        {
            return Ok(());
        }
        let docs = selection.documents(&self.home, false)?;
        let local = self.endpoint.as_deref().ok_or(STALE)?;
        let info = Agent::Codex.inspect_documents(&docs, local, false);
        for field in info.model_fields(Agent::Codex, &docs) {
            let Some(current) = field.current else {
                continue;
            };
            let Some(model) = selection.models.iter().find(|m| m.raw_model_id == current) else {
                continue;
            };
            if field.name == "default" {
                if selection.default_id.is_none()
                    && requested.is_none_or(|e| e.contains_key("default"))
                {
                    selection.default_id = Some(model.candidate_id.clone());
                }
            } else if requested.is_none_or(|e| e.contains_key(&format!("role:{}", field.name))) {
                selection
                    .roles
                    .entry(field.name)
                    .or_insert_with(|| model.candidate_id.clone());
            }
        }
        Ok(())
    }

    pub(super) fn removal_references(
        &self,
        agent: Agent,
        target: Option<&str>,
        selected: &BTreeSet<&str>,
    ) -> Result<Vec<Reference>> {
        let ranks: BTreeMap<_, _> = self
            .catalog
            .iter()
            .flat_map(|c| &c.models)
            .enumerate()
            .map(|(i, m)| (m.raw_model_id.as_str(), i))
            .collect();
        let source_id = target.map_or_else(|| agent.native_id(), str::to_owned);
        let mut references = Vec::new();
        let mut add = |slot: String,
                       label: String,
                       current: String,
                       missing,
                       mut choices: Vec<String>,
                       scope: &str| {
            if !selected.contains(current.as_str()) {
                return;
            }
            let mut seen = BTreeSet::new();
            choices.retain(|id| !selected.contains(id.as_str()) && seen.insert(id.clone()));
            choices.sort_by_key(|id| ranks.get(id.as_str()).copied().unwrap_or(usize::MAX));
            references.push(Reference {
                key: digest(format!("{source_id}\0{slot}\0{current}").as_bytes()),
                slot,
                label,
                model_id: current,
                missing,
                choices,
                scope: scope.into(),
            });
        };
        if let Some(id) = target {
            let mut selection = self.targets.get(id).ok_or(STALE)?.selection.clone();
            if selection.agent != agent
                || selection.native
                || selection.upstream_id != super::PRESET
            {
                return Err(STALE.into());
            }
            self.include_inherited_codex(&mut selection, None)?;
            let scope = selection.project.as_ref().map_or_else(
                || "手动分配".to_owned(),
                |p| format!("项目 · {}", p.display()),
            );
            if let Some(id) = &selection.default_id {
                add(
                    "default".into(),
                    "默认模型".into(),
                    selection.model(id)?.raw_model_id.clone(),
                    false,
                    selection.assigned_choices(),
                    &scope,
                );
            }
            for (role, id) in &selection.roles {
                let label = match role.as_str() {
                    "review" => "审查模型",
                    "subagent" => "子智能体模型",
                    "plan" => "Plan",
                    "build" => "Build",
                    _ => role,
                };
                add(
                    format!("role:{role}"),
                    label.into(),
                    selection.model(id)?.raw_model_id.clone(),
                    false,
                    selection.assigned_choices(),
                    &scope,
                );
            }
        } else {
            let docs = agent.native_documents(&self.home, false)?;
            let local = self.endpoint.as_deref().ok_or("本机通道尚未启动")?;
            let info = agent.inspect_documents(&docs, local, false);
            for field in info.model_fields(agent, &docs) {
                if let Some(current) = field.current {
                    add(
                        field.name,
                        field.label,
                        current,
                        field.missing,
                        field.choices,
                        "客户端原有配置",
                    );
                }
            }
        }
        Ok(references)
    }
}

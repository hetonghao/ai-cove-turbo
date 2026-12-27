use super::{Agent, BTreeSet, Manager, Result, STALE, Selection, Serialize};
use crate::routing::digest;
use std::collections::BTreeMap;

pub(super) type Edits = BTreeMap<String, Edit>;

#[derive(Clone)]
pub(super) struct Edit {
    pub from: Option<String>,
    pub to: String,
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
    ) -> Result<Edits> {
        let mut edits = Edits::new();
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
                    },
                );
            }
        }
        Ok(edits)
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
            let selection = &self.targets.get(id).ok_or(STALE)?.selection;
            if selection.agent != agent
                || selection.native
                || selection.upstream_id != super::PRESET
            {
                return Err(STALE.into());
            }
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

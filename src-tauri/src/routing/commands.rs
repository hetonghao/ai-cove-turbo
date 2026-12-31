use super::{
    Agent, Candidate, Discovery, PRESET, Result,
    application::{
        CandidateRemovalPreview, DefaultPreview, Preview, RemovalPreview, Request, State,
    },
};
use crate::runtime::AppRuntime;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

type Runtime<'a> = tauri::State<'a, Arc<AppRuntime>>;

#[tauri::command]
pub(crate) async fn unlock_routing_vault(runtime: Runtime<'_>) -> Result<()> {
    if runtime
        .with_routing(super::Manager::unlock_credentials)
        .await?
    {
        runtime.initialize().await;
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn get_routing_state(runtime: Runtime<'_>, rescan: Option<bool>) -> Result<State> {
    let app = runtime.inner().clone();
    runtime
        .with_routing(move |m| {
            if rescan == Some(true) {
                m.rescan();
                app.after_agent_rescan(m);
            }
            Ok(m.refresh())
        })
        .await
}
#[tauri::command]
pub(crate) async fn save_visible_agents(
    runtime: Runtime<'_>,
    visible: crate::cc_switch::apps::VisibleApps,
) -> Result<()> {
    runtime
        .with_routing(move |m| {
            m.save_visible_agents(&visible)?;
            m.detect_agents();
            Ok(())
        })
        .await
}
#[tauri::command]
pub(crate) async fn set_agent_mode(
    runtime: Runtime<'_>,
    agent: Agent,
    managed: bool,
) -> Result<()> {
    runtime.set_agent_mode(agent, managed).await
}
#[tauri::command]
pub(crate) async fn set_cove_key(
    runtime: Runtime<'_>,
    agent: Option<Agent>,
    api_key: Option<String>,
) -> Result<()> {
    runtime
        .with_routing(move |m| m.set_key(agent, api_key.as_deref()))
        .await
}
#[tauri::command]
pub(crate) async fn use_agent_key_as_global(runtime: Runtime<'_>, agent: Agent) -> Result<()> {
    runtime
        .with_routing(move |m| m.use_agent_key_as_global(agent))
        .await
}
#[tauri::command]
pub(crate) async fn finish_setup(runtime: Runtime<'_>) -> Result<()> {
    runtime.with_routing(|m| m.finish_setup()).await
}
#[tauri::command]
pub(crate) async fn discover_models(
    runtime: Runtime<'_>,
    authorize: Option<bool>,
) -> Result<Discovery> {
    let request = runtime
        .with_routing(move |m| {
            if authorize == Some(true) {
                m.authorize_discovery()
            } else {
                m.discover_for(None)
            }
        })
        .await?;
    run_discovery(runtime, request).await
}

#[derive(serde::Serialize)]
pub(crate) struct SetupResult {
    discovery: Option<Discovery>,
    error: Option<String>,
}

#[tauri::command]
pub(crate) async fn setup_and_discover(
    runtime: Runtime<'_>,
    agent: Option<Agent>,
    api_key: Option<String>,
) -> Result<SetupResult> {
    let request = runtime
        .with_routing(move |m| m.setup_discovery(agent, api_key))
        .await?;
    // The key is already saved. Discovery can be retried separately.
    Ok(match run_discovery(runtime, request).await {
        Ok(discovery) => SetupResult {
            discovery: Some(discovery),
            error: None,
        },
        Err(error) => SetupResult {
            discovery: None,
            error: Some(error),
        },
    })
}

async fn run_discovery(
    runtime: Runtime<'_>,
    (source, headers, seq): (super::upstreams::Upstream, axum::http::HeaderMap, String),
) -> Result<Discovery> {
    let result = super::discover(&source, headers).await;
    runtime
        .with_routing(move |m| m.finish_discovery(&source, &seq, result))
        .await
}
#[tauri::command]
pub(crate) async fn save_candidates(
    runtime: Runtime<'_>,
    revision: u64,
    models: Vec<Candidate>,
) -> Result<()> {
    if models.iter().any(|m| m.upstream_id != PRESET) {
        return Err("模型候选仅支持 AI Cove".into());
    }
    runtime
        .with_routing(move |m| m.save_candidates(revision, models))
        .await
}
#[tauri::command]
pub(crate) async fn preview_application(runtime: Runtime<'_>, request: Request) -> Result<Preview> {
    if request.upstream_id != PRESET {
        return Err("仅支持 AI Cove".into());
    }
    runtime.with_routing(move |m| m.preview(&request)).await
}
#[tauri::command]
pub(crate) async fn apply_application(runtime: Runtime<'_>, ticket: String) -> Result<String> {
    runtime.with_routing(move |m| m.apply(&ticket)).await
}
#[tauri::command]
pub(crate) async fn export_application(
    runtime: Runtime<'_>,
    request: Request,
    from_client: Option<bool>,
) -> Result<Vec<Value>> {
    if request.upstream_id != PRESET {
        return Err("仅支持 AI Cove".into());
    }
    runtime
        .with_routing(move |m| {
            if from_client == Some(true) && request.agent == Agent::Mcode {
                m.export_mcode_models()
            } else {
                m.export(&request)
            }
        })
        .await
}
#[tauri::command]
pub(crate) async fn preview_default_model(
    runtime: Runtime<'_>,
    agent: Agent,
    model_id: String,
    target_id: Option<String>,
) -> Result<DefaultPreview> {
    runtime
        .with_routing(move |m| m.preview_default_model(agent, &model_id, target_id.as_deref()))
        .await
}
#[tauri::command]
pub(crate) async fn apply_default_model(runtime: Runtime<'_>, ticket: String) -> Result<()> {
    let app = runtime.inner().clone();
    runtime
        .with_routing(move |m| {
            let agent = m.apply_default_model(&ticket)?;
            app.after_model_change(m, agent);
            Ok(())
        })
        .await
}
#[tauri::command]
pub(crate) async fn preview_model_removal(
    runtime: Runtime<'_>,
    agent: Agent,
    model_id: String,
    target_id: Option<String>,
    replacements: Option<BTreeMap<String, String>>,
) -> Result<RemovalPreview> {
    runtime
        .with_routing(move |m| {
            m.preview_removing_model(
                agent,
                &model_id,
                target_id.as_deref(),
                &replacements.unwrap_or_default(),
            )
        })
        .await
}
#[tauri::command]
pub(crate) async fn apply_model_removal(runtime: Runtime<'_>, ticket: String) -> Result<()> {
    runtime.apply_model_removal(ticket).await
}
#[tauri::command]
pub(crate) async fn preview_candidate_removal(
    runtime: Runtime<'_>,
    revision: u64,
    candidate_ids: BTreeSet<String>,
    replacements: Option<BTreeMap<String, String>>,
) -> Result<CandidateRemovalPreview> {
    runtime
        .with_routing(move |m| match replacements {
            Some(choices) => m.preview_replacing_candidates(revision, candidate_ids, &choices),
            None => m.preview_candidate_removal(revision, candidate_ids),
        })
        .await
}
#[tauri::command]
pub(crate) async fn apply_candidate_removal(
    runtime: Runtime<'_>,
    ticket: String,
    agents: BTreeSet<Agent>,
) -> Result<()> {
    let app = runtime.inner().clone();
    runtime
        .with_routing(move |m| {
            m.apply_candidate_removal(&ticket, &agents, |manager, agent| {
                app.after_model_change(manager, agent);
            })
        })
        .await
}
#[tauri::command]
pub(crate) async fn release_target(runtime: Runtime<'_>, id: String) -> Result<()> {
    runtime.with_routing(move |m| m.release(&id)).await
}
#[tauri::command]
pub(crate) async fn retry_target(runtime: Runtime<'_>, id: String) -> Result<()> {
    runtime.with_routing(move |m| m.retry(&id)).await
}

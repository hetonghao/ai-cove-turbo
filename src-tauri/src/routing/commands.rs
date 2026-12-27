use super::{
    Candidate, Discovery, NewUpstream, Result,
    application::{Preview, Request, State},
};
use crate::runtime::AppRuntime;
use serde_json::Value;
use std::sync::Arc;

type Runtime<'a> = tauri::State<'a, Arc<AppRuntime>>;

#[tauri::command]
pub(crate) async fn get_routing_state(runtime: Runtime<'_>) -> Result<State> {
    runtime.with_routing(|m| Ok(m.refresh())).await
}
#[tauri::command]
pub(crate) async fn list_client_providers(
    runtime: Runtime<'_>,
    agent: super::adapters::Agent,
) -> Result<Vec<super::adapters::ProviderSummary>> {
    runtime
        .with_routing(move |m| m.client_providers(agent))
        .await
}
#[tauri::command]
pub(crate) async fn save_visible_agents(
    runtime: Runtime<'_>,
    visible: crate::cc_switch::apps::VisibleApps,
) -> Result<()> {
    runtime
        .with_routing(move |m| m.save_visible_agents(&visible))
        .await
}
#[tauri::command]
pub(crate) async fn save_upstream(runtime: Runtime<'_>, input: NewUpstream) -> Result<String> {
    runtime.with_routing(move |m| m.save_upstream(input)).await
}
#[tauri::command]
pub(crate) async fn remove_upstream(runtime: Runtime<'_>, id: String) -> Result<()> {
    runtime.with_routing(move |m| m.remove_upstream(&id)).await
}
#[tauri::command]
pub(crate) async fn revoke_credential(runtime: Runtime<'_>, id: String) -> Result<()> {
    runtime.with_routing(move |m| m.revoke(&id)).await
}
#[tauri::command]
pub(crate) async fn discover_models(runtime: Runtime<'_>, id: String) -> Result<Discovery> {
    let (source, headers, seq) = runtime.with_routing(move |m| m.discovery(&id)).await?;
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
    runtime
        .with_routing(move |m| m.save_candidates(revision, models))
        .await
}
#[tauri::command]
pub(crate) async fn preview_application(runtime: Runtime<'_>, request: Request) -> Result<Preview> {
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
) -> Result<Vec<Value>> {
    runtime.with_routing(move |m| m.export(&request)).await
}
#[tauri::command]
pub(crate) async fn release_target(runtime: Runtime<'_>, id: String) -> Result<()> {
    runtime.with_routing(move |m| m.release(&id)).await
}
#[tauri::command]
pub(crate) async fn retry_target(runtime: Runtime<'_>, id: String) -> Result<()> {
    runtime.with_routing(move |m| m.retry(&id)).await
}

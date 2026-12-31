#![allow(clippy::assigning_clones)]

use std::{
    collections::{BTreeMap, HashSet},
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, OnceLock, RwLock, RwLockReadGuard, RwLockWriteGuard, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

// Fast 暂停：恢复状态字段和设置指令时重新启用。
// use std::collections::BTreeSet;

#[cfg(all(not(test), target_os = "macos"))]
use std::process::Command;

use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;
use tokio::sync::{Mutex as AsyncMutex, oneshot};
use url::Url;

use crate::{
    catalog::{self, CatalogMetadata, CatalogModel, CatalogModelUpdate, CatalogStatus},
    catalog_discovery::{self, DiscoveryResult},
    codex_thread_title::CodexThreadInfo,
    config::{
        AI_COVE_UPSTREAM, ConfigError, ManagedConfig, ManagedOwnership, Preflight, RestoreOutcome,
        SessionHandoff, StaleRecovery, UpstreamCompatibility, managed_ownership, preflight,
        read_session_handoff, recover_stale, relinquish_websocket, remove_session_handoff, restore,
        set_ai_cove_upstream as replace_loopback_upstream, set_managed_websocket, take_over,
        upstream_compatibility, write_session_handoff,
    },
    proxy::{
        CapabilityModelStatus, ConnectionSnapshot, Metrics, ModelPolicyStatus, ModelPolicyUpdate,
        ProxyError, ProxyHandle, ProxyOptions, start_proxy_with_routes,
        traffic::{RequestEvent, TrafficWindow},
    },
    session_names::{SessionNameCache, SessionNameSnapshot, SessionNameTask},
};

const DESKTOP_PROXY_PORT: u16 = 44_175;
const TRAFFIC_SAVE_INTERVAL: Duration = Duration::from_secs(30);
const TRAFFIC_COMPACT_INTERVAL: Duration = Duration::from_secs(60 * 60);
const CATALOG_SYNC_MIN_INTERVAL_MS: u64 = 5_000;

fn codex_database_path(config_path: &Path) -> PathBuf {
    config_path
        .parent()
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf)
        .join("state_5.sqlite")
}

#[derive(Clone, Debug)]
pub(crate) struct RuntimePaths {
    pub(crate) config_path: PathBuf,
    pub(crate) data_dir: PathBuf,
}

impl RuntimePaths {
    fn catalog_home(&self) -> &Path {
        self.config_path
            .parent()
            .and_then(Path::parent)
            .unwrap_or_else(|| Path::new("."))
    }

    fn repair_catalog(
        &self,
        fallback: &[CatalogModel],
    ) -> Result<CatalogStatus, catalog::CatalogError> {
        catalog::repair_catalog(
            self.catalog_home(),
            &self.config_path,
            &self.catalog_recovery_path(),
            fallback,
        )
    }

    fn recovery_path(&self) -> PathBuf {
        self.data_dir.join("recovery.json")
    }

    fn session_handoff_path(&self) -> PathBuf {
        self.data_dir.join("handoff.json")
    }

    fn catalog_recovery_path(&self) -> PathBuf {
        self.data_dir.join("catalog-recovery.json")
    }

    fn preferences_path(&self) -> PathBuf {
        self.data_dir.join("preferences.json")
    }

    fn model_policy_path(&self) -> PathBuf {
        self.data_dir.join("ai_cove_turbo_model_policy.json")
    }

    fn model_settings_journal_path(&self) -> PathBuf {
        self.data_dir
            .join("ai_cove_turbo_model_settings.journal.json")
    }

    fn traffic_path(&self) -> PathBuf {
        self.data_dir.join("traffic.jsonl")
    }
}

// CLIPPY-ALLOW: 各偏好项是独立持久化开关，合并会破坏配置字段语义。
#[allow(clippy::struct_excessive_bools)]
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
struct Preferences {
    image_compression: crate::image_processing::Settings,
    compression_enabled: bool,
    websocket_enabled: bool,
    autostart_initialized: bool,
    dock_visible: bool,
    confirmed_non_ai_cove_upstream: Option<String>,
    upstream_override: Option<String>,
}

const MODEL_SETTINGS_JOURNAL_VERSION: u8 = 1;

#[derive(Clone, Debug, Deserialize, Serialize)]
struct ModelSettingsJournal {
    version: u8,
    #[serde(default)]
    catalog_only: bool,
    catalog_before: Vec<u8>,
    catalog_before_revision: String,
    catalog_after_revision: Option<String>,
    metadata_before: CatalogMetadata,
    #[serde(default)]
    metadata_after: Option<CatalogMetadata>,
    policy_before: Option<Vec<u8>>,
    policy_after_revision: Option<String>,
    #[serde(default)]
    policy_after: Option<JournalPolicy>,
    committed: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
struct JournalPolicy {
    default_transport: String,
    models: BTreeMap<String, String>,
}

struct ModelSettingsJournalContext {
    before: Vec<u8>,
    metadata_before: CatalogMetadata,
    policy_path: PathBuf,
    journal_path: PathBuf,
    journal: ModelSettingsJournal,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            image_compression: crate::image_processing::Settings::default(),
            compression_enabled: true,
            websocket_enabled: true,
            autostart_initialized: false,
            dock_visible: false,
            confirmed_non_ai_cove_upstream: None,
            upstream_override: None,
        }
    }
}

// CLIPPY-ALLOW: 状态字段直接对应前端契约，拆分会增加跨层映射。
#[allow(clippy::struct_excessive_bools)]
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AppStatus {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) connection_snapshot: Option<ConnectionSnapshot>,
    pub(crate) image_compression: crate::image_processing::Settings,
    pub(crate) image_cache_bytes: usize,
    pub(crate) image_cache_entries: usize,
    pub(crate) service_healthy: bool,
    pub(crate) endpoint: String,
    pub(crate) config_state: String,
    pub(crate) config_message: String,
    pub(crate) provider: String,
    pub(crate) upstream: String,
    pub(crate) original_upstream: String,
    pub(crate) ai_cove_upstream: bool,
    pub(crate) ai_cove_upstream_fix_available: bool,
    pub(crate) compression_enabled: bool,
    pub(crate) compression_verified: bool,
    pub(crate) websocket_enabled: bool,
    pub(crate) websocket_verified: bool,
    pub(crate) websocket_zstd_verified: bool,
    pub(crate) websocket_state: String,
    pub(crate) prewarm_state: String,
    pub(crate) model_policy: ModelPolicyStatus,
    // pub(crate) fast_models: BTreeSet<String>,
    pub(crate) transport_capabilities: std::collections::HashMap<String, CapabilityModelStatus>,
    pub(crate) transport_capabilities_by_version:
        std::collections::HashMap<String, std::collections::HashMap<String, CapabilityModelStatus>>,
    pub(crate) transport_capability_reason: Option<String>,
    pub(crate) websocket_handshakes: u64,
    pub(crate) websocket_raw_bytes: u64,
    pub(crate) websocket_sent_bytes: u64,
    pub(crate) websocket_messages: u64,
    pub(crate) http_fallbacks: u64,
    pub(crate) hybrid_ws: u64,
    pub(crate) hybrid_cold_start_http: u64,
    pub(crate) hybrid_recovery_http: u64,
    pub(crate) hybrid_policy_http: u64,
    pub(crate) hybrid_capability_http: u64,
    pub(crate) hybrid_large_request_http: u64,
    pub(crate) direct_http: u64,
    pub(crate) recent_requests: Vec<RequestEvent>,
    pub(crate) session_names: SessionNameSnapshot,
    pub(crate) traffic_windows: Vec<TrafficWindow>,
    pub(crate) autostart_enabled: bool,
    pub(crate) dock_visible: bool,
    pub(crate) dock_control_available: bool,
    pub(crate) codex_state: String,
    pub(crate) vault_issue: Option<&'static str>,
    pub(crate) codex_config_present: bool,
    pub(crate) restart_required: bool,
    pub(crate) desktop_restarted: bool,
    pub(crate) requests: u64,
    pub(crate) raw_bytes: u64,
    pub(crate) sent_bytes: u64,
    pub(crate) compression_ratio: f64,
    pub(crate) update_state: String,
    pub(crate) update_message: String,
    pub(crate) update_progress: u8,
    pub(crate) catalog: CatalogStatus,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ModelSettingsSaveStatus {
    pub(crate) catalog: CatalogStatus,
    pub(crate) model_policy: ModelPolicyStatus,
    pub(crate) rolled_back: bool,
    pub(crate) partial_failure: bool,
    pub(crate) error: Option<String>,
}

impl AppStatus {
    fn starting(preferences: &Preferences) -> Self {
        Self {
            connection_snapshot: None,
            service_healthy: false,
            endpoint: "—".to_owned(),
            config_state: "starting".to_owned(),
            config_message: "正在检查 Codex 配置".to_owned(),
            provider: "—".to_owned(),
            upstream: "—".to_owned(),
            original_upstream: "—".to_owned(),
            ai_cove_upstream: false,
            ai_cove_upstream_fix_available: false,
            image_compression: preferences.image_compression,
            image_cache_bytes: 0,
            image_cache_entries: 0,
            compression_enabled: preferences.compression_enabled,
            compression_verified: false,
            websocket_enabled: preferences.websocket_enabled,
            websocket_verified: false,
            websocket_zstd_verified: false,
            websocket_state: if preferences.websocket_enabled {
                "waiting".to_owned()
            } else {
                "disabled".to_owned()
            },
            prewarm_state: "disabled".to_owned(),
            model_policy: ModelPolicyStatus {
                default_transport: "auto".to_owned(),
                models: std::collections::HashMap::new(),
                reason: None,
            },
            // fast_models: BTreeSet::new(),
            transport_capabilities: std::collections::HashMap::new(),
            transport_capabilities_by_version: std::collections::HashMap::new(),
            transport_capability_reason: None,
            websocket_handshakes: 0,
            websocket_raw_bytes: 0,
            websocket_sent_bytes: 0,
            websocket_messages: 0,
            http_fallbacks: 0,
            hybrid_ws: 0,
            hybrid_cold_start_http: 0,
            hybrid_recovery_http: 0,
            hybrid_policy_http: 0,
            hybrid_capability_http: 0,
            hybrid_large_request_http: 0,
            direct_http: 0,
            recent_requests: Vec::new(),
            session_names: std::collections::HashMap::<String, Option<CodexThreadInfo>>::new(),
            traffic_windows: Vec::new(),
            autostart_enabled: true,
            dock_visible: preferences.dock_visible,
            dock_control_available: cfg!(target_os = "macos"),
            codex_state: "checking".to_owned(),
            vault_issue: None,
            codex_config_present: false,
            restart_required: false,
            desktop_restarted: false,
            requests: 0,
            raw_bytes: 0,
            sent_bytes: 0,
            compression_ratio: 0.0,
            update_state: "idle".to_owned(),
            update_message: "尚未检查更新".to_owned(),
            update_progress: 0,
            catalog: CatalogStatus {
                path: "—".to_owned(),
                state: "starting".to_owned(),
                source_path: None,
                models: Vec::new(),
                changes: Vec::new(),
                difference_counts: Default::default(),
                context: catalog::ContextStatus::default(),
                codex_context_limits: Default::default(),
                restart_required: false,
                loaded: false,
                request_verified: false,
                revision: String::new(),
                problem: None,
                metadata: CatalogMetadata::default(),
            },
        }
    }
}

#[derive(Debug)]
pub(crate) struct AppRuntime {
    routing: Mutex<crate::routing::Manager>,
    paths: RuntimePaths,
    listen_port: u16,
    preferences: Mutex<Preferences>,
    status: RwLock<AppStatus>,
    catalog: Mutex<CatalogStatus>,
    catalog_write_lock: AsyncMutex<()>,
    catalog_last_sync_ms: AtomicU64,
    catalog_sync_running: AtomicBool,
    compression_enabled: Arc<AtomicBool>,
    websocket_enabled: Arc<AtomicBool>,
    metrics: Arc<Metrics>,
    managed: Mutex<Option<ManagedConfig>>,
    proxy: AsyncMutex<Option<ProxyHandle>>,
    transport_changes: tokio::sync::watch::Sender<()>,
    transport_watch: Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
    traffic_persistence: AsyncMutex<Option<TrafficPersistence>>,
    lifecycle_lock: AsyncMutex<()>,
    codex_pid_before_restart: Mutex<Option<u32>>,
    activation_baseline: AtomicU64,
    activation_baseline_request_id: AtomicU64,
    pending_verification_models: Mutex<HashSet<String>>,
    shutting_down: AtomicBool,
    session_names: Arc<SessionNameCache>,
    session_name_task: AsyncMutex<Option<SessionNameTask>>,
    self_ref: OnceLock<Weak<Self>>,
}

#[derive(Debug)]
struct TrafficPersistence {
    stop: oneshot::Sender<()>,
    task: tauri::async_runtime::JoinHandle<io::Result<()>>,
}

impl AppRuntime {
    pub(crate) async fn with_routing<T: Send + 'static>(
        self: &Arc<Self>,
        f: impl FnOnce(&mut crate::routing::Manager) -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        let _lifecycle = self.lifecycle_lock.lock().await;
        let _catalog = self.catalog_write_lock.lock().await;
        if self.shutting_down.load(Ordering::Acquire) {
            return Err("Turbo 正在退出".into());
        }
        let runtime = self.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let mut routing = lock_mutex(&runtime.routing);
            let was_connected = routing.native_active(crate::routing::Agent::Codex);
            let result = f(&mut routing);
            if !was_connected && routing.native_active(crate::routing::Agent::Codex) {
                drop(routing);
                runtime.resume_codex_catalog();
            }
            result
        })
        .await
        .map_err(|_| "无法完成配置操作".to_owned())?
    }

    pub(crate) async fn apply_model_removal(
        self: &Arc<Self>,
        ticket: String,
    ) -> Result<(), String> {
        let runtime = self.clone();
        self.with_routing(move |m| {
            let agent = m.apply_model_removal(&ticket)?;
            runtime.after_model_change(m, agent);
            Ok(())
        })
        .await
    }

    pub(crate) fn after_model_change(
        &self,
        m: &crate::routing::Manager,
        agent: crate::routing::Agent,
    ) {
        if agent == crate::routing::Agent::Codex
            && !m.codex_bound()
            && lock_mutex(&self.catalog).state == "owned"
        {
            // Update the legacy catalog's revision under the same write lock.
            // Otherwise its next sync mistakes our own edit for an external one.
            match catalog::read_catalog(
                self.paths.catalog_home(),
                &self.paths.config_path,
                &self.paths.catalog_recovery_path(),
                true,
                false,
                false,
            ) {
                Ok(next) => {
                    self.set_pending_verification_models(std::iter::empty());
                    self.publish_catalog(next);
                }
                Err(error) => self.report_catalog_error(&error),
            }
        }
    }

    pub(crate) fn tray_text(&self) -> &'static str {
        let status = read_lock(&self.status);
        if status.config_state == "starting" {
            return "Turbo 正在启动";
        }
        if !status.service_healthy {
            return "Turbo 本地通道不可用";
        }
        if status.config_state == "error" {
            return "Turbo 有配置待恢复";
        }
        let incomplete = matches!(status.config_state.as_str(), "conflict" | "needs_https");
        drop(status);
        if incomplete || lock_mutex(&self.routing).has_problems() {
            "Turbo 部分接入需要处理"
        } else {
            "AI Cove Turbo 正在运行"
        }
    }
    pub(crate) fn new(paths: RuntimePaths) -> Arc<Self> {
        let listen_port = if cfg!(test) { 0 } else { DESKTOP_PROXY_PORT };
        Self::with_listen_port(paths, listen_port)
    }

    pub(crate) fn with_listen_port(paths: RuntimePaths, listen_port: u16) -> Arc<Self> {
        let preferences = load_preferences(&paths.preferences_path());
        let mut status = AppStatus::starting(&preferences);
        let session_names = SessionNameCache::new(codex_database_path(&paths.config_path));
        let catalog_status = catalog::starting_status(paths.catalog_home());
        status.catalog = catalog_status.clone();
        let metrics = Arc::new(Metrics::load_traffic(&paths.traffic_path()));
        let runtime = Arc::new(Self {
            routing: Mutex::new(crate::routing::Manager::new(
                paths.catalog_home().to_path_buf(),
                &paths.data_dir,
            )),
            paths,
            listen_port,
            compression_enabled: Arc::new(AtomicBool::new(preferences.compression_enabled)),
            websocket_enabled: Arc::new(AtomicBool::new(preferences.websocket_enabled)),
            preferences: Mutex::new(preferences),
            status: RwLock::new(status),
            catalog: Mutex::new(catalog_status),
            catalog_write_lock: AsyncMutex::new(()),
            catalog_last_sync_ms: AtomicU64::new(0),
            catalog_sync_running: AtomicBool::new(false),
            metrics,
            managed: Mutex::new(None),
            proxy: AsyncMutex::new(None),
            transport_changes: tokio::sync::watch::channel(()).0,
            transport_watch: Mutex::new(None),
            traffic_persistence: AsyncMutex::new(None),
            lifecycle_lock: AsyncMutex::new(()),
            codex_pid_before_restart: Mutex::new(None),
            activation_baseline: AtomicU64::new(0),
            activation_baseline_request_id: AtomicU64::new(0),
            pending_verification_models: Mutex::new(HashSet::new()),
            shutting_down: AtomicBool::new(false),
            session_names,
            session_name_task: AsyncMutex::new(None),
            self_ref: OnceLock::new(),
        });
        let _ = runtime.self_ref.set(Arc::downgrade(&runtime));
        runtime
    }

    pub(crate) async fn initialize(&self) {
        let _guard = self.lifecycle_lock.lock().await;
        if self.shutting_down.load(Ordering::Relaxed) {
            return;
        }
        self.start_session_name_task().await;
        self.start_traffic_persistence().await;
        let _transition;
        if self.proxy.lock().await.is_none() {
            _transition = lock_mutex(&self.routing).registry.transition();
            let credentials = lock_mutex(&self.routing).prepare_credentials(false);
            if let Err(error) = credentials {
                self.block(&error);
                return;
            }
            let proxy = match self.start_listener().await {
                Ok(proxy) => proxy,
                Err(error) => {
                    self.release_stale_routes().await;
                    self.block(&error);
                    return;
                }
            };
            let endpoint = proxy.endpoint().to_owned();
            self.watch_transport_changes(&proxy);
            *self.proxy.lock().await = Some(proxy);
            self.update_status(|status| {
                status.service_healthy = true;
                status.endpoint.clone_from(&endpoint);
                status.config_state = "starting".into();
                status.config_message = "本地通道已就绪，正在检查客户端".into();
            });
            let mut routing = lock_mutex(&self.routing);
            routing.prefer_websockets(self.websocket_enabled.load(Ordering::Relaxed));
            routing.listen(&endpoint);
            routing.recover();
        }
        let recovery = lock_mutex(&self.routing).require_recovered(crate::routing::Agent::Codex);
        if let Err(error) = recovery {
            self.codex_blocked(&error);
        } else if lock_mutex(&self.managed).is_none()
            && lock_mutex(&self.routing).codex_binding().is_none()
        {
            self.attach_codex().await;
        }
        let legacy_codex = lock_mutex(&self.managed).is_some();
        let skip_codex = self.has_upstream_override()
            || matches!(
                read_lock(&self.status).config_state.as_str(),
                "error" | "conflict"
            );
        {
            let mut routing = lock_mutex(&self.routing);
            routing.auto_connect(legacy_codex, skip_codex);
            routing.resume();
        }
        let _catalog = self.catalog_write_lock.lock().await;
        self.resume_codex_catalog();
        self.transport_changes.send_replace(());
    }

    async fn release_stale_routes(&self) {
        // Never leave a previously bound client pointed at a different process.
        // A partially published operation must wait for a healthy listener.
        let _catalog_guard = self.catalog_write_lock.lock().await;
        let mut routing = lock_mutex(&self.routing);
        routing.recover();
        if !routing.codex_bound() {
            let _ = self.recover_stale_config(&self.paths.recovery_path());
        }
    }

    fn native_codex_status(&self) {
        self.update_status(|status| {
            status.config_state = "direct".into();
            status.codex_state = "direct".into();
            status.config_message = "Codex 使用原生直连".into();
            status.provider = "—".into();
            status.upstream = AI_COVE_UPSTREAM.into();
            status.ai_cove_upstream = true;
            status.ai_cove_upstream_fix_available = false;
            status.restart_required = false;
        });
    }
    pub(crate) async fn set_agent_mode(
        self: &Arc<Self>,
        agent: crate::routing::Agent,
        managed: bool,
    ) -> Result<(), String> {
        let runtime = self.clone();
        self.with_routing(move |m| {
            if managed {
                let codex = lock_mutex(&runtime.managed).is_some();
                return m.connect_existing(agent, codex);
            }
            m.disconnect(agent)?;
            if agent == crate::routing::Agent::Codex {
                let mut owner = lock_mutex(&runtime.managed);
                let provider_conflict = if let Some(managed) = owner.as_ref() {
                    let outcome = restore(managed, &runtime.paths.recovery_path())
                        .map_err(|e| e.to_string())?;
                    owner.take();
                    outcome == RestoreOutcome::Conflict
                } else {
                    false
                };
                drop(owner);
                // Sync can fail after the catalog pointer and window were already written.
                if runtime.paths.catalog_recovery_path().exists() {
                    let restored = catalog::restore_catalog(
                        runtime.paths.catalog_home(),
                        &runtime.paths.config_path,
                        &runtime.paths.catalog_recovery_path(),
                    )
                    .map_err(|e| e.to_string())?;
                    runtime.publish_catalog(restored);
                }
                runtime.native_codex_status();
                if provider_conflict {
                    return Err("外部已修改 Codex，保留了外部值。".into());
                }
            }
            m.direct_manual_urls(agent)
        })
        .await
    }

    async fn attach_codex(&self) {
        let endpoint = read_lock(&self.status).endpoint.clone();
        let _catalog_guard = self.catalog_write_lock.lock().await;
        if let Err(error) = self.recover_model_settings_journal() {
            lock_mutex(&self.routing).defer_migration();
            self.report_catalog_error(&catalog::CatalogError::Journal(error));
            self.codex_blocked("上次写入未完成，请先修复 Codex 目录");
            return;
        }
        let recovery_path = self.paths.recovery_path();
        if let Err(error) = self.recover_stale_config(&recovery_path) {
            lock_mutex(&self.routing).defer_migration();
            self.codex_blocked(&error.to_string());
            return;
        }
        let source = if !self.has_upstream_override()
            && preflight(&self.paths.config_path)
                .is_ok_and(|p| upstream_compatibility(&p.upstream) == UpstreamCompatibility::AiCove)
        {
            crate::routing::PRESET
        } else {
            "legacy"
        };
        let _ = lock_mutex(&self.routing).migrate(source);
        if lock_mutex(&self.routing).prefers_direct(crate::routing::Agent::Codex) {
            self.native_codex_status();
            return;
        }
        let handoff_path = self.paths.session_handoff_path();
        let (session_handoff, handoff_error) = load_session_handoff(&handoff_path);

        let check = match preflight(&self.paths.config_path) {
            Ok(check) => check,
            Err(
                ConfigError::MissingProviderSelection
                | ConfigError::MissingProvider(_)
                | ConfigError::MissingBaseUrl(_),
            ) => {
                self.native_codex_status();
                return;
            }
            Err(error) => {
                if let ConfigError::InsecureUpstream {
                    provider,
                    upstream,
                    ai_cove,
                } = &error
                {
                    self.update_status(|status| {
                        status.config_state = "needs_https".to_owned();
                        status.config_message = error.to_string();
                        status.provider.clone_from(provider);
                        status.upstream.clone_from(upstream);
                        status.ai_cove_upstream = *ai_cove;
                        status.codex_state = "checking".to_owned();
                        status.restart_required = false;
                        status.ai_cove_upstream_fix_available = false;
                    });
                } else {
                    let ai_cove_fix_available = matches!(&error, ConfigError::LoopbackUpstream);
                    self.codex_blocked(&error.to_string());
                    if ai_cove_fix_available {
                        self.update_status(|status| status.ai_cove_upstream_fix_available = true);
                    }
                }
                return;
            }
        };

        // A previous override did not identify the owner of its credential. Never
        // reuse it for another client, or silently redirect its traffic to AI Cove.
        if self.has_upstream_override() {
            self.codex_blocked("旧版上游覆盖已停用，请在智能体页核对接入。其他客户端仍可使用。");
            return;
        }
        if !crate::routing::is_cove_address(check.upstream.as_str())
            || !lock_mutex(&self.routing).legacy_codex_allowed(&self.paths.config_path)
        {
            self.native_codex_status();
            return;
        }
        self.update_status(|status| {
            status.provider.clone_from(&check.provider);
            status.upstream = AI_COVE_UPSTREAM.to_owned();
            status.original_upstream = check.upstream.as_str().to_owned();
            status.ai_cove_upstream = true;
        });
        let websocket_enabled = self.websocket_enabled.load(Ordering::Relaxed);
        let managed = match take_over(&check, &endpoint, websocket_enabled, &recovery_path) {
            Ok(managed) => managed,
            Err(e) => {
                self.codex_blocked(&e.to_string());
                return;
            }
        };
        *lock_mutex(&self.managed) = Some(managed);
        let codex_pid = codex_desktop_process_id();
        self.apply_codex_activation(
            endpoint,
            session_handoff.as_ref(),
            &check,
            websocket_enabled,
            codex_pid,
        );
        if let Some(error) = handoff_error {
            self.report_session_handoff_error(&error);
        }
        if let Some(error) = clear_session_handoff(&handoff_path) {
            self.report_session_handoff_error(&error);
        }
    }

    // Called with the lifecycle and catalog locks held, after routing has settled.
    fn resume_codex_catalog(&self) {
        let legacy = lock_mutex(&self.managed).is_some();
        {
            let routing = lock_mutex(&self.routing);
            if routing.codex_assignment_pending_or_active()
                || routing.prefers_direct(crate::routing::Agent::Codex)
                || (!legacy && !routing.native_codex_uses_root(&self.paths.config_path))
                || self.paths.model_settings_journal_path().exists()
                || lock_mutex(&self.catalog).state == "owned"
            {
                return;
            }
        }
        let home = self.paths.catalog_home();
        let config = &self.paths.config_path;
        let recovery = self.paths.catalog_recovery_path();
        let result = if legacy {
            catalog::ensure_catalog(home, config, &recovery).map(Some)
        } else {
            catalog::resume_native_context(home, config, &recovery)
        };
        match result {
            Ok(None) => {}
            Ok(Some(catalog)) => {
                if !legacy && catalog.restart_required {
                    *lock_mutex(&self.codex_pid_before_restart) = codex_desktop_process_id();
                }
                self.catalog_last_sync_ms
                    .store(unix_time_ms(), Ordering::Relaxed);
                self.publish_catalog(catalog);
            }
            Err(error) => self.report_catalog_error(&error),
        }
    }

    pub(crate) fn transport_changes(&self) -> tokio::sync::watch::Receiver<()> {
        self.transport_changes.subscribe()
    }

    fn watch_transport_changes(&self, proxy: &ProxyHandle) {
        self.stop_transport_watch();
        let mut changes = proxy.capability_changes();
        let notifications = self.transport_changes.clone();
        *lock_mutex(&self.transport_watch) = Some(tauri::async_runtime::spawn(async move {
            while changes.changed().await.is_ok() {
                notifications.send_replace(());
            }
        }));
    }

    fn stop_transport_watch(&self) {
        if let Some(task) = lock_mutex(&self.transport_watch).take() {
            task.abort();
        }
    }

    fn describe_codex_binding(
        status: &mut AppStatus,
        binding: Result<Arc<crate::routing::Binding>, String>,
        verified: bool,
    ) {
        status.ai_cove_upstream_fix_available = false;
        status.codex_config_present = true;
        match binding {
            Ok(binding) => {
                status.config_state = "managed".into();
                status.provider.clone_from(&binding.source.name);
                status.upstream.clone_from(&binding.source.root);
                status.ai_cove_upstream = binding.source.is_preset();
                if matches!(status.codex_state.as_str(), "restarting" | "restart_failed")
                    || (binding.native
                        && !verified
                        && matches!(
                            status.codex_state.as_str(),
                            "waiting_start" | "restart_required" | "waiting_request"
                        ))
                {
                    return;
                }
                status.restart_required = false;
                if verified {
                    status.codex_state = "active".into();
                    status.config_message = "已观察到当前 Codex 接入的成功请求".into();
                } else {
                    status.codex_state = "assigned".into();
                    status.config_message = "Codex 已配置，等待当前接入的首次成功请求".into();
                }
            }
            Err(reason) => {
                status.restart_required = false;
                status.config_state = "blocked".into();
                status.codex_state = "unavailable".into();
                status.config_message = reason;
            }
        }
    }

    fn codex_status_snapshot(
        &self,
        requests: &[RequestEvent],
        successful_responses: u64,
    ) -> AppStatus {
        let binding = lock_mutex(&self.routing).codex_binding();
        let baseline = self.activation_baseline_request_id.load(Ordering::Relaxed);
        let verified = |model: Option<&str>| {
            let current = match &binding {
                Some(Ok(current)) => Some(current.as_ref()),
                Some(Err(_)) => return false,
                None => None,
            };
            requests
                .iter()
                .rev()
                .take_while(|r| r.id > baseline)
                .any(|r| r.is_successful_responses_for(model, current))
        };
        let catalog_request_verified = {
            let catalog = lock_mutex(&self.catalog);
            let mut pending = lock_mutex(&self.pending_verification_models);
            if !catalog.loaded || catalog.request_verified {
                false
            } else if pending.is_empty() {
                // A removal leaves no removed model that could serve a verification request.
                catalog.models.iter().any(|m| verified(Some(&m.slug)))
            } else {
                pending.retain(|slug| !verified(Some(slug)));
                pending.is_empty()
            }
        };
        let waiting_for_request = read_lock(&self.status).codex_state == "waiting_request";
        if binding.is_none()
            && successful_responses > self.activation_baseline.load(Ordering::Relaxed)
            && verified(None)
            && waiting_for_request
            && read_lock(&self.status).config_state == "managed"
        {
            self.update_status(|status| {
                status.codex_state = "active".to_owned();
                status.restart_required = false;
                status.config_message = "已观察到本次配置后的成功 Responses 请求".to_owned();
            });
        }
        let catalog_update = if catalog_request_verified {
            let mut catalog = lock_mutex(&self.catalog);
            if catalog.loaded && !catalog.request_verified {
                catalog.request_verified = true;
                Some(catalog.clone())
            } else {
                None
            }
        } else {
            None
        };
        if let Some(catalog) = catalog_update {
            self.update_status(|status| status.catalog = catalog);
        }
        let mut status = read_lock(&self.status).clone();
        let binding_verified = binding.is_some() && verified(None);
        if let Some(binding) = binding {
            Self::describe_codex_binding(&mut status, binding, binding_verified);
        }
        status
    }

    pub(crate) async fn status(&self) -> AppStatus {
        self.status_with_connections(false).await
    }

    pub(crate) async fn status_with_connections(&self, include_connections: bool) -> AppStatus {
        self.refresh_ownership().await;
        self.verify_codex_restart().await;
        let connections = self.connection_snapshot().await;
        let metrics = self.metrics.snapshot();
        let traffic = self.metrics.traffic_snapshot();
        let mut status =
            self.codex_status_snapshot(&traffic.recent_requests, metrics.successful_responses);
        status.vault_issue = lock_mutex(&self.routing).vault_issue();
        status.connection_snapshot = include_connections.then_some(connections);
        if let Some(proxy) = self.proxy.lock().await.as_ref() {
            (status.image_cache_bytes, status.image_cache_entries) = proxy.images.usage();
        }
        self.refresh_transport_status(&mut status).await;
        status.requests = metrics.requests;
        status.raw_bytes = metrics.raw_bytes;
        status.sent_bytes = metrics.sent_bytes;
        status.compression_verified = status.compression_enabled && metrics.compression_verified;
        status.websocket_verified = status.websocket_enabled && metrics.websocket_verified;
        status.websocket_zstd_verified =
            status.websocket_enabled && metrics.websocket_zstd_verified;
        status.websocket_handshakes = metrics.websocket_handshakes;
        status.websocket_raw_bytes = metrics.websocket_raw_bytes;
        status.websocket_sent_bytes = metrics.websocket_sent_bytes;
        status.websocket_messages = metrics.websocket_messages;
        status.http_fallbacks = metrics.http_fallbacks;
        status.hybrid_ws = metrics.hybrid_ws;
        status.hybrid_cold_start_http = metrics.hybrid_cold_start_http;
        status.hybrid_recovery_http = metrics.hybrid_recovery_http;
        status.hybrid_policy_http = metrics.hybrid_policy_http;
        status.hybrid_capability_http = metrics.hybrid_capability_http;
        status.hybrid_large_request_http = metrics.hybrid_large_request_http;
        status.direct_http = metrics.direct_http;
        self.session_names
            .observe_requests(&traffic.recent_requests)
            .await;
        self.session_names
            .observe_hints(&self.metrics.take_session_name_hints())
            .await;
        status.recent_requests = traffic.recent_requests;
        status.session_names = self.session_names.snapshot().await;
        status.traffic_windows = traffic.windows;
        if status.websocket_state != "conflict" {
            status.websocket_state = if !status.websocket_enabled {
                "disabled".to_owned()
            } else if metrics.websocket_active > 0 {
                "connected".to_owned()
            } else if metrics.websocket_verified {
                "closed".to_owned()
            } else if metrics.websocket_failures > 0 {
                "failed".to_owned()
            } else {
                "waiting".to_owned()
            };
        }
        status.compression_ratio = if metrics.raw_bytes == 0 {
            0.0
        } else {
            let saved = metrics.raw_bytes.saturating_sub(metrics.sent_bytes);
            let basis_points = saved.saturating_mul(10_000) / metrics.raw_bytes;
            f64::from(u32::try_from(basis_points).unwrap_or_default()) / 100.0
        };
        status
    }

    pub(crate) async fn reset_route_metrics(&self) -> io::Result<()> {
        self.metrics.reset_route_metrics();
        persist_traffic_once(Arc::clone(&self.metrics), self.paths.traffic_path(), false).await
    }

    async fn refresh_transport_status(&self, status: &mut AppStatus) {
        let capability_models = lock_mutex(&self.catalog)
            .models
            .iter()
            .map(|model| model.slug.clone())
            .collect::<Vec<_>>();
        let bindings = lock_mutex(&self.routing).registry.active_cove_bindings();
        let values = {
            let proxy = self.proxy.lock().await;
            proxy.as_ref().map(|proxy| {
                // Bound requests refresh their own capabilities with the authorized key.
                if !bindings
                    .iter()
                    .any(|b| b.agent == crate::routing::Agent::Codex)
                {
                    proxy.refresh_capabilities(&capability_models);
                }
                status.transport_capabilities_by_version = proxy.binding_capabilities(&bindings);
                (
                    proxy.prewarm_state(),
                    proxy.model_policy_status(),
                    // proxy.fast_models(),
                    proxy.capability_statuses(),
                    proxy.capability_reason(),
                )
            })
        };
        let Some((
            prewarm_state,
            model_policy,
            // fast_models,
            transport_capabilities,
            transport_capability_reason,
        )) = values
        else {
            status.prewarm_state = "disabled".to_owned();
            return;
        };
        status.prewarm_state = prewarm_state;
        status.model_policy = model_policy;
        // status.fast_models = fast_models;
        status.transport_capabilities = transport_capabilities;
        status.transport_capability_reason = transport_capability_reason;
    }

    async fn connection_snapshot(&self) -> ConnectionSnapshot {
        let proxy = self.proxy.lock().await;
        let snapshot = match proxy.as_ref() {
            Some(proxy) => proxy.connection_snapshot().await,
            None => ConnectionSnapshot::default(),
        };
        drop(proxy);
        self.session_names.observe_connections(&snapshot).await;
        snapshot
    }

    pub(crate) async fn update_model_policy(
        &self,
        update: ModelPolicyUpdate,
    ) -> Result<ModelPolicyStatus, String> {
        self.proxy
            .lock()
            .await
            .as_ref()
            .ok_or_else(|| "Turbo 代理尚未启动".to_owned())?
            .update_model_policy(update)
    }

    /*
    pub(crate) async fn set_model_fast(
        &self,
        slug: String,
        enabled: bool,
    ) -> Result<BTreeSet<String>, String> {
        if enabled
            && !lock_mutex(&self.catalog)
                .models
                .iter()
                .any(|model| model.slug == slug)
        {
            return Err("找不到这个模型候选".to_owned());
        }
        self.proxy
            .lock()
            .await
            .as_ref()
            .ok_or_else(|| "Turbo 代理尚未启动".to_owned())?
            .set_model_fast(slug, enabled)
    }
    */

    pub(crate) async fn clear_image_cache(&self) {
        if let Some(proxy) = self.proxy.lock().await.as_ref() {
            proxy.images.clear();
        }
    }

    pub(crate) async fn set_image_compression(
        &self,
        value: crate::image_processing::Settings,
    ) -> Result<(), String> {
        if !value.valid() {
            return Err("图片压缩参数超出范围".to_owned());
        }
        let proxy = self.proxy.lock().await;
        {
            let mut prefs = lock_mutex(&self.preferences);
            let mut next = prefs.clone();
            next.image_compression = value;
            save_preferences(&self.paths.preferences_path(), &next)
                .map_err(|error| error.to_string())?;
            *prefs = next;
        }
        if let Some(proxy) = proxy.as_ref() {
            proxy.images.configure(value)
        }
        self.update_status(|status| status.image_compression = value);
        Ok(())
    }

    pub(crate) fn set_compression(&self, enabled: bool) {
        self.compression_enabled.store(enabled, Ordering::Relaxed);
        self.metrics.reset_compression_verification();
        let preferences = {
            let mut preferences = lock_mutex(&self.preferences);
            preferences.compression_enabled = enabled;
            preferences.clone()
        };
        let _ = save_preferences(&self.paths.preferences_path(), &preferences);
        self.update_status(|status| {
            status.compression_enabled = enabled;
            status.compression_verified = false;
            if enabled {
                status.config_message = "压缩已开启，等待首次 JSON 请求验证".to_owned();
            }
        });
    }

    pub(crate) async fn set_websocket(
        &self,
        enabled: bool,
    ) -> Result<(), crate::config::ConfigError> {
        let _lifecycle = self.lifecycle_lock.lock().await;
        let _catalog = self.catalog_write_lock.lock().await;
        let managed = {
            let mut guard = lock_mutex(&self.managed);
            if let Some(owner) = guard.as_mut()
                && !lock_mutex(&self.routing).native_active(crate::routing::Agent::Codex)
            {
                set_managed_websocket(owner, enabled, &self.paths.recovery_path())?;
            }
            guard.is_some()
        };
        lock_mutex(&self.routing).prefer_websockets(enabled);
        self.websocket_enabled.store(enabled, Ordering::Relaxed);
        self.metrics.reset_websocket_verification();
        let preferences = {
            let mut preferences = lock_mutex(&self.preferences);
            preferences.websocket_enabled = enabled;
            preferences.clone()
        };
        let _ = save_preferences(&self.paths.preferences_path(), &preferences);
        let activation =
            managed.then(|| self.prepare_codex_activation(true, codex_desktop_process_id()));
        self.update_status(|status| {
            status.websocket_enabled = enabled;
            status.websocket_verified = false;
            status.websocket_zstd_verified = false;
            status.websocket_state = if enabled {
                "waiting".to_owned()
            } else {
                "disabled".to_owned()
            };
            if let Some((codex_state, restart_required, config_message)) = activation {
                status.codex_state = codex_state.to_owned();
                status.restart_required = restart_required;
                status.desktop_restarted = false;
                status.config_message = config_message.to_owned();
            }
        });
        self.transport_changes.send_replace(());
        Ok(())
    }

    pub(crate) fn autostart_initialized(&self) -> bool {
        lock_mutex(&self.preferences).autostart_initialized
    }

    pub(crate) fn set_autostart_state(&self, enabled: bool, initialized: bool) {
        let preferences = {
            let mut preferences = lock_mutex(&self.preferences);
            preferences.autostart_initialized = initialized;
            preferences.clone()
        };
        let _ = save_preferences(&self.paths.preferences_path(), &preferences);
        self.update_status(|status| status.autostart_enabled = enabled);
    }

    pub(crate) fn set_dock_state(&self, visible: bool) {
        let preferences = {
            let mut preferences = lock_mutex(&self.preferences);
            preferences.dock_visible = visible;
            preferences.clone()
        };
        let _ = save_preferences(&self.paths.preferences_path(), &preferences);
        self.update_status(|status| status.dock_visible = visible);
    }

    pub(crate) fn should_show_dock(&self, has_open_windows: bool) -> bool {
        has_open_windows || lock_mutex(&self.preferences).dock_visible
    }

    pub(crate) fn mark_desktop_restarting(&self) {
        self.update_status(|status| {
            status.codex_state = "restarting".to_owned();
            status.restart_required = true;
            status.desktop_restarted = false;
            status.config_message = "正在等待 Codex 完成退出并重新启动".to_owned();
        });
    }

    pub(crate) fn mark_desktop_restart_failed(&self, message: &str) {
        self.update_status(|status| {
            status.codex_state = "restart_failed".to_owned();
            status.restart_required = true;
            status.desktop_restarted = false;
            status.config_message = message.to_owned();
        });
    }

    pub(crate) fn mark_desktop_restarted(&self, pid: Option<u32>) {
        self.reset_activation_baseline();
        *lock_mutex(&self.codex_pid_before_restart) = pid;
        self.update_status(|status| {
            status.codex_state = "waiting_request".to_owned();
            status.desktop_restarted = true;
            status.restart_required = false;
            status.config_message = "已检测到 Codex 重新启动，等待首次请求验证".to_owned();
        });
        let catalog_update = {
            let mut catalog = lock_mutex(&self.catalog);
            if catalog.restart_required {
                catalog.restart_required = false;
                catalog.loaded = true;
                Some(catalog.clone())
            } else {
                None
            }
        };
        if let Some(catalog) = catalog_update {
            self.update_status(|status| status.catalog = catalog);
        }
        self.refresh_catalog();
    }

    #[allow(clippy::unused_async)]
    pub(crate) async fn model_catalog(&self) -> CatalogStatus {
        self.refresh_catalog();
        lock_mutex(&self.catalog).clone()
    }

    fn check_legacy_catalog_write(&self) -> Result<(), catalog::CatalogError> {
        if lock_mutex(&self.routing).codex_bound() {
            return Err(catalog::CatalogError::InvalidSchema(
                "Codex 目录由智能体配置管理，请在智能体页调整或解除接入。".into(),
            ));
        }
        Ok(())
    }

    pub(crate) async fn choose_context_window(
        &self,
        expected_window: i64,
        per_model: bool,
    ) -> Result<CatalogStatus, String> {
        let _lifecycle = self.lifecycle_lock.lock().await;
        let _guard = self.catalog_write_lock.lock().await;
        self.check_legacy_catalog_write()
            .map_err(|e| e.problem().detail)?;
        let mut next = lock_mutex(&self.catalog).clone();
        if !matches!(next.state.as_str(), "owned" | "external")
            || next.problem.is_some()
            || self.shutting_down.load(Ordering::Acquire)
        {
            return Err("请等待模型目录恢复后重试。".to_owned());
        }
        if next.state == "external" {
            let refreshed = self
                .refresh_pending_context()
                .map_err(|e| e.problem().detail)?;
            if refreshed.revision != next.revision
                || refreshed.context.global_window != Some(expected_window)
            {
                return Err("Codex 配置已变化，请核对最新窗口后重新选择。".into());
            }
            next = refreshed;
        } else if per_model {
            let bytes = fs::read(catalog::fixed_catalog_path(self.paths.catalog_home()))
                .map_err(|_| "无法读取模型目录，请检查后重试。")?;
            if catalog::revision(&bytes) != next.revision {
                return Err("模型目录已变化，请重新核对后再选择。".into());
            }
        }
        // 与 WebSocket 模式切换串行写入同一份配置。
        let managed_guard = lock_mutex(&self.managed);
        next.context = catalog::choose_context_window(
            self.paths.catalog_home(),
            &self.paths.config_path,
            &self.paths.catalog_recovery_path(),
            expected_window,
            per_model,
        )
        .map_err(|error| match error {
            catalog::CatalogError::ContentChanged => {
                "Codex 配置已变化，请刷新后重新选择。".to_owned()
            }
            _ => error.problem().detail,
        })?;
        drop(managed_guard);
        if per_model {
            *lock_mutex(&self.codex_pid_before_restart) = codex_desktop_process_id();
            next.state = "owned".into();
            next.restart_required = true;
            next.loaded = false;
            next.request_verified = false;
            self.set_pending_verification_models(
                next.models.iter().map(|model| model.slug.clone()),
            );
        }
        self.publish_catalog(next.clone());
        Ok(next)
    }

    pub(crate) async fn catalog_differences(
        &self,
    ) -> Result<catalog::CatalogDifferences, catalog::CatalogError> {
        let _guard = self.catalog_write_lock.lock().await;
        catalog::catalog_differences(
            self.paths.catalog_home(),
            &self.paths.config_path,
            &self.paths.catalog_recovery_path(),
        )
    }

    pub(crate) async fn resolve_catalog_differences(
        &self,
        revision: &str,
        decisions: &[catalog::DifferenceDecision],
    ) -> Result<CatalogStatus, catalog::CatalogError> {
        use catalog::CatalogError;
        let _guard = self.catalog_write_lock.lock().await;
        self.check_legacy_catalog_write()?;
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(CatalogError::InvalidSchema(
                "Turbo 正在退出，请稍后重试。".into(),
            ));
        }
        let current = lock_mutex(&self.catalog).clone();
        if current.state != "owned" || current.problem.is_some() {
            return Err(CatalogError::OwnershipConflict);
        }
        let home = self.paths.catalog_home();
        let config = &self.paths.config_path;
        let recovery = self.paths.catalog_recovery_path();
        self.recover_model_settings_journal().map_err(|detail| {
            let error = CatalogError::Journal(detail);
            self.report_catalog_error(&error);
            error
        })?;
        let prepared =
            catalog::prepare_catalog_differences(home, config, &recovery, revision, decisions)?;
        let modified = !prepared.changed.is_empty();
        let mut context = self.prepare_settings_journal(home, &prepared.before_revision(), true)?;
        context.journal.catalog_after_revision = prepared.after_revision();
        context.journal.metadata_after = Some(prepared.metadata_after().clone());
        if let Err(e) = write_model_settings_journal(&context.journal_path, &context.journal)
            .map_err(CatalogError::Write)
            .and_then(|()| prepared.check_current(config, &recovery))
        {
            remove_file_if_present(&context.journal_path).map_err(CatalogError::Write)?;
            return Err(e);
        }
        let write_result = prepared.write().and_then(|()| {
            catalog::read_catalog(
                home,
                config,
                &recovery,
                current.restart_required || modified,
                current.loaded && !modified,
                current.request_verified && !modified,
            )
        });
        let next = match write_result {
            Ok(next) => next,
            Err(error) => {
                if let Err(detail) = self.recover_model_settings_journal() {
                    let failure = CatalogError::Journal(detail);
                    self.report_catalog_error(&failure);
                    return Err(failure);
                }
                return Err(error);
            }
        };
        if let Err(detail) = Self::complete_model_settings_journal(&mut context) {
            let failure = CatalogError::Journal(detail);
            self.report_catalog_error(&failure);
            return Err(failure);
        }
        if modified {
            let mut pending = lock_mutex(&self.pending_verification_models);
            pending.extend(prepared.changed);
            pending.retain(|slug| next.models.iter().any(|m| &m.slug == slug));
        }
        self.publish_catalog(next.clone());
        Ok(next)
    }

    pub(crate) async fn repair_model_catalog(&self) -> Result<CatalogStatus, String> {
        let _lifecycle_guard = self.lifecycle_lock.lock().await;
        let _write_guard = self.catalog_write_lock.lock().await;
        self.check_legacy_catalog_write()
            .map_err(|e| e.problem().detail)?;
        if self.shutting_down.load(Ordering::Acquire) {
            return Err("Turbo 正在退出，请重新打开后再修复。".to_owned());
        }
        let current = lock_mutex(&self.catalog).clone();
        if current.problem.is_none() && current.state == "owned" {
            return Ok(current);
        }
        if !current
            .problem
            .as_ref()
            .is_some_and(|problem| problem.can_repair)
        {
            return Err("当前模型目录无法安全接管。请先检查 Codex 配置。".to_owned());
        }
        let journal = self.paths.model_settings_journal_path();
        if let Some(bytes) = read_optional_file(&journal).map_err(|error| error.to_string())? {
            match serde_json::from_slice::<ModelSettingsJournal>(&bytes) {
                Ok(_) => self.recover_model_settings_journal()?,
                Err(_) => catalog::quarantine_damaged_journal(&journal, &bytes)
                    .map_err(|error| error.problem().detail)?,
            }
        }
        let paths = self.paths.clone();
        let mut result = tauri::async_runtime::spawn_blocking(move || paths.repair_catalog(&[]))
            .await
            .map_err(|error| error.to_string())?;
        if matches!(result, Err(catalog::CatalogError::SourceUnavailable)) {
            self.report_catalog_error(&catalog::CatalogError::SourceUnavailable);
            let ai_cove = {
                let status = read_lock(&self.status);
                status.ai_cove_upstream
                    && Url::parse(&status.original_upstream)
                        .ok()
                        .is_some_and(|url| {
                            upstream_compatibility(&url) == UpstreamCompatibility::AiCove
                        })
            };
            if !ai_cove {
                return Err(
                    "没有可用的本地模型目录。请更新或重新安装 Codex，再点击修复。".to_owned(),
                );
            }
            let configured = catalog::configured_model(&self.paths.config_path)
                .map_err(|error| error.problem().detail)?;
            let models = self
                .fetch_discovery_catalog()
                .await
                .map_err(|error| error.to_string())?
                .into_repair_models(configured.as_deref());
            if models.is_empty() {
                return Err("当前密钥没有可用于恢复的 Codex 模型。请确认密钥有 Responses 模型权限，或更新 Codex 后重试。".to_owned());
            }
            let paths = self.paths.clone();
            result = tauri::async_runtime::spawn_blocking(move || paths.repair_catalog(&models))
                .await
                .map_err(|error| error.to_string())?;
        }
        match result {
            Ok(repaired) => {
                self.set_pending_verification_models(
                    repaired.models.iter().map(|model| model.slug.clone()),
                );
                self.catalog_last_sync_ms
                    .store(unix_time_ms(), Ordering::Relaxed);
                self.publish_catalog(repaired.clone());
                let source =
                    if read_lock(&self.status).ai_cove_upstream && !self.has_upstream_override() {
                        crate::routing::PRESET
                    } else {
                        "legacy"
                    };
                let _ = lock_mutex(&self.routing).migrate(source);
                Ok(repaired)
            }
            Err(error) => {
                self.report_catalog_error(&error);
                Err(error.problem().detail)
            }
        }
    }

    #[allow(clippy::unused_async)]
    pub(crate) async fn update_model_catalog(
        &self,
        updates: Vec<CatalogModelUpdate>,
        expected_revision: String,
    ) -> Result<CatalogStatus, catalog::CatalogError> {
        let _write_guard = self.catalog_write_lock.lock().await;
        self.check_legacy_catalog_write()?;
        let home = self
            .paths
            .config_path
            .parent()
            .and_then(Path::parent)
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
        let current = catalog::update_catalog(
            &home,
            &self.paths.config_path,
            &self.paths.catalog_recovery_path(),
            &updates,
            &expected_revision,
        )
        .map_err(|error| self.note_catalog_save_error(error))?;
        self.set_pending_verification_models(updates.iter().map(|update| update.slug.clone()));
        self.publish_catalog(current.clone());
        Ok(current)
    }

    #[allow(clippy::unused_async)]
    pub(crate) async fn save_model_catalog(
        &self,
        models: Vec<CatalogModel>,
        expected_revision: String,
    ) -> Result<CatalogStatus, catalog::CatalogError> {
        let _write_guard = self.catalog_write_lock.lock().await;
        self.check_legacy_catalog_write()?;
        let home = self
            .paths
            .config_path
            .parent()
            .and_then(Path::parent)
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
        let current = catalog::save_catalog_models(
            &home,
            &self.paths.config_path,
            &self.paths.catalog_recovery_path(),
            &models,
            &expected_revision,
        )
        .map_err(|error| self.note_catalog_save_error(error))?;
        self.set_pending_verification_models(models.iter().map(|model| model.slug.clone()));
        self.publish_catalog(current.clone());
        Ok(current)
    }

    fn prepare_model_settings_journal(
        &self,
        home: &Path,
        expected_revision: &str,
    ) -> Result<ModelSettingsJournalContext, catalog::CatalogError> {
        self.prepare_settings_journal(home, expected_revision, false)
    }

    fn prepare_settings_journal(
        &self,
        home: &Path,
        expected_revision: &str,
        catalog_only: bool,
    ) -> Result<ModelSettingsJournalContext, catalog::CatalogError> {
        let fixed_path = catalog::fixed_catalog_path(home);
        let before = fs::read(&fixed_path).map_err(catalog::CatalogError::Read)?;
        let metadata_before = catalog::read_metadata(home);
        let policy_path = self.paths.model_policy_path();
        let journal_path = self.paths.model_settings_journal_path();
        let journal = ModelSettingsJournal {
            version: MODEL_SETTINGS_JOURNAL_VERSION,
            catalog_only,
            catalog_before_revision: expected_revision.to_owned(),
            catalog_before: before.clone(),
            catalog_after_revision: None,
            metadata_before: metadata_before.clone(),
            metadata_after: None,
            policy_before: if catalog_only {
                None
            } else {
                read_optional_file(&policy_path).map_err(catalog::CatalogError::Read)?
            },
            policy_after_revision: None,
            policy_after: None,
            committed: false,
        };
        write_model_settings_journal(&journal_path, &journal)
            .map_err(catalog::CatalogError::Write)?;
        Ok(ModelSettingsJournalContext {
            before,
            metadata_before,
            policy_path,
            journal_path,
            journal,
        })
    }

    async fn rollback_model_settings_catalog(
        &self,
        home: &Path,
        context: &ModelSettingsJournalContext,
        catalog: CatalogStatus,
        error: String,
    ) -> ModelSettingsSaveStatus {
        let rollback = catalog::restore_catalog_bytes(
            home,
            &self.paths.config_path,
            &self.paths.catalog_recovery_path(),
            &catalog.revision,
            &context.before,
        );
        if let Ok(restored) = rollback {
            self.set_pending_verification_models(std::iter::empty());
            if let Err(metadata_error) = catalog::save_metadata(home, &context.metadata_before) {
                return ModelSettingsSaveStatus {
                    catalog: restored,
                    model_policy: self.current_model_policy().await,
                    rolled_back: false,
                    partial_failure: true,
                    error: Some(format!(
                        "model_settings_partial_failure:{error};metadata_rollback:{metadata_error}"
                    )),
                };
            }
            let _ = remove_file_if_present(&context.journal_path);
            self.publish_catalog(restored);
            return ModelSettingsSaveStatus {
                catalog: self.model_catalog().await,
                model_policy: self.current_model_policy().await,
                rolled_back: true,
                partial_failure: false,
                error: Some(format!("model_settings_rollback:{error}")),
            };
        }
        self.set_pending_verification_models(std::iter::empty());
        ModelSettingsSaveStatus {
            catalog,
            model_policy: self.current_model_policy().await,
            rolled_back: false,
            partial_failure: true,
            error: Some(format!("model_settings_partial_failure:{error}")),
        }
    }

    fn complete_model_settings_journal(
        context: &mut ModelSettingsJournalContext,
    ) -> Result<(), String> {
        if !context.journal.catalog_only {
            context.journal.policy_after_revision = read_optional_file(&context.policy_path)
                .map_err(|error| error.to_string())?
                .map(|bytes| catalog::revision(&bytes));
        }
        context.journal.committed = true;
        write_model_settings_journal(&context.journal_path, &context.journal)
            .map_err(|error| format!("model_settings_journal_failed:{error}"))?;
        remove_file_if_present(&context.journal_path)
            .map_err(|error| format!("model_settings_journal_cleanup_failed:{error}"))
    }

    pub(crate) async fn save_model_settings(
        &self,
        models: Vec<CatalogModel>,
        expected_revision: String,
        policy: ModelPolicyUpdate,
        removed_slugs: Vec<String>,
    ) -> Result<ModelSettingsSaveStatus, String> {
        let _write_guard = self.catalog_write_lock.lock().await;
        self.check_legacy_catalog_write()
            .map_err(|e| e.problem().detail)?;
        let home = self
            .paths
            .config_path
            .parent()
            .and_then(Path::parent)
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
        let mut context = self
            .prepare_model_settings_journal(&home, &expected_revision)
            .map_err(|error| self.note_catalog_save_error(error).problem().detail)?;
        let (catalog_after_revision, metadata_after) = match catalog::preview_catalog_models(
            &home,
            &self.paths.config_path,
            &self.paths.catalog_recovery_path(),
            &models,
            &expected_revision,
            &removed_slugs,
        ) {
            Ok(preview) => preview,
            Err(error) => {
                let _ = remove_file_if_present(&context.journal_path);
                return Err(self.note_catalog_save_error(error).problem().detail);
            }
        };
        context.journal.catalog_after_revision = Some(catalog_after_revision);
        context.journal.metadata_after = Some(metadata_after);
        context.journal.policy_after = Some(journal_policy(&policy));
        if let Err(error) = write_model_settings_journal(&context.journal_path, &context.journal) {
            let _ = remove_file_if_present(&context.journal_path);
            self.report_catalog_error(&catalog::CatalogError::Journal(error.to_string()));
            return Err(format!("model_settings_journal_failed:{error}"));
        }
        let catalog = match catalog::save_catalog_models_with_removals(
            &home,
            &self.paths.config_path,
            &self.paths.catalog_recovery_path(),
            &models,
            &expected_revision,
            &removed_slugs,
        ) {
            Ok(catalog) => catalog,
            Err(error) => {
                let error = self.note_catalog_save_error(error);
                let catalog_restored = fs::read(catalog::fixed_catalog_path(&home))
                    .is_ok_and(|bytes| bytes == context.before);
                let metadata_restored = catalog::read_metadata(&home) == context.metadata_before;
                if catalog_restored && metadata_restored {
                    let _ = remove_file_if_present(&context.journal_path);
                    return Err(error.problem().detail);
                }
                let catalog = match catalog::read_catalog(
                    &home,
                    &self.paths.config_path,
                    &self.paths.catalog_recovery_path(),
                    true,
                    false,
                    false,
                ) {
                    Ok(catalog) => catalog,
                    Err(_) => self.model_catalog().await,
                };
                self.set_pending_verification_models(std::iter::empty());
                let catalog = catalog::failed_status(
                    catalog,
                    &catalog::CatalogError::Journal(error.problem().detail),
                );
                self.publish_catalog(catalog.clone());
                return Ok(ModelSettingsSaveStatus {
                    catalog,
                    model_policy: self.current_model_policy().await,
                    rolled_back: false,
                    partial_failure: true,
                    error: Some(format!("model_settings_partial_failure:{error}")),
                });
            }
        };
        let model_policy = match self.update_model_policy(policy).await {
            Ok(status) => status,
            Err(error) => {
                return Ok(self
                    .rollback_model_settings_catalog(&home, &context, catalog, error)
                    .await);
            }
        };
        if let Err(error) = Self::complete_model_settings_journal(&mut context) {
            let catalog =
                catalog::failed_status(catalog, &catalog::CatalogError::Journal(error.clone()));
            self.publish_catalog(catalog.clone());
            return Ok(ModelSettingsSaveStatus {
                catalog,
                model_policy,
                rolled_back: false,
                partial_failure: true,
                error: Some(format!("model_settings_journal_failed:{error}")),
            });
        }
        self.set_pending_verification_models(models.iter().map(|model| model.slug.clone()));
        self.publish_catalog(catalog.clone());
        Ok(ModelSettingsSaveStatus {
            catalog,
            model_policy,
            rolled_back: false,
            partial_failure: false,
            error: None,
        })
    }

    fn recover_model_settings_journal(&self) -> Result<(), String> {
        let journal_path = self.paths.model_settings_journal_path();
        let bytes = match fs::read(&journal_path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(format!("无法读取模型设置恢复记录：{error}")),
        };
        let journal: ModelSettingsJournal = serde_json::from_slice(&bytes)
            .map_err(|error| format!("模型设置恢复记录无效：{error}"))?;
        if journal.version != MODEL_SETTINGS_JOURNAL_VERSION {
            return Err("模型设置恢复记录版本不受支持".to_owned());
        }
        let home = self
            .paths
            .config_path
            .parent()
            .and_then(Path::parent)
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
        let fixed_path = catalog::fixed_catalog_path(&home);
        let current_catalog =
            fs::read(&fixed_path).map_err(|error| format!("无法读取待恢复的模型目录：{error}"))?;
        let current_catalog_revision = catalog::revision(&current_catalog);
        let catalog_before = current_catalog_revision == journal.catalog_before_revision;
        let catalog_after = journal
            .catalog_after_revision
            .as_deref()
            .is_some_and(|revision| revision == current_catalog_revision);
        if !catalog_before && !catalog_after {
            return Err("模型目录在联合保存恢复期间发生外部修改，请人工确认".to_owned());
        }

        let metadata_current = catalog::read_metadata(&home);
        let metadata_before = metadata_current == journal.metadata_before;
        let metadata_after = journal
            .metadata_after
            .as_ref()
            .is_some_and(|metadata| metadata_current == *metadata);
        if !metadata_before && !metadata_after {
            return Err("模型目录元数据在联合保存恢复期间发生外部修改，请人工确认".to_owned());
        }

        let policy_path = self.paths.model_policy_path();
        let (policy_before, policy_after) = if journal.catalog_only {
            (true, false)
        } else {
            let current_policy = read_optional_file(&policy_path)
                .map_err(|error| format!("无法读取待恢复的传输策略：{error}"))?;
            let policy_before = optional_revision(current_policy.as_deref())
                == optional_revision(journal.policy_before.as_deref());
            let policy_after = journal
                .policy_after_revision
                .as_deref()
                .is_some_and(|revision| {
                    optional_revision(current_policy.as_deref()).as_deref() == Some(revision)
                })
                || journal.policy_after.as_ref().is_some_and(|expected| {
                    current_policy
                        .as_deref()
                        .and_then(parse_journal_policy)
                        .is_some_and(|current| current == *expected)
                });
            (policy_before, policy_after)
        };
        if !policy_before && !policy_after {
            return Err("传输策略在联合保存恢复期间发生外部修改，请人工确认".to_owned());
        }

        if journal.committed {
            return remove_file_if_present(&journal_path)
                .map_err(|error| format!("无法清理模型设置恢复记录：{error}"));
        }
        if catalog_after {
            if journal.catalog_only {
                catalog::undo_review_write(
                    &home,
                    &self.paths.config_path,
                    &self.paths.catalog_recovery_path(),
                    &current_catalog_revision,
                    &journal.catalog_before,
                )
                .map_err(|e| format!("无法恢复模型目录：{e}"))?;
            } else {
                catalog::restore_catalog_bytes(
                    &home,
                    &self.paths.config_path,
                    &self.paths.catalog_recovery_path(),
                    &current_catalog_revision,
                    &journal.catalog_before,
                )
                .map_err(|e| format!("无法恢复模型目录：{e}"))?;
            }
        }
        if catalog_after || metadata_after {
            catalog::save_metadata(&home, &journal.metadata_before)
                .map_err(|error| format!("无法恢复模型目录元数据：{error}"))?;
        }
        if policy_after {
            restore_optional_file(&policy_path, journal.policy_before.as_deref())
                .map_err(|error| format!("无法恢复传输策略：{error}"))?;
        }
        remove_file_if_present(&journal_path)
            .map_err(|error| format!("无法清理模型设置恢复记录：{error}"))
    }

    async fn current_model_policy(&self) -> ModelPolicyStatus {
        self.proxy.lock().await.as_ref().map_or_else(
            || ModelPolicyStatus {
                default_transport: "auto".to_owned(),
                models: std::collections::HashMap::new(),
                reason: Some("Turbo 代理尚未启动".to_owned()),
            },
            ProxyHandle::model_policy_status,
        )
    }

    async fn codex_catalog_headers(
        &self,
    ) -> Result<axum::http::HeaderMap, catalog_discovery::DiscoveryError> {
        use catalog_discovery::DiscoveryError::{InvalidUpstream, MissingCredentials};
        let owner = lock_mutex(&self.managed).clone().ok_or(InvalidUpstream)?;
        let original = owner.original_preflight().map_err(|_| InvalidUpstream)?;
        if self.has_upstream_override()
            || upstream_compatibility(&original.upstream) != UpstreamCompatibility::AiCove
        {
            return Err(InvalidUpstream);
        }
        let binding = lock_mutex(&self.routing).codex_binding();
        if let Some(binding) = binding {
            let binding = binding.map_err(|_| MissingCredentials)?;
            if !binding.native || !binding.source.is_preset() {
                return Err(InvalidUpstream);
            }
            return binding.authorize().await.map_err(|()| MissingCredentials);
        }
        if managed_ownership(&owner).ok() != Some(ManagedOwnership::Owned) {
            return Err(InvalidUpstream);
        }
        let registry = lock_mutex(&self.routing).registry.clone();
        registry
            .local_headers(Some(crate::routing::Agent::Codex))
            .await
            .map_err(|_| MissingCredentials)
    }

    async fn fetch_discovery_catalog(
        &self,
    ) -> Result<DiscoveryResult, catalog_discovery::DiscoveryError> {
        let upstream = self
            .catalog_upstream()
            .map_err(|_| catalog_discovery::DiscoveryError::InvalidUpstream)?;
        let headers = self.codex_catalog_headers().await?;
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| catalog_discovery::DiscoveryError::Network)?;
        catalog_discovery::fetch(&client, &upstream, &headers, env!("CARGO_PKG_VERSION")).await
    }

    pub(crate) async fn discover_model_catalog(
        &self,
    ) -> Result<DiscoveryResult, catalog_discovery::DiscoveryError> {
        let read_only = lock_mutex(&self.catalog).problem.is_some();
        let mut result = self.fetch_discovery_catalog().await?;
        let _write_guard = self.catalog_write_lock.lock().await;
        if read_only || lock_mutex(&self.catalog).problem.is_some() {
            return Ok(result);
        }
        let existing = lock_mutex(&self.catalog)
            .models
            .iter()
            .map(|model| (model.slug.clone(), model.max_context_window))
            .collect::<std::collections::HashMap<_, _>>();
        for model in &mut result.models {
            if let (Some(current), Some(discovered)) = (
                existing.get(&model.slug).copied().flatten(),
                model.max_context_window,
            ) && current != discovered
            {
                let conservative_max = current.min(discovered);
                model.max_context_window = Some(conservative_max);
                model.context_window = model
                    .context_window
                    .map(|context| context.min(conservative_max));
                model
                    .field_sources
                    .insert("maxContextWindow".to_owned(), "冲突".to_owned());
                model.conflicts.push(format!(
                    "max_context_window: 已配置 {current}，上游报告 {discovered}"
                ));
            }
        }
        // Discovery describes a remote provider; it must not replace the Codex snapshot or local decisions.
        let home = self.paths.catalog_home();
        let metadata = CatalogMetadata {
            source_url: Some(result.source_url.clone()),
            source_version: result.source_version.clone(),
            fetched_at: Some(result.fetched_at.clone()),
            etag: result.etag.clone(),
            metadata_path: Some(
                catalog::fixed_catalog_path(home)
                    .with_file_name("ai_cove_turbo.metadata.json")
                    .display()
                    .to_string(),
            ),
            ..catalog::read_metadata(home)
        };
        catalog::save_metadata(home, &metadata)
            .map_err(|_| catalog_discovery::DiscoveryError::MetadataWrite)?;
        lock_mutex(&self.catalog).metadata = metadata.clone();
        self.update_status(|app_status| app_status.catalog.metadata = metadata);
        Ok(result)
    }

    #[allow(clippy::unused_async)]
    pub(crate) async fn restore_model_catalog(
        &self,
    ) -> Result<CatalogStatus, catalog::CatalogError> {
        let _write_guard = self.catalog_write_lock.lock().await;
        self.check_legacy_catalog_write()?;
        let home = self
            .paths
            .config_path
            .parent()
            .and_then(Path::parent)
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
        let current = catalog::restore_catalog(
            &home,
            &self.paths.config_path,
            &self.paths.catalog_recovery_path(),
        )?;
        *lock_mutex(&self.catalog) = current.clone();
        self.update_status(|status| status.catalog = current.clone());
        Ok(current)
    }

    #[allow(clippy::unused_async)]
    pub(crate) async fn reclaim_model_catalog(
        &self,
    ) -> Result<CatalogStatus, catalog::CatalogError> {
        let _write_guard = self.catalog_write_lock.lock().await;
        self.check_legacy_catalog_write()?;
        let home = self
            .paths
            .config_path
            .parent()
            .and_then(Path::parent)
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
        let current = catalog::reclaim_catalog(
            &home,
            &self.paths.config_path,
            &self.paths.catalog_recovery_path(),
        )?;
        self.publish_catalog(current.clone());
        Ok(current)
    }

    pub(crate) async fn verify_codex_restart(&self) {
        {
            let status = read_lock(&self.status);
            if status.codex_state == "restarting"
                || (!status.catalog.restart_required
                    && !matches!(
                        status.codex_state.as_str(),
                        "restart_required" | "waiting_start" | "restart_failed"
                    ))
            {
                return;
            }
        }
        let previous = *lock_mutex(&self.codex_pid_before_restart);
        let current = tauri::async_runtime::spawn_blocking(codex_desktop_process_id)
            .await
            .ok()
            .flatten();
        if codex_restart_observed(previous, current) {
            self.mark_desktop_restarted(current);
        }
    }

    pub(crate) fn set_update_status(&self, state: &str, message: &str, progress: u8) {
        self.update_status(|status| {
            status.update_state = state.to_owned();
            status.update_message = message.to_owned();
            status.update_progress = progress;
        });
    }

    pub(crate) async fn confirm_non_ai_cove(&self) {
        let upstream = read_lock(&self.status).upstream.clone();
        if upstream == "—" {
            return;
        }
        let preferences = {
            let mut preferences = lock_mutex(&self.preferences);
            preferences.confirmed_non_ai_cove_upstream = Some(upstream);
            preferences.clone()
        };
        let _ = save_preferences(&self.paths.preferences_path(), &preferences);
        self.initialize().await;
    }

    fn has_upstream_override(&self) -> bool {
        lock_mutex(&self.preferences).upstream_override.is_some()
    }

    fn catalog_upstream(&self) -> Result<Url, ConfigError> {
        Url::parse(AI_COVE_UPSTREAM).map_err(ConfigError::InvalidBaseUrl)
    }

    async fn start_listener(&self) -> Result<ProxyHandle, String> {
        let upstream = self.catalog_upstream().map_err(|e| e.to_string())?;
        let codex_config = preflight(&self.paths.config_path)
            .ok()
            .filter(|check| {
                !self.has_upstream_override()
                    && !lock_mutex(&self.routing).prefers_direct(crate::routing::Agent::Codex)
                    && crate::routing::is_cove_address(check.upstream.as_str())
            })
            .map(|_| self.paths.config_path.clone());
        let registry = lock_mutex(&self.routing).registry.clone();
        let proxy = start_proxy_with_routes(
            ProxyOptions {
                upstream,
                compression_enabled: Arc::clone(&self.compression_enabled),
                websocket_enabled: Arc::clone(&self.websocket_enabled),
                ai_cove_private_websocket_zstd: true,
                metrics: Arc::clone(&self.metrics),
                listen_port: self.listen_port,
            },
            crate::proxy::ModelPolicyStore::automatic(self.paths.model_policy_path()),
            codex_config,
            registry,
        )
        .await
        .map_err(|error| match error {
            ProxyError::Bind(error) if error.kind() == io::ErrorKind::AddrInUse => {
                format!(
                    "Turbo 本地端口 {} 已被占用，请释放端口后重试",
                    self.listen_port
                )
            }
            error => error.to_string(),
        })?;
        proxy
            .images
            .configure(lock_mutex(&self.preferences).image_compression);
        Ok(proxy)
    }

    fn codex_blocked(&self, reason: &str) {
        self.update_status(|status| {
            status.config_state = "blocked".into();
            status.config_message = reason.to_owned();
            status.codex_state = "unavailable".into();
            status.codex_config_present = self.paths.config_path.exists();
            status.restart_required = false;
        });
    }

    pub(crate) async fn set_ai_cove_upstream(&self) -> Result<(), ConfigError> {
        replace_loopback_upstream(&self.paths.config_path)?;
        self.update_status(|status| {
            status.ai_cove_upstream_fix_available = false;
            status.config_state = "starting".to_owned();
            status.config_message = format!("已设置 AI Cove 上游 {AI_COVE_UPSTREAM}，正在重新接管");
        });
        self.initialize().await;
        Ok(())
    }

    pub(crate) async fn retry_takeover(&self) -> Result<(), String> {
        self.initialize().await;
        {
            let status = read_lock(&self.status);
            if matches!(
                status.config_state.as_str(),
                "blocked" | "error" | "conflict" | "needs_https"
            ) {
                return Err(status.config_message.clone());
            }
        }
        Ok(())
    }

    pub(crate) async fn resume_after_failed_update(&self) {
        self.shutting_down.store(false, Ordering::Relaxed);
        self.initialize().await;
    }

    pub(crate) async fn shutdown(&self) -> Result<(), ConfigError> {
        let _guard = self.lifecycle_lock.lock().await;
        let _catalog_guard = self.catalog_write_lock.lock().await;
        let _transition = lock_mutex(&self.routing).registry.transition();
        let detached = lock_mutex(&self.routing).shutdown();
        if let Err(error) = detached {
            self.update_status(|s| {
                s.config_state = "error".into();
                s.config_message = format!("有客户端待恢复，Turbo 继续运行。{error}");
            });
            return Err(ConfigError::Write(io::Error::other(error)));
        }
        self.shutting_down.store(true, Ordering::Relaxed);
        self.stop_session_name_task().await;
        let managed = lock_mutex(&self.managed).clone();
        let recovery_path = self.paths.recovery_path();
        let handoff_path = self.paths.session_handoff_path();
        let session_handoff = session_handoff_for_shutdown(
            managed.as_ref(),
            &read_lock(&self.status),
            codex_desktop_process_id(),
        );
        if let Some(managed) = managed {
            match restore(&managed, &recovery_path) {
                Ok(RestoreOutcome::Restored) => {
                    let handoff_error = session_handoff.as_ref().map_or_else(
                        || clear_session_handoff(&handoff_path),
                        |handoff| write_session_handoff(&handoff_path, handoff).err(),
                    );
                    lock_mutex(&self.managed).take();
                    self.update_status(|status| {
                        status.config_state = "restored".to_owned();
                        status.config_message = "Codex 配置已恢复".to_owned();
                    });
                    if let Some(error) = handoff_error {
                        self.report_session_handoff_error(&error);
                    }
                }
                Ok(RestoreOutcome::NoRecord) => {
                    let handoff_error = clear_session_handoff(&handoff_path);
                    lock_mutex(&self.managed).take();
                    self.update_status(|status| {
                        status.config_state = "restored".to_owned();
                        status.config_message = "Codex 配置已恢复".to_owned();
                    });
                    if let Some(error) = handoff_error {
                        self.report_session_handoff_error(&error);
                    }
                }
                Ok(RestoreOutcome::Conflict) => {
                    let handoff_error = clear_session_handoff(&handoff_path);
                    lock_mutex(&self.managed).take();
                    self.update_status(|status| {
                        status.config_state = "conflict".to_owned();
                        status.config_message = "外部配置已取得所有权，Turbo 未覆盖该值".to_owned();
                    });
                    if let Some(error) = handoff_error {
                        self.report_session_handoff_error(&error);
                    }
                }
                Err(error) => {
                    self.shutting_down.store(false, Ordering::Relaxed);
                    self.update_status(|status| {
                        status.config_state = "error".to_owned();
                        status.config_message =
                            format!("恢复 Codex 配置失败，Turbo 继续运行：{error}");
                    });
                    return Err(error);
                }
            }
        }
        if self.paths.catalog_recovery_path().exists() {
            let home = self
                .paths
                .config_path
                .parent()
                .and_then(Path::parent)
                .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
            let restored = catalog::restore_catalog(
                &home,
                &self.paths.config_path,
                &self.paths.catalog_recovery_path(),
            );
            match restored {
                Ok(catalog) => self.publish_catalog(catalog),
                Err(
                    error @ (catalog::CatalogError::RecoveryJson(_)
                    | catalog::CatalogError::OwnershipConflict
                    | catalog::CatalogError::InvalidPointer),
                ) => {
                    // 无法安全还原目录指针时保留现场，仍让用户退出 Turbo。
                    self.report_catalog_error(&error);
                }
                Err(error) => {
                    self.shutting_down.store(false, Ordering::Relaxed);
                    return Err(ConfigError::Write(io::Error::other(error.to_string())));
                }
            }
        }
        self.stop_transport_watch();
        let proxy = self.proxy.lock().await.take();
        if let Some(proxy) = proxy {
            proxy.stop().await;
        }
        self.stop_traffic_persistence().await?;
        self.update_status(|status| status.service_healthy = false);
        Ok(())
    }

    async fn start_traffic_persistence(&self) {
        let mut persistence = self.traffic_persistence.lock().await;
        if persistence.is_some() {
            return;
        }
        let (stop, stopped) = oneshot::channel();
        let metrics = Arc::clone(&self.metrics);
        let path = self.paths.traffic_path();
        let task = tauri::async_runtime::spawn(persist_traffic(metrics, path, stopped));
        *persistence = Some(TrafficPersistence { stop, task });
    }

    async fn start_session_name_task(&self) {
        let mut task = self.session_name_task.lock().await;
        if task.is_none() {
            *task = Some(self.session_names.start());
        }
    }

    async fn stop_session_name_task(&self) {
        let task = self.session_name_task.lock().await.take();
        if let Some(task) = task {
            task.stop().await;
        }
    }

    async fn stop_traffic_persistence(&self) -> Result<(), ConfigError> {
        let persistence = self.traffic_persistence.lock().await.take();
        if let Some(persistence) = persistence {
            let _ = persistence.stop.send(());
            if matches!(persistence.task.await, Ok(Ok(()))) {
                return Ok(());
            }
        }
        persist_traffic_once(Arc::clone(&self.metrics), self.paths.traffic_path(), false)
            .await
            .map_err(ConfigError::TrafficWrite)
    }

    async fn refresh_ownership(&self) {
        if self.shutting_down.load(Ordering::Relaxed)
            || lock_mutex(&self.routing).native_active(crate::routing::Agent::Codex)
        {
            return;
        }
        let managed = lock_mutex(&self.managed).clone();
        let Some(managed) = managed else {
            return;
        };
        match managed_ownership(&managed) {
            Ok(ManagedOwnership::Owned) => {}
            Ok(ManagedOwnership::BaseUrlLost) => {
                let _ = restore(&managed, &self.paths.recovery_path());
                lock_mutex(&self.managed).take();
                self.update_status(|status| {
                    status.config_state = "conflict".to_owned();
                    status.config_message =
                        "检测到外部修改，Turbo 已停止接管且不会覆盖当前 base_url".to_owned();
                    status.restart_required = false;
                });
            }
            Ok(ManagedOwnership::WebSocketLost) => {
                let mut managed_guard = lock_mutex(&self.managed);
                if let Some(managed) = managed_guard.as_mut() {
                    let _ = relinquish_websocket(managed, &self.paths.recovery_path());
                }
                drop(managed_guard);
                self.update_status(|status| {
                    status.config_state = "conflict".to_owned();
                    status.websocket_state = "conflict".to_owned();
                    status.websocket_verified = false;
                    status.config_message = "检测到外部修改 supports_websockets；HTTP 通道继续运行，Turbo 不再覆盖该字段".to_owned();
                    status.restart_required = false;
                });
            }
            Err(error) => {
                self.update_status(|status| {
                    status.config_state = "error".to_owned();
                    status.config_message =
                        format!("读取 Codex 配置失败，Turbo 保持当前通道：{error}");
                });
            }
        }
    }

    fn block(&self, message: &str) {
        self.update_status(|status| {
            status.service_healthy = false;
            status.config_state = "blocked".to_owned();
            status.config_message = message.to_owned();
            status.endpoint = "—".to_owned();
            status.codex_state = "checking".to_owned();
            status.restart_required = false;
            status.ai_cove_upstream_fix_available = false;
        });
    }

    fn apply_codex_activation(
        &self,
        endpoint: String,
        session_handoff: Option<&SessionHandoff>,
        check: &Preflight,
        websocket_enabled: bool,
        codex_pid: Option<u32>,
    ) {
        let config_changed = config_requires_codex_restart(
            session_handoff,
            check,
            &endpoint,
            websocket_enabled,
            codex_pid,
        );
        let (codex_state, restart_required, config_message) =
            self.prepare_codex_activation(config_changed, codex_pid);
        self.update_status(|status| {
            status.service_healthy = true;
            status.endpoint = endpoint;
            status.config_state = "managed".to_owned();
            status.config_message = config_message.to_owned();
            status.codex_state = codex_state.to_owned();
            status.restart_required = restart_required;
            status.desktop_restarted = false;
            status.websocket_enabled = websocket_enabled;
            status.websocket_state = if websocket_enabled {
                "waiting".to_owned()
            } else {
                "disabled".to_owned()
            };
        });
    }

    fn prepare_codex_activation(
        &self,
        config_changed: bool,
        codex_pid: Option<u32>,
    ) -> (&'static str, bool, &'static str) {
        self.reset_activation_baseline();
        *lock_mutex(&self.codex_pid_before_restart) = codex_pid;
        initial_codex_state(config_changed, codex_pid)
    }

    fn reset_activation_baseline(&self) {
        self.activation_baseline.store(
            self.metrics.snapshot().successful_responses,
            Ordering::Relaxed,
        );
        let request_id = self
            .metrics
            .traffic_snapshot()
            .recent_requests
            .last()
            .map_or(0, |request| request.id);
        self.activation_baseline_request_id
            .store(request_id, Ordering::Relaxed);
    }

    fn set_pending_verification_models(&self, models: impl IntoIterator<Item = String>) {
        let mut pending = lock_mutex(&self.pending_verification_models);
        pending.clear();
        pending.extend(models);
    }

    fn recover_stale_config(&self, recovery_path: &Path) -> Result<StaleRecovery, ConfigError> {
        let recovery = recover_stale(recovery_path)?;
        if recovery.outcome == RestoreOutcome::Conflict {
            self.update_status(|status| {
                status.config_message = "检测到外部配置修改，已放弃旧接管值".to_owned();
            });
        }
        Ok(recovery)
    }

    fn update_status(&self, update: impl FnOnce(&mut AppStatus)) {
        update(&mut write_lock(&self.status));
    }

    fn publish_catalog(&self, next: CatalogStatus) {
        let mut current = lock_mutex(&self.catalog);
        if next.state == "owned"
            && !next.models.is_empty()
            && (next.revision != current.revision || current.state != "owned")
            && let Err(error) = catalog::remember_good(&next)
        {
            eprintln!("Turbo 模型目录备份失败：{error}");
        }
        *current = next.clone();
        self.update_status(|status| status.catalog = next);
    }

    fn report_catalog_error(&self, error: &catalog::CatalogError) {
        let current = lock_mutex(&self.catalog).clone();
        self.publish_catalog(catalog::failed_status(current, error));
    }

    fn note_catalog_save_error(&self, error: catalog::CatalogError) -> catalog::CatalogError {
        use catalog::CatalogError::{
            ContentChanged, InvalidPointer, InvalidSchema, Json, OwnershipConflict, Read,
            RecoveryJson, SourceUnavailable, Toml, Write,
        };
        if matches!(
            error,
            Read(_)
                | Write(_)
                | Json(_)
                | RecoveryJson(_)
                | SourceUnavailable
                | OwnershipConflict
                | ContentChanged
                | Toml(_)
                | InvalidPointer
        ) {
            self.report_catalog_error(&error);
        } else if matches!(error, InvalidSchema(_))
            && let Err(on_disk) = catalog::check_catalog_contract(self.paths.catalog_home())
        {
            self.report_catalog_error(&on_disk);
        }
        error
    }

    pub(crate) fn refresh_catalog(&self) {
        if self.shutting_down.load(Ordering::Acquire) {
            return;
        }
        let now = unix_time_ms();
        let previous = self.catalog_last_sync_ms.load(Ordering::Relaxed);
        if !catalog_sync_due(previous, now) {
            return;
        }
        if self.catalog_sync_running.swap(true, Ordering::AcqRel) {
            return;
        }
        self.catalog_last_sync_ms.store(now, Ordering::Relaxed);
        let Some(runtime) = self.self_ref.get().and_then(Weak::upgrade) else {
            self.catalog_sync_running.store(false, Ordering::Release);
            return;
        };
        let _ = tauri::async_runtime::spawn_blocking(move || {
            runtime.refresh_catalog_sync();
            runtime.catalog_sync_running.store(false, Ordering::Release);
        });
    }

    pub(crate) fn after_agent_rescan(&self, routing: &crate::routing::Manager) {
        if !routing.codex_assignment_pending_or_active()
            && lock_mutex(&self.catalog).state == "external"
        {
            let _ = self.refresh_pending_context();
        }
    }

    fn refresh_pending_context(&self) -> Result<CatalogStatus, catalog::CatalogError> {
        let result = catalog::pending_context(
            self.paths.catalog_home(),
            &self.paths.config_path,
            &self.paths.catalog_recovery_path(),
        );
        match &result {
            Ok(snapshot) => self.publish_catalog(snapshot.clone()),
            Err(error) => self.report_catalog_error(error),
        }
        result
    }

    fn refresh_catalog_sync(&self) {
        if lock_mutex(&self.routing).codex_bound() {
            return;
        }

        let Ok(_write_guard) = self.catalog_write_lock.try_lock() else {
            return;
        };
        let current = lock_mutex(&self.catalog).clone();
        if current.state == "external" {
            let _ = self.refresh_pending_context();
            return;
        }
        if current.state != "owned" {
            return;
        }
        let home = self
            .paths
            .config_path
            .parent()
            .and_then(Path::parent)
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
        match catalog::sync_catalog(
            &home,
            &self.paths.config_path,
            &self.paths.catalog_recovery_path(),
            &current.revision,
            current.restart_required,
            current.loaded,
            current.request_verified,
        ) {
            Ok(mut updated) => {
                let context_changed = updated.context.global_window
                    != current.context.global_window
                    || updated.context.compact_limit != current.context.compact_limit;
                if context_changed {
                    updated.restart_required = true;
                    updated.request_verified = false;
                    updated.loaded = false;
                }
                if updated.revision != current.revision || context_changed {
                    self.set_pending_verification_models(
                        updated.models.iter().map(|model| model.slug.clone()),
                    );
                }
                self.publish_catalog(updated);
            }
            Err(error) => self.report_catalog_error(&error),
        }
    }

    fn report_session_handoff_error(&self, error: &ConfigError) {
        self.update_status(|status| {
            status.config_message =
                format!("Turbo 会话续接记录失败，下次启动将要求重启 Codex：{error}");
        });
    }
}

fn unix_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|duration| u64::try_from(duration.as_millis()).ok())
        .unwrap_or(u64::MAX)
}

fn catalog_sync_due(last_probe_ms: u64, now_ms: u64) -> bool {
    last_probe_ms == 0 || now_ms.saturating_sub(last_probe_ms) >= CATALOG_SYNC_MIN_INTERVAL_MS
}

fn load_session_handoff(handoff_path: &Path) -> (Option<SessionHandoff>, Option<ConfigError>) {
    match read_session_handoff(handoff_path) {
        Ok(handoff) => (handoff, None),
        Err(error) => (None, Some(error)),
    }
}

fn clear_session_handoff(handoff_path: &Path) -> Option<ConfigError> {
    remove_session_handoff(handoff_path).err()
}

fn session_handoff_for_shutdown(
    managed: Option<&ManagedConfig>,
    status: &AppStatus,
    codex_pid: Option<u32>,
) -> Option<SessionHandoff> {
    let managed = managed?;
    let codex_pid = codex_pid?;
    (!status.restart_required
        && matches!(status.codex_state.as_str(), "waiting_request" | "active"))
    .then(|| SessionHandoff::new(managed, codex_pid))
    .flatten()
}

fn config_requires_codex_restart(
    session_handoff: Option<&SessionHandoff>,
    check: &Preflight,
    endpoint: &str,
    websocket_enabled: bool,
    codex_pid: Option<u32>,
) -> bool {
    !session_handoff.is_some_and(|handoff| {
        handoff.matches_effective_config(check, endpoint, websocket_enabled, codex_pid)
    })
}

const fn initial_codex_state(
    config_changed: bool,
    codex_pid: Option<u32>,
) -> (&'static str, bool, &'static str) {
    if codex_pid.is_none() {
        return (
            "waiting_start",
            false,
            "本地服务已就绪，等待 Codex 启动后加载配置",
        );
    }
    if config_changed {
        return (
            "restart_required",
            true,
            "本地服务已就绪，需要重启 Codex 加载新配置",
        );
    }
    (
        "waiting_request",
        false,
        "Codex 已加载相同配置，等待首次真实请求验证",
    )
}

async fn persist_traffic(
    metrics: Arc<Metrics>,
    path: PathBuf,
    mut stopped: oneshot::Receiver<()>,
) -> io::Result<()> {
    let mut compact_at = tokio::time::Instant::now() + TRAFFIC_COMPACT_INTERVAL;
    loop {
        tokio::select! {
            biased;
            _ = &mut stopped => break,
            () = metrics.wait_for_traffic_changes() => {},
        }
        tokio::select! {
            biased;
            _ = &mut stopped => break,
            () = tokio::time::sleep(TRAFFIC_SAVE_INTERVAL) => {},
        };
        let now = tokio::time::Instant::now();
        let compact = now >= compact_at;
        if compact {
            compact_at = now + TRAFFIC_COMPACT_INTERVAL;
        }
        let _ = persist_traffic_once(Arc::clone(&metrics), path.clone(), compact).await;
    }
    persist_traffic_once(metrics, path, false).await
}

async fn persist_traffic_once(
    metrics: Arc<Metrics>,
    path: PathBuf,
    compact: bool,
) -> io::Result<()> {
    tauri::async_runtime::spawn_blocking(move || {
        if compact {
            metrics.compact_traffic(&path)
        } else {
            metrics.save_traffic(&path)
        }
    })
    .await
    .map_err(io::Error::other)?
}

fn load_preferences(path: &Path) -> Preferences {
    let mut prefs: Preferences = fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    if !prefs.image_compression.valid() {
        prefs.image_compression = crate::image_processing::Settings::default();
    }
    prefs
}

fn read_optional_file(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn optional_revision(bytes: Option<&[u8]>) -> Option<String> {
    bytes.map(catalog::revision)
}

fn journal_policy(update: &ModelPolicyUpdate) -> JournalPolicy {
    JournalPolicy {
        default_transport: update.default_transport.clone(),
        models: update
            .models
            .iter()
            .map(|(model, transport)| (model.clone(), transport.clone()))
            .collect(),
    }
}

fn parse_journal_policy(bytes: &[u8]) -> Option<JournalPolicy> {
    let value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    if value.get("version").and_then(serde_json::Value::as_u64) != Some(1) {
        return None;
    }
    let object = value.as_object()?;
    if object
        .keys()
        .any(|key| !matches!(key.as_str(), "version" | "default_transport" | "models"))
    {
        return None;
    }
    let default_transport = value
        .get("default_transport")
        .and_then(serde_json::Value::as_str)?
        .to_owned();
    if !matches!(default_transport.as_str(), "auto" | "http") {
        return None;
    }
    let models = value
        .get("models")
        .and_then(serde_json::Value::as_object)?
        .iter()
        .map(|(model, entry)| {
            if model.trim().is_empty() {
                return None;
            }
            let entry_object = entry.as_object()?;
            if entry_object.keys().any(|key| key != "transport") {
                return None;
            }
            let transport = entry.get("transport").and_then(serde_json::Value::as_str)?;
            if !matches!(transport, "auto" | "http") {
                return None;
            }
            Some((model.clone(), transport.to_owned()))
        })
        .collect::<Option<BTreeMap<_, _>>>()?;
    Some(JournalPolicy {
        default_transport,
        models,
    })
}

fn write_model_settings_journal(path: &Path, journal: &ModelSettingsJournal) -> io::Result<()> {
    let bytes = serde_json::to_vec_pretty(journal).map_err(io::Error::other)?;
    write_atomic_bytes(path, &bytes)
}

fn restore_optional_file(path: &Path, bytes: Option<&[u8]>) -> io::Result<()> {
    bytes.map_or_else(
        || remove_file_if_present(path),
        |bytes| write_atomic_bytes(path, bytes),
    )
}

fn remove_file_if_present(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn write_atomic_bytes(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("atomic file path has no parent"))?;
    fs::create_dir_all(parent)?;
    let mut temporary = NamedTempFile::new_in(parent)?;
    temporary.write_all(bytes)?;
    temporary.as_file().sync_all()?;
    temporary.persist(path).map_err(|error| error.error)?;
    Ok(())
}

fn save_preferences(path: &Path, preferences: &Preferences) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(preferences).map_err(std::io::Error::other)?;
    write_atomic_bytes(path, &bytes)
}

const fn codex_restart_observed(previous: Option<u32>, current: Option<u32>) -> bool {
    match (previous, current) {
        (Some(previous), Some(current)) => previous != current,
        (None, Some(_)) => true,
        (Some(_) | None, None) => false,
    }
}

#[cfg(all(not(test), target_os = "macos"))]
pub(crate) fn codex_desktop_process_id() -> Option<u32> {
    let script = r#"tell application "System Events" to get unix id of first application process whose bundle identifier is "com.openai.codex""#;
    let output = Command::new("/usr/bin/osascript")
        .args(["-e", script])
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().parse().ok())
        .flatten()
}

#[cfg(all(not(test), target_os = "windows"))]
pub(crate) fn codex_desktop_process_id() -> Option<u32> {
    crate::windows_process::codex_desktop_process_id()
}

#[cfg(any(test, not(any(target_os = "macos", target_os = "windows"))))]
pub(crate) const fn codex_desktop_process_id() -> Option<u32> {
    None
}

fn lock_mutex<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn read_lock<T>(lock: &RwLock<T>) -> RwLockReadGuard<'_, T> {
    lock.read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn write_lock<T>(lock: &RwLock<T>) -> RwLockWriteGuard<'_, T> {
    lock.write()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use std::{error::Error, fs};

    use tempfile::tempdir;

    use crate::proxy::CapabilityTransport;

    use super::*;

    #[tokio::test]
    async fn capability_notifications_reach_runtime_status_without_polling_and_stop_on_shutdown()
    -> Result<(), Box<dyn Error>> {
        let root = tempdir()?;
        let runtime = AppRuntime::new(RuntimePaths {
            config_path: root.path().join("config.toml"),
            data_dir: root.path().join("data"),
        });
        let proxy = crate::proxy::start_proxy_with_policy(
            ProxyOptions {
                upstream: Url::parse("http://127.0.0.1:9/v1")?,
                compression_enabled: Arc::new(AtomicBool::new(true)),
                websocket_enabled: Arc::new(AtomicBool::new(true)),
                ai_cove_private_websocket_zstd: true,
                metrics: Arc::clone(&runtime.metrics),
                listen_port: 0,
            },
            crate::proxy::ModelPolicyStore::automatic(root.path().join("policy.json")),
            None,
        )
        .await?;
        runtime.watch_transport_changes(&proxy);
        *runtime.proxy.lock().await = Some(proxy);
        let mut changed = runtime.transport_changes();
        runtime
            .proxy
            .lock()
            .await
            .as_ref()
            .ok_or("proxy missing")?
            .set_capability_for_test("test", CapabilityTransport::HttpOnly);
        tokio::time::timeout(Duration::from_secs(1), changed.changed()).await??;
        assert_eq!(
            runtime
                .status()
                .await
                .transport_capabilities
                .get("test")
                .map(|status| status.transport),
            Some(CapabilityTransport::HttpOnly)
        );
        runtime.shutdown().await?;
        assert!(lock_mutex(&runtime.transport_watch).is_none());
        Ok(())
    }

    #[test]
    fn dock_defaults_to_hidden_without_windows_and_preserves_explicit_choices()
    -> Result<(), Box<dyn Error>> {
        let root = tempdir()?;
        let path = root.path().join("preferences.json");

        assert!(!load_preferences(&path).dock_visible);
        fs::write(&path, br#"{"autostartInitialized":true}"#)?;
        assert!(!load_preferences(&path).dock_visible);
        fs::write(&path, br#"{"dockVisible":true,"dockInitialized":true}"#)?;
        assert!(load_preferences(&path).dock_visible);
        fs::write(&path, br#"{"dockVisible":false}"#)?;
        let runtime = AppRuntime::new(RuntimePaths {
            config_path: root.path().join("config.toml"),
            data_dir: root.path().to_path_buf(),
        });
        assert!(!runtime.should_show_dock(false));
        assert!(runtime.should_show_dock(true));

        runtime.set_dock_state(true);
        assert!(runtime.should_show_dock(false));
        assert!(runtime.should_show_dock(true));
        assert!(AppRuntime::new(runtime.paths.clone()).should_show_dock(false));

        runtime.set_dock_state(false);
        assert!(runtime.should_show_dock(true));
        assert!(!runtime.should_show_dock(false));
        let saved = load_preferences(&path);
        assert!(!saved.dock_visible);
        let restarted = AppRuntime::new(runtime.paths.clone());
        assert!(!restarted.should_show_dock(false));
        assert!(restarted.should_show_dock(true));
        Ok(())
    }

    #[tokio::test]
    async fn removing_legacy_codex_model_updates_catalog_revision_and_restart_state()
    -> Result<(), Box<dyn Error>> {
        let root = tempdir()?;
        let home = root.path().join("home");
        let config_path = home.join(".codex/config.toml");
        fs::create_dir_all(home.join(".codex/model-catalogs"))?;
        fs::write(
            &config_path,
            "model_provider='relay'\nmodel='writer'\nreview_model='reviewer'\n[model_providers.relay]\nbase_url='https://api.ai-cove.com/v1'\n",
        )?;
        let path = catalog::fixed_catalog_path(&home);
        let rows = ["writer", "reviewer", "remove-me"]
            .map(|slug| catalog::client_model(CatalogModel::basic(slug.into())));
        fs::write(&path, serde_json::json!({"models": rows}).to_string())?;
        let runtime = AppRuntime::new(RuntimePaths {
            config_path,
            data_dir: root.path().join("data"),
        });
        runtime.initialize().await;
        let initial = runtime.status().await.catalog;
        let preview = runtime
            .with_routing(|m| {
                let agent = crate::routing::Agent::Codex;
                assert!(m.preview_model_removal(agent, "writer", None).is_err());
                assert!(m.preview_model_removal(agent, "reviewer", None).is_err());
                m.preview_model_removal(agent, "remove-me", None)
            })
            .await?;
        runtime.apply_model_removal(preview.ticket).await?;
        let next = runtime.status().await.catalog;
        assert!(next.restart_required && !next.loaded);
        assert_ne!(initial.revision, next.revision);
        assert_eq!(next.revision, catalog::revision(&fs::read(&path)?));
        assert!(
            next.models
                .iter()
                .any(|m| m.slug == "remove-me" && m.visibility == "hide")
        );
        runtime.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn legacy_codex_and_explicit_target_release_in_order() -> Result<(), Box<dyn Error>> {
        use crate::routing::{Candidate, PRESET, application::Request};
        use serde_json::json;
        let root = tempdir()?;
        let home = root.path().join("home");
        let path = home.join(".codex/config.toml");
        fs::create_dir_all(home.join(".codex/model-catalogs"))?;
        let config = r#"# original
model_provider="relay"
model="writer"
[model_providers.relay]
base_url="https://api.ai-cove.com/v1"
[mcp_servers.user]
command="keep"
"#;
        fs::write(&path, config)?;
        let cat = catalog::fixed_catalog_path(&home);
        fs::write(
            &cat,
            json!({"models":[catalog::client_model(CatalogModel::basic("writer".into()))]})
                .to_string(),
        )?;
        let runtime = AppRuntime::new(RuntimePaths {
            config_path: path.clone(),
            data_dir: root.path().join("data"),
        });
        runtime.initialize().await;
        let initial = runtime.status().await;
        assert!(initial.service_healthy);
        let legacy: serde_json::Value = serde_json::from_slice(&fs::read(&cat)?)?;
        let id=runtime.with_routing(|m|{
            m.save_upstream(serde_json::from_value(json!({"id":PRESET,"name":"AI Cove","baseUrl":"https://api.ai-cove.com/v1","auth":"bearer","apiKey":"fake-key"})).map_err(|e|e.to_string())?)?;
            let model=Candidate::from_entry(PRESET,"writer",&json!({"supported_endpoint_types":["openai-response"],"display_name":"Changed by user"}),"manual");
            let book=json!(m.state());
            assert_eq!(book["catalog"]["models"].as_array().map(Vec::len),Some(1));
            let revision=book["catalog"]["revision"].as_u64().ok_or("revision")?;
            m.save_candidates(revision,vec![model.clone()])?;
            let p=m.preview(&Request{upstream_id:PRESET.into(),revision:revision+1, model_ids:vec![model.candidate_id.clone()],default_id:Some(model.candidate_id),..Request::default()})?;
            m.apply(&p.ticket)
        }).await?;
        assert!(fs::read_to_string(&cat)?.contains("Changed by user"));
        assert!(!fs::read_to_string(&path)?.contains("fake-key"));
        assert!(
            runtime
                .save_model_catalog(vec![], String::new())
                .await
                .is_err()
        );
        assert_eq!(runtime.status().await.codex_state, "assigned");
        runtime.mark_desktop_restarting();
        assert_eq!(runtime.status().await.codex_state, "restarting");
        runtime.mark_desktop_restart_failed("模拟失败");
        let failed = runtime.status().await;
        assert_eq!(failed.codex_state, "restart_failed");
        assert_eq!(failed.config_message, "模拟失败");
        runtime.mark_desktop_restarted(None);
        runtime.with_routing(|m| m.revoke(PRESET)).await?;
        let paused = runtime.status().await;
        assert_eq!(paused.codex_state, "unavailable");
        assert!(paused.service_healthy);
        runtime.with_routing(move |m| m.release(&id)).await?;
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&fs::read(&cat)?)?,
            legacy
        );
        assert!(fs::read_to_string(&path)?.contains(&initial.endpoint));
        runtime.shutdown().await?;
        let restored = fs::read_to_string(&path)?;
        assert!(
            restored.contains("https://api.ai-cove.com/v1")
                && restored.contains("mcp_servers.user")
        );
        assert!(!restored.contains("turbo_local_") && !restored.contains("127.0.0.1"));
        Ok(())
    }

    #[tokio::test]
    async fn listener_without_codex_keeps_manual_and_bound_routes() -> Result<(), Box<dyn Error>> {
        let root = tempdir()?;
        let config_path = root.path().join("home/.codex/config.toml");
        let runtime = AppRuntime::new(RuntimePaths {
            config_path: config_path.clone(),
            data_dir: root.path().join("data"),
        });
        runtime.initialize().await;
        let state = runtime.status().await;
        assert!(state.service_healthy);
        assert!(state.endpoint.starts_with("http://127.0.0.1:"));
        runtime.set_websocket(!state.websocket_enabled).await?;
        let updated = runtime.status().await;
        assert_ne!(state.websocket_enabled, updated.websocket_enabled);
        assert_eq!(updated.codex_state, "unavailable");
        assert!(!updated.restart_required);
        reqwest::get(format!(
            "{}/healthz",
            state.endpoint.trim_end_matches("/v1")
        ))
        .await?
        .error_for_status()?;
        assert!(!config_path.exists());
        runtime.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn retry_takeover_reports_a_failed_initialization() -> Result<(), Box<dyn Error>> {
        let root = tempdir()?;
        let runtime = AppRuntime::new(RuntimePaths {
            config_path: root.path().join("config.toml"),
            data_dir: root.path().join("data"),
        });

        let result = runtime.retry_takeover().await;

        assert!(result.is_err());
        assert_eq!(read_lock(&runtime.status).config_state, "blocked");
        runtime.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn occupied_proxy_port_blocks_takeover_until_the_same_port_is_free()
    -> Result<(), Box<dyn Error>> {
        let occupied = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let address = occupied.local_addr()?;
        let root = tempdir()?;
        let config_path = root.path().join(".codex/config.toml");
        fs::create_dir_all(root.path().join(".codex"))?;
        let data_dir = root.path().join("data");
        let original = r#"model_provider = "custom"

[model_providers.custom]
base_url = "https://api.ai-cove.com/v1"
"#;
        fs::write(&config_path, original)?;
        fs::create_dir_all(&data_dir)?;
        fs::write(data_dir.join("preferences.json"), br#"{"lastPort":0}"#)?;
        let runtime = AppRuntime::with_listen_port(
            RuntimePaths {
                config_path: config_path.clone(),
                data_dir,
            },
            address.port(),
        );

        let failure = runtime.retry_takeover().await.expect_err("端口已被占用");
        assert!(failure.contains(&format!("端口 {} 已被占用", address.port())));
        assert_eq!(read_lock(&runtime.status).config_state, "blocked");
        assert_eq!(fs::read_to_string(&config_path)?, original);

        drop(occupied);
        runtime.retry_takeover().await?;
        let status = runtime.status().await;
        let endpoint = format!("http://{address}/v1");
        assert!(status.service_healthy);
        assert_eq!(status.endpoint, endpoint);
        assert!(fs::read_to_string(&config_path)?.contains(&endpoint));
        reqwest::get(format!("http://{address}/healthz"))
            .await?
            .error_for_status()?;
        runtime.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn refresh_transport_status_keeps_last_capabilities_when_proxy_unavailable() {
        let root = tempdir().expect("temporary runtime root");
        let runtime = AppRuntime::new(RuntimePaths {
            config_path: root.path().join("config.toml"),
            data_dir: root.path().join("data"),
        });
        let mut status = AppStatus::starting(&Preferences::default());
        status.transport_capabilities.insert(
            "gpt-5.6-sol".to_owned(),
            CapabilityModelStatus {
                allowed: true,
                http: true,
                transport: CapabilityTransport::WebSocket,
                reason_code: "ok".to_owned(),
                image_processing: None,
            },
        );

        runtime.refresh_transport_status(&mut status).await;

        assert_eq!(
            status
                .transport_capabilities
                .get("gpt-5.6-sol")
                .map(|capability| capability.transport.as_str()),
            Some("websocket")
        );
    }

    #[tokio::test]
    async fn http_ai_cove_upstream_reports_the_required_configuration_change()
    -> Result<(), Box<dyn Error>> {
        let root = tempdir()?;
        let config_path = root.path().join("config.toml");
        fs::write(
            &config_path,
            "model_provider = \"custom\"\n\n[model_providers.custom]\nbase_url = \"http://long-api.ai-cove.com\"\n",
        )?;
        let runtime = AppRuntime::new(RuntimePaths {
            config_path,
            data_dir: root.path().join("data"),
        });

        let result = runtime.retry_takeover().await;
        let status = runtime.status().await;

        assert!(result.is_err());
        assert_eq!(status.config_state, "needs_https");
        assert_eq!(status.provider, "custom");
        assert_eq!(status.upstream, "http://long-api.ai-cove.com");
        assert!(status.config_message.contains("HTTPS"));
        runtime.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn lifecycle_exposes_health_then_restores_codex_on_shutdown() -> Result<(), Box<dyn Error>>
    {
        let root = tempdir()?;
        let config_dir = root.path().join("home/.codex");
        fs::create_dir_all(&config_dir)?;
        let config_path = config_dir.join("config.toml");
        fs::write(
            &config_path,
            r#"model_provider = "custom"

[model_providers.custom]
base_url = "https://api.ai-cove.com/v1"
supports_websockets = false
"#,
        )?;
        let runtime = AppRuntime::new(RuntimePaths {
            config_path: config_path.clone(),
            data_dir: root.path().join("data"),
        });

        runtime.initialize().await;
        let active = runtime.status().await;
        assert!(active.service_healthy);
        assert_eq!(active.config_state, "managed");
        assert_eq!(active.upstream, "https://api.ai-cove.com/v1");
        assert!(active.websocket_enabled);
        assert_eq!(active.websocket_state, "waiting");
        assert!(active.endpoint.starts_with("http://127.0.0.1:"));
        let managed_config = fs::read_to_string(&config_path)?;
        assert!(managed_config.contains(&active.endpoint));
        assert!(managed_config.contains("supports_websockets = true"));

        runtime.set_websocket(false).await?;
        let websocket_off = runtime.status().await;
        assert!(!websocket_off.websocket_enabled);
        assert!(websocket_off.compression_enabled);
        assert_eq!(websocket_off.websocket_state, "disabled");
        assert!(fs::read_to_string(&config_path)?.contains("supports_websockets = false"));

        runtime.shutdown().await?;
        let restored = fs::read_to_string(&config_path)?;
        assert!(restored.contains("https://api.ai-cove.com/v1"));
        assert!(restored.contains("supports_websockets = false"));
        assert!(!restored.contains("http://127.0.0.1:"));
        Ok(())
    }

    fn codex_restart_config(local: &str) -> String {
        format!(
            r#"model_provider = "ai-cove"
model = "writer"
[model_providers.ai-cove]
base_url = "https://api.ai-cove.com/v1"
wire_api = "responses"
env_key = "TEST_CODEX_KEY"
[model_providers.custom]
base_url = "{local}"
wire_api = "responses"
experimental_bearer_token = "PROXY_MANAGED"
"#
        )
    }

    fn codex_provider_token<'a>(
        config: &'a toml_edit::DocumentMut,
        provider: &str,
    ) -> Option<&'a str> {
        config
            .get("model_providers")?
            .get(provider)?
            .get("experimental_bearer_token")?
            .as_str()
    }

    #[tokio::test]
    async fn codex_runtime_restart_keeps_a_running_t3_client_authorized()
    -> Result<(), Box<dyn Error>> {
        let root = tempdir()?;
        let cfg = root.path().join(".codex/config.toml");
        fs::create_dir_all(root.path().join(".codex"))?;
        let port = std::net::TcpListener::bind("127.0.0.1:0")?
            .local_addr()?
            .port();
        let make = || {
            AppRuntime::with_listen_port(
                RuntimePaths {
                    config_path: cfg.clone(),
                    data_dir: root.path().join("data"),
                },
                port,
            )
        };
        fs::write(
            &cfg,
            codex_restart_config(&format!("http://127.0.0.1:{port}/v1")),
        )?;
        let first = make();
        lock_mutex(&first.routing)
            .set_key(Some(crate::routing::Agent::Codex), Some("sk-fixture"))?;
        first.initialize().await;
        let config = fs::read_to_string(&cfg)?.parse::<toml_edit::DocumentMut>()?;
        let cached = codex_provider_token(&config, "custom").ok_or("token")?;
        assert!(cached.starts_with(crate::routing::LOCAL_PREFIX));
        first.shutdown().await?;
        drop(first);
        let next = make();
        next.initialize().await;
        let restored = lock_mutex(&next.routing)
            .codex_binding()
            .ok_or("binding")??;
        assert!(restored.accepts(cached));
        assert!(restored.authorize().await.is_ok());
        next.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn codex_startup_recovers_stale_native_and_legacy_records_together()
    -> Result<(), Box<dyn Error>> {
        check_stale_codex_recovery(false).await
    }

    #[tokio::test]
    async fn codex_upgrade_without_saved_token_keeps_t3_authorized_after_recovery_and_restart()
    -> Result<(), Box<dyn Error>> {
        check_stale_codex_recovery(true).await
    }

    async fn check_stale_codex_recovery(without_saved_token: bool) -> Result<(), Box<dyn Error>> {
        use crate::routing::{Agent, Manager};
        let root = tempdir()?;
        let config_path = root.path().join(".codex/config.toml");
        let data_dir = root.path().join("data");
        fs::create_dir_all(root.path().join(".codex"))?;
        fs::create_dir_all(&data_dir)?;
        let port = std::net::TcpListener::bind("127.0.0.1:0")?
            .local_addr()?
            .port();
        let local = format!("http://127.0.0.1:{port}/v1");
        fs::write(&config_path, codex_restart_config(&local))?;
        let paths = RuntimePaths {
            config_path: config_path.clone(),
            data_dir,
        };
        take_over(
            &preflight(&config_path)?,
            &local,
            true,
            &paths.recovery_path(),
        )?;
        let returned = fs::read_to_string(&config_path)?;
        let mut prior = Manager::new(root.path().into(), &paths.data_dir);
        prior.listen(&local);
        prior.set_key(Some(Agent::Codex), Some("sk-fixture"))?;
        prior.auto_connect(true, false);
        let id = prior
            .codex_binding()
            .ok_or("初次接管失败")??
            .target_id
            .clone();
        drop(prior);
        if without_saved_token {
            // Older Turbo builds left both recovery records but no reusable token.
            let path = paths.data_dir.join(format!("routing/targets/{id}.json"));
            let mut receipt: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)?;
            receipt
                .as_object_mut()
                .ok_or("接管记录格式错误")?
                .remove("codexToken")
                .ok_or("测试接管记录缺少令牌")?;
            fs::write(path, serde_json::to_vec(&receipt)?)?;
        }
        let (active, custom) = returned
            .split_once("[model_providers.custom]")
            .ok_or("custom")?;
        let external = custom.replace(&local, "http://127.0.0.1:15721/v1");
        fs::write(
            &config_path,
            format!("{active}[model_providers.custom]{external}"),
        )?;

        let runtime = AppRuntime::with_listen_port(paths.clone(), port);
        runtime.initialize().await;
        let binding = lock_mutex(&runtime.routing)
            .codex_binding()
            .ok_or("未接管")??;
        assert!(binding.authorize().await.is_ok());
        assert_eq!(runtime.status().await.config_state, "managed");
        let inventory = serde_json::to_value(lock_mutex(&runtime.routing).refresh())?;
        let row = inventory
            .get("agents")
            .and_then(serde_json::Value::as_array)
            .ok_or("agents")?
            .iter()
            .find(|row| row["id"] == "codex")
            .ok_or("codex")?;
        assert!(row["modeProblem"].is_null());
        assert_eq!(row["nativeVersion"], binding.version);
        let managed = fs::read_to_string(&config_path)?;
        assert!(managed.contains("/t/codex-") && managed.ends_with(&external));
        let config = managed.parse::<toml_edit::DocumentMut>()?;
        let cached = codex_provider_token(&config, "ai-cove").ok_or("缺少恢复后令牌")?;
        assert!(cached.starts_with(crate::routing::LOCAL_PREFIX) && binding.accepts(cached));
        runtime.shutdown().await?;
        drop(runtime);
        let restored = fs::read_to_string(&config_path)?;
        assert!(restored.contains("https://api.ai-cove.com/v1"));
        assert!(restored.ends_with(&external) && !restored.contains("turbo_local_"));

        let next = AppRuntime::with_listen_port(paths, port);
        next.initialize().await;
        let resumed = lock_mutex(&next.routing)
            .codex_binding()
            .ok_or("重启后未接管")??;
        assert_eq!(resumed.target_id, id);
        assert!(resumed.accepts(cached) && resumed.authorize().await.is_ok());
        assert!(fs::read_to_string(&config_path)?.ends_with(&external));
        next.shutdown().await?;
        assert_eq!(fs::read_to_string(&config_path)?, restored);
        Ok(())
    }

    #[tokio::test]
    async fn upgrading_codex_respects_active_provider_direct_choice_and_restarts()
    -> Result<(), Box<dyn Error>> {
        use crate::routing::Agent;
        let root = tempdir()?;
        let cfg = root.path().join(".codex/config.toml");
        let data = root.path().join("data");
        fs::create_dir_all(root.path().join(".codex"))?;
        let login = r#"{"auth_mode":"chatgpt","OPENAI_API_KEY":"sk-ignored-login"}"#;
        let config = "model_provider='existing'\nmodel='writer'\n[model_providers.existing]\nbase_url='https://api.ai-cove.com/v1'\nwire_api='responses'\nrequires_openai_auth=true\n";
        fs::write(root.path().join(".codex/auth.json"), login)?;
        fs::write(&cfg, config)?;
        let make = || {
            AppRuntime::new(RuntimePaths {
                config_path: cfg.clone(),
                data_dir: data.clone(),
            })
        };
        let runtime = make();
        runtime.initialize().await;
        let initial = runtime.status().await;
        assert_eq!(initial.config_state, "managed");
        assert!(fs::read_to_string(&cfg)?.contains(&initial.endpoint));
        assert!(
            runtime
                .with_routing(|m| m.discover_for(Some(Agent::Codex)).map(|_| ()))
                .await
                .is_err()
        );
        runtime.set_agent_mode(Agent::Codex, false).await?;
        assert_eq!(runtime.status().await.config_state, "direct");
        assert!(fs::read_to_string(&cfg)?.contains("https://api.ai-cove.com/v1"));
        runtime.shutdown().await?;
        let next = make();
        next.initialize().await;
        assert_eq!(next.status().await.config_state, "direct");
        assert!(!fs::read_to_string(&cfg)?.contains("127.0.0.1"));
        next.set_agent_mode(Agent::Codex, true).await?;
        assert_eq!(next.status().await.config_state, "managed");
        assert!(fs::read_to_string(&cfg)?.contains("/t/codex-"));
        next.shutdown().await?;
        assert!(!fs::read_to_string(&cfg)?.contains("127.0.0.1"));
        assert_eq!(
            fs::read_to_string(root.path().join(".codex/auth.json"))?,
            login
        );
        Ok(())
    }

    #[tokio::test]
    async fn official_codex_profile_and_unrelated_hosts_stay_direct() -> Result<(), Box<dyn Error>>
    {
        for config in [
            "model='writer'\n",
            "profile='work'\nmodel_provider='cove'\n[profiles.work]\nmodel_provider='openai'\n[model_providers.cove]\nbase_url='https://api.ai-cove.com/v1'\n",
            "model_provider='cove'\n[model_providers.cove]\nbase_url='https://other.ai-cove.com/v1'\n",
        ] {
            let root = tempdir()?;
            let cfg = root.path().join(".codex/config.toml");
            fs::create_dir_all(root.path().join(".codex"))?;
            fs::write(&cfg, config)?;
            let runtime = AppRuntime::new(RuntimePaths {
                config_path: cfg.clone(),
                data_dir: root.path().join("data"),
            });
            runtime.initialize().await;
            assert_eq!(runtime.status().await.config_state, "direct");
            assert_eq!(fs::read_to_string(&cfg)?, config);
            runtime.shutdown().await?;
            assert_eq!(fs::read_to_string(&cfg)?, config);
        }
        Ok(())
    }

    #[tokio::test]
    async fn legacy_override_never_retargets_other_clients() -> Result<(), Box<dyn Error>> {
        let root = tempdir()?;
        let cfg = root.path().join("home/.codex/config.toml");
        let data = root.path().join("data");
        fs::create_dir_all(&data)?;
        fs::create_dir_all(root.path().join("home/.codex"))?;
        let before = "model_provider='custom'\n[model_providers.custom]\nbase_url='https://api.ai-cove.com/v1'";
        fs::write(&cfg, before)?;
        fs::write(
            data.join("preferences.json"),
            br#"{"upstreamOverride":"https://gateway.example/v1"}"#,
        )?;
        let runtime = AppRuntime::new(RuntimePaths {
            config_path: cfg.clone(),
            data_dir: data,
        });
        runtime.initialize().await;
        let state = runtime.status().await;
        assert!(state.service_healthy);
        assert_eq!(state.config_state, "blocked");
        assert_eq!(fs::read_to_string(&cfg)?, before);
        runtime.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn context_choice_and_external_change_require_reload_without_catalog_edits()
    -> Result<(), Box<dyn Error>> {
        let root = tempdir()?;
        let home = root.path();
        let source = home.join("models.json");
        fs::write(
            &source,
            r#"{"models":[{"slug":"alpha","visibility":"list","priority":1,"context_window":872000,"max_context_window":872000}]}"#,
        )?;
        let config_path = home.join(".codex/config.toml");
        fs::create_dir_all(home.join(".codex"))?;
        fs::write(
            &config_path,
            format!(
                "model_context_window = 600000\nmodel_catalog_json = {}\n",
                toml_edit::value(source.display().to_string())
            ),
        )?;
        let runtime = AppRuntime::new(RuntimePaths {
            config_path: config_path.clone(),
            data_dir: home.join("data"),
        });
        let initial =
            catalog::ensure_catalog(home, &config_path, &runtime.paths.catalog_recovery_path())?;
        let revision = initial.revision.clone();
        runtime.publish_catalog(initial);
        runtime
            .catalog_last_sync_ms
            .store(unix_time_ms(), Ordering::Relaxed);
        runtime.mark_desktop_restarted(Some(42));
        let kept = runtime.choose_context_window(600_000, false).await?;
        assert!(kept.loaded && !kept.restart_required);
        let chosen = runtime.choose_context_window(600_000, true).await?;
        assert_eq!(chosen.revision, revision);
        assert!(chosen.restart_required && !chosen.loaded && !chosen.request_verified);
        assert_eq!(chosen.context.global_window, None);
        runtime.mark_desktop_restarted(Some(43));
        fs::write(
            &config_path,
            format!(
                "model_context_window = 400000\n{}",
                fs::read_to_string(&config_path)?
            ),
        )?;
        runtime.refresh_catalog_sync();
        let changed = lock_mutex(&runtime.catalog).clone();
        assert_eq!(changed.context.global_window, Some(400_000));
        assert_eq!(changed.context.mode, "external");
        assert!(changed.restart_required && !changed.loaded && !changed.request_verified);
        runtime.shutdown().await?;
        assert!(fs::read_to_string(&config_path)?.contains("model_context_window = 400000"));
        Ok(())
    }

    #[tokio::test]
    async fn catalog_restart_and_request_states_are_independent_from_transport_restart()
    -> Result<(), Box<dyn Error>> {
        let root = tempdir()?;
        let home = root.path().join("home");
        let config_dir = home.join(".codex");
        fs::create_dir_all(&config_dir)?;
        let source = root.path().join("models.json");
        fs::write(
            &source,
            r#"{"models":[{"slug":"alpha","visibility":"list","priority":1},{"slug":"beta","visibility":"list","priority":2}]}"#,
        )?;
        let config_path = config_dir.join("config.toml");
        fs::write(
            &config_path,
            format!(
                "model_provider = \"custom\"\nmodel_catalog_json = {}\n",
                toml_edit::value(source.display().to_string())
            ),
        )?;
        let runtime = AppRuntime::new(RuntimePaths {
            config_path: config_path.clone(),
            data_dir: root.path().join("data"),
        });
        let recovery = runtime.paths.catalog_recovery_path();
        let initial = catalog::ensure_catalog(&home, &config_path, &recovery)?;
        let saved = runtime
            .update_model_catalog(
                vec![
                    CatalogModelUpdate {
                        slug: "alpha".to_owned(),
                        display_name: None,
                        description: None,
                        visibility: Some("hide".to_owned()),
                        priority: Some(1),
                    },
                    CatalogModelUpdate {
                        slug: "beta".to_owned(),
                        display_name: None,
                        description: None,
                        visibility: Some("hide".to_owned()),
                        priority: Some(2),
                    },
                ],
                initial.revision,
            )
            .await?;
        assert!(saved.restart_required);
        assert!(!runtime.status().await.restart_required);

        runtime.mark_desktop_restarted(Some(42));
        let loaded = runtime.model_catalog().await;
        assert!(loaded.loaded);
        assert!(!loaded.request_verified);
        runtime
            .metrics
            .record_successful_response_for_model_for_test("beta", None);
        assert!(!runtime.status().await.catalog.request_verified);
        runtime
            .metrics
            .record_successful_response_for_model_for_test("alpha", None);
        assert!(runtime.status().await.catalog.request_verified);
        Ok(())
    }

    #[tokio::test]
    async fn joint_model_settings_save_rolls_back_after_policy_failure()
    -> Result<(), Box<dyn Error>> {
        let root = tempdir()?;
        let home = root.path().join("home");
        let config_dir = home.join(".codex");
        fs::create_dir_all(&config_dir)?;
        let source = root.path().join("models.json");
        fs::write(
            &source,
            r#"{"models":[{"slug":"alpha","visibility":"list","priority":1}]}"#,
        )?;
        let config_path = config_dir.join("config.toml");
        fs::write(
            &config_path,
            format!(
                "model_provider = \"custom\"\nmodel_catalog_json = {}\n",
                toml_edit::value(source.display().to_string())
            ),
        )?;
        let runtime = AppRuntime::new(RuntimePaths {
            config_path: config_path.clone(),
            data_dir: root.path().join("data"),
        });
        let recovery = runtime.paths.catalog_recovery_path();
        let initial = catalog::ensure_catalog(&home, &config_path, &recovery)?;
        let mut model = CatalogModel::basic("alpha".to_owned());
        model.context_window = Some(125_000);
        model.max_context_window = Some(250_000);
        model.supported_reasoning_levels = vec![catalog::ReasoningLevel {
            effort: "low".to_owned(),
            description: String::new(),
        }];
        model.default_reasoning_level = Some("low".to_owned());

        let result = runtime
            .save_model_settings(
                vec![model],
                initial.revision,
                ModelPolicyUpdate {
                    default_transport: "auto".to_owned(),
                    models: std::collections::HashMap::new(),
                },
                Vec::new(),
            )
            .await?;

        assert!(result.rolled_back);
        assert!(!result.partial_failure);
        assert!(result.error.is_some());
        assert_eq!(
            fs::read(catalog::fixed_catalog_path(&home))?,
            fs::read(&source)?
        );
        assert!(!runtime.paths.model_settings_journal_path().exists());
        Ok(())
    }

    #[tokio::test]
    async fn review_saved_choices_publish_the_right_lifecycle_without_changing_policy()
    -> Result<(), Box<dyn Error>> {
        let temp = tempdir()?;
        let home = temp.path();
        let fixed = catalog::fixed_catalog_path(home);
        let paths = RuntimePaths {
            config_path: home.join(".codex/config.toml"),
            data_dir: home.join("data"),
        };
        fs::create_dir_all(fixed.parent().ok_or("catalog directory")?)?;
        fs::create_dir_all(&paths.data_dir)?;
        fs::write(
            &paths.config_path,
            format!(
                "model_catalog_json = {}",
                toml_edit::value(fixed.display().to_string())
            ),
        )?;
        let local = serde_json::json!({"slug":"alpha","priority":2,"display_name":"My alpha","description":"My description","visibility":"list","shell_type":"shell_command","support_verbosity":true,"truncation_policy":{"mode":"tokens","limit":10000}});
        fs::write(
            &fixed,
            serde_json::to_vec(&serde_json::json!({"models":[local]}))?,
        )?;
        let mut builtin = local.as_object().ok_or("model")?.clone();
        builtin.remove("slug");
        builtin.insert("display_name".into(), serde_json::json!("Default alpha"));
        builtin.insert(
            "description".into(),
            serde_json::json!("Default description"),
        );
        builtin.insert("visibility".into(), serde_json::json!("hide"));
        let recovery = paths.catalog_recovery_path();
        fs::write(
            &recovery,
            serde_json::to_vec(
                &serde_json::json!({"config_path":paths.config_path,"fixed_path":fixed,"baseline_models":[],"root_fields":{"alpha":builtin}}),
            )?,
        )?;
        catalog::save_metadata(
            home,
            &CatalogMetadata {
                root_available: true,
                root_source_type: Some("bundled_cli".into()),
                ..CatalogMetadata::default()
            },
        )?;
        let initial =
            catalog::read_catalog(home, &paths.config_path, &recovery, false, true, true)?;
        let runtime = AppRuntime::new(paths);
        runtime.publish_catalog(initial.clone());
        let choose = |field: &str, choice: &str| {
            serde_json::from_value(
                serde_json::json!({"slug":"alpha","field":field,"choice":choice}),
            )
        };
        let diff = runtime.catalog_differences().await?;
        let kept = runtime
            .resolve_catalog_differences(&diff.revision, &[choose("display_name", "local")?])
            .await?;
        assert_eq!(kept.revision, initial.revision);
        assert!(!kept.restart_required && kept.loaded && kept.request_verified);
        let diff = runtime.catalog_differences().await?;
        let adopted = runtime
            .resolve_catalog_differences(&diff.revision, &[choose("description", "codex")?])
            .await?;
        assert!(adopted.restart_required && !adopted.loaded && !adopted.request_verified);
        assert_eq!(adopted.models[0].description, "Default description");
        assert_eq!(adopted.models[0].visibility, "list");
        assert!(!runtime.paths.model_policy_path().exists());
        assert!(!runtime.paths.model_settings_journal_path().exists());
        Ok(())
    }

    #[test]
    fn persisted_joint_save_journal_restores_catalog_after_interrupted_write()
    -> Result<(), Box<dyn Error>> {
        let root = tempdir()?;
        let home = root.path().join("home");
        let config_dir = home.join(".codex");
        fs::create_dir_all(&config_dir)?;
        let source = root.path().join("models.json");
        fs::write(
            &source,
            r#"{"models":[{"slug":"alpha","visibility":"list","priority":1}]}"#,
        )?;
        let config_path = config_dir.join("config.toml");
        fs::write(
            &config_path,
            format!(
                "model_provider = \"custom\"\nmodel_catalog_json = {}\n",
                toml_edit::value(source.display().to_string())
            ),
        )?;
        let runtime = AppRuntime::new(RuntimePaths {
            config_path: config_path.clone(),
            data_dir: root.path().join("data"),
        });
        let recovery = runtime.paths.catalog_recovery_path();
        let initial = catalog::ensure_catalog(&home, &config_path, &recovery)?;
        let mut context = runtime.prepare_model_settings_journal(&home, &initial.revision)?;
        let changed = catalog::update_catalog(
            &home,
            &config_path,
            &recovery,
            &[CatalogModelUpdate {
                slug: "alpha".to_owned(),
                display_name: Some("Interrupted".to_owned()),
                description: None,
                visibility: None,
                priority: None,
            }],
            &initial.revision,
        )?;
        context.journal.catalog_after_revision = Some(changed.revision);
        write_model_settings_journal(&context.journal_path, &context.journal)?;

        runtime.recover_model_settings_journal()?;

        assert_eq!(
            fs::read(catalog::fixed_catalog_path(&home))?,
            fs::read(&source)?
        );
        assert!(!context.journal_path.exists());
        Ok(())
    }

    #[test]
    fn journal_policy_match_rejects_external_shape_changes() {
        let expected = JournalPolicy {
            default_transport: "auto".to_owned(),
            models: BTreeMap::from([(String::from("alpha"), String::from("http"))]),
        };
        let current = parse_journal_policy(
            br#"{"version":1,"default_transport":"auto","models":{"alpha":{"transport":"http"}}}"#,
        );
        assert_eq!(current, Some(expected));
        assert!(
            parse_journal_policy(
                br#"{"version":1,"default_transport":"auto","models":{},"unexpected":true}"#,
            )
            .is_none()
        );
    }

    #[test]
    fn joint_save_journal_restores_target_written_after_journal_persisted()
    -> Result<(), Box<dyn Error>> {
        let root = tempdir()?;
        let home = root.path().join("home");
        let config_dir = home.join(".codex");
        fs::create_dir_all(&config_dir)?;
        let source = root.path().join("models.json");
        fs::write(
            &source,
            r#"{"models":[{"slug":"alpha","visibility":"list","priority":1}]}"#,
        )?;
        let config_path = config_dir.join("config.toml");
        fs::write(
            &config_path,
            format!(
                "model_provider = \"custom\"\nmodel_catalog_json = {}\n",
                toml_edit::value(source.display().to_string())
            ),
        )?;
        let runtime = AppRuntime::new(RuntimePaths {
            config_path: config_path.clone(),
            data_dir: root.path().join("data"),
        });
        let recovery = runtime.paths.catalog_recovery_path();
        let initial = catalog::ensure_catalog(&home, &config_path, &recovery)?;
        let mut model = CatalogModel::basic("alpha".to_owned());
        model.context_window = Some(125_000);
        model.max_context_window = Some(250_000);
        model.supported_reasoning_levels = vec![catalog::ReasoningLevel {
            effort: "low".to_owned(),
            description: String::new(),
        }];
        model.default_reasoning_level = Some("low".to_owned());
        let (catalog_after, metadata_after) = catalog::preview_catalog_models(
            &home,
            &config_path,
            &recovery,
            std::slice::from_ref(&model),
            &initial.revision,
            &[],
        )?;
        let mut context = runtime.prepare_model_settings_journal(&home, &initial.revision)?;
        context.journal.catalog_after_revision = Some(catalog_after);
        context.journal.metadata_after = Some(metadata_after);
        context.journal.policy_after = Some(JournalPolicy {
            default_transport: "auto".to_owned(),
            models: BTreeMap::new(),
        });
        write_model_settings_journal(&context.journal_path, &context.journal)?;

        catalog::save_catalog_models(&home, &config_path, &recovery, &[model], &initial.revision)?;
        runtime.recover_model_settings_journal()?;

        assert_eq!(
            fs::read(catalog::fixed_catalog_path(&home))?,
            fs::read(&source)?
        );
        assert_eq!(catalog::read_metadata(&home), CatalogMetadata::default());
        assert!(!context.journal_path.exists());
        Ok(())
    }

    #[tokio::test]
    async fn codex_activation_and_catalog_require_the_current_binding() -> Result<(), Box<dyn Error>>
    {
        let root = tempdir()?;
        let config_path = root.path().join(".codex/config.toml");
        fs::create_dir_all(root.path().join(".codex"))?;
        fs::write(
            &config_path,
            "model_provider='cove'\nmodel='writer'\n[model_providers.cove]\nbase_url='https://api.ai-cove.com/v1'\nwire_api='responses'\nexperimental_bearer_token='sk-codex-fixture'\n",
        )?;
        let runtime = AppRuntime::new(RuntimePaths {
            config_path,
            data_dir: root.path().join("data"),
        });
        let endpoint = "http://127.0.0.1:34910/v1";
        *lock_mutex(&runtime.managed) = Some(take_over(
            &preflight(&runtime.paths.config_path)?,
            endpoint,
            true,
            &runtime.paths.recovery_path(),
        )?);
        {
            let mut routing = lock_mutex(&runtime.routing);
            routing.listen(endpoint);
            routing.auto_connect(true, false);
        }
        {
            let mut catalog = lock_mutex(&runtime.catalog);
            catalog.models = vec![CatalogModel::basic("writer".into())];
            catalog.loaded = true;
        }
        let binding = || {
            lock_mutex(&runtime.routing)
                .codex_binding()
                .ok_or("binding")
        };
        let record = |route| {
            runtime
                .metrics
                .record_successful_response_for_model_for_test("writer", route);
        };
        let first = binding()??;
        record(None);
        let unrelated = runtime.status().await;
        assert_eq!(unrelated.codex_state, "assigned");
        assert!(!unrelated.catalog.request_verified);
        record(Some(&first));
        let verified = runtime.status().await;
        assert_eq!(verified.codex_state, "active");
        assert!(verified.catalog.request_verified);
        lock_mutex(&runtime.routing)
            .set_key(Some(crate::routing::Agent::Codex), Some("sk-new-fixture"))?;
        let next = binding()??;
        assert_eq!(
            runtime
                .codex_catalog_headers()
                .await?
                .get("authorization")
                .ok_or("catalog auth")?,
            "Bearer sk-new-fixture"
        );
        record(Some(&first));
        assert_eq!(runtime.status().await.codex_state, "assigned");
        record(Some(&next));
        assert_eq!(runtime.status().await.codex_state, "active");
        runtime.reset_activation_baseline();
        assert_eq!(runtime.status().await.codex_state, "assigned");
        runtime.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn activation_requires_a_successful_response_after_the_current_baseline()
    -> Result<(), Box<dyn Error>> {
        let root = tempdir()?;
        let config_path = root.path().join(".codex/config.toml");
        fs::create_dir_all(root.path().join(".codex"))?;
        fs::write(
            &config_path,
            r#"model_provider = "custom"

[model_providers.custom]
base_url = "https://api.ai-cove.com/v1"
"#,
        )?;
        let runtime = AppRuntime::new(RuntimePaths {
            config_path,
            data_dir: root.path().join("data"),
        });
        runtime.metrics.record_successful_response_for_test();
        runtime.initialize().await;

        let waiting = runtime.status().await;
        assert_eq!(waiting.codex_state, "waiting_start");
        assert!(!waiting.restart_required);

        runtime.metrics.record_failed_response_for_test();
        assert_eq!(runtime.status().await.codex_state, "waiting_start");

        runtime.metrics.record_successful_response_for_test();
        assert_eq!(runtime.status().await.codex_state, "waiting_start");

        runtime.mark_desktop_restarted(Some(42));
        assert_eq!(runtime.status().await.codex_state, "waiting_request");
        runtime.metrics.record_failed_response_for_test();
        assert_eq!(runtime.status().await.codex_state, "waiting_request");
        runtime.metrics.record_successful_response_for_test();
        assert_eq!(runtime.status().await.codex_state, "active");
        runtime.shutdown().await?;
        Ok(())
    }

    #[test]
    fn initial_activation_state_distinguishes_restart_and_startup() {
        assert_eq!(initial_codex_state(true, Some(41)).0, "restart_required");
        assert!(initial_codex_state(true, Some(41)).1);
        assert_eq!(initial_codex_state(true, None).0, "waiting_start");
        assert!(!initial_codex_state(true, None).1);
        assert_eq!(initial_codex_state(false, Some(41)).0, "waiting_request");
        assert!(!initial_codex_state(false, Some(41)).1);
    }

    #[test]
    fn shutdown_handoff_requires_loaded_codex_config() -> Result<(), Box<dyn Error>> {
        let root = tempdir()?;
        let config_path = root.path().join(".codex/config.toml");
        fs::create_dir_all(root.path().join(".codex"))?;
        let recovery_path = root.path().join("recovery.json");
        fs::write(
            &config_path,
            r#"model_provider = "custom"

[model_providers.custom]
base_url = "https://api.ai-cove.com/v1"
"#,
        )?;
        let managed = take_over(
            &preflight(&config_path)?,
            "http://127.0.0.1:44175/v1",
            true,
            &recovery_path,
        )?;
        let mut status = AppStatus::starting(&Preferences::default());
        status.codex_state = "waiting_request".to_owned();

        assert!(session_handoff_for_shutdown(Some(&managed), &status, Some(41)).is_some());
        status.restart_required = true;
        assert!(session_handoff_for_shutdown(Some(&managed), &status, Some(41)).is_none());
        status.restart_required = false;
        status.codex_state = "waiting_start".to_owned();
        assert!(session_handoff_for_shutdown(Some(&managed), &status, Some(41)).is_none());
        Ok(())
    }

    #[test]
    fn codex_restart_decision_requires_session_handoff() -> Result<(), Box<dyn Error>> {
        let root = tempdir()?;
        let config_path = root.path().join(".codex/config.toml");
        fs::create_dir_all(root.path().join(".codex"))?;
        let recovery_path = root.path().join("recovery.json");
        fs::write(
            &config_path,
            r#"model_provider = "custom"

[model_providers.custom]
base_url = "https://api.ai-cove.com/v1"
"#,
        )?;
        let endpoint = "http://127.0.0.1:44175/v1";
        let managed = take_over(&preflight(&config_path)?, endpoint, true, &recovery_path)?;
        restore(&managed, &recovery_path)?;
        let check = preflight(&config_path)?;
        let handoff = SessionHandoff::new(&managed, 41).expect("managed config has a fingerprint");

        assert!(!config_requires_codex_restart(
            Some(&handoff),
            &check,
            endpoint,
            true,
            Some(41),
        ));
        assert!(config_requires_codex_restart(
            None,
            &check,
            endpoint,
            true,
            Some(41),
        ));
        assert!(config_requires_codex_restart(
            Some(&handoff),
            &check,
            endpoint,
            true,
            Some(42),
        ));
        Ok(())
    }

    #[tokio::test]
    async fn loopback_upstream_offers_ai_cove_repair_and_retries_takeover()
    -> Result<(), Box<dyn Error>> {
        let root = tempdir()?;
        let config_dir = root.path().join("home/.codex");
        fs::create_dir_all(&config_dir)?;
        let config_path = config_dir.join("config.toml");
        fs::write(
            &config_path,
            r#"model_provider = "custom"

[model_providers.custom]
base_url = "http://127.0.0.1:44175/v1"
api_key = "keep-me"
"#,
        )?;
        let runtime = AppRuntime::new(RuntimePaths {
            config_path: config_path.clone(),
            data_dir: root.path().join("data"),
        });

        runtime.initialize().await;
        let blocked = runtime.status().await;
        assert!(blocked.service_healthy);
        assert!(blocked.ai_cove_upstream_fix_available);

        runtime.set_ai_cove_upstream().await?;
        let active = runtime.status().await;
        assert!(active.service_healthy);
        assert_eq!(active.upstream, "https://api.ai-cove.com/v1");
        assert!(!active.ai_cove_upstream_fix_available);
        assert!(fs::read_to_string(&config_path)?.contains("api_key = \"keep-me\""));

        runtime.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn external_websocket_edit_keeps_http_channel_running() -> Result<(), Box<dyn Error>> {
        let root = tempdir()?;
        let config_dir = root.path().join("home/.codex");
        fs::create_dir_all(&config_dir)?;
        let config_path = config_dir.join("config.toml");
        fs::write(
            &config_path,
            r#"model_provider = "custom"

[model_providers.custom]
base_url = "https://api.ai-cove.com/v1"
supports_websockets = false
"#,
        )?;
        let runtime = AppRuntime::new(RuntimePaths {
            config_path: config_path.clone(),
            data_dir: root.path().join("data"),
        });
        runtime.initialize().await;
        let endpoint = runtime.status().await.endpoint;
        let source = fs::read_to_string(&config_path)?
            .replace("supports_websockets = true", "supports_websockets = false");
        fs::write(&config_path, source)?;

        let status = runtime.status().await;

        assert!(status.service_healthy);
        assert_eq!(status.endpoint, endpoint);
        assert_eq!(status.config_state, "conflict");
        assert!(status.compression_enabled);
        runtime.shutdown().await?;
        let restored = fs::read_to_string(&config_path)?;
        assert!(restored.contains("https://api.ai-cove.com/v1"));
        assert!(restored.contains("supports_websockets = false"));
        Ok(())
    }

    #[tokio::test]
    async fn startup_retains_candidates_when_catalog_recovery_cannot_be_read()
    -> Result<(), Box<dyn Error>> {
        let root = tempdir()?;
        let config_dir = root.path().join(".codex");
        let fixed = catalog::fixed_catalog_path(root.path());
        fs::create_dir_all(fixed.parent().ok_or("catalog directory")?)?;
        let config_path = config_dir.join("config.toml");
        fs::write(
            &config_path,
            format!(
                "model_provider = \"custom\"\nmodel_catalog_json = {}\n\n[model_providers.custom]\nbase_url = \"https://api.ai-cove.com/v1\"\n",
                toml_edit::value(fixed.display().to_string())
            ),
        )?;
        fs::write(
            &fixed,
            br#"{"models":[{"slug":"customer-model","visibility":"list"}]}"#,
        )?;
        let data_dir = root.path().join("data");
        fs::create_dir(&data_dir)?;
        fs::write(data_dir.join("catalog-recovery.json"), b"{")?;
        let runtime = AppRuntime::new(RuntimePaths {
            config_path,
            data_dir,
        });

        runtime.initialize().await;
        let status = runtime.status().await;

        assert_eq!(
            status
                .catalog
                .models
                .iter()
                .map(|model| model.slug.as_str())
                .collect::<Vec<_>>(),
            ["customer-model"]
        );
        assert_eq!(status.catalog.state, "error");
        assert!(
            status
                .catalog
                .problem
                .is_some_and(|problem| problem.can_repair)
        );

        let repaired = runtime.repair_model_catalog().await?;
        assert_eq!(repaired.state, "owned");
        assert_eq!(repaired.models[0].slug, "customer-model");
        assert_eq!(repaired.models[0].display_name, "customer-model");
        assert!(repaired.models[0].base_instructions.is_some());
        assert!(
            fs::read(fixed.with_extension(format!(
                "json.damaged-{}",
                catalog::revision(br#"{"models":[{"slug":"customer-model","visibility":"list"}]}"#)
            )))?
            .starts_with(b"{")
        );
        runtime.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn one_click_backs_up_an_unreadable_save_journal_and_starts_the_catalog()
    -> Result<(), Box<dyn Error>> {
        let root = tempdir()?;
        let fixed = catalog::fixed_catalog_path(root.path());
        fs::create_dir_all(fixed.parent().ok_or("catalog directory")?)?;
        let config_path = root.path().join(".codex/config.toml");
        fs::write(
            &config_path,
            "model_provider = 'custom'\n[model_providers.custom]\nbase_url = 'https://api.ai-cove.com/v1'\n",
        )?;
        fs::write(
            &fixed,
            br#"{"models":[{"slug":"customer-model","visibility":"list"}]}"#,
        )?;
        let data_dir = root.path().join("data");
        fs::create_dir(&data_dir)?;
        let runtime = AppRuntime::new(RuntimePaths {
            config_path,
            data_dir,
        });
        let journal = runtime.paths.model_settings_journal_path();
        fs::write(&journal, b"{")?;
        runtime.initialize().await;
        assert!(runtime.status().await.service_healthy);

        let repaired = runtime.repair_model_catalog().await?;

        assert_eq!(
            repaired.models.first().map(|model| model.slug.as_str()),
            Some("customer-model")
        );
        assert!(runtime.status().await.service_healthy);
        assert!(!journal.exists());
        assert!(
            fs::read(journal.with_extension(format!("json.damaged-{}", catalog::revision(b"{"))))?
                == b"{"
        );
        runtime.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn repair_empty_owned_catalog_preserves_the_users_last_saved_models()
    -> Result<(), Box<dyn Error>> {
        let root = tempdir()?;
        let fixed = catalog::fixed_catalog_path(root.path());
        fs::create_dir_all(fixed.parent().ok_or("catalog directory")?)?;
        let config_path = root.path().join(".codex/config.toml");
        fs::write(
            &config_path,
            "model_provider = 'custom'\n[model_providers.custom]\nbase_url = 'https://api.ai-cove.com/v1'\n",
        )?;
        let good = br#"{"models":[{"slug":"customer-model","display_name":"Customer Model","visibility":"list","priority":17,"truncation_policy":{"mode":"tokens","limit":10000},"shell_type":"shell_command","support_verbosity":true}]}"#;
        fs::write(&fixed, good)?;
        let paths = RuntimePaths {
            config_path: config_path.clone(),
            data_dir: root.path().join("data"),
        };
        let original = AppRuntime::new(paths.clone());
        original.initialize().await;
        original.shutdown().await?;
        let broken = br#"{"models":[]}"#;
        fs::write(&fixed, broken)?;

        let runtime = AppRuntime::new(paths);
        runtime.initialize().await;
        let repaired = runtime.repair_model_catalog().await?;

        let model = repaired
            .models
            .iter()
            .find(|model| model.slug == "customer-model")
            .ok_or("user candidate missing")?;
        assert_eq!(model.priority, 17);
        assert_eq!(model.display_name, "Customer Model");
        assert_eq!(runtime.status().await.catalog.revision, repaired.revision);
        assert!(repaired.restart_required);
        let broken_backup =
            fixed.with_extension(format!("json.damaged-{}", catalog::revision(broken)));
        assert!(fs::read(broken_backup)? == broken);
        runtime.shutdown().await?;
        assert!(!fs::read_to_string(config_path)?.contains("model_catalog_json"));
        Ok(())
    }

    #[tokio::test]
    async fn catalog_save_path_error_enables_repair_and_save_after_permissions_recover()
    -> Result<(), Box<dyn Error>> {
        let root = tempdir()?;
        let fixed = catalog::fixed_catalog_path(root.path());
        fs::create_dir_all(fixed.parent().ok_or("catalog directory")?)?;
        let config_path = root.path().join(".codex/config.toml");
        fs::write(
            &config_path,
            "model_provider = 'custom'\n[model_providers.custom]\nbase_url = 'https://api.ai-cove.com/v1'\n",
        )?;
        let original = br#"{"models":[{"slug":"customer-model","display_name":"Customer Model","visibility":"list","priority":17,"truncation_policy":{"mode":"tokens","limit":10000},"shell_type":"shell_command","support_verbosity":true}]}"#;
        fs::write(&fixed, original)?;
        let runtime = AppRuntime::new(RuntimePaths {
            config_path,
            data_dir: root.path().join("data"),
        });
        runtime.initialize().await;
        let initial = runtime.status().await.catalog;
        let catalog_directory = fixed.parent().ok_or("catalog directory")?;
        let saved_directory = catalog_directory.with_file_name("saved-model-catalogs");
        fs::rename(catalog_directory, &saved_directory)?;
        fs::write(catalog_directory, b"directory unavailable")?;
        let updates = vec![CatalogModelUpdate {
            slug: "customer-model".to_owned(),
            display_name: Some("New name".to_owned()),
            description: None,
            visibility: None,
            priority: None,
        }];
        assert!(
            runtime
                .update_model_catalog(updates.clone(), initial.revision)
                .await
                .is_err()
        );
        let failed = runtime.status().await.catalog;
        assert!(failed.problem.is_some_and(|problem| problem.can_repair));
        assert_eq!(failed.models[0].display_name, "Customer Model");

        fs::remove_file(catalog_directory)?;
        fs::rename(saved_directory, catalog_directory)?;
        let metadata = fixed.with_file_name("ai_cove_turbo.metadata.json");
        if metadata.is_file() {
            fs::remove_file(&metadata)?;
        }
        fs::create_dir(&metadata)?;
        assert!(runtime.repair_model_catalog().await.is_err());
        assert!(
            runtime
                .status()
                .await
                .catalog
                .problem
                .is_some_and(|problem| problem.can_repair)
        );
        fs::remove_dir(metadata)?;
        let repaired = runtime.repair_model_catalog().await?;

        assert!(repaired.problem.is_none());
        let saved = runtime
            .update_model_catalog(updates, repaired.revision)
            .await?;
        assert_eq!(saved.models[0].display_name, "New name");
        runtime.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn restart_after_shutdown_keeps_user_added_models() -> Result<(), Box<dyn Error>> {
        let root = tempdir()?;
        let config_dir = root.path().join("home/.codex");
        let catalogs = config_dir.join("model-catalogs");
        fs::create_dir_all(&catalogs)?;
        let config_path = config_dir.join("config.toml");
        let original = catalogs.join("original.json");
        fs::write(
            &original,
            r#"{"models":[{"slug":"gpt-5.6-sol","display_name":"GPT-5.6-Sol","visibility":"list","priority":1}]}"#,
        )?;
        fs::write(
            &config_path,
            format!(
                "model_provider = \"custom\"\nmodel_catalog_json = {}\n\n[model_providers.custom]\nbase_url = \"https://api.ai-cove.com/v1\"\nsupports_websockets = false\n",
                toml_edit::value(original.display().to_string())
            ),
        )?;
        let runtime = AppRuntime::new(RuntimePaths {
            config_path: config_path.clone(),
            data_dir: root.path().join("data"),
        });
        runtime.initialize().await;

        let catalog_path = catalogs.join("ai_cove_turbo.json");
        let mut document: serde_json::Value = serde_json::from_slice(&fs::read(&catalog_path)?)?;
        document["models"]
            .as_array_mut()
            .expect("catalog models")
            .push(serde_json::json!({
                "slug": "user-flash",
                "display_name": "User Flash",
                "visibility": "list",
                "priority": 2
            }));
        fs::write(&catalog_path, serde_json::to_vec_pretty(&document)?)?;
        let home = config_dir.parent().expect("home");
        let mut metadata = catalog::read_metadata(home);
        metadata.root_removed_slugs = vec!["legacy-model".to_owned()];
        catalog::save_metadata(home, &metadata)?;

        runtime.shutdown().await?;
        // 原始模型目录在 Turbo 退出后被移除，随后 Turbo 以新进程重新启动。
        fs::remove_file(&original)?;
        let restarted = AppRuntime::new(RuntimePaths {
            config_path: config_path.clone(),
            data_dir: root.path().join("data"),
        });
        restarted.initialize().await;

        let document: serde_json::Value = serde_json::from_slice(&fs::read(&catalog_path)?)?;
        let slugs = document["models"]
            .as_array()
            .expect("catalog models")
            .iter()
            .filter_map(|model| model.get("slug").and_then(serde_json::Value::as_str))
            .collect::<Vec<_>>();
        assert!(
            slugs.contains(&"user-flash"),
            "重启后用户手动添加的模型被移除：{slugs:?}"
        );
        assert_eq!(
            catalog::read_metadata(home).root_removed_slugs,
            vec!["legacy-model".to_owned()],
            "重启后模型目录元数据被丢弃"
        );
        restarted.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn shutdown_prevents_later_takeover() -> Result<(), Box<dyn Error>> {
        let root = tempdir()?;
        let config_dir = root.path().join("home/.codex");
        fs::create_dir_all(&config_dir)?;
        let config_path = config_dir.join("config.toml");
        fs::write(
            &config_path,
            r#"model_provider = "custom"

[model_providers.custom]
base_url = "https://api.ai-cove.com/v1"
supports_websockets = false
"#,
        )?;
        let runtime = AppRuntime::new(RuntimePaths {
            config_path: config_path.clone(),
            data_dir: root.path().join("data"),
        });
        runtime.initialize().await;

        runtime.shutdown().await?;
        runtime.initialize().await;

        let status = runtime.status().await;
        assert!(!status.service_healthy);
        assert_eq!(status.config_state, "restored");
        assert!(!fs::read_to_string(&config_path)?.contains("http://127.0.0.1:"));
        Ok(())
    }

    #[tokio::test]
    async fn ownership_read_error_keeps_proxy_running() -> Result<(), Box<dyn Error>> {
        let root = tempdir()?;
        let config_dir = root.path().join("home/.codex");
        fs::create_dir_all(&config_dir)?;
        let config_path = config_dir.join("config.toml");
        fs::write(
            &config_path,
            r#"model_provider = "custom"

[model_providers.custom]
base_url = "https://api.ai-cove.com/v1"
supports_websockets = false
"#,
        )?;
        let runtime = AppRuntime::new(RuntimePaths {
            config_path: config_path.clone(),
            data_dir: root.path().join("data"),
        });
        runtime.initialize().await;
        fs::remove_file(&config_path)?;

        let status = runtime.status().await;

        assert!(status.service_healthy);
        assert_eq!(status.config_state, "error");
        Ok(())
    }

    #[test]
    fn codex_restart_requires_a_new_running_process() {
        assert!(codex_restart_observed(Some(41), Some(42)));
        assert!(codex_restart_observed(None, Some(42)));
        assert!(!codex_restart_observed(Some(42), Some(42)));
        assert!(!codex_restart_observed(Some(42), None));
    }

    #[tokio::test(start_paused = true)]
    async fn traffic_persistence_waits_when_clean_and_saves_after_first_record()
    -> Result<(), Box<dyn Error>> {
        let root = tempdir()?;
        let path = root.path().join("traffic.jsonl");
        let metrics = Arc::new(Metrics::default());
        let (stop, stopped) = oneshot::channel();
        let worker = tokio::spawn(persist_traffic(Arc::clone(&metrics), path.clone(), stopped));

        tokio::time::sleep(Duration::from_secs(3601)).await;
        assert!(!path.exists());

        metrics.record_test_traffic();
        tokio::time::sleep(Duration::from_secs(29)).await;
        assert!(!path.exists());
        tokio::time::sleep(Duration::from_secs(2)).await;
        tokio::time::resume();
        tokio::time::timeout(Duration::from_secs(2), async {
            while !fs::read_to_string(&path).is_ok_and(|data| data.contains("/test")) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await?;

        let _ = stop.send(());
        worker.await??;
        Ok(())
    }

    #[tokio::test]
    async fn image_cache_ttl_is_saved_and_legacy_preferences_default_to_fifteen_minutes()
    -> Result<(), Box<dyn Error>> {
        let root = tempdir()?;
        let paths = RuntimePaths {
            config_path: root.path().join("config.toml"),
            data_dir: root.path().to_owned(),
        };
        fs::write(
            paths.preferences_path(),
            br#"{"imageCompression":{"maxSide":1024}}"#,
        )?;
        let runtime = AppRuntime::new(paths.clone());
        let settings = runtime.status().await.image_compression;
        assert_eq!(settings.max_side, 1024);
        assert_eq!(settings.cache_ttl_minutes, 15);

        runtime
            .set_image_compression(crate::image_processing::Settings {
                cache_ttl_minutes: 30,
                ..settings
            })
            .await?;
        let reloaded = AppRuntime::new(paths);
        let status = reloaded.status_with_connections(true).await;
        assert_eq!(status.image_compression.cache_ttl_minutes, 30);
        assert_eq!(status.image_compression.max_side, 1024);
        Ok(())
    }

    #[test]
    fn catalog_sync_probe_is_throttled_between_intervals() {
        assert!(catalog_sync_due(0, 1));
        assert!(!catalog_sync_due(10_000, 14_999));
        assert!(catalog_sync_due(10_000, 15_000));
    }

    #[test]
    fn catalog_refresh_is_single_flight() {
        let root = tempdir().expect("temporary runtime root");
        let runtime = AppRuntime::new(RuntimePaths {
            config_path: root.path().join("config.toml"),
            data_dir: root.path().join("data"),
        });
        runtime.catalog_sync_running.store(true, Ordering::Release);

        runtime.refresh_catalog();

        assert!(runtime.catalog_sync_running.load(Ordering::Acquire));
    }

    #[test]
    fn catalog_refresh_schedules_without_waiting_for_probe() {
        let root = tempdir().expect("temporary runtime root");
        let runtime = AppRuntime::new(RuntimePaths {
            config_path: root.path().join("config.toml"),
            data_dir: root.path().join("data"),
        });
        let started = std::time::Instant::now();

        runtime.refresh_catalog();

        assert!(started.elapsed() < Duration::from_millis(250));
        assert!(runtime.catalog_last_sync_ms.load(Ordering::Acquire) > 0);
    }

    #[tokio::test]
    async fn traffic_persistence_reports_write_failures() -> Result<(), Box<dyn Error>> {
        let root = tempdir()?;
        let blocked_parent = root.path().join("blocked");
        fs::write(&blocked_parent, b"not a directory")?;
        let metrics = Arc::new(Metrics::default());
        metrics.record_test_traffic();

        let result =
            persist_traffic_once(metrics, blocked_parent.join("traffic.jsonl"), false).await;

        assert!(result.is_err());
        Ok(())
    }

    #[tokio::test]
    async fn traffic_persistence_retries_after_worker_failure() -> Result<(), Box<dyn Error>> {
        let root = tempdir()?;
        let runtime = AppRuntime::new(RuntimePaths {
            config_path: root.path().join("config.toml"),
            data_dir: root.path().join("data"),
        });
        runtime.metrics.record_test_traffic();
        let (stop, stopped) = oneshot::channel();
        let task = tauri::async_runtime::spawn(async move {
            let _ = stopped.await;
            Err(io::Error::other("worker failed"))
        });
        *runtime.traffic_persistence.lock().await = Some(TrafficPersistence { stop, task });

        runtime.stop_traffic_persistence().await?;

        assert!(fs::read_to_string(runtime.paths.traffic_path())?.contains("/test"));
        Ok(())
    }

    #[tokio::test]
    async fn shutdown_flushes_pending_traffic() -> Result<(), Box<dyn Error>> {
        let root = tempdir()?;
        let config_dir = root.path().join("home/.codex");
        fs::create_dir_all(&config_dir)?;
        let config_path = config_dir.join("config.toml");
        fs::write(
            &config_path,
            r#"model_provider = "custom"

[model_providers.custom]
base_url = "https://api.ai-cove.com/v1"
supports_websockets = false
"#,
        )?;
        let data_dir = root.path().join("data");
        let runtime = AppRuntime::new(RuntimePaths {
            config_path,
            data_dir: data_dir.clone(),
        });
        runtime.initialize().await;
        runtime.metrics.record_test_traffic();

        runtime.shutdown().await?;

        assert!(fs::read_to_string(data_dir.join("traffic.jsonl"))?.contains("/test"));
        Ok(())
    }
}

#[cfg(test)]
#[path = "runtime_context_tests.rs"]
mod context_tests;

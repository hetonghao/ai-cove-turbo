//! Native core for AI Cove Turbo.

#![allow(clippy::unreachable)] // Tauri's command macro emits an internal unreachable branch.
#![allow(clippy::redundant_pub_crate)] // Private modules expose crate-scoped test seams.

pub(crate) mod catalog;
mod catalog_discovery;
mod cc_switch;
#[cfg(any(test, target_os = "windows"))]
mod codex_desktop_windows;
mod codex_thread_title;
pub(crate) mod config;
#[cfg(target_os = "macos")]
mod desktop_instance;
mod image_processing;
#[cfg(target_os = "macos")]
mod macos_autostart;
pub(crate) mod proxy;
mod routing;
pub(crate) mod runtime;
mod session_names;
pub(crate) mod skills;
mod skills_catalog;
mod skills_install;
#[cfg(target_os = "windows")]
mod windows_process;

#[cfg(test)]
mod benchmark;
#[cfg(test)]
mod codex_thread_title_tests;
#[cfg(test)]
mod skills_tests;
#[cfg(test)]
mod transport_ack_benchmark;

#[cfg(test)]
mod updater_tests {
    use super::{DEFAULT_UPDATER_ENDPOINT, UPDATER_ENDPOINT, updater_endpoint};

    #[test]
    fn updater_endpoint_matches_the_compile_time_value() {
        assert_eq!(
            updater_endpoint().map(|endpoint| endpoint.to_string()),
            Ok(UPDATER_ENDPOINT.to_owned()),
        );
    }

    #[test]
    fn production_endpoint_remains_the_fallback() {
        assert_eq!(
            DEFAULT_UPDATER_ENDPOINT,
            "https://ai-cove.com/downloads/turbo/latest.json",
        );
    }
}

use std::{
    process::Command,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use runtime::{AppRuntime, AppStatus, RuntimePaths};
#[cfg(target_os = "macos")]
use tauri::menu::{IconMenuItem, NativeIcon};
use tauri::{
    AppHandle, Emitter, Manager, RunEvent, State, WebviewWindowBuilder, WindowEvent,
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::TrayIconBuilder,
};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt as AutostartExt};
use tauri_plugin_updater::UpdaterExt;

pub(crate) fn process_command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    #[cfg(windows)]
    {
        windows_process::hidden_command(program)
    }
    #[cfg(not(windows))]
    {
        Command::new(program)
    }
}

const MAIN_WINDOW_LABEL: &str = "main";
const TRAY_ID: &str = "ai-cove-turbo";
const OPEN_MENU_ID: &str = "open";
const OPEN_AI_COVE_MENU_ID: &str = "open-ai-cove";
const QUIT_MENU_ID: &str = "quit";
const AI_COVE_URL: &str = "https://ai-cove.com";
const DEFAULT_UPDATER_ENDPOINT: &str = "https://ai-cove.com/downloads/turbo/latest.json";
const UPDATER_ENDPOINT: &str = match option_env!("TURBO_UPDATER_ENDPOINT") {
    Some(endpoint) if !endpoint.is_empty() => endpoint,
    _ => DEFAULT_UPDATER_ENDPOINT,
};

/// Starts the Turbo desktop application.
///
/// # Errors
/// Returns an error when Tauri cannot initialize or run the application.
pub fn run() -> tauri::Result<()> {
    let updater = updater_public_key()
        .map_or_else(tauri_plugin_updater::Builder::new, |public_key| {
            tauri_plugin_updater::Builder::new().pubkey(public_key)
        });
    let builder = tauri::Builder::default();
    #[cfg(target_os = "windows")]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, args, _| {
        if !args.iter().any(|arg| arg == "--background") {
            show_main_window(app);
        }
    }));
    #[cfg(target_os = "macos")]
    let builder = builder.on_web_content_process_terminate(|webview| {
        if let Some(window) = webview.app_handle().get_webview_window(webview.label()) {
            let _close_result = window.destroy();
        }
    });
    let app = builder
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            Some(vec!["--background"]),
        ))
        .plugin(updater.build())
        .invoke_handler(tauri::generate_handler![
            get_app_status,
            routing::commands::get_routing_state,
            routing::commands::unlock_routing_vault,
            routing::commands::save_visible_agents,
            routing::commands::set_cove_key,
            routing::commands::use_agent_key_as_global,
            routing::commands::setup_and_discover,
            routing::commands::set_agent_mode,
            routing::commands::finish_setup,
            routing::commands::discover_models,
            routing::commands::save_candidates,
            routing::commands::preview_application,
            routing::commands::apply_application,
            routing::commands::preview_model_removal,
            routing::commands::apply_model_removal,
            routing::commands::preview_default_model,
            routing::commands::apply_default_model,
            routing::commands::preview_candidate_removal,
            routing::commands::apply_candidate_removal,
            routing::commands::export_application,
            routing::commands::release_target,
            routing::commands::retry_target,
            reset_route_metrics,
            update_model_policy,
            // Fast 暂停：随平台需求恢复设置指令。
            // set_model_fast,
            get_codex_thread_info,
            get_model_catalog,
            get_catalog_differences,
            resolve_catalog_differences,
            repair_model_catalog,
            update_model_catalog,
            save_model_catalog,
            save_model_settings,
            discover_model_catalog,
            choose_context_window,
            restore_model_catalog,
            reclaim_model_catalog,
            open_ai_cove,
            set_compression,
            set_image_compression,
            clear_image_cache,
            set_websocket,
            set_autostart,
            set_dock_visible,
            restart_codex,
            retry_takeover,
            set_ai_cove_upstream,
            confirm_non_ai_cove,
            check_for_updates,
            install_update,
            get_skills,
            install_skill,
            uninstall_skill,
        ])
        .setup(|app| {
            let home = app.path().home_dir()?;
            let data_dir = app.path().app_data_dir()?;
            #[cfg(target_os = "macos")]
            {
                let Some(instance) = desktop_instance::DesktopInstance::try_acquire(&data_dir)?
                else {
                    std::process::exit(0);
                };
                app.manage(instance);
            }
            let runtime = AppRuntime::new(RuntimePaths {
                config_path: home.join(".codex").join("config.toml"),
                data_dir: data_dir.clone(),
            });
            let skills_manager = skills::SkillsManager::new(home.clone(), data_dir)?;
            app.manage(Arc::new(skills_manager));
            app.manage(Arc::clone(&runtime));
            let mut transport_changes = runtime.transport_changes();
            let event_app = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                while transport_changes.changed().await.is_ok() {
                    // Invalidation only: no credentials, scope hashes or stale snapshot payloads.
                    let _ = event_app.emit("turbo-capabilities-changed", ());
                }
            });
            initialize_desktop_preferences(app.handle(), &runtime, &home);
            install_tray(app)?;
            let tray_app = app.handle().clone();
            if background_requested() {
                #[cfg(target_os = "macos")]
                sync_dock_policy(app.handle())?;
            } else {
                show_main_window(app.handle());
            }
            tauri::async_runtime::spawn(async move {
                runtime.initialize().await;
                update_tray_status(&tray_app, &runtime);
            });
            Ok(())
        })
        .on_window_event(|window, event| {
            if matches!(event, WindowEvent::Focused(true)) {
                let runtime = Arc::clone(window.state::<Arc<AppRuntime>>().inner());
                tauri::async_runtime::spawn(async move {
                    runtime.refresh_catalog();
                    runtime.verify_codex_restart().await;
                });
            }
        })
        .build(tauri::generate_context!())?;

    app.run(|app_handle, event| match event {
        #[cfg(target_os = "macos")]
        RunEvent::Reopen { .. } => show_main_window(app_handle),
        // Tauri requests exit when the last window is destroyed. Keep the tray and proxy alive.
        RunEvent::ExitRequested {
            code: None, api, ..
        } => {
            api.prevent_exit();
            #[cfg(target_os = "macos")]
            let _ = sync_dock_policy(app_handle);
        }
        RunEvent::ExitRequested { api, .. } => {
            let runtime = Arc::clone(app_handle.state::<Arc<AppRuntime>>().inner());
            if tauri::async_runtime::block_on(runtime.shutdown()).is_err() {
                api.prevent_exit();
                show_main_window(app_handle);
            }
        }
        _ => {}
    });
    Ok(())
}

#[cfg(target_os = "macos")]
type TrayStatus = IconMenuItem<tauri::Wry>;
#[cfg(not(target_os = "macos"))]
type TrayStatus = MenuItem<tauri::Wry>;

fn update_tray_status(app: &AppHandle, runtime: &AppRuntime) {
    if let Some(status) = app.try_state::<TrayStatus>() {
        let _ = status.set_text(runtime.tray_text());
    }
}

fn install_tray(app: &tauri::App) -> tauri::Result<()> {
    #[cfg(target_os = "macos")]
    let status = IconMenuItem::with_native_icon(
        app,
        "Turbo 正在启动",
        false,
        Some(NativeIcon::StatusAvailable),
        None::<&str>,
    )?;
    #[cfg(not(target_os = "macos"))]
    let status = MenuItem::new(app, "Turbo 正在启动", false, None::<&str>)?;
    app.manage(status.clone());
    let status_separator = PredefinedMenuItem::separator(app)?;
    let open = MenuItem::with_id(app, OPEN_MENU_ID, "打开主界面", true, None::<&str>)?;
    let open_ai_cove = MenuItem::with_id(
        app,
        OPEN_AI_COVE_MENU_ID,
        "打开 AI Cove",
        true,
        None::<&str>,
    )?;
    let version = MenuItem::new(
        app,
        concat!("版本 ", env!("CARGO_PKG_VERSION")),
        false,
        None::<&str>,
    )?;
    let quit_separator = PredefinedMenuItem::separator(app)?;
    let quit = MenuItem::with_id(app, QUIT_MENU_ID, "退出 Turbo", true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[
            &status,
            &status_separator,
            &open,
            &open_ai_cove,
            &version,
            &quit_separator,
            &quit,
        ],
    )?;
    let tray = TrayIconBuilder::with_id(TRAY_ID)
        .menu(&menu)
        .show_menu_on_left_click(true)
        .tooltip("AI Cove Turbo")
        .on_menu_event(|app, event| match event.id.as_ref() {
            OPEN_MENU_ID => show_main_window(app),
            OPEN_AI_COVE_MENU_ID => {
                let _open_result = open_ai_cove_url();
            }
            QUIT_MENU_ID => quit_after_restore(app),
            _ => {}
        });
    #[cfg(target_os = "macos")]
    let tray = tray
        .icon(tauri::image::Image::from_bytes(include_bytes!(
            "../icons/tray-template.png"
        ))?)
        .icon_as_template(true);
    #[cfg(not(target_os = "macos"))]
    let tray = match app.default_window_icon() {
        Some(icon) => tray.icon(icon.clone()).title("Turbo"),
        None => tray.title("Turbo"),
    };
    tray.build(app)?;
    Ok(())
}

fn open_ai_cove_url() -> Result<(), String> {
    #[cfg(target_os = "macos")]
    Command::new("open")
        .arg(AI_COVE_URL)
        .spawn()
        .map_err(|error| error.to_string())?;
    #[cfg(target_os = "windows")]
    process_command("cmd")
        .args(["/C", "start", "", AI_COVE_URL])
        .spawn()
        .map_err(|error| error.to_string())?;
    #[cfg(all(unix, not(target_os = "macos")))]
    Command::new("xdg-open")
        .arg(AI_COVE_URL)
        .spawn()
        .map_err(|error| error.to_string())?;
    Ok(())
}

fn initialize_desktop_preferences(app: &AppHandle, runtime: &AppRuntime, home: &std::path::Path) {
    let autolaunch = app.autolaunch();
    let initialized = runtime.autostart_initialized();
    #[cfg(target_os = "macos")]
    let register = std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .is_ok_and(|exe| {
            macos_autostart::should_register(home, &app.package_info().name, &exe, initialized)
        });
    #[cfg(not(target_os = "macos"))]
    let register = {
        let _ = home;
        !initialized
    };
    let enabled = if register {
        autolaunch.enable().is_ok()
    } else {
        autolaunch.is_enabled().unwrap_or(false)
    };
    runtime.set_autostart_state(enabled, initialized || register || enabled);
}

#[cfg(target_os = "macos")]
fn sync_dock_policy(app: &AppHandle) -> tauri::Result<()> {
    // Read both inputs on the event loop so a pending toggle cannot undo a close or reopen.
    let handle = app.clone();
    app.run_on_main_thread(move || {
        let runtime = handle.state::<Arc<AppRuntime>>();
        let policy = if runtime.should_show_dock(!handle.webview_windows().is_empty()) {
            tauri::ActivationPolicy::Regular
        } else {
            tauri::ActivationPolicy::Accessory
        };
        let _ = handle.set_activation_policy(policy);
    })
}

fn show_main_window(app: &AppHandle) {
    static OPENING_WINDOW: Mutex<()> = Mutex::new(());
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let Ok(_opening) = OPENING_WINDOW.try_lock() else {
            return;
        };
        if let Err(error) = present_main_window(&app) {
            eprintln!("Turbo 无法打开主界面：{error}");
        }
    });
}

fn present_main_window(app: &AppHandle) -> tauri::Result<()> {
    let window = if let Some(window) = app.get_webview_window(MAIN_WINDOW_LABEL) {
        window
    } else {
        let config = app
            .config()
            .app
            .windows
            .iter()
            .find(|window| window.label == MAIN_WINDOW_LABEL)
            .ok_or(tauri::Error::WindowNotFound)?;
        WebviewWindowBuilder::from_config(app, config)?.build()?
    };
    #[cfg(target_os = "macos")]
    sync_dock_policy(app)?;
    window.unminimize()?;
    window.show()?;
    window.set_focus()
}

fn background_requested() -> bool {
    std::env::args_os().any(|argument| argument == "--background")
}

fn quit_after_restore(app: &AppHandle) {
    let runtime = Arc::clone(app.state::<Arc<AppRuntime>>().inner());
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if runtime.shutdown().await.is_ok() {
            app.exit(0);
        } else {
            show_main_window(&app);
        }
    });
}

#[tauri::command]
async fn get_app_status(
    app: AppHandle,
    runtime: State<'_, Arc<AppRuntime>>,
    include_connections: Option<bool>,
) -> Result<AppStatus, String> {
    let status = runtime
        .status_with_connections(include_connections.unwrap_or_default())
        .await;
    update_tray_status(&app, &runtime);
    Ok(status)
}

#[tauri::command]
async fn reset_route_metrics(runtime: State<'_, Arc<AppRuntime>>) -> Result<AppStatus, String> {
    runtime
        .reset_route_metrics()
        .await
        .map_err(|error| error.to_string())?;
    Ok(runtime.status().await)
}

#[tauri::command]
async fn update_model_policy(
    runtime: State<'_, Arc<AppRuntime>>,
    update: proxy::ModelPolicyUpdate,
) -> Result<proxy::ModelPolicyStatus, String> {
    runtime.update_model_policy(update).await
}

/*
#[tauri::command]
async fn set_model_fast(
    runtime: State<'_, Arc<AppRuntime>>,
    slug: String,
    enabled: bool,
) -> Result<std::collections::BTreeSet<String>, String> {
    runtime.set_model_fast(slug, enabled).await
}
*/

#[tauri::command]
async fn get_codex_thread_info(
    app: AppHandle,
    thread_id: String,
) -> Option<codex_thread_title::CodexThreadInfo> {
    let home = app.path().home_dir().ok()?;
    let codex_home = std::env::var_os("CODEX_HOME")
        .map_or_else(|| home.join(".codex"), std::path::PathBuf::from);
    codex_thread_title::read(codex_home.join("state_5.sqlite"), thread_id).await
}

#[tauri::command]
async fn get_model_catalog(
    runtime: State<'_, Arc<AppRuntime>>,
) -> Result<catalog::CatalogStatus, String> {
    Ok(runtime.model_catalog().await)
}

#[derive(Debug, serde::Serialize)]
struct CatalogReviewError {
    message: String,
    detail: String,
}
impl From<catalog::CatalogError> for CatalogReviewError {
    fn from(error: catalog::CatalogError) -> Self {
        use catalog::CatalogError;
        let message = match &error {
            CatalogError::ContentChanged => "清单已变化，请重新读取后再选择。".into(),
            CatalogError::SourceUnavailable => {
                "暂时没有可用的 Codex 内置目录。请检查 Codex 后重新读取。".into()
            }
            CatalogError::OwnershipConflict => {
                "模型目录未由 Turbo 接管。请先检查配置，再重新读取。".into()
            }
            CatalogError::InvalidSchema(message) => message.clone(),
            CatalogError::Journal(_) => {
                "保存状态需要核对。请关闭清单，查看模型目录的修复提示。".into()
            }
            _ => "暂时无法读写模型目录。请检查目录后重新读取。".into(),
        };
        Self {
            message,
            detail: error.to_string(),
        }
    }
}

#[tauri::command]
async fn get_catalog_differences(
    runtime: State<'_, Arc<AppRuntime>>,
) -> Result<catalog::CatalogDifferences, CatalogReviewError> {
    runtime.catalog_differences().await.map_err(Into::into)
}

#[tauri::command]
async fn resolve_catalog_differences(
    runtime: State<'_, Arc<AppRuntime>>,
    revision: String,
    decisions: Vec<catalog::DifferenceDecision>,
) -> Result<catalog::CatalogStatus, CatalogReviewError> {
    runtime
        .resolve_catalog_differences(&revision, &decisions)
        .await
        .map_err(Into::into)
}

#[tauri::command]
async fn repair_model_catalog(
    runtime: State<'_, Arc<AppRuntime>>,
) -> Result<catalog::CatalogStatus, String> {
    runtime.repair_model_catalog().await
}

#[tauri::command]
async fn update_model_catalog(
    runtime: State<'_, Arc<AppRuntime>>,
    updates: Vec<catalog::CatalogModelUpdate>,
    expected_revision: String,
) -> Result<catalog::CatalogStatus, String> {
    runtime
        .update_model_catalog(updates, expected_revision)
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
async fn save_model_catalog(
    runtime: State<'_, Arc<AppRuntime>>,
    models: Vec<catalog::CatalogModel>,
    expected_revision: String,
) -> Result<catalog::CatalogStatus, String> {
    runtime
        .save_model_catalog(models, expected_revision)
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
async fn save_model_settings(
    runtime: State<'_, Arc<AppRuntime>>,
    models: Vec<catalog::CatalogModel>,
    expected_revision: String,
    policy: proxy::ModelPolicyUpdate,
    remove_slugs: Option<Vec<String>>,
) -> Result<runtime::ModelSettingsSaveStatus, String> {
    runtime
        .save_model_settings(
            models,
            expected_revision,
            policy,
            remove_slugs.unwrap_or_default(),
        )
        .await
}

#[tauri::command]
async fn discover_model_catalog(
    runtime: State<'_, Arc<AppRuntime>>,
) -> Result<catalog_discovery::DiscoveryResult, String> {
    runtime
        .discover_model_catalog()
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
async fn choose_context_window(
    runtime: State<'_, Arc<AppRuntime>>,
    expected_window: i64,
    per_model: bool,
) -> Result<catalog::CatalogStatus, String> {
    runtime
        .choose_context_window(expected_window, per_model)
        .await
}

#[tauri::command]
async fn restore_model_catalog(
    runtime: State<'_, Arc<AppRuntime>>,
) -> Result<catalog::CatalogStatus, String> {
    runtime
        .restore_model_catalog()
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
async fn reclaim_model_catalog(
    runtime: State<'_, Arc<AppRuntime>>,
) -> Result<catalog::CatalogStatus, String> {
    runtime
        .reclaim_model_catalog()
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
fn open_ai_cove() -> Result<(), String> {
    open_ai_cove_url()
}

#[tauri::command]
async fn clear_image_cache(runtime: State<'_, Arc<AppRuntime>>) -> Result<AppStatus, String> {
    runtime.clear_image_cache().await;
    Ok(runtime.status().await)
}

#[tauri::command]
async fn set_image_compression(
    runtime: State<'_, Arc<AppRuntime>>,
    settings: image_processing::Settings,
) -> Result<AppStatus, String> {
    runtime.set_image_compression(settings).await?;
    Ok(runtime.status().await)
}

#[tauri::command]
async fn set_compression(
    runtime: State<'_, Arc<AppRuntime>>,
    enabled: bool,
) -> Result<AppStatus, String> {
    runtime.set_compression(enabled);
    Ok(runtime.status().await)
}

#[tauri::command]
async fn set_websocket(
    runtime: State<'_, Arc<AppRuntime>>,
    enabled: bool,
) -> Result<AppStatus, String> {
    runtime
        .set_websocket(enabled)
        .await
        .map_err(|error| error.to_string())?;
    Ok(runtime.status().await)
}

#[tauri::command]
async fn set_autostart(
    app: AppHandle,
    runtime: State<'_, Arc<AppRuntime>>,
    enabled: bool,
) -> Result<AppStatus, String> {
    let result = if enabled {
        app.autolaunch().enable()
    } else {
        app.autolaunch().disable()
    };
    result.map_err(|error| error.to_string())?;
    runtime.set_autostart_state(enabled, true);
    Ok(runtime.status().await)
}

#[tauri::command]
async fn set_dock_visible(
    app: AppHandle,
    runtime: State<'_, Arc<AppRuntime>>,
    visible: bool,
) -> Result<AppStatus, String> {
    #[cfg(target_os = "macos")]
    {
        runtime.set_dock_state(visible);
        sync_dock_policy(&app).map_err(|error| error.to_string())?;
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (app, visible);
    Ok(runtime.status().await)
}

#[tauri::command]
async fn restart_codex(runtime: State<'_, Arc<AppRuntime>>) -> Result<AppStatus, String> {
    runtime.mark_desktop_restarting();
    let restarted = tauri::async_runtime::spawn_blocking(restart_codex_desktop).await;
    let pid = match restarted {
        Ok(Ok(pid)) => pid,
        Ok(Err(error)) => {
            runtime.mark_desktop_restart_failed(&error);
            return Err(error);
        }
        Err(error) => {
            let error = error.to_string();
            runtime.mark_desktop_restart_failed(&error);
            return Err(error);
        }
    };
    runtime.mark_desktop_restarted(pid);
    Ok(runtime.status().await)
}

#[tauri::command]
async fn retry_takeover(runtime: State<'_, Arc<AppRuntime>>) -> Result<AppStatus, String> {
    runtime.retry_takeover().await?;
    Ok(runtime.status().await)
}

#[tauri::command]
async fn set_ai_cove_upstream(runtime: State<'_, Arc<AppRuntime>>) -> Result<AppStatus, String> {
    runtime
        .set_ai_cove_upstream()
        .await
        .map_err(|error| error.to_string())?;
    Ok(runtime.status().await)
}

#[tauri::command]
async fn confirm_non_ai_cove(runtime: State<'_, Arc<AppRuntime>>) -> Result<AppStatus, String> {
    runtime.confirm_non_ai_cove().await;
    Ok(runtime.status().await)
}

#[tauri::command]
async fn check_for_updates(
    app: AppHandle,
    runtime: State<'_, Arc<AppRuntime>>,
) -> Result<AppStatus, String> {
    if updater_public_key().is_none() {
        runtime.set_update_status("unconfigured", "当前构建未注入 Turbo 独立更新公钥", 0);
        return Ok(runtime.status().await);
    }
    runtime.set_update_status("checking", "正在检查更新", 0);
    let update = async {
        let endpoint = updater_endpoint()?;
        let updater = app
            .updater_builder()
            .endpoints(vec![endpoint])
            .map_err(|error| error.to_string())?
            .build()
            .map_err(|error| error.to_string())?;
        updater.check().await.map_err(|error| error.to_string())
    }
    .await;
    match update {
        Ok(Some(update)) => {
            runtime.set_update_status("available", &format!("发现新版本 {}", update.version), 0);
        }
        Ok(None) => runtime.set_update_status("current", "Turbo 已是最新", 100),
        Err(error) => {
            runtime.set_update_status("error", &format!("检查更新失败，可重试：{error}"), 0);
        }
    }
    Ok(runtime.status().await)
}

#[tauri::command]
async fn install_update(
    app: AppHandle,
    runtime: State<'_, Arc<AppRuntime>>,
) -> Result<AppStatus, String> {
    if updater_public_key().is_none() {
        runtime.set_update_status("unconfigured", "当前构建未注入 Turbo 独立更新公钥", 0);
        return Ok(runtime.status().await);
    }
    let endpoint = updater_endpoint()?;
    let updater = app
        .updater_builder()
        .endpoints(vec![endpoint])
        .map_err(|error| error.to_string())?
        .build()
        .map_err(|error| error.to_string())?;
    let Some(update) = updater.check().await.map_err(|error| error.to_string())? else {
        runtime.set_update_status("current", "Turbo 已是最新", 100);
        return Ok(runtime.status().await);
    };
    runtime.set_update_status("downloading", "正在下载签名更新", 0);
    let progress_runtime = Arc::clone(runtime.inner());
    let downloaded = Arc::new(AtomicU64::new(0));
    let progress_downloaded = Arc::clone(&downloaded);
    let bytes = match update
        .download(
            move |chunk, total| {
                let downloaded =
                    progress_downloaded.fetch_add(chunk as u64, Ordering::Relaxed) + chunk as u64;
                let progress = total
                    .filter(|total| *total > 0)
                    .map_or(0, |total| ((downloaded * 100) / total).min(99) as u8);
                progress_runtime.set_update_status("downloading", "正在下载签名更新", progress);
            },
            || {},
        )
        .await
    {
        Ok(bytes) => bytes,
        Err(error) => {
            runtime.set_update_status("error", &format!("下载失败，可重新下载：{error}"), 0);
            return Err(error.to_string());
        }
    };
    runtime.set_update_status("installing", "签名已验证，正在安装", 100);
    if let Err(error) = runtime.shutdown().await {
        runtime.set_update_status(
            "error",
            &format!("恢复 Codex 配置失败，已取消安装：{error}"),
            0,
        );
        return Err(error.to_string());
    }
    if let Err(error) = update.install(bytes) {
        runtime.set_update_status("error", &format!("安装失败：{error}"), 0);
        runtime.resume_after_failed_update().await;
        return Err(error.to_string());
    }
    #[cfg(target_os = "macos")]
    app.state::<desktop_instance::DesktopInstance>()
        .release_for_restart();
    app.restart();
}

fn updater_endpoint() -> Result<url::Url, String> {
    url::Url::parse(UPDATER_ENDPOINT).map_err(|error| error.to_string())
}

fn updater_public_key() -> Option<&'static str> {
    option_env!("TURBO_UPDATER_PUBLIC_KEY").filter(|key| !key.trim().is_empty())
}

#[cfg(target_os = "macos")]
fn restart_codex_desktop() -> Result<Option<u32>, String> {
    const EXIT_ATTEMPTS: usize = 150;
    const LAUNCH_ATTEMPTS: usize = 300;
    const POLL_INTERVAL: Duration = Duration::from_millis(100);

    let script = r#"if application id "com.openai.codex" is running then
tell application id "com.openai.codex" to quit
end if"#;
    let old_pid = runtime::codex_desktop_process_id();
    restart_codex_desktop_with(
        old_pid,
        || {
            Command::new("/usr/bin/osascript")
                .args(["-e", script])
                .status()
                .map_err(|error| error.to_string())?
                .success()
                .then_some(())
                .ok_or_else(|| "无法优雅退出 Codex Desktop".to_owned())
        },
        |pid| {
            Command::new("/bin/kill")
                .args(["-0", &pid.to_string()])
                .status()
                .is_ok_and(|status| status.success())
        },
        || {
            Command::new("/usr/bin/open")
                .args(["-b", "com.openai.codex"])
                .status()
                .map_err(|error| error.to_string())?
                .success()
                .then_some(())
                .ok_or_else(|| "无法请求系统重新打开 Codex Desktop".to_owned())
        },
        runtime::codex_desktop_process_id,
        (EXIT_ATTEMPTS, LAUNCH_ATTEMPTS, POLL_INTERVAL),
    )
    .map(Some)
}

#[cfg(any(test, target_os = "macos", target_os = "windows"))]
fn restart_codex_desktop_with<Q, E, O, P>(
    old_pid: Option<u32>,
    mut quit: Q,
    mut pid_exists: E,
    mut open: O,
    mut current_pid: P,
    limits: (usize, usize, Duration),
) -> Result<u32, String>
where
    Q: FnMut() -> Result<(), String>,
    E: FnMut(u32) -> bool,
    O: FnMut() -> Result<(), String>,
    P: FnMut() -> Option<u32>,
{
    if let Some(old_pid) = old_pid {
        quit()?;
        let mut exited = false;
        for _ in 0..limits.0 {
            if !pid_exists(old_pid) {
                exited = true;
                break;
            }
            std::thread::sleep(limits.2);
        }
        if !exited {
            return Err("Codex Desktop 未能退出，请稍后重试".to_owned());
        }
    }

    open()?;
    for _ in 0..limits.1 {
        if let Some(pid) = current_pid()
            && Some(pid) != old_pid
        {
            return Ok(pid);
        }
        std::thread::sleep(limits.2);
    }
    Err("Codex Desktop 未能重新启动，请手动打开后重试".to_owned())
}

#[cfg(test)]
mod restart_codex_tests {
    use std::{
        cell::{Cell, RefCell},
        collections::VecDeque,
    };

    use super::restart_codex_desktop_with;
    use std::time::Duration;

    #[test]
    fn old_pid_must_exit_before_opening_codex() {
        let open_calls = Cell::new(0);

        let result = restart_codex_desktop_with(
            Some(41),
            || Ok(()),
            |_| true,
            || {
                open_calls.set(open_calls.get() + 1);
                Ok(())
            },
            || None,
            (2, 2, Duration::ZERO),
        );

        assert!(result.is_err_and(|error| error.contains("未能退出")));
        assert_eq!(open_calls.get(), 0);
    }

    #[test]
    fn accepted_open_without_a_new_pid_is_a_failure() {
        let result = restart_codex_desktop_with(
            Some(41),
            || Ok(()),
            |_| false,
            || Ok(()),
            || None,
            (2, 2, Duration::ZERO),
        );

        assert!(result.is_err_and(|error| error.contains("未能重新启动")));
    }

    #[test]
    fn a_different_new_pid_completes_the_restart() {
        let pids = RefCell::new(VecDeque::from([Some(41), Some(42)]));

        let result = restart_codex_desktop_with(
            Some(41),
            || Ok(()),
            |_| false,
            || Ok(()),
            || pids.borrow_mut().pop_front().flatten(),
            (2, 2, Duration::ZERO),
        );

        assert_eq!(result, Ok(42));
    }
}

#[cfg(target_os = "windows")]
fn restart_codex_desktop() -> Result<Option<u32>, String> {
    const EXIT_ATTEMPTS: usize = 150;
    const LAUNCH_ATTEMPTS: usize = 300;
    const POLL_INTERVAL: Duration = Duration::from_millis(100);
    const LOCATE_SCRIPT: &str = r"[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$package = Get-AppxPackage -Name OpenAI.Codex -ErrorAction SilentlyContinue | Sort-Object Version -Descending | Select-Object -First 1
if ($package) {
  $application = @(($package | Get-AppxPackageManifest).Package.Applications.Application) | Select-Object -First 1
  if ($application) { 'shell:AppsFolder\' + $package.PackageFamilyName + '!' + $application.Id; exit 0 }
}
$path = Join-Path $env:LOCALAPPDATA 'Programs\Codex\Codex.exe'
if (Test-Path -LiteralPath $path) { $path; exit 0 }
exit 2";
    const CLOSE_SCRIPT: &str = r"$process = Get-Process -Id $env:TURBO_CODEX_PID -ErrorAction SilentlyContinue
if (-not $process) { exit 0 }
if (-not $process.CloseMainWindow()) { exit 3 }";
    const LAUNCH_SCRIPT: &str = "Start-Process -FilePath $env:TURBO_CODEX_TARGET";

    let located = windows_powershell(LOCATE_SCRIPT, None).map_err(|error| error.to_string())?;
    let target = String::from_utf8_lossy(&located.stdout).trim().to_owned();
    if !located.status.success() || target.is_empty() {
        return Err("未找到 Codex Desktop 安装，请手动打开 Codex 后重试".to_owned());
    }
    let old_pid = runtime::codex_desktop_process_id();
    restart_codex_desktop_with(
        old_pid,
        || {
            let pid = old_pid.map(|pid| pid.to_string()).unwrap_or_default();
            let closed = windows_powershell(CLOSE_SCRIPT, Some(("TURBO_CODEX_PID", &pid)))
                .map_err(|error| error.to_string())?;
            match closed.status.code() {
                Some(0) => Ok(()),
                Some(3) => Err(
                    "Codex Desktop 没有可关闭的窗口，可能已最小化到托盘，请手动退出后重试"
                        .to_owned(),
                ),
                _ => Err("无法优雅退出 Codex Desktop".to_owned()),
            }
        },
        crate::windows_process::process_exists,
        || {
            windows_powershell(LAUNCH_SCRIPT, Some(("TURBO_CODEX_TARGET", &target)))
                .map_err(|error| error.to_string())?
                .status
                .success()
                .then_some(())
                .ok_or_else(|| "无法请求系统重新打开 Codex Desktop".to_owned())
        },
        runtime::codex_desktop_process_id,
        (EXIT_ATTEMPTS, LAUNCH_ATTEMPTS, POLL_INTERVAL),
    )
    .map(Some)
}

#[cfg(target_os = "windows")]
fn windows_powershell(
    script: &str,
    env: Option<(&str, &str)>,
) -> std::io::Result<std::process::Output> {
    let mut command = crate::windows_process::hidden_command("powershell.exe");
    command.args(["-NoProfile", "-NonInteractive", "-Command", script]);
    if let Some((name, value)) = env {
        command.env(name, value);
    }
    command.output()
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn restart_codex_desktop() -> Result<Option<u32>, String> {
    Err("当前平台不支持重启 Codex Desktop".to_owned())
}

#[tauri::command]
async fn get_skills(
    manager: State<'_, Arc<skills::SkillsManager>>,
    refresh: bool,
) -> Result<skills::SkillsStatus, skills::SkillError> {
    manager.status(refresh).await
}

#[tauri::command]
async fn install_skill(
    manager: State<'_, Arc<skills::SkillsManager>>,
    id: String,
    expected_release_revision: String,
    expected_local_revision: String,
    confirm_replace: bool,
) -> Result<skills::SkillMutationResult, skills::SkillError> {
    manager
        .install(
            &id,
            &expected_release_revision,
            &expected_local_revision,
            confirm_replace,
        )
        .await
}

#[tauri::command]
async fn uninstall_skill(
    manager: State<'_, Arc<skills::SkillsManager>>,
    id: String,
    expected_local_revision: String,
    confirmed: bool,
) -> Result<skills::SkillMutationResult, skills::SkillError> {
    manager
        .uninstall(&id, &expected_local_revision, confirmed)
        .await
}

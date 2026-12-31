use super::*;
use crate::routing::Agent;
use std::{error::Error, fs};
use tempfile::tempdir;

type TestResult = Result<(), Box<dyn Error>>;

fn released_window(home: &Path, url: &str) -> Result<RuntimePaths, Box<dyn Error>> {
    let paths = RuntimePaths {
        config_path: home.join(".codex/config.toml"),
        data_dir: home.join("data"),
    };
    let fixed = catalog::fixed_catalog_path(home);
    fs::create_dir_all(fixed.parent().ok_or("catalog")?)?;
    fs::create_dir_all(&paths.data_dir)?;
    fs::write(
        &fixed,
        r#"{"models":[{"slug":"writer","display_name":"Writer","visibility":"list","priority":1,"context_window":872000,"max_context_window":872000,"effective_context_window_percent":95}]}"#,
    )?;
    fs::write(
        &paths.config_path,
        format!(
            "model_provider='ai-cove'\nmodel='writer'\nmodel_context_window=600000\nmodel_auto_compact_token_limit=123456\n[model_providers.ai-cove]\nbase_url='{url}'\nwire_api='responses'\nenv_key='TEST_CODEX_KEY'\n"
        ),
    )?;
    let recovery = paths.catalog_recovery_path();
    catalog::ensure_catalog(home, &paths.config_path, &recovery)?;
    catalog::choose_context_window(home, &paths.config_path, &recovery, 600_000, true)?;
    catalog::restore_catalog(home, &paths.config_path, &recovery)?;
    Ok(paths)
}

fn check_window(paths: &RuntimePaths, managed: bool) -> TestResult {
    let doc = fs::read_to_string(&paths.config_path)?.parse::<toml_edit::DocumentMut>()?;
    let fixed = catalog::fixed_catalog_path(paths.catalog_home());
    assert_eq!(
        doc.get("model_context_window")
            .and_then(toml_edit::Item::as_integer),
        (!managed).then_some(600_000)
    );
    assert_eq!(
        doc.get("model_catalog_json")
            .and_then(toml_edit::Item::as_str),
        fixed.to_str().filter(|_| managed)
    );
    assert_eq!(
        doc.get("model_auto_compact_token_limit")
            .and_then(toml_edit::Item::as_integer),
        Some(123_456)
    );
    Ok(())
}

#[tokio::test]
async fn per_model_window_survives_native_and_legacy_restarts() -> TestResult {
    for loopback in [true, false] {
        let dir = tempdir()?;
        let port = std::net::TcpListener::bind("127.0.0.1:0")?
            .local_addr()?
            .port();
        let local = format!("http://127.0.0.1:{port}/v1");
        let paths = released_window(dir.path(), if loopback { &local } else { AI_COVE_UPSTREAM })?;
        for boot in 0..2 {
            let app = AppRuntime::with_listen_port(paths.clone(), port);
            if boot == 0 {
                lock_mutex(&app.routing).set_key(Some(Agent::Codex), Some("sk-fixture"))?;
            }
            app.initialize().await;
            let status = app.status().await;
            assert_eq!(status.config_state, "managed");
            assert!(fs::read_to_string(&paths.config_path)?.contains("/t/codex-"));
            check_window(&paths, true)?;
            assert_eq!(status.catalog.context.mode, "perModel");
            assert!(
                status
                    .catalog
                    .models
                    .iter()
                    .any(|model| model.slug == "writer" && model.context_window == Some(872_000))
            );
            assert!(status.catalog.restart_required && !status.catalog.loaded);
            app.shutdown().await?;
            check_window(&paths, false)?;
        }
    }
    Ok(())
}

#[tokio::test]
async fn direct_stays_direct_until_manual_reconnect_restores_context() -> TestResult {
    let dir = tempdir()?;
    let paths = released_window(dir.path(), AI_COVE_UPSTREAM)?;
    let first = AppRuntime::new(paths.clone());
    lock_mutex(&first.routing).set_key(Some(Agent::Codex), Some("sk-fixture"))?;
    first.initialize().await;
    first.set_agent_mode(Agent::Codex, false).await?;
    check_window(&paths, false)?;
    first.shutdown().await?;
    drop(first);

    let app = AppRuntime::new(paths.clone());
    app.initialize().await;
    assert_eq!(app.status().await.config_state, "direct");
    check_window(&paths, false)?;
    app.set_agent_mode(Agent::Codex, true).await?;
    assert_eq!(app.status().await.config_state, "managed");
    check_window(&paths, true)?;
    app.set_agent_mode(Agent::Codex, false).await?;
    check_window(&paths, false)?;
    app.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn direct_returns_window_even_if_catalog_sync_failed() -> TestResult {
    let dir = tempdir()?;
    let paths = released_window(dir.path(), AI_COVE_UPSTREAM)?;
    fs::write(
        catalog::fixed_catalog_path(dir.path()).with_file_name("ai_cove_turbo.metadata.json"),
        "{invalid",
    )?;
    let app = AppRuntime::new(paths.clone());
    app.initialize().await;
    assert!(app.status().await.catalog.problem.is_some());
    app.set_agent_mode(Agent::Codex, false).await?;
    assert_eq!(app.status().await.config_state, "direct");
    check_window(&paths, false)?;
    app.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn changed_catalog_is_never_replaced_during_automatic_recovery() -> TestResult {
    let dir = tempdir()?;
    let paths = released_window(dir.path(), AI_COVE_UPSTREAM)?;
    let customer = dir.path().join("other.json");
    fs::write(&customer, r#"{"models":[{"slug":"customer"}]}"#)?;
    let input = fs::read_to_string(&paths.config_path)?;
    fs::write(
        &paths.config_path,
        format!(
            "model_catalog_json = {}\n{input}",
            toml_edit::value(customer.display().to_string())
        ),
    )?;
    let app = AppRuntime::new(paths.clone());
    app.initialize().await;
    let check = || -> TestResult {
        let doc = fs::read_to_string(&paths.config_path)?.parse::<toml_edit::DocumentMut>()?;
        assert_eq!(
            doc.get("model_catalog_json")
                .and_then(toml_edit::Item::as_str),
            customer.to_str()
        );
        assert_eq!(
            doc.get("model_context_window")
                .and_then(toml_edit::Item::as_integer),
            Some(600_000)
        );
        Ok(())
    };
    check()?;
    assert_eq!(app.status().await.catalog.state, "conflict");
    app.shutdown().await?;
    check()
}

#[tokio::test]
async fn changed_window_waits_for_explicit_choice_without_redirecting_catalog() -> TestResult {
    for per_model in [false, true] {
        let dir = tempdir()?;
        let paths = released_window(dir.path(), AI_COVE_UPSTREAM)?;
        let read = || fs::read_to_string(&paths.config_path);
        fs::write(&paths.config_path, read()?.replace("600000", "400000"))?;
        let app = AppRuntime::new(paths.clone());
        app.initialize().await;
        let status = app.status().await.catalog;
        assert_eq!(status.context.mode, "external");
        assert_eq!(status.context.global_window, Some(400_000));
        assert!(!read()?.contains("model_catalog_json"));
        assert!(app.choose_context_window(600_000, true).await.is_err());
        let chosen = app.choose_context_window(400_000, per_model).await?;
        assert_eq!(
            chosen.context.mode,
            if per_model { "perModel" } else { "global" }
        );
        assert_eq!(read()?.contains("model_catalog_json"), per_model);
        assert_eq!(read()?.contains("400000"), !per_model);
        app.shutdown().await?;
        assert!(read()?.contains("400000"));
        assert!(!read()?.contains("model_catalog_json"));
    }
    Ok(())
}

#[tokio::test]
async fn native_reconnect_requires_a_saved_per_model_choice() -> TestResult {
    let dir = tempdir()?;
    let port = std::net::TcpListener::bind("127.0.0.1:0")?
        .local_addr()?
        .port();
    let paths = released_window(dir.path(), &format!("http://127.0.0.1:{port}/v1"))?;
    let recovery = paths.catalog_recovery_path();
    let mut old: serde_json::Value = serde_json::from_slice(&fs::read(&recovery)?)?;
    old.as_object_mut()
        .ok_or("recovery")?
        .remove("window_policy");
    fs::write(&recovery, serde_json::to_vec(&old)?)?;
    let app = AppRuntime::with_listen_port(paths.clone(), port);
    lock_mutex(&app.routing).set_key(Some(Agent::Codex), Some("sk-fixture"))?;
    app.initialize().await;
    assert_eq!(app.status().await.config_state, "managed");
    check_window(&paths, false)?;
    let status = app.status().await.catalog;
    assert_eq!(status.context.mode, "ask");
    assert_eq!(status.context.global_window, Some(600_000));
    assert_eq!(
        status.models.first().and_then(|m| m.context_window),
        Some(872_000)
    );
    app.shutdown().await?;
    check_window(&paths, false)
}

#[tokio::test]
async fn pending_choice_rejects_a_catalog_replaced_after_preview() -> TestResult {
    let dir = tempdir()?;
    let paths = released_window(dir.path(), AI_COVE_UPSTREAM)?;
    let input = fs::read_to_string(&paths.config_path)?.replace("600000", "400000");
    fs::write(&paths.config_path, input)?;
    let app = AppRuntime::new(paths.clone());
    app.initialize().await;
    let before = fs::read(&paths.config_path)?;
    fs::write(catalog::fixed_catalog_path(dir.path()), "{invalid")?;
    assert!(app.choose_context_window(400_000, true).await.is_err());
    assert_eq!(fs::read(&paths.config_path)?, before);
    app.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn direct_releases_catalog_even_when_provider_was_edited() -> TestResult {
    let dir = tempdir()?;
    let paths = released_window(dir.path(), AI_COVE_UPSTREAM)?;
    let app = AppRuntime::new(paths.clone());
    app.initialize().await;
    check_window(&paths, true)?;
    let current = fs::read_to_string(&paths.config_path)?;
    let local = app.status().await.endpoint;
    assert!(current.contains(&local));
    fs::write(
        &paths.config_path,
        current.replace(&local, "https://outside.example/v1"),
    )?;
    assert!(app.set_agent_mode(Agent::Codex, false).await.is_err());
    check_window(&paths, false)?;
    assert!(fs::read_to_string(&paths.config_path)?.contains("https://outside.example/v1"));
    app.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn top_level_loopback_and_hidden_existing_binding_resume_context() -> TestResult {
    let dir = tempdir()?;
    let port = std::net::TcpListener::bind("127.0.0.1:0")?
        .local_addr()?
        .port();
    let local = format!("http://127.0.0.1:{port}/v1");
    let paths = released_window(dir.path(), &local)?;
    let config = fs::read_to_string(&paths.config_path)?;
    fs::write(
        &paths.config_path,
        format!("openai_base_url='{local}'\n{config}"),
    )?;
    for boot in 0..2 {
        let app = AppRuntime::with_listen_port(paths.clone(), port);
        if boot == 0 {
            lock_mutex(&app.routing).set_key(Some(Agent::Codex), Some("sk-fixture"))?;
        }
        app.initialize().await;
        assert_eq!(app.status().await.config_state, "managed");
        check_window(&paths, true)?;
        lock_mutex(&app.routing).save_visible_agents(&crate::cc_switch::apps::VisibleApps {
            codex: false,
            ..Default::default()
        })?;
        app.shutdown().await?;
        check_window(&paths, false)?;
    }
    Ok(())
}

#[tokio::test]
async fn pending_context_refreshes_after_another_edit_and_allows_reselection() -> TestResult {
    let dir = tempdir()?;
    let paths = released_window(dir.path(), AI_COVE_UPSTREAM)?;
    let change = |from: &str, to: &str| -> TestResult {
        fs::write(
            &paths.config_path,
            fs::read_to_string(&paths.config_path)?.replace(from, to),
        )?;
        Ok(())
    };
    change("600000", "400000")?;
    let app = AppRuntime::new(paths.clone());
    app.initialize().await;
    change("400000", "300000")?;
    assert!(app.choose_context_window(400_000, true).await.is_err());
    assert_eq!(
        app.status().await.catalog.context.global_window,
        Some(300_000)
    );
    app.choose_context_window(300_000, false).await?;
    app.choose_context_window(300_000, true).await?;
    check_window(&paths, true)?;
    app.shutdown().await?;
    assert!(fs::read_to_string(&paths.config_path)?.contains("300000"));
    Ok(())
}

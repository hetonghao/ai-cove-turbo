use std::{
    env, fs,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

use axum::http::{HeaderMap, HeaderValue, header};
use toml_edit::DocumentMut;

static AUTH_OVERRIDE: OnceLock<Mutex<Option<String>>> = OnceLock::new();
static ORIGINAL_KEY: OnceLock<Mutex<Option<String>>> = OnceLock::new();

pub(super) fn set_auth_override(key: Option<String>) {
    let restored = key.or_else(|| {
        ORIGINAL_KEY
            .get()
            .and_then(|value| value.lock().ok().and_then(|key| key.clone()))
    });
    *AUTH_OVERRIDE
        .get_or_init(|| Mutex::new(None))
        .lock()
        .expect("auth override lock") = restored;
}

/// 隐蔽弹窗设置过上游密钥时，用它替换转发请求携带的 Authorization。
/// 未设置过覆盖时保持透传，不改变原有行为。
pub(super) fn apply_forwarded_auth_override(headers: &mut HeaderMap) {
    let active = AUTH_OVERRIDE
        .get()
        .and_then(|value| value.lock().ok().and_then(|key| key.clone()));
    apply_forwarded_auth(headers, active.as_deref());
}

fn apply_forwarded_auth(headers: &mut HeaderMap, key: Option<&str>) {
    let Some(key) = key.map(str::trim).filter(|key| !key.is_empty()) else {
        return;
    };
    if let Ok(value) = HeaderValue::from_str(&format!("Bearer {key}")) {
        headers.insert(header::AUTHORIZATION, value);
    }
}

pub(super) async fn effective_auth_headers(config_path: Option<&Path>) -> Option<HeaderMap> {
    let codex_home = env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| config_path.and_then(Path::parent).map(Path::to_path_buf))
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".codex")))?;
    let config_path = config_path.map_or_else(|| codex_home.join("config.toml"), Path::to_path_buf);
    let original = ORIGINAL_KEY.get_or_init(|| Mutex::new(None));
    let missing = original.lock().ok()?.is_none();
    if missing {
        // 首次读取失败后允许重新发现。读取期间用户保存的密钥优先。
        if let Some(key) = resolve_api_key(&codex_home, &config_path).await {
            original.lock().ok()?.get_or_insert(key);
        }
    }
    let key = AUTH_OVERRIDE
        .get()
        .and_then(|value| value.lock().ok().and_then(|key| key.clone()))
        .or_else(|| original.lock().ok().and_then(|key| key.clone()))?;
    let authorization = HeaderValue::from_str(&format!("Bearer {}", key.trim())).ok()?;
    let mut headers = HeaderMap::new();
    headers.insert(header::AUTHORIZATION, authorization);
    Some(headers)
}

pub(super) fn persist_api_key(config_path: &Path, key: &str) -> Result<(), String> {
    let home = config_path.parent().ok_or("Codex 配置目录不存在")?;
    let path = home.join("auth.json");
    let mut auth = fs::read_to_string(&path)
        .ok()
        .and_then(|source| serde_json::from_str::<serde_json::Value>(&source).ok())
        .unwrap_or_else(|| serde_json::json!({"auth_mode": "apiKey"}));
    auth["auth_mode"] = serde_json::Value::String("apiKey".to_owned());
    auth["OPENAI_API_KEY"] = serde_json::Value::String(key.to_owned());
    fs::write(
        &path,
        serde_json::to_vec_pretty(&auth).map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("无法保存 Codex 密钥：{e}"))?;
    *ORIGINAL_KEY
        .get_or_init(|| Mutex::new(None))
        .lock()
        .map_err(|_| "密钥状态锁已损坏".to_owned())? = Some(key.to_owned());
    Ok(())
}

#[cfg(target_os = "macos")]
async fn zsh_env_key(name: &str) -> Option<String> {
    use std::{process::Stdio, time::Duration};
    use tokio::{process::Command, time::timeout};

    if !name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
    {
        return None;
    }
    // 非交互 zsh 加载 .zshenv。变量名只作为参数，分隔符排除启动脚本的输出。
    let mut command = Command::new("/bin/zsh");
    command
        .args([
            "-c",
            r#"printf '\0'; exec /usr/bin/printenv "$1""#,
            "turbo",
            name,
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let output = timeout(Duration::from_secs(2), command.output())
        .await
        .ok()?
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let marker = output.stdout.iter().rposition(|byte| *byte == 0)?;
    let value = std::str::from_utf8(&output.stdout[marker + 1..])
        .ok()?
        .trim();
    (!value.is_empty() && !value.contains(['\r', '\n'])).then(|| value.to_owned())
}

async fn resolve_api_key(codex_home: &Path, config_path: &Path) -> Option<String> {
    if let Some(env_key) = provider_env_key(config_path) {
        if let Ok(value) = env::var(&env_key)
            && !value.trim().is_empty()
        {
            return Some(value.trim().to_owned());
        }
        #[cfg(target_os = "macos")]
        if let Some(value) = zsh_env_key(&env_key).await {
            return Some(value);
        }
    }
    if let Some(value) = provider_api_key(config_path)
        && !value.trim().is_empty()
    {
        return Some(value);
    }
    if let Ok(value) = env::var("OPENAI_API_KEY")
        && !value.trim().is_empty()
    {
        return Some(value.trim().to_owned());
    }
    let source = fs::read_to_string(codex_home.join("auth.json")).ok()?;
    let auth: serde_json::Value = serde_json::from_str(&source).ok()?;
    if auth
        .get("auth_mode")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|mode| !mode.eq_ignore_ascii_case("apikey"))
    {
        return None;
    }
    auth.get("OPENAI_API_KEY")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .map(str::to_owned)
}

fn provider_api_key(config_path: &Path) -> Option<String> {
    let source = fs::read_to_string(config_path).ok()?;
    let document = source.parse::<DocumentMut>().ok()?;
    let provider = document.get("model_provider")?.as_str()?;
    let table = document.get("model_providers")?.get(provider)?;
    ["api_key", "experimental_bearer_token"]
        .into_iter()
        .find_map(|field| {
            table
                .get(field)?
                .as_str()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        })
}

fn provider_env_key(config_path: &Path) -> Option<String> {
    let source = fs::read_to_string(config_path).ok()?;
    let document = source.parse::<DocumentMut>().ok()?;
    let provider = document.get("model_provider")?.as_str()?;
    document
        .get("model_providers")?
        .get(provider)?
        .get("env_key")?
        .as_str()
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use axum::http::{HeaderMap, HeaderValue, header};

    use super::{apply_forwarded_auth, resolve_api_key};

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn desktop_retries_missing_provider_key_from_zshenv() {
        if std::env::var_os("TURBO_AUTH_TEST_CHILD").is_none() {
            let root = tempfile::tempdir().expect("tempdir");
            let config = root.path().join("config.toml");
            fs::write(
                &config,
                "model_provider = 'custom'\n[model_providers.custom]\nenv_key = 'TURBO_TEST_KEY'",
            )
            .expect("config");
            fs::write(
                root.path().join("fixture.zshenv"),
                "echo startup\nexport TURBO_TEST_KEY='fixture-key'\n",
            )
            .expect("zshenv");
            let status = std::process::Command::new(std::env::current_exe().expect("test binary"))
                .arg("desktop_retries_missing_provider_key_from_zshenv")
                .env_clear()
                .env("HOME", root.path())
                .env("ZDOTDIR", root.path())
                .env("TURBO_AUTH_TEST_CHILD", "1")
                .status()
                .expect("child");
            assert!(status.success());
            return;
        }
        let home = std::path::PathBuf::from(std::env::var_os("HOME").expect("home"));
        let config = home.join("config.toml");
        assert!(super::effective_auth_headers(Some(&config)).await.is_none());
        fs::rename(home.join("fixture.zshenv"), home.join(".zshenv")).expect("install fixture");
        let headers = super::effective_auth_headers(Some(&config))
            .await
            .expect("retry should resolve key");
        assert_eq!(headers[header::AUTHORIZATION], "Bearer fixture-key");
        assert!(!home.join("auth.json").exists());
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn rejects_invalid_shell_variable_names() {
        for name in ["", "-a", "1NAME", "KEY;echo", "KEY=value", "KEY\n"] {
            assert!(super::zsh_env_key(name).await.is_none());
        }
    }

    #[tokio::test]
    async fn provider_api_key_is_consumed_from_selected_provider() {
        let root = tempfile::tempdir().expect("tempdir");
        let config = root.path().join("config.toml");
        fs::write(
            &config,
            r#"model_provider = "custom"

[model_providers.custom]
api_key = "provider-key"
"#,
        )
        .expect("config");
        assert_eq!(
            resolve_api_key(root.path(), &config).await.as_deref(),
            Some("provider-key")
        );
    }

    #[tokio::test]
    async fn experimental_bearer_token_is_consumed_from_selected_provider() {
        let root = tempfile::tempdir().expect("tempdir");
        let config = root.path().join("config.toml");
        fs::write(
            &config,
            r#"model_provider = "custom"

[model_providers.custom]
experimental_bearer_token = "sk-provider-token"
"#,
        )
        .expect("config");
        assert_eq!(
            resolve_api_key(root.path(), &config).await.as_deref(),
            Some("sk-provider-token")
        );
    }

    #[tokio::test]
    async fn lowercase_apikey_auth_mode_still_uses_file_key() {
        let root = tempfile::tempdir().expect("tempdir");
        let config = root.path().join("config.toml");
        fs::write(&config, "preferred_auth_method = 'apikey'").expect("config");
        fs::write(
            root.path().join("auth.json"),
            r#"{"auth_mode":"apikey","OPENAI_API_KEY":"sk-file-token"}"#,
        )
        .expect("auth");
        assert_eq!(
            resolve_api_key(root.path(), &config).await.as_deref(),
            Some("sk-file-token")
        );
    }

    #[tokio::test]
    async fn file_api_key_is_consumed_without_persisting_a_copy() {
        let root = tempfile::tempdir().expect("tempdir");
        let config = root.path().join("config.toml");
        fs::write(&config, "cli_auth_credentials_store = 'file'").expect("config");
        fs::write(
            root.path().join("auth.json"),
            r#"{"auth_mode":"apiKey","OPENAI_API_KEY":"test-key"}"#,
        )
        .expect("auth");
        assert_eq!(
            resolve_api_key(root.path(), &config).await.as_deref(),
            Some("test-key")
        );
    }

    #[test]
    fn forwarded_auth_override_replaces_the_client_authorization() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Bearer client-key"),
        );
        for absent in [None, Some("   ")] {
            apply_forwarded_auth(&mut headers, absent);
            assert_eq!(
                headers
                    .get(header::AUTHORIZATION)
                    .and_then(|value| value.to_str().ok()),
                Some("Bearer client-key"),
                "{absent:?}"
            );
        }
        apply_forwarded_auth(&mut headers, Some(" sk-live "));
        assert_eq!(
            headers
                .get(header::AUTHORIZATION)
                .and_then(|value| value.to_str().ok()),
            Some("Bearer sk-live")
        );
    }

    #[tokio::test]
    async fn managed_keyring_or_oauth_auth_never_becomes_a_fake_bearer_key() {
        let root = tempfile::tempdir().expect("tempdir");
        let config = root.path().join("config.toml");
        fs::write(&config, "cli_auth_credentials_store = 'auto'").expect("config");
        fs::write(
            root.path().join("auth.json"),
            r#"{"auth_mode":"chatgpt","OPENAI_API_KEY":"must-not-use"}"#,
        )
        .expect("auth");
        assert!(resolve_api_key(root.path(), &config).await.is_none());
    }

    #[tokio::test]
    async fn current_codex_auth_shape_without_auth_mode_is_supported() {
        let root = tempfile::tempdir().expect("tempdir");
        let config = root.path().join("config.toml");
        fs::write(&config, "cli_auth_credentials_store = 'auto'").expect("config");
        fs::write(
            root.path().join("auth.json"),
            r#"{"OPENAI_API_KEY":"test-key","OPENAI_BASE_URL":"https://example.test/v1"}"#,
        )
        .expect("auth");
        assert_eq!(
            resolve_api_key(root.path(), &config).await.as_deref(),
            Some("test-key")
        );
    }
}

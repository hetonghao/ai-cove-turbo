use std::{
    env, fs,
    path::{Path, PathBuf},
};

use axum::http::{HeaderMap, HeaderValue, header};
use toml_edit::DocumentMut;

pub(super) async fn effective_auth_headers(config_path: Option<&Path>) -> Option<HeaderMap> {
    let codex_home = env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| config_path.and_then(Path::parent).map(Path::to_path_buf))
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".codex")))?;
    let config_path = config_path.map_or_else(|| codex_home.join("config.toml"), Path::to_path_buf);
    let key = resolve_api_key(&codex_home, &config_path).await?;
    if crate::routing::is_proxy_token(&key) {
        return None;
    }
    let authorization = HeaderValue::from_str(&format!("Bearer {}", key.trim())).ok()?;
    let mut headers = HeaderMap::new();
    headers.insert(header::AUTHORIZATION, authorization);
    Some(headers)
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

    use super::resolve_api_key;
    use axum::http::header;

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

    #[tokio::test]
    async fn proxy_tokens_cannot_be_used_for_discovery() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let config = dir.path().join("config.toml");
        for token in ["turbo_local_example", "PROXY_MANAGED"] {
            fs::write(
                &config,
                format!(
                    "model_provider = 'custom'\n[model_providers.custom]\nexperimental_bearer_token = '{token}'"
                ),
            )?;
            assert!(super::effective_auth_headers(Some(&config)).await.is_none());
        }
        Ok(())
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

use super::*;
use serde_json::json;

#[test]
fn pi_and_opencode_google_clients_append_the_model_to_the_versioned_base() {
    for pi in [true, false] {
        assert_eq!(
            api_base("https://relay.example/gateway", ApiFormat::GeminiNative, pi),
            "https://relay.example/gateway/v1beta"
        );
    }
}
fn sample(agent: Agent) -> Result<Selection> {
    let mut models = vec![];
    for (slug, format) in [
        ("writer", ApiFormat::OpenAiResponses),
        ("reviewer", ApiFormat::OpenAiChat),
    ] {
        let mut model = Candidate::from_entry("ai-cove", slug, &Value::Null, "manual");
        model.api_format = Some(format);
        models.push(model);
    }
    Ok(Selection {
        native: false,
        custom_order: false,
        catalog_options: vec![],
        websockets: false,
        agent,
        upstream_id: "ai-cove".into(),
        models,
        default_id: None,
        roles: BTreeMap::new(),
        project: None,
        dialect: Dialect::Auto,
    })
}
#[test]
fn gemini_listing_keeps_order_except_when_the_gateway_uses_the_first_model() -> Result<()> {
    let mut selection = sample(Agent::Pi)?;
    for model in &mut selection.models {
        model.api_format = Some(ApiFormat::GeminiNative);
    }
    selection.default_id = selection.models.last().map(|m| m.candidate_id.clone());
    let first = |s: &Selection| {
        s.genai_model_list()
            .first()
            .and_then(|row| row.get("name").cloned())
    };
    assert_eq!(first(&selection), Some(json!("models/writer")));
    selection.agent = Agent::Agy;
    assert_eq!(first(&selection), Some(json!("models/reviewer")));
    Ok(())
}

#[test]
fn pi_merges_models_without_changing_defaults() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let home = tmp.path();
    let sel = sample(Agent::Pi)?;
    let files = sel.files(home)?;
    let (path, _) = files.first().ok_or("missing Pi models")?;
    std::fs::create_dir_all(path.parent().ok_or("missing parent")?).map_err(|e| e.to_string())?;
    std::fs::write(
        path,
        "{ // keep\n \"providers\":{\"custom\":{\"extension\":true}}}",
    )
    .map_err(|e| e.to_string())?;
    let mut docs = sel.documents(home, false)?;
    sel.project_into(&mut docs, "http://127.0.0.1:1234/t/binding", "local-test")?;
    let doc = docs.first().ok_or("missing")?;
    let provider = sel.provider_id();
    let native = &doc.value["providers"][&provider];
    assert_eq!(native["models"][0]["api"], "openai-responses");
    assert_eq!(native["models"][1]["api"], "openai-completions");
    assert_eq!(doc.value["providers"]["custom"]["extension"], true);
    assert!(
        String::from_utf8(doc.render()?)
            .map_err(|e| e.to_string())?
            .contains("// keep")
    );
    assert!(docs.get(1).is_none_or(|doc| doc.changes().is_empty()));
    Ok(())
}

#[test]
fn opencode_projects_mixed_apis_and_roles() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut s = sample(Agent::Opencode)?;
    s.roles.insert(
        "plan".into(),
        s.models.first().ok_or("missing")?.candidate_id.clone(),
    );
    s.roles.insert(
        "build".into(),
        s.models.last().ok_or("missing")?.candidate_id.clone(),
    );
    let key = s.provider_id();
    for dialect in [Dialect::V2, Dialect::V1] {
        s.dialect = dialect;
        let mut docs = s.documents(tmp.path(), false)?;
        s.project_into(&mut docs, "http://127.0.0.1:1234/t/binding", "local-test")?;
        let cfg = &docs.first().ok_or("missing")?.value;
        if dialect == Dialect::V2 {
            let models = &cfg["providers"][&key]["models"];
            assert_eq!(
                models["writer"]["package"],
                "@opencode/ai/providers/openai-compatible/responses"
            );
            assert_eq!(
                models["reviewer"]["package"],
                "@opencode/ai/providers/openai-compatible"
            );
            assert_eq!(cfg["agents"]["plan"]["model"], format!("{key}/writer"));
        } else {
            assert_eq!(
                cfg["provider"][format!("{key}-responses")]["npm"],
                "@ai-sdk/openai"
            );
            assert_eq!(
                cfg["agent"]["build"]["model"],
                format!("{key}-chat/reviewer")
            );
        }
        assert!(cfg.get("model").is_none());
    }
    Ok(())
}

#[test]
fn claude_assignment_preserves_hooks_and_other_aliases() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut s = sample(Agent::Claude)?;
    s.models = vec![Candidate::from_entry(
        "ai-cove",
        "claude-test",
        &json!({"supported_endpoint_types":["anthropic"]}),
        "manual",
    )];
    s.default_id = Some(s.models[0].candidate_id.clone());
    s.roles
        .insert("sonnet".into(), s.models[0].candidate_id.clone());
    let mut docs = s.documents(tmp.path(), false)?;
    docs[0].value = json!({"hooks":{"UserPromptSubmit":[1]},"env":{"ANTHROPIC_DEFAULT_HAIKU_MODEL":"keep","AWS_REGION":"local"}});
    s.project_into(&mut docs, "http://localhost:9/t/one", "local-token")?;
    assert_eq!(docs[0].value["hooks"]["UserPromptSubmit"], json!([1]));
    assert_eq!(
        docs[0].value["env"]["ANTHROPIC_DEFAULT_SONNET_MODEL"],
        "claude-test"
    );
    assert_eq!(
        docs[0].value["env"]["ANTHROPIC_DEFAULT_HAIKU_MODEL"],
        "keep"
    );
    assert_eq!(docs[0].value["env"]["AWS_REGION"], "local");
    Ok(())
}

#[test]
fn gemini_settings_and_env_apply_as_one() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut s = sample(Agent::Gemini)?;
    s.models = vec![Candidate::from_entry(
        "ai-cove",
        "gemini-test",
        &json!({"supported_endpoint_types":["gemini"]}),
        "manual",
    )];
    s.default_id = Some(s.models[0].candidate_id.clone());
    let home = tmp.path().join(".gemini");
    std::fs::create_dir_all(&home).map_err(|e| e.to_string())?;
    std::fs::write(home.join(".env"), b"# keep\r\nGOOGLE_PROJECT=old\r\n")
        .map_err(|e| e.to_string())?;
    let mut docs = s.documents(tmp.path(), false)?;
    s.project_into(&mut docs, "http://127.0.0.1:9/t/binding", "temporary")?;
    let content = String::from_utf8(docs[0].render()?).map_err(|e| e.to_string())?;
    assert!(content.contains("# keep\r\nGOOGLE_PROJECT=old\r\n"));
    assert!(content.contains("GOOGLE_GEMINI_BASE_URL=http://127.0.0.1:9/t/binding\r\n"));
    assert_eq!(
        docs[1].value["security"]["auth"]["selectedType"],
        "gemini-api-key"
    );
    assert_eq!(docs[1].value["model"]["name"], "gemini-test");
    Ok(())
}

#[test]
fn codex_projection_roundtrips_user_owned_fields() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut s = sample(Agent::Codex)?;
    assert!(s.validate().is_err());
    s.models.truncate(1);
    s.default_id = Some(s.models[0].candidate_id.clone());
    let home = tmp.path().join(".codex");
    std::fs::create_dir_all(&home).map_err(|e| e.to_string())?;
    std::fs::write(
        home.join("config.toml"),
        "# keep\nmodel_provider = 'old'\n[mcp_servers.demo]\ncommand = 'tool'\n",
    )
    .map_err(|e| e.to_string())?;
    let mut docs = s.documents(tmp.path(), false)?;
    s.project_into(&mut docs, "http://127.0.0.1:9/t/binding", "test-token")?;
    let cfg = String::from_utf8(docs[0].render()?).map_err(|e| e.to_string())?;
    assert!(
        cfg.contains("# keep")
            && cfg.contains("mcp_servers.demo")
            && cfg.contains("wire_api = \"responses\"")
    );
    assert_eq!(docs[1].value["models"][0]["slug"], "writer");
    Ok(())
}

#[test]
fn agent_preview_blocks_ambiguous_scope_or_unsupported_format() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut s = sample(Agent::Opencode)?;
    let mut docs = s.documents(tmp.path(), false)?;
    assert!(
        s.project_into(&mut docs, "http://localhost:9/t/b", "token")
            .is_err(),
        "empty OpenCode config has no identified dialect"
    );
    for agent in [Agent::Pi, Agent::Opencode, Agent::Gemini] {
        s.agent = agent;
        s.models = vec![Candidate::from_entry(
            "ai-cove",
            "group/model",
            &json!({"supported_endpoint_types":["gemini"]}),
            "manual",
        )];
        assert!(
            s.validate().is_err(),
            "invalid Gemini path must be blocked before writing {agent:?}"
        );
    }
    Ok(())
}
#[test]
fn claude_rejects_unsupported_model_and_managed_conflict() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut s = sample(Agent::Claude)?;
    assert!(s.validate().is_err());
    s.models = vec![Candidate::from_entry(
        "ai-cove",
        "claude-test",
        &json!({"supported_endpoint_types":["anthropic"]}),
        "manual",
    )];
    s.roles
        .insert("subagent".into(), s.models[0].candidate_id.clone());
    for current in [
        json!({"model":"other"}),
        json!({"env":{"ANTHROPIC_MODEL":"another"}}),
        json!({"model":"sonnet","env":{"ANTHROPIC_DEFAULT_SONNET_MODEL":"alternate"}}),
        json!({}),
    ] {
        let mut docs = s.documents(tmp.path(), false)?;
        docs[0].value = current.clone();
        assert!(
            s.project_into(&mut docs, "http://localhost:9/t/b", "token")
                .is_err()
        );
        assert_eq!(docs[0].value, current);
    }
    Ok(())
}
#[test]
fn codex_projection_refuses_profile_conflict_or_chat() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut s = sample(Agent::Codex)?;
    assert!(s.validate().is_err());
    s.models.truncate(1);
    let mut docs = s.documents(tmp.path(), false)?;
    docs[0].value = json!({"profile":"prod","profiles":{"prod":{"model_provider":"custom"}}});
    assert!(
        s.project_into(&mut docs, "http://localhost:9/t/b", "token")
            .is_err()
    );
    Ok(())
}
#[test]
fn pi_rejects_stale_revision_and_duplicate_models() -> Result<()> {
    let mut selection = sample(Agent::Pi)?;
    selection.models.push(selection.models[0].clone());
    assert!(selection.validate().is_err());
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let file = dir.path().join("models.json");
    std::fs::write(&file, "{}").map_err(|e| e.to_string())?;
    let old = Document::load(&file, Kind::Jsonc)?.revision();
    std::fs::write(&file, "{\"new\":{}}").map_err(|e| e.to_string())?;
    assert_ne!(Document::load(&file, Kind::Jsonc)?.revision(), old);
    Ok(())
}

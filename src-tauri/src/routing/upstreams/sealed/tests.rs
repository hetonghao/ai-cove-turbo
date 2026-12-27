use super::*;
use crate::routing::{
    Agent, Manager, PRESET,
    upstreams::{Upstreams, random_id},
};
use std::sync::Arc;

type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

#[test]
fn legacy_migration_preserves_denied_items_and_resumes_without_reprompting() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("vault-v1.json");
    let vault = Vault::new(tmp.path());
    let first = digest(b"global");
    let backup = format!("previous-{}", random_id()?);
    let ids = BTreeSet::from([first.clone(), backup.clone()]);
    vault.raw_set(&first, "global-fixture")?;
    vault.raw_set(&backup, "backup-fixture")?;
    vault
        .requires_permission
        .lock()
        .map_err(|_| "mock")?
        .insert(backup.clone());
    assert!(vault.prepare(&ids, false).is_err());
    assert_eq!(vault.issue(), Some("migration"));
    assert_eq!(vault.prompts.load(Ordering::Relaxed), 0);
    assert_eq!(vault.get(&first)?, "global-fixture");
    assert!(vault.raw_read(&first, KeyAccess::Silent)?.is_none());
    vault.reject.store(true, Ordering::Relaxed);
    assert!(vault.prepare(&ids, true).is_err());
    assert!(
        vault
            .entries
            .lock()
            .map_err(|_| "mock")?
            .contains_key(&backup)
    );
    assert_eq!(vault.prompts.load(Ordering::Relaxed), 1);
    vault.reject.store(false, Ordering::Relaxed);
    vault.prepare(&ids, true)?;
    assert_eq!(vault.get(&backup)?, "backup-fixture");
    assert_eq!(vault.entries.lock().map_err(|_| "mock")?.len(), 1);
    let disk = std::fs::read_to_string(&path)?;
    assert!(!disk.contains("global-fixture") && !disk.contains("backup-fixture"));
    assert_eq!(vault.issue(), None);
    let next = Vault::new(tmp.path());
    next.prepare(&ids, false)?;
    assert_eq!(next.get(&first)?, "global-fixture");
    assert_eq!(next.get(&backup)?, "backup-fixture");
    next.remove(&first)?;
    next.set(&first, "rotated")?;
    next.remove(&backup)?;
    assert_eq!(next.system_reads.load(Ordering::Relaxed), 1);
    assert_eq!(next.get(&first)?, "rotated");
    assert!(next.get(&backup).is_err());
    Ok(())
}

#[test]
fn cancelled_startup_is_silent_until_the_user_retries_and_lock_discards_session() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let vault = Vault::new(tmp.path());
    vault.set("agent", "mock-agent-key")?;
    vault.set("backup", "mock-original")?;
    let next = Vault::new(tmp.path());
    let file: File = read_json(&tmp.path().join("vault-v1.json"))?.ok_or("missing file")?;
    next.requires_permission
        .lock()
        .map_err(|_| "mock")?
        .insert(file.account);
    next.reject.store(true, Ordering::Relaxed);
    let ids = BTreeSet::new();
    assert!(next.prepare(&ids, false).is_err());
    for _ in 0..4 {
        assert!(next.get("agent").is_err());
        assert!(next.prepare(&ids, false).is_err());
    }
    assert_eq!(next.prompts.load(Ordering::Relaxed), 1);
    assert_eq!(next.issue(), Some("locked"));
    next.reject.store(false, Ordering::Relaxed);
    next.prepare(&ids, true)?;
    for _ in 0..8 {
        assert_eq!(next.get("agent")?, "mock-agent-key");
        assert_eq!(next.get("backup")?, "mock-original");
    }
    assert_eq!(next.prompts.load(Ordering::Relaxed), 2);
    next.locked.store(true, Ordering::Release);
    assert!(next.get("agent").is_err());
    next.locked.store(false, Ordering::Release);
    assert!(next.get("backup").is_err());
    assert_eq!(next.prompts.load(Ordering::Relaxed), 2);
    next.prepare(&ids, true)?;
    assert_eq!(next.get("backup")?, "mock-original");
    Ok(())
}

#[test]
fn concurrent_clients_share_one_unlock_and_serialize_backup_writes() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let vault = Arc::new(Vault::new(tmp.path()));
    vault.set("key", "fixture")?;
    vault.clear_session();
    let before = vault.system_reads.load(Ordering::Relaxed);
    let workers = (0..12)
        .map(|i| {
            let vault = Arc::clone(&vault);
            std::thread::spawn(move || -> Result<()> {
                assert_eq!(vault.get("key")?, "fixture");
                vault.set(&format!("backup-{i}"), &format!("value-{i}"))
            })
        })
        .collect::<Vec<_>>();
    for worker in workers {
        worker.join().map_err(|_| "worker")??;
    }
    for i in 0..12 {
        assert_eq!(vault.get(&format!("backup-{i}"))?, format!("value-{i}"));
    }
    assert_eq!(vault.system_reads.load(Ordering::Relaxed) - before, 1);
    Ok(())
}

#[test]
fn swapped_records_replaced_master_and_corrupt_files_fail_closed() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("vault-v1.json");
    let vault = Vault::new(tmp.path());
    vault.set("codex", "sk-agent-one")?;
    vault.set("pi", "sk-agent-two")?;
    let mut file: File = read_json(&path)?.ok_or("file")?;
    let one = file.items.remove("codex").ok_or("first")?;
    file.items.insert("pi".into(), one);
    save_json(&path, &file)?;
    assert!(vault.get("pi").is_err());
    assert_eq!(vault.issue(), Some("invalid"));
    let bytes = std::fs::read(&path)?;
    vault.raw_set(&file.account, &random_id()?)?;
    assert!(vault.set("other", "another").is_err());
    assert_eq!(std::fs::read(&path)?, bytes);
    std::fs::write(&path, b"{corrupt")?;
    assert!(vault.set("x", "data").is_err());
    assert_eq!(std::fs::read(&path)?, b"{corrupt");
    Ok(())
}

#[tokio::test]
async fn upgrade_imports_referenced_credentials_and_recovers_an_interrupted_client() -> TestResult {
    let dir = tempfile::tempdir()?;
    let home = dir.path();
    let data = home.join("data");
    let root = data.join("routing");
    let path = root.join("upstreams.json");
    let client = home.join(".pi/agent/models.json");
    let original = serde_json::json!({"providers":{"one":{"baseUrl":"https://api.ai-cove.com/v1","apiKey":"sk-previous-pi","models":[{"id":"writer"}]}}});
    save_json(&client, &original)?;
    let mut app = Manager::new(home.to_owned(), &data);
    app.listen("http://127.0.0.1:34910/v1");
    app.set_key(Some(Agent::Pi), Some("sk-current-pi"))?;
    app.auto_connect(false, false);
    let sources = Upstreams::open(&path)?;
    let id = sources
        .effective(PRESET, Some(Agent::Pi))?
        .credential_id()?;
    let file_path = root.join("vault-v1.json");
    let file: File = read_json(&file_path)?.ok_or("file")?;
    assert!(file.items.contains_key(&id));
    assert!(file.items.keys().any(|id| id.starts_with("previous-")));
    // Model a previous release, which left each referenced secret in a separate item.
    let old = Vault::new(&root);
    for account in file.items.keys() {
        old.raw_set(account, &old.get(account)?)?;
    }
    old.raw_remove(&file.account)?;
    std::fs::remove_file(&file_path)?;
    drop(app);
    let mut next = Manager::new(home.to_owned(), &data);
    next.prepare_credentials(false)?;
    next.listen("http://127.0.0.1:34910/v1");
    next.recover();
    assert_eq!(read_json::<serde_json::Value>(&client)?, Some(original));
    let headers = next.registry.local_headers(Some(Agent::Pi)).await?;
    assert_eq!(
        headers.get("authorization").ok_or("auth")?,
        "Bearer sk-current-pi"
    );
    assert_eq!(old.entries.lock().map_err(|_| "mock")?.len(), 1);
    Ok(())
}

#[test]
fn migration_limits_each_click_to_one_protected_item() -> TestResult {
    let dir = tempfile::tempdir()?;
    let vault = Vault::new(dir.path());
    let mut ids = BTreeSet::new();
    for n in 0..18 {
        let id = if n < 4 {
            digest(format!("agent-{n}").as_bytes())
        } else {
            format!("previous-{}", random_id()?)
        };
        vault.raw_set(&id, "legacy-fixture")?;
        ids.insert(id);
    }
    *vault.requires_permission.lock().map_err(|_| "mock")? = ids.clone();
    assert!(vault.prepare(&ids, false).is_err());
    assert_eq!(vault.prompts.load(Ordering::Relaxed), 0);
    assert_eq!(vault.migration_pending(), ids.len());
    for step in 1..=ids.len() {
        vault.prepare(&ids, true)?;
        assert_eq!(vault.prompts.load(Ordering::Relaxed), step);
        assert_eq!(vault.migration_pending(), ids.len() - step);
        assert_eq!(vault.issue().is_none(), step == ids.len());
    }
    for id in &ids {
        assert_eq!(vault.get(id)?, "legacy-fixture");
    }
    assert_eq!(vault.issue(), None);
    Ok(())
}

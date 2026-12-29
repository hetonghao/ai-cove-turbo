use super::*;
use crate::routing::{
    Agent, Manager, PRESET,
    upstreams::{Upstreams, random_id},
};
use std::{fs, sync::Arc};

type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

#[test]
fn local_master_survives_restart_without_a_single_keychain_call() -> TestResult {
    let dir = tempfile::tempdir()?;
    let vault = Vault::new(dir.path());
    let id = digest(b"codex");
    let ids = BTreeSet::from([id.clone()]);
    vault.keychain_locked.store(true, Ordering::Relaxed);
    // No previously saved credentials are referenced on a fresh installation.
    vault.prepare(&BTreeSet::new(), false)?;
    vault.set(&id, "sk-local-fixture")?;
    vault.set("backup", "private-backup-fixture")?;
    assert!(vault.entries.lock().map_err(|_| "mock")?.is_empty());
    assert_eq!(vault.system_reads.load(Ordering::Relaxed), 0);
    let key = dir.path().join("private/master.key");
    assert_eq!(fs::metadata(&key)?.len(), 32);
    let encrypted = fs::read_to_string(dir.path().join("vault-v1.json"))?;
    assert!(
        !encrypted.contains("sk-local-fixture") && !encrypted.contains("private-backup-fixture")
    );
    assert!(!encrypted.contains(&URL_SAFE_NO_PAD.encode(fs::read(&key)?)));
    let next = Vault::new(dir.path());
    next.keychain_locked.store(true, Ordering::Relaxed);
    next.prepare(&ids, false)?;
    next.prepare(&ids, true)?;
    assert_eq!(next.get(&id)?, "sk-local-fixture");
    assert_eq!(next.get("backup")?, "private-backup-fixture");
    next.remove("backup")?;
    assert_eq!(next.system_reads.load(Ordering::Relaxed), 0);
    assert_eq!(next.prompts.load(Ordering::Relaxed), 0);
    Ok(())
}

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
    assert!(vault.set("unrelated", "blocked").is_err());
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
    assert!(vault.entries.lock().map_err(|_| "mock")?.is_empty());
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
    assert_eq!(next.system_reads.load(Ordering::Relaxed), 0);
    assert_eq!(next.get(&first)?, "rotated");
    assert!(next.get(&backup).is_err());
    Ok(())
}

fn old_vault(root: &std::path::Path, vault: &Vault) -> Result<(File, Master)> {
    let master = Master {
        bytes: Zeroizing::new([17; 32]),
    };
    let file = File {
        version: 1,
        account: master.account(),
        items: BTreeMap::from([
            (
                digest(b"agent"),
                master.seal(&digest(b"agent"), "sk-agent-fixture")?,
            ),
            ("backup".into(), master.seal("backup", "backup-fixture")?),
        ]),
    };
    vault.raw_set(
        &file.account,
        &URL_SAFE_NO_PAD.encode(master.bytes.as_ref()),
    )?;
    save_json(&root.join("vault-v1.json"), &file)?;
    Ok((file, master))
}

#[test]
fn protected_master_only_prompts_on_explicit_migration_and_can_resume_after_cancel() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let vault = Vault::new(tmp.path());
    let (file, _) = old_vault(tmp.path(), &vault)?;
    let id = digest(b"agent");
    let ids = BTreeSet::from([id.clone()]);
    let path = tmp.path().join("vault-v1.json");
    let before = fs::read(&path)?;
    vault
        .requires_permission
        .lock()
        .map_err(|_| "mock")?
        .insert(file.account.clone());
    vault.reject.store(true, Ordering::Relaxed);
    for _ in 0..3 {
        assert!(vault.prepare(&ids, false).is_err());
        assert!(vault.get(&id).is_err());
        assert!(vault.read(&id, KeyAccess::Authorized).is_err());
    }
    assert_eq!(vault.issue(), Some("migration"));
    assert_eq!(vault.prompts.load(Ordering::Relaxed), 0);
    assert!(vault.prepare(&ids, true).is_err());
    assert_eq!(vault.prompts.load(Ordering::Relaxed), 1);
    assert_eq!(fs::read(&path)?, before);
    assert!(!tmp.path().join("private/master.key").exists());
    vault.reject.store(false, Ordering::Relaxed);
    vault.prepare(&ids, true)?;
    assert_eq!(vault.prompts.load(Ordering::Relaxed), 2);
    assert_eq!(vault.issue(), None);
    let after: File = read_json(&path)?.ok_or("file")?;
    assert_eq!(after.version, LOCAL_VERSION);
    assert_eq!(
        serde_json::to_value(after.items)?,
        serde_json::to_value(file.items)?
    );
    vault.raw_remove(&file.account)?;
    let next = Vault::new(tmp.path());
    next.prepare(&ids, false)?;
    assert_eq!(next.get(&id)?, "sk-agent-fixture");
    assert_eq!(next.get("backup")?, "backup-fixture");
    assert_eq!(next.system_reads.load(Ordering::Relaxed), 0);
    Ok(())
}

#[test]
fn interrupted_master_copy_resumes_silently_and_preserves_the_saved_client_token() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let vault = Vault::new(tmp.path());
    let (file, master) = old_vault(tmp.path(), &vault)?;
    let context = "codex-local/fixture/true/v1";
    let old_token = master.seal(context, "turbo_local_saved")?;
    private_key::install(&tmp.path().join("private/master.key"), &master.bytes)?;
    vault.raw_remove(&file.account)?;
    vault.prepare(&BTreeSet::from([digest(b"agent")]), false)?;
    assert_eq!(vault.get("backup")?, "backup-fixture");
    assert_eq!(vault.system_reads.load(Ordering::Relaxed), 0);
    #[cfg(not(windows))]
    assert_eq!(
        vault.codex_token(context, Some(&old_token))?.0,
        "turbo_local_saved"
    );
    #[cfg(windows)]
    drop(old_token);
    Ok(())
}

#[test]
fn old_master_and_individual_backups_never_prompt_on_the_same_click() -> TestResult {
    let dir = tempfile::tempdir()?;
    let vault = Vault::new(dir.path());
    let (file, _) = old_vault(dir.path(), &vault)?;
    let backup = format!("previous-{}", random_id()?);
    vault.raw_set(&backup, "protected-backup")?;
    let ids = BTreeSet::from([digest(b"agent"), backup.clone()]);
    *vault.requires_permission.lock().map_err(|_| "mock")? =
        BTreeSet::from([file.account, backup.clone()]);
    assert!(vault.prepare(&ids, false).is_err());
    assert_eq!(vault.prompts.load(Ordering::Relaxed), 0);
    vault.prepare(&ids, true)?;
    assert_eq!(vault.prompts.load(Ordering::Relaxed), 1);
    assert_eq!(vault.migration_pending(), 1);
    assert_eq!(vault.issue(), Some("migration"));
    let reopened = Vault::new(dir.path());
    reopened
        .requires_permission
        .lock()
        .map_err(|_| "mock")?
        .insert(backup.clone());
    assert!(reopened.prepare(&ids, false).is_err());
    assert_eq!(reopened.prompts.load(Ordering::Relaxed), 0);
    reopened.prepare(&ids, true)?;
    assert_eq!(reopened.prompts.load(Ordering::Relaxed), 1);
    assert_eq!(reopened.issue(), None);
    assert_eq!(reopened.get(&backup)?, "protected-backup");
    let completed = Vault::new(dir.path());
    completed.keychain_locked.store(true, Ordering::Relaxed);
    completed.prepare(&ids, false)?;
    assert_eq!(completed.get(&backup)?, "protected-backup");
    assert_eq!(completed.system_reads.load(Ordering::Relaxed), 0);
    Ok(())
}

#[test]
fn missing_vault_cannot_replace_the_original_private_key() -> TestResult {
    let dir = tempfile::tempdir()?;
    let vault = Vault::new(dir.path());
    vault.set("first", "original")?;
    let file = dir.path().join("vault-v1.json");
    let key = dir.path().join("private/master.key");
    let before = fs::read(&key)?;
    let saved = fs::read(&file)?;
    fs::remove_file(&file)?;
    assert!(vault.prepare(&BTreeSet::new(), false).is_err());
    assert!(vault.set("second", "replacement").is_err());
    assert!(!file.exists());
    assert_eq!(fs::read(&key)?, before);
    fs::write(&file, saved)?;
    vault.prepare(&BTreeSet::new(), false)?;
    assert_eq!(vault.get("first")?, "original");
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn extended_acl_blocks_private_key_access_even_if_unix_mode_is_unchanged() -> TestResult {
    let dir = tempfile::tempdir()?;
    let vault = Vault::new(dir.path());
    vault.set("agent", "fixture")?;
    let key = dir.path().join("private/master.key");
    let acl = |args: &[&str]| {
        std::process::Command::new("/bin/chmod")
            .args(args)
            .arg(&key)
            .status()
    };
    assert!(acl(&["+a", "everyone allow read"])?.success());
    assert!(vault.get("agent").is_err());
    assert!(vault.prepare(&BTreeSet::new(), true).is_err());
    assert_eq!(vault.system_reads.load(Ordering::Relaxed), 0);
    assert!(acl(&["-N"])?.success());
    vault.prepare(&BTreeSet::new(), false)?;
    assert_eq!(vault.get("agent")?, "fixture");
    Ok(())
}

#[test]
fn bad_legacy_master_or_damaged_record_never_commits_migration() -> TestResult {
    for wrong_key in [true, false] {
        let tmp = tempfile::tempdir()?;
        let vault = Vault::new(tmp.path());
        let (mut file, _) = old_vault(tmp.path(), &vault)?;
        let path = tmp.path().join("vault-v1.json");
        if wrong_key {
            vault.raw_set(&file.account, &random_id()?)?;
        } else {
            file.items
                .get_mut("backup")
                .ok_or("missing")?
                .ciphertext
                .clear();
            save_json(&path, &file)?;
        }
        let before = fs::read(&path)?;
        assert!(vault.prepare(&BTreeSet::new(), false).is_err());
        assert_eq!(vault.issue(), Some("invalid"));
        assert_eq!(fs::read(&path)?, before);
        assert!(!tmp.path().join("private/master.key").exists());
        assert!(vault.raw_read(&file.account, KeyAccess::Silent)?.is_some());
    }
    Ok(())
}

#[test]
fn local_master_is_required_even_when_the_previous_keychain_entry_still_exists() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let vault = Vault::new(tmp.path());
    old_vault(tmp.path(), &vault)?;
    let ids = BTreeSet::from([digest(b"agent")]);
    vault.prepare(&ids, false)?;
    assert_eq!(vault.prompts.load(Ordering::Relaxed), 0);
    let path = tmp.path().join("vault-v1.json");
    let saved = fs::read(&path)?;
    let key = tmp.path().join("private/master.key");
    fs::remove_file(&key)?;
    for contents in [
        None,
        Some(vec![1; 31]),
        Some(vec![2; 32]),
        Some(vec![3; 33]),
    ] {
        if let Some(bytes) = contents {
            fs::write(&key, bytes)?;
        }
        let app = Vault::new(tmp.path());
        assert!(app.prepare(&ids, true).is_err());
        assert_eq!(app.issue(), Some("invalid"));
        assert!(app.get("backup").is_err());
        assert!(app.set("new", "secret").is_err());
        assert!(app.remove("backup").is_err());
        assert_eq!(app.system_reads.load(Ordering::Relaxed), 0);
        assert_eq!(fs::read(&path)?, saved);
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn private_file_rejects_open_permissions_symlinks_and_hardlinks() -> TestResult {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let tmp = tempfile::tempdir()?;
    let vault = Vault::new(tmp.path());
    vault.set("agent", "fixture")?;
    let dir = tmp.path().join("private");
    let key = dir.join("master.key");
    assert_eq!(fs::metadata(&dir)?.permissions().mode() & 0o777, 0o700);
    assert_eq!(fs::metadata(&key)?.permissions().mode() & 0o777, 0o600);
    let original = fs::read(&key)?;
    for (path, other, expected) in [(&key, 0o644, 0o600), (&dir, 0o755, 0o700)] {
        fs::set_permissions(path, fs::Permissions::from_mode(other))?;
        assert!(vault.get("agent").is_err());
        assert!(vault.item_stamp("agent").is_none());
        assert!(vault.set("new", "new").is_err());
        fs::set_permissions(path, fs::Permissions::from_mode(expected))?;
    }
    let moved = tmp.path().join("moved");
    fs::hard_link(&key, &moved)?;
    assert!(vault.get("agent").is_err());
    fs::remove_file(&key)?;
    symlink(&moved, &key)?;
    assert!(vault.get("agent").is_err());
    fs::remove_file(&key)?;
    fs::rename(&moved, &key)?;
    assert!(private_key::install(&key, &Zeroizing::new([0; 32])).is_err());
    assert_eq!(fs::read(&key)?, original);
    fs::rename(&dir, &moved)?;
    symlink(&moved, &dir)?;
    assert!(vault.get("agent").is_err());
    assert_eq!(vault.system_reads.load(Ordering::Relaxed), 0);
    Ok(())
}

#[test]
fn concurrent_clients_serialize_backup_writes_without_keychain_reads() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let vault = Arc::new(Vault::new(tmp.path()));
    vault.set("key", "fixture")?;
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
    assert_eq!(vault.system_reads.load(Ordering::Relaxed) - before, 0);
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
    fs::write(tmp.path().join("private/master.key"), [7_u8; 32])?;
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
    fs::remove_file(root.join("private/master.key"))?;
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
    assert!(old.entries.lock().map_err(|_| "mock")?.is_empty());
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

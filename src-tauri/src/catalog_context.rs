use std::path::Path;

use serde::{Deserialize, Serialize};
use toml_edit::{DocumentMut, value};

use super::{
    CatalogError, OwnershipRecord, catalog_storage, fixed_catalog_path, is_fixed_pointer,
    owned_record, read_record, write_record,
};

const WINDOW: &str = "model_context_window";

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub(super) enum WindowPolicy {
    #[default]
    Ask,
    KeepGlobal,
    PerModel(i64),
    External,
}

#[derive(Clone, Debug, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ContextStatus {
    pub(crate) global_window: Option<i64>,
    pub(crate) compact_limit: Option<i64>,
    pub(crate) mode: &'static str,
}

fn positive(document: &DocumentMut, key: &str) -> Option<i64> {
    document.get(key)?.as_integer().filter(|v| *v > 0)
}

pub(super) fn status(record: &OwnershipRecord) -> Result<ContextStatus, CatalogError> {
    let doc = catalog_storage::read_config(&record.config_path)?;
    let global_window = positive(&doc, WINDOW);
    let mode = match (global_window, record.window_policy) {
        (None, _) if doc.contains_key(WINDOW) => "invalid",
        (None, _) => "perModel",
        (Some(_), WindowPolicy::Ask) => "ask",
        (Some(_), WindowPolicy::KeepGlobal) => "global",
        (Some(_), _) => "external",
    };
    Ok(ContextStatus {
        global_window,
        compact_limit: positive(&doc, "model_auto_compact_token_limit"),
        mode,
    })
}

// 接管期间重新出现的全局值属于外部编辑者，即使数字与原值相同。
pub(super) fn observe(record: &mut OwnershipRecord, recovery: &Path) -> Result<(), CatalogError> {
    if matches!(record.window_policy, WindowPolicy::PerModel(_))
        && catalog_storage::read_config(&record.config_path)?.contains_key(WINDOW)
    {
        record.window_policy = WindowPolicy::External;
        write_record(recovery, record)?;
    }
    Ok(())
}

pub(super) fn acquire(
    record: &mut OwnershipRecord,
    recovery: &Path,
    pointer: Option<&Path>,
) -> Result<(), CatalogError> {
    let fixed = &record.fixed_path;
    let was_owned = is_fixed_pointer(pointer, fixed);
    if !was_owned && record.original_model_catalog_json.as_deref().map(Path::new) != pointer {
        record.original_model_catalog_json = pointer.map(|path| path.display().to_string());
        write_record(recovery, record)?;
    }
    catalog_storage::edit_config(&record.config_path, pointer, |doc| {
        if let WindowPolicy::PerModel(original) = record.window_policy {
            if record.released && !was_owned && positive(doc, WINDOW) == Some(original) {
                doc.remove(WINDOW);
            } else if doc.contains_key(WINDOW) || (record.released && !was_owned) {
                // Turbo 停止期间用户修改或删除了原值，旧选择不再适用。
                record.window_policy = WindowPolicy::External;
            }
        }
        // An external edit while Turbo was stopped revokes the previous choice.
        if record.released && !was_owned && record.window_policy == WindowPolicy::External {
            return Ok(());
        }
        catalog_storage::set_pointer(doc, Some(fixed));
        record.released = false;
        Ok(())
    })?;
    write_record(recovery, record)
}

pub(super) fn release(
    record: &mut OwnershipRecord,
    recovery: &Path,
    pointer: Option<&Path>,
) -> Result<(), CatalogError> {
    let owned = is_fixed_pointer(pointer, &record.fixed_path);
    if record.released && !owned {
        return Ok(());
    }
    let config = record.config_path.clone();
    catalog_storage::edit_config(&config, pointer, |doc| {
        if let WindowPolicy::PerModel(original) = record.window_policy {
            if doc.contains_key(WINDOW) {
                record.window_policy = WindowPolicy::External;
            } else {
                doc.insert(WINDOW, value(original));
            }
        }
        if owned {
            let original = record
                .original_model_catalog_json
                .as_deref()
                .map(Path::new)
                .filter(|path| !super::paths_eq(path, &record.fixed_path));
            catalog_storage::set_pointer(doc, original);
        }
        // 先标记释放。若在原子替换前中断，下次启动仍能识别受管指针和原窗口。
        record.released = true;
        write_record(recovery, record)
    })
}

pub(crate) fn choose_context_window(
    home: &Path,
    config: &Path,
    recovery: &Path,
    expected_window: i64,
    per_model: bool,
) -> Result<ContextStatus, CatalogError> {
    let fixed = fixed_catalog_path(home);
    let mut record = read_record(recovery)?.ok_or(CatalogError::SourceUnavailable)?;
    if !owned_record(&record, &fixed, config)
        || (record.released && matches!(record.window_policy, WindowPolicy::PerModel(_)))
    {
        return Err(CatalogError::OwnershipConflict);
    }
    let original = record.original_model_catalog_json.clone();
    let expected_pointer = if record.released {
        original.as_deref().map(Path::new)
    } else {
        Some(fixed.as_path())
    };
    catalog_storage::edit_config(config, expected_pointer, |doc| {
        if positive(doc, WINDOW) != Some(expected_window) {
            return Err(CatalogError::ContentChanged);
        }
        record.window_policy = if per_model {
            if record.released {
                catalog_storage::set_pointer(doc, Some(&fixed));
            }
            doc.remove(WINDOW);
            WindowPolicy::PerModel(expected_window)
        } else {
            WindowPolicy::KeepGlobal
        };
        // 先持久化原值，再提交 TOML 变更。
        write_record(recovery, &record)
    })?;
    if per_model && record.released {
        record.released = false;
        write_record(recovery, &record)?;
    }
    status(&record)
}

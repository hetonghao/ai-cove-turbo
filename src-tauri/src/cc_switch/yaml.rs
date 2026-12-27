//! CC Switch 4.0.63 · MIT © 2025 Jason Young.
//! Port of the block editor in `omp_config.rs`, the profile splicer in `dsh_config.rs`
//! and the section locator in `hermes_config.rs`. The caller verifies the whole result.
use serde_json::Value;
use std::collections::BTreeSet;
use yaml_serde::Value as Yaml;

type Result<T> = std::result::Result<T, String>;
fn manual_edit() -> String {
    "当前 YAML 使用了无法无损修改的结构，请保留原配置并使用仅导出".into()
}

/// A block mapping only. Never reserialize the user's document. Blank lines and comments
/// at the end of a node belong to the surrounding text and survive replacement/removal.
pub(crate) fn edit_provider(
    text: &str,
    section: &str,
    id: &str,
    previous: Option<&Value>,
    replacement: Option<&Value>,
    empty: bool,
) -> Result<String> {
    if text.contains('\t') {
        return Err(manual_edit());
    }
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut offsets = Vec::new();
    let mut offset = 0;
    for line in &lines {
        offsets.push(offset);
        offset += line.len();
    }
    offsets.push(offset);
    let offset_at = |index: usize| offsets.get(index).copied().ok_or_else(manual_edit);
    let mut header = None;
    for (i, line) in lines.iter().enumerate() {
        if line.starts_with(' ') || line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        if line.trim() == "---" {
            continue;
        }
        if line.trim() == "..." {
            return Err(manual_edit());
        }
        if mapping_key(line)? == section {
            header = Some(i);
        }
    }
    let mut output = text.to_string();
    let (start, end, indent) = if let Some(header) = header {
        let line = lines.get(header).ok_or_else(manual_edit)?;
        let (_, tail) = line.split_once(':').ok_or_else(manual_edit)?;
        let tail = tail.split('#').next().unwrap_or_default().trim();
        // omp writes an empty flow mapping (`providers: {}`) on first run. It parses
        // as an empty providers map, so treat it like a null header and normalize it
        // to block style below instead of demanding a manual edit.
        let empty_flow = tail == "{}";
        if !matches!(tail, "" | "null" | "~") && !empty_flow {
            return Err(manual_edit());
        }
        let end = ((header + 1)..lines.len())
            .find(|&i| {
                lines.get(i).is_some_and(|l| {
                    !l.starts_with(' ') && !l.trim().is_empty() && !l.trim_start().starts_with('#')
                })
            })
            .unwrap_or(lines.len());
        let mut indent = None;
        let mut children = Vec::new();
        for (i, line) in lines.iter().enumerate().take(end).skip(header + 1) {
            if line.trim().is_empty() || line.trim_start().starts_with('#') {
                continue;
            }
            // MiniMax can share lists inside models. Only its edited block needs
            // a reference check, and a connection edit need not emit the block.
            if section != "custom_provider" {
                reject_yaml_tokens(line)?;
            }
            let spaces = line.len() - line.trim_start_matches(' ').len();
            let child_indent = *indent.get_or_insert(spaces);
            if spaces < child_indent {
                return Err(manual_edit());
            }
            if spaces == child_indent {
                if line.trim() == "{}" {
                    children.push((i, String::new()));
                    continue;
                }
                let key = mapping_key(line.trim_start())?;
                if key == "<<" {
                    return Err(manual_edit());
                }
                children.push((i, key));
            }
        }
        let indent = indent.unwrap_or(2);
        let mut start = end;
        while start > header + 1
            && lines
                .get(start - 1)
                .is_some_and(|l| l.trim().is_empty() || l.trim_start().starts_with('#'))
        {
            start -= 1;
        }
        let mut stop = start;
        if let Some(index) = children
            .iter()
            .position(|(_, key)| key == id || key.is_empty())
        {
            start = children.get(index).ok_or_else(manual_edit)?.0;
            stop = children.get(index + 1).map_or(end, |c| c.0);
            while stop > start + 1
                && lines
                    .get(stop - 1)
                    .is_some_and(|l| l.trim().is_empty() || l.trim_start().starts_with('#'))
            {
                stop -= 1;
            }
            if section == "custom_provider" {
                let block = lines.get(start..stop).ok_or_else(manual_edit)?;
                if let (Some(old), Some(new)) = (previous, replacement)
                    && let Some(next) = edit_mcode_options(block, old, new)
                {
                    output.replace_range(offset_at(start)?..offset_at(stop)?, &next);
                    return Ok(output);
                }
                for line in block {
                    reject_yaml_tokens(line)?;
                }
            }
        }
        if !tail.is_empty() {
            // Normalize only the providers header when its value is null. Edit the
            // provider range first: the header rewrite changes its length.
            let colon = line.find(':').ok_or_else(manual_edit)?;
            let suffix = line.find('#').map_or_else(
                || "\n".into(),
                |i| format!(" {}", line.get(i..).unwrap_or_default()),
            );
            let mut original = text.to_string();
            let emitted = emit_provider(id, replacement, indent)?;
            original.replace_range(offset_at(start)?..offset_at(stop)?, &emitted);
            original.replace_range(
                offset_at(header)?..offset_at(header + 1)?,
                &format!("{}:{}", line.get(..colon).ok_or_else(manual_edit)?, suffix),
            );
            return Ok(original);
        }
        (offset_at(start)?, offset_at(stop)?, indent)
    } else {
        if replacement.is_none() {
            return Ok(output);
        }
        if !output.is_empty() && !output.ends_with('\n') {
            output.push('\n');
        }
        output.push_str(section);
        output.push_str(":\n");
        (output.len(), output.len(), 2)
    };
    let mut emitted = if empty {
        format!("{}{{}}\n", " ".repeat(indent))
    } else {
        emit_provider(id, replacement, indent)?
    };
    if start == end
        && output
            .get(..start)
            .is_some_and(|s| !s.is_empty() && !s.ends_with('\n'))
    {
        emitted.insert(0, '\n');
    }
    output.replace_range(start..end, &emitted);
    Ok(output)
}

// Patch only direct, single-line options. Keep the user's quotes, comments,
// model anchors and all other bytes. YamlFile::render re-parses the result and
// checks both the complete provider map and the rest of the document.
fn edit_mcode_options(block: &[&str], previous: &Value, next: &Value) -> Option<String> {
    let options = next.get("options")?.as_object()?;
    let (header, body) = block.split_first()?;
    if has_yaml_reference_tokens(header) {
        return None;
    }
    let mut result = (*header).to_string();
    let mut field_indent = None;
    let mut option_indent = None;
    let mut in_options = false;
    let mut patched = previous.clone();
    for &line in body {
        let content = line.trim_start();
        if !content.is_empty() && !content.starts_with('#') {
            let indent = line.len() - content.len();
            if indent == *field_indent.get_or_insert(indent) {
                in_options = content.split('#').next()?.trim_end() == "options:";
            } else if in_options
                && indent == *option_indent.get_or_insert(indent)
                && let Some((key, raw)) = content.split_once(':')
                && matches!(key, "baseURL" | "apiKey")
            {
                let old = patched.get_mut("options")?.get_mut(key)?;
                let new = options.get(key)?;
                if old != new {
                    result.push_str(&replace_scalar(
                        line,
                        raw.trim_start(),
                        old.as_str()?,
                        new.as_str()?,
                    )?);
                    old.clone_from(new);
                    continue;
                }
            }
        }
        result.push_str(line);
    }
    if patched == *next {
        return Some(result);
    }
    // Remove all selected blocks in one pass. The caller reparses the complete
    // result, so aliases can be removed together with their anchor, but no
    // surviving alias can be left dangling.
    let models = patched.get_mut("models")?.as_object_mut()?;
    let kept = next.get("models")?.as_object()?;
    let mut removed = BTreeSet::new();
    models.retain(|id, _| {
        let keep = kept.contains_key(id);
        if !keep {
            removed.insert(id.clone());
        }
        keep
    });
    if removed.is_empty() || patched != *next {
        return None;
    }
    remove_mcode_models(&result, field_indent?, removed, kept.is_empty())
}

fn remove_mcode_models(
    block: &str,
    field_indent: usize,
    mut removed: BTreeSet<String>,
    empty: bool,
) -> Option<String> {
    let mut in_models = false;
    let mut model_indent = None;
    let mut skip_children = false;
    let mut output = String::with_capacity(block.len());
    let mut copied = 0;
    let mut offset = 0;
    for line in block.split_inclusive('\n') {
        let start = offset;
        offset += line.len();
        let content = line.trim_start();
        if content.trim_end().is_empty() || content.starts_with('#') {
            continue;
        }
        let indent = line.len() - content.len();
        if skip_children && indent > model_indent? {
            copied = offset;
            continue;
        }
        skip_children = false;
        if indent == field_indent {
            in_models = content.split('#').next()?.trim_end() == "models:";
        } else if in_models
            && indent == *model_indent.get_or_insert(indent)
            && removed.remove(&mapping_key(content).ok()?)
        {
            output.push_str(block.get(copied..start)?);
            if empty && removed.is_empty() {
                output.push_str(line.get(..indent)?);
                output.push_str("{}\n");
            }
            copied = offset;
            skip_children = true;
        }
    }
    if !removed.is_empty() {
        return None;
    }
    output.push_str(block.get(copied..)?);
    Some(output)
}

// MiniMax stores preferences outside custom_provider. Only edit plain
// top-level defaultModel and existing scalar role values, keeping comments.
pub(crate) fn edit_mcode_references(text: &str, before: &Value, next: &Value) -> Result<String> {
    let mut output = String::with_capacity(text.len());
    let mut role_indent = None;
    let mut roles = false;
    let mut found = false;
    for line in text.split_inclusive('\n') {
        let content = line.trim_start();
        let depth = line.len() - content.len();
        if content.is_empty() || content.starts_with('#') || content.trim_end() == "---" {
            output.push_str(line);
            continue;
        }
        let (old, new) = if depth == 0 {
            let key = mapping_key(content)?;
            roles = key == "roles";
            if key != "defaultModel" {
                output.push_str(line);
                continue;
            }
            found = true;
            (before.get(&key), next.get(&key))
        } else if roles && depth == *role_indent.get_or_insert(depth) {
            let role = mapping_key(content)?;
            (before["roles"].get(&role), next["roles"].get(&role))
        } else {
            output.push_str(line);
            continue;
        };
        if old == new {
            output.push_str(line);
            continue;
        }
        let raw = content
            .split_once(':')
            .ok_or_else(manual_edit)?
            .1
            .trim_start();
        let previous = old.and_then(Value::as_str).ok_or_else(manual_edit)?;
        if let Some(value) = new.and_then(Value::as_str) {
            output.push_str(&replace_scalar(line, raw, previous, value).ok_or_else(manual_edit)?);
        } else if depth != 0 || new.is_some() || has_yaml_reference_tokens(line) {
            return Err(manual_edit());
        }
    }
    if !found && let Some(value) = next.get("defaultModel").and_then(Value::as_str) {
        if !output.is_empty() && !output.ends_with('\n') {
            output.push('\n');
        }
        let literal = serde_json::to_string(value).map_err(|_| manual_edit())?;
        output.push_str("defaultModel: ");
        output.push_str(&literal);
        output.push('\n');
    }
    Ok(output)
}

fn replace_scalar(line: &str, raw: &str, old: &str, new: &str) -> Option<String> {
    let (tail, token) = if raw.starts_with('"') {
        (
            raw.strip_prefix(&serde_json::to_string(old).ok()?)?,
            serde_json::to_string(new).ok()?,
        )
    } else if raw.starts_with('\'') {
        let quote = |text: &str| format!("'{}'", text.replace('\'', "''"));
        (raw.strip_prefix(&quote(old))?, quote(new))
    } else {
        (
            raw.strip_prefix(old)?,
            yaml_serde::to_string(new).ok()?.trim_end().to_owned(),
        )
    };
    if token.contains(['\n', '\r'])
        || (!tail.trim().is_empty() && !tail.trim_start().starts_with('#'))
    {
        return None;
    }
    Some(format!("{}{token}{tail}", line.strip_suffix(raw)?))
}

fn emit_provider(id: &str, value: Option<&Value>, indent: usize) -> Result<String> {
    let Some(value) = value else {
        return Ok(String::new());
    };
    let yaml = yaml_serde::to_string(&std::collections::BTreeMap::from([(id, value)]))
        .map_err(|_| manual_edit())?;
    let mut result = String::new();
    let padding = " ".repeat(indent);
    for line in yaml.lines() {
        result.push_str(&padding);
        result.push_str(line);
        result.push('\n');
    }
    Ok(result)
}

fn mapping_key(line: &str) -> Result<String> {
    // Find the mapping delimiter outside a quoted key (provider IDs are opaque).
    let mut quote = None;
    let mut escaped = false;
    let mut colon = None;
    for (index, c) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if quote == Some('"') && c == '\\' {
            escaped = true;
            continue;
        }
        if quote == Some(c) {
            quote = None;
            continue;
        }
        if quote.is_some() {
            continue;
        }
        match c {
            '"' | '\'' => quote = Some(c),
            ':' => {
                colon = Some(index);
                break;
            }
            _ => {}
        }
    }
    let colon = colon.ok_or_else(manual_edit)?;
    let header = format!("{}: null", line.get(..colon).ok_or_else(manual_edit)?);
    let mapping: yaml_serde::Mapping = yaml_serde::from_str(&header).map_err(|_| manual_edit())?;
    mapping
        .keys()
        .next()
        .and_then(yaml_serde::Value::as_str)
        .map(str::to_string)
        .ok_or_else(manual_edit)
}

/// Anchors, aliases, tags and merge keys can't be edited as text without breaking a
/// reference elsewhere; refuse them before writing.
fn reject_yaml_tokens(line: &str) -> Result<()> {
    if has_yaml_reference_tokens(line) {
        return Err(manual_edit());
    }
    Ok(())
}

/// Whether a YAML line has an anchor, alias, tag or merge key outside quotes and comments.
/// `&`, `*` and `!` are only YAML indicators where a node starts: inside a plain scalar
/// (`name: Search & Fetch`, which `serde_yaml` and Bun both write unquoted) they are
/// ordinary text.
pub(crate) fn has_yaml_reference_tokens(line: &str) -> bool {
    let mut quote = None;
    let mut escaped = false;
    // A node may start here: line start, after `:`, a flow opener or `,`, and after a
    // `- `/`? ` entry marker that itself sits where a node starts. Whitespace keeps the
    // state; any other character is node content.
    let mut node_start = true;
    // `#` starts a comment only at line start or after whitespace.
    let mut after_space = true;
    let mut previous = [' '; 2];
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if escaped {
            escaped = false;
            continue;
        }
        if quote == Some('"') && c == '\\' {
            escaped = true;
            continue;
        }
        if quote == Some('\'') && c == '\'' && chars.peek() == Some(&'\'') {
            // `''` is an escaped quote inside a single-quoted scalar.
            chars.next();
            continue;
        }
        if quote == Some(c) {
            quote = None;
            node_start = false;
            after_space = false;
            continue;
        }
        if quote.is_some() {
            continue;
        }
        if c == ':' && previous == ['<', '<'] {
            return true;
        }
        match c {
            '#' if after_space => break,
            '"' | '\'' if node_start => quote = Some(c),
            '&' | '*' | '!' if node_start => return true,
            _ => {}
        }
        previous = [previous[1], c];
        after_space = c.is_whitespace();
        if !c.is_whitespace() {
            let entry_marker = node_start
                && matches!(c, '-' | '?')
                && chars.peek().is_none_or(|next| next.is_whitespace());
            node_start = entry_marker || matches!(c, ':' | '[' | '{' | ',');
        }
    }
    false
}

// dsh_config.rs
pub(crate) fn entries(text: &str) -> Result<Vec<Yaml>> {
    let value: Yaml = yaml_serde::from_str(text).map_err(|_| manual_edit())?;
    match value {
        Yaml::Null => Ok(vec![]),
        Yaml::Sequence(entries) => Ok(entries),
        _ => Err(manual_edit()),
    }
}

/// Replace one plugin override, retaining every other entry byte for byte (including !!js).
/// The replaced entry itself is reserialized and must not use tags, anchors or aliases.
pub(crate) fn replace_entry(text: &str, id: &str, entry: Option<Yaml>) -> Result<String> {
    let parsed = entries(text)?;
    let matching: Vec<_> = parsed
        .iter()
        .enumerate()
        .filter(|(_, entry)| entry["id"].as_str() == Some(id))
        .map(|(index, _)| index)
        .collect();
    if matching.len() > 1 {
        return Err("DeepSeek Harness 插件配置重复".into());
    }
    replace_patch(text, &parsed, matching.first().copied(), entry)
}

/// Edit a top-level patch, including an insert list without its own plugin id.
fn replace_patch(
    text: &str,
    parsed: &[Yaml],
    index: Option<usize>,
    entry: Option<Yaml>,
) -> Result<String> {
    let next = splice_patch(text, parsed, index, entry)?;
    // Removing or rewriting an entry can strand an alias whose anchor lived in it; refuse rather
    // than write a profile DSH can no longer load.
    entries(&next).map_err(|_| manual_edit())?;
    Ok(next)
}

fn splice_patch(
    text: &str,
    parsed: &[Yaml],
    index: Option<usize>,
    entry: Option<Yaml>,
) -> Result<String> {
    // DSH requires a sequence even when the last patch is removed.
    let empty = if parsed.is_empty() || (parsed.len() == 1 && index.is_some()) {
        "[]\n"
    } else {
        ""
    };
    let reserialized = entry.is_some();
    let replacement = entry
        .map(|entry| yaml_serde::to_string(&vec![entry]))
        .transpose()
        .map_err(|_| manual_edit())?
        .unwrap_or_else(|| empty.to_owned());
    if parsed.is_empty() {
        // Native profiles start with comments followed by `[]`. Appending a
        // block entry to that flow sequence would produce invalid YAML.
        let mut next: String = text
            .split_inclusive('\n')
            .filter(|line| line.trim().is_empty() || line.trim_start().starts_with('#'))
            .collect();
        if !next.is_empty() && !next.ends_with('\n') {
            next.push('\n');
        }
        next.push_str(&replacement);
        return Ok(next);
    }
    let mut starts = vec![];
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        if line.starts_with("- ") || line.trim_end() == "-" {
            starts.push(offset);
        }
        offset += line.len();
    }
    if parsed.len() != starts.len() {
        return Err(manual_edit());
    }
    if let Some(index) = index {
        let start = starts.get(index).copied().ok_or_else(manual_edit)?;
        let end = starts.get(index + 1).copied().unwrap_or(text.len());
        // serde_yaml drops `!!js` tags and expands anchors, so rewriting an entry
        // that uses them would silently change what DSH evaluates.
        if reserialized
            && text
                .get(start..end)
                .ok_or_else(manual_edit)?
                .lines()
                .any(has_yaml_reference_tokens)
        {
            return Err(manual_edit());
        }
        Ok(format!(
            "{}{}{}",
            text.get(..start).ok_or_else(manual_edit)?,
            replacement,
            text.get(end..).ok_or_else(manual_edit)?
        ))
    } else if replacement.is_empty() {
        Ok(text.into())
    } else {
        Ok(format!(
            "{}{}{}",
            text,
            if text.is_empty() || text.ends_with('\n') {
                ""
            } else {
                "\n"
            },
            replacement
        ))
    }
}

// hermes_config.rs
fn is_top_level_key_line(line: &str) -> bool {
    if line.is_empty() {
        return false;
    }
    let Some(&first_char) = line.as_bytes().first() else {
        return false;
    };
    if first_char == b' ' || first_char == b'\t' || first_char == b'#' || first_char == b'-' {
        return false;
    }
    line.split_once(':')
        .is_some_and(|(_, tail)| tail.is_empty() || tail.starts_with([' ', '\t', '\r', '\n']))
}

/// Find the byte range of a top-level YAML section.
///
/// A YAML top-level key is a line that starts at column 0 (no leading
/// whitespace), is not a comment, and contains `:` after the key name.
///
/// Returns `(start_byte_inclusive, end_byte_exclusive)` or `None` if not found.
pub(crate) fn find_yaml_section_range(raw: &str, section_key: &str) -> Option<(usize, usize)> {
    let target = format!("{section_key}:");
    let mut section_start = None;
    let mut offset = 0;

    for line in raw.split('\n') {
        if section_start.is_none() && is_top_level_key_line(line) && line.starts_with(&target) {
            // Verify exact match: after "key:" must be whitespace or EOL
            let after_target = line.strip_prefix(&target)?;
            if after_target.is_empty()
                || after_target.starts_with(' ')
                || after_target.starts_with('\t')
                || after_target.starts_with('\r')
            {
                section_start = Some(offset);
            }
        } else if let Some(start) = section_start
            && is_top_level_key_line(line)
        {
            // Found the next top-level key — this is the end of our section
            return Some((start, offset));
        }
        offset += line.len() + 1; // +1 for the \n
    }

    // Section extends to end of file
    section_start.map(|start| (start, raw.len()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn surgical_edits_preserve_every_untouched_byte() -> Result<()> {
        let before = "# before\nother: 'quoted' # keep\nproviders: # catalog\n    first:\n        baseUrl: https://first.example\n\n    # comment for target\n    target:\n        apiKey: old # replaced\n\n    # comment for last\n    last:\n        headers: {X-Test: 'verbatim'}\n\n# after\nother2: [1, 2]\n";
        let replacement = json!({"baseUrl":"https://example.com/v1","apiKey":"LITERAL_KEY","api":"openai-completions","models":[{"id":"model-a"}]});
        let after = edit_provider(
            before,
            "providers",
            "target",
            None,
            Some(&replacement),
            false,
        )?;
        let prefix = before.split("    target:").next().ok_or("prefix")?;
        let (_, suffix) = before.split_once("# comment for last").ok_or("suffix")?;
        assert!(after.starts_with(prefix) && after.ends_with(suffix));
        let read: Value = yaml_serde::from_str(&after).map_err(|e| e.to_string())?;
        assert_eq!(read["providers"]["target"], replacement);
        let removed = edit_provider(&after, "providers", "target", None, None, false)?;
        assert!(removed.starts_with(prefix) && removed.ends_with(suffix));
        let added = edit_provider(
            &removed,
            "providers",
            "new",
            None,
            Some(&replacement),
            false,
        )?;
        assert!(added.ends_with("# after\nother2: [1, 2]\n"));
        Ok(())
    }
    #[test]
    fn find_section_handles_crlf() -> Result<()> {
        let yaml = "model:\r\n  default: gpt-4\r\nagent:\r\n  max_turns: 10\r\n";
        let (start, end) = find_yaml_section_range(yaml, "model").ok_or("section")?;
        assert_eq!(yaml.get(start..end), Some("model:\r\n  default: gpt-4\r\n"));
        Ok(())
    }
}

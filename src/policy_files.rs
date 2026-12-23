use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};
use toml::{Table, Value};

fn normalize(path: &Path) -> String {
    let mut normalized = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir if normalized.file_name().is_some() => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
        .to_string_lossy()
        .replace(std::path::MAIN_SEPARATOR, "/")
}

pub(crate) fn load(
    path: &str,
    read: impl Fn(&str) -> Result<String, String>,
) -> Result<(crate::Policy, String, BTreeSet<String>), String> {
    let mut paths = BTreeSet::new();
    let mut merged = Table::new();
    let mut sources = BTreeMap::new();
    visit(
        &normalize(Path::new(path)),
        &read,
        &mut Vec::new(),
        &mut paths,
        &mut merged,
        &mut sources,
    )?;
    let salt = toml::to_string(&merged).map_err(|e| e.to_string())?;
    let mut policy: crate::Policy = toml::from_str(&salt).map_err(|e| format!("{path}: {e}"))?;
    for ((key, name), source) in sources {
        if key == "levels" {
            policy.level_sources.insert(name, source);
        } else if let Some(rules) = merged["policy"][&name]
            .get("rules")
            .and_then(Value::as_table)
        {
            for id in rules.keys() {
                policy.level_sources.insert(id.clone(), source.clone());
            }
        }
    }
    Ok((policy, salt, paths))
}

fn visit(
    path: &str,
    read: &impl Fn(&str) -> Result<String, String>,
    stack: &mut Vec<String>,
    paths: &mut BTreeSet<String>,
    merged: &mut Table,
    sources: &mut BTreeMap<(String, String), String>,
) -> Result<(), String> {
    if stack.iter().any(|p| p == path) {
        return Err(format!(
            "policy extends cycle: {} -> {path}",
            stack.join(" -> ")
        ));
    }
    if paths.contains(path) {
        return Ok(());
    }
    if stack.len() >= 128 {
        return Err(format!(
            "{path}: policy inheritance exceeds 128 files in one chain"
        ));
    }
    let mut doc: Table = toml::from_str(&read(path)?).map_err(|e| format!("{path}: {e}"))?;
    if stack.is_empty()
        && Path::new(path)
            .file_name()
            .is_some_and(|n| n == "stst.toml")
    {
        for key in [
            "ratchet",
            "suppressions",
            "checks",
            "proof",
            "replay",
            "defaults",
            "jobs",
            "contract_checks",
            "test_inventory",
            "ci",
        ] {
            doc.remove(key);
        }
    }
    stack.push(path.to_owned());
    if let Some(value) = doc.remove("extends") {
        let parents: Vec<String> = match value {
            Value::String(parent) => vec![parent],
            value => value
                .try_into()
                .map_err(|e| format!("{path}: extends: {e}"))?,
        };
        for parent in parents {
            if parent.is_empty() || parent.starts_with(['/', '\\']) || parent.contains([':', '\\'])
            {
                return Err(format!(
                    "{path}: extends expects a relative path with forward slashes"
                ));
            }
            let parent = Path::new(path)
                .parent()
                .unwrap_or(Path::new(""))
                .join(parent);
            visit(&normalize(&parent), read, stack, paths, merged, sources)?;
        }
    }
    for (key, value) in doc {
        match key.as_str() {
            "forbidden_literals" | "presets" | "rule" | "override" | "architecture"
            | "reference" => {
                let items = value
                    .as_array()
                    .ok_or_else(|| format!("{path}: expected array for {key}"))?;
                let out = merged
                    .entry(&key)
                    .or_insert_with(|| Value::Array(vec![]))
                    .as_array_mut()
                    .unwrap();
                for mut item in items.iter().cloned() {
                    if matches!(
                        key.as_str(),
                        "rule" | "override" | "architecture" | "reference"
                    ) {
                        let row = item
                            .as_table_mut()
                            .ok_or_else(|| format!("{path}: expected {key} table"))?;
                        if row
                            .insert("origin".into(), Value::String(path.into()))
                            .is_some()
                        {
                            return Err(format!("{path}: {key} origin is set by the loader"));
                        }
                    }
                    if matches!(
                        key.as_str(),
                        "rule" | "override" | "architecture" | "reference"
                    ) || !out.contains(&item)
                    {
                        out.push(item);
                    }
                }
            }
            "policy" | "aliases" | "levels" | "scopes" | "utilities" => {
                let Value::Table(map) = value else {
                    return Err(format!("{path}: expected table for {key}"));
                };
                if matches!(key.as_str(), "levels" | "policy") {
                    for name in map.keys() {
                        sources.insert((key.clone(), name.clone()), path.to_owned());
                    }
                }
                merged
                    .entry(&key)
                    .or_insert_with(|| Value::Table(Table::new()))
                    .as_table_mut()
                    .unwrap()
                    .extend(map);
            }
            _ => return Err(format!("{path}: unknown field `{key}`")),
        }
    }
    stack.pop();
    paths.insert(path.into());
    Ok(())
}
pub(crate) fn default_path() -> Result<Option<&'static str>, String> {
    discover(
        |p| Path::new(p).try_exists().map_err(|e| e.to_string()),
        |p| std::fs::read_to_string(p).map_err(|e| e.to_string()),
    )
}
pub(crate) fn discover(
    exists: impl Fn(&str) -> Result<bool, String>,
    read: impl Fn(&str) -> Result<String, String>,
) -> Result<Option<&'static str>, String> {
    if !exists("policy.toml")? {
        return Ok(exists("stst.toml")?.then_some("stst.toml"));
    }
    if exists("stst.toml")? {
        let doc: Table = toml::from_str(&read("stst.toml")?).map_err(|e| e.to_string())?;
        if doc.keys().any(|k| {
            !matches!(
                k.as_str(),
                "ratchet"
                    | "suppressions"
                    | "checks"
                    | "proof"
                    | "replay"
                    | "defaults"
                    | "jobs"
                    | "contract_checks"
                    | "test_inventory"
                    | "ci"
            )
        }) {
            let (_, _, paths) = load("stst.toml", read)?;
            if !paths.contains("policy.toml") {
                return Err("Two policies found. Add extends = 'policy.toml' to stst.toml or consolidate them.".into());
            }
            return Ok(Some("stst.toml"));
        }
    }
    Ok(Some("policy.toml"))
}

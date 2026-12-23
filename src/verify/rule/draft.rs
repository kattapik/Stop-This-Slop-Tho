use super::*;
use std::io::Write;
use toml::{Table, Value as Toml};

pub(super) struct Draft {
    pub id: String,
    pub policy: Policy,
}

impl Draft {
    pub fn load(text: &str) -> Result<Self> {
        let doc: Table = toml::from_str(text).map_err(|e| e.to_string())?;
        let rows = doc
            .get("rule")
            .and_then(Toml::as_array)
            .ok_or("expected one [[rule]]")?;
        if doc.len() != 1 || rows.len() != 1 {
            return Err("draft must contain exactly one [[rule]] and no other settings".into());
        }
        let id = rows[0]
            .get("id")
            .and_then(Toml::as_str)
            .ok_or("missing rule ID")?
            .to_owned();
        // Compose the proposal in memory at the policy root so aliases, scopes
        // and inherited rules retain their normal precedence.
        let active = policy_files::default_path()?;
        let root = active.unwrap_or("stst.toml");
        let draft = toml::to_string(&doc).map_err(|e| e.to_string())?;
        let (policy, _, _) = policy_files::load(root, |p| {
            if p != root {
                return read(p);
            }
            let prior = active.map(read).transpose()?.unwrap_or_default();
            Ok(format!("{prior}\n{draft}"))
        })?;
        Ok(Self { id, policy })
    }

    fn rule(&self, caller: &str) -> Result<Value> {
        let active = self.policy.explain(caller, None)?;
        active["rules"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|r| r["id"] == self.id && r["severity"] != "off")
            .cloned()
            .ok_or_else(|| {
                format!(
                    "{} is inactive for {caller}, check the draft scope",
                    self.id
                )
            })
    }

    pub fn in_scope(&self, caller: &str) -> bool {
        self.rule(caller).is_ok()
    }

    pub fn check_scope(&self, caller: &str) -> Result<()> {
        if self.rule(caller)?["severity"] != "error" {
            return Err("a warning cannot reject an example, use a blocking draft".into());
        }
        Ok(())
    }
}

pub(super) fn route(found: &Value, caller: &str, name: &str) -> Result<Value> {
    let helpers = found["utility"]
        .as_array()
        .ok_or("expected JS/TS helper candidates")?;
    if found["index"]["matches"].as_u64().unwrap_or_default() > helpers.len() as u64 {
        return Err("too many helper candidates, narrow the search with stst rule discover".into());
    }
    let mut matching = helpers
        .iter()
        .filter(|row| row["route"]["symbol"] == name || row["name"] == name);
    let first = matching.next().ok_or_else(|| {
        format!(
            "no allowed helper named {name} for {caller}, inspect stst rule discover --for {caller}"
        )
    })?;
    if matching.next().is_some() {
        return Err(format!(
            "ambiguous helper {name}, inspect stst rule discover {name} --for {caller} and specify --kind require-utility --from <module> --symbol <name>"
        ));
    }
    Ok(first.clone())
}

fn save(path: &str, text: &str) -> Result<()> {
    let path = Path::new(path);
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if matches!(name.as_str(), "policy.toml" | "stst.toml") || !name.ends_with(".toml") {
        return Err("choose a new draft .toml file other than policy.toml or stst.toml".into());
    }
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let err = |e: std::io::Error| format!("{}: {e}", path.display());
    let mut file = tempfile::NamedTempFile::new_in(dir).map_err(err)?;
    file.write_all(text.as_bytes()).map_err(err)?;
    file.persist_noclobber(path).map_err(|e| err(e.error))?;
    Ok(())
}

pub(super) fn preview(id: &str, opts: &Options) -> Result<(u8, Value)> {
    let caller = opts.caller()?;
    let mut rule = Table::new();
    rule.insert("id".into(), id.into());
    let include = opts
        .get("--include")
        .map(str::to_owned)
        .unwrap_or_else(|| globset::escape(&caller));
    rule.insert("include".into(), Toml::Array(vec![include.into()]));
    let mut helper = Value::Null;
    match (opts.get("--utility"), opts.get("--kind")) {
        (Some(name), None) => {
            if opts.get("--from").is_some() || opts.get("--symbol").is_some() {
                return Err("--utility discovers the import, omit --from and --symbol".into());
            }
            helper = route(&discover(&caller, name)?, &caller, name)?;
            rule.insert("kind".into(), "require-utility".into());
            for key in ["from", "symbol"] {
                rule.insert(key.into(), field(&helper["route"], key).into());
            }
        }
        (None, Some(kind)) => {
            rule.insert("kind".into(), kind.into());
        }
        _ => return Err("provide either --utility <name> or --kind <kind>".into()),
    }
    for key in ["pattern", "from", "symbol", "reason", "fix"] {
        if let Some(v) = opts.get(&format!("--{key}")) {
            rule.insert(key.into(), v.into());
        }
    }
    if let Some(max) = opts.get("--max") {
        let max: u32 = max
            .parse()
            .map_err(|_| format!("--max expects a non-negative integer, got {max}"))?;
        rule.insert("max".into(), i64::from(max).into());
    }
    if !opts.properties.is_empty() {
        rule.insert(
            "properties".into(),
            Toml::Array(opts.properties.iter().copied().map(Toml::from).collect()),
        );
    }
    let doc = Table::from_iter([("rule".to_owned(), Toml::Array(vec![Toml::Table(rule)]))]);
    let config = toml::to_string_pretty(&doc).map_err(|e| e.to_string())?;
    let draft = Draft::load(&config)?;
    let proposed = draft.rule(&caller)?;
    if !crate::javascript(Path::new(&caller)) {
        draft.policy.evaluate_facts(&caller, &[])?;
    }
    let effective = draft.policy.describe(&caller, None)?;
    for row in effective["rules"].as_array().into_iter().flatten() {
        if row["id"] != id
            && [
                "kind",
                "pattern",
                "from",
                "symbol",
                "properties",
                "argument_from",
                "argument_symbols",
                "max",
            ]
            .iter()
            .all(|k| row[*k] == proposed[*k])
        {
            return Err(format!(
                "{} already covers {caller}, inspect stst explain {caller}",
                field(row, "id")
            ));
        }
    }
    let out = opts.get("--out");
    if let Some(path) = out {
        save(path, &config)?;
    }
    Ok((
        0,
        json!({"version":1,"status":"pass","action":"preview","rule":id,"caller":caller,"helper":helper,"config":config,"output":out}),
    ))
}

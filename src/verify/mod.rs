mod baseline;
mod ci;
mod execution;
mod graph;
mod init;
mod mutation;
mod project;
mod ratchet;
mod session;
mod setup;
mod snapshot;
mod staged_cache;
mod typecheck;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::ExitCode,
};
type Result<T> = std::result::Result<T, String>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    ci: Option<ci::Ci>,
    #[serde(default, rename = "test_inventory")]
    _inventory: Vec<crate::integrity::Inventory>,
    #[serde(default)]
    contract_checks: Vec<String>,
    jobs: Option<usize>,
    checks: BTreeMap<String, Check>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Check {
    command: Vec<String>,
    inputs: Vec<PathBuf>,
    cwd: Option<PathBuf>,
    timeout_ms: Option<u64>,
    #[serde(default)]
    severity: Severity,
    #[serde(default)]
    share: bool,
    baseline: Option<u64>,
    adapter: Option<Vec<String>>,
    #[serde(default)]
    mutate: Vec<PathBuf>,
}

#[derive(Default, PartialEq, Deserialize, Serialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum Severity {
    #[default]
    Error,
    Warn,
    Off,
    Ratchet,
}

impl Check {
    fn cwd(&self) -> &Path {
        self.cwd.as_deref().unwrap_or(Path::new("."))
    }
    fn timeout(&self) -> u64 {
        self.timeout_ms.unwrap_or(120000)
    }
    fn decide(&self, raw: &str, count: Option<u64>) -> &str {
        match raw {
            "fail" if self.severity == Severity::Warn => "warning",
            "fail" => "fail",
            "pass" if self.severity == Severity::Ratchet => match (count, self.baseline) {
                (Some(n), Some(b)) if n <= b => "pass",
                (Some(_), Some(_)) => "fail",
                _ => "incomplete",
            },
            "pass" => "pass",
            _ => "incomplete",
        }
    }
}
fn valid(p: &Path) -> bool {
    !p.as_os_str().is_empty()
        && p.components().all(|c| {
            matches!(
                c,
                std::path::Component::Normal(_) | std::path::Component::CurDir
            )
        })
}
fn parse_plan(text: &str) -> Result<Plan> {
    let mut table: toml::Table = toml::from_str(text).map_err(|e| e.to_string())?;
    for key in [
        "policy",
        "suppressions",
        "ratchet",
        "extends",
        "architecture",
        "reference",
        "override",
        "rule",
        "levels",
        "aliases",
        "scopes",
        "utilities",
        "presets",
        "forbidden_literals",
    ] {
        table.remove(key);
    }
    let defaults = table
        .remove("defaults")
        .unwrap_or_else(|| toml::Value::Table(toml::Table::new()));
    let defaults = defaults.as_table().ok_or("defaults must be a table")?;
    for key in defaults.keys() {
        if !matches!(key.as_str(), "inputs" | "timeout_ms" | "share") {
            return Err(format!("unknown defaults key {key}"));
        }
    }
    if let Some(checks) = table.get_mut("checks").and_then(toml::Value::as_table_mut) {
        for (id, row) in checks.iter_mut() {
            if row.is_array() {
                let mut fields = toml::Table::new();
                fields.insert("command".into(), row.clone());
                *row = toml::Value::Table(fields);
            }
            let fields = row
                .as_table_mut()
                .ok_or_else(|| format!("{id}: expected a check table or command array"))?;
            for (key, value) in defaults {
                fields.entry(key.clone()).or_insert_with(|| value.clone());
            }
        }
    }
    table.try_into().map_err(|e: toml::de::Error| e.to_string())
}
fn load(path: &str) -> Result<(String, Plan)> {
    let text = fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    let plan = parse_plan(&text)?;
    validate(&plan)?;
    Ok((text, plan))
}

fn validate(plan: &Plan) -> Result<()> {
    if !(1..=64).contains(&plan.jobs.unwrap_or(1)) {
        return Err("jobs must be 1..64".into());
    }
    for (id, c) in &plan.checks {
        let invalid = |a: &Vec<String>| a.first().is_none_or(|v| v.trim().is_empty());
        if id.trim().is_empty()
            || invalid(&c.command)
            || c.adapter.as_ref().is_some_and(invalid)
            || c.inputs.is_empty()
            || c.inputs.iter().any(|p| !valid(p))
            || c.mutate.iter().any(|p| {
                !valid(p)
                    || !owns(c, p)
                    || !crate::javascript(p)
                    || crate::integrity::is_test_file(&p.to_string_lossy().replace('\\', "/"))
            })
            || !valid(c.cwd())
            || c.timeout() == 0
            || (c.severity == Severity::Ratchet) != c.baseline.is_some()
        {
            return Err(format!(
                "{id}: invalid command, inputs, timeout or ratchet baseline"
            ));
        }
    }
    for id in &plan.contract_checks {
        if !plan
            .checks
            .get(id)
            .is_some_and(|c| c.severity == Severity::Error)
        {
            return Err(format!(
                "{id}: contract checks must exist and use error severity"
            ));
        }
    }
    if let Some(ci) = &plan.ci {
        ci.validate(&plan.checks)?;
    }
    Ok(())
}

fn run(args: &[String]) -> Result<(u8, Value)> {
    if args[0] == "setup" {
        return setup::run(&args[1..]);
    }
    if args[0] == "init" {
        return init::run(&args[1..]);
    }
    if args[0] == "typecheck" {
        return typecheck::run(&args[1..]);
    }
    if args[0] == "baseline" {
        return baseline::run(&args[1..]);
    }
    if args[0] == "mutate" {
        return mutation::run(&args[1..]);
    }
    let mut staged = false;
    let mut quick = false;
    let mut iter = args[1..].iter();
    let session = if args[0] == "session" {
        Some(iter.next().ok_or("missing check name")?)
    } else {
        None
    };
    let mut config = None;
    let mut base = None;
    let mut changed = vec![];
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--json" => (),
            "--staged" if !staged && session.is_none() => staged = true,
            "--quick" if !quick && session.is_none() => quick = true,
            "--base" if base.is_none() && session.is_none() && config.is_none() => {
                base = Some(iter.next().ok_or("missing base commit")?.as_str());
            }
            "--config" if config.is_none() && base.is_none() => {
                config = Some(iter.next().ok_or("missing plan")?.as_str())
            }
            "--changed" if session.is_none() => {
                let p = Path::new(iter.next().ok_or("missing path")?);
                if !valid(p) {
                    return Err("expected relative path".into());
                }
                changed.push(p)
            }
            _ => return Err(format!("unexpected argument {arg}")),
        }
    }
    if (staged || quick)
        && (config.is_some() || base.is_some() || !changed.is_empty() || staged && quick)
    {
        return Err("use --staged or --quick alone".into());
    }
    let automatic = session.is_none() && config.is_none() && base.is_none();
    if automatic && crate::git::has_head()? {
        base = Some("HEAD");
    }
    let mut contracts = vec![];
    let changes;
    let trusted = if let Some(base) = base {
        let mut diff = crate::git::changes(Path::new("."), base, staged)?;
        let commit = diff.commit;
        changes = diff.paths;
        if quick {
            changed.extend(changes.iter().map(Path::new));
        }
        let mut report = crate::integrity::inspect_changes(&mut diff.files, &diff.inventories);
        if !staged
            && report
                .findings
                .iter()
                .any(|f| f.rule.starts_with("contract/"))
            && (!automatic || crate::git::base_plan(&commit).is_ok())
        {
            let trusted: Plan = parse_plan(&crate::git::base_plan(&commit)?)?;
            if !trusted.contract_checks.is_empty() {
                (contracts, report.findings) = report
                    .findings
                    .into_iter()
                    .partition(|f| f.rule.starts_with("contract/"));
            }
        }
        if !report.errors.is_empty() || !report.findings.is_empty() {
            if automatic && !staged && Path::new("stst.toml").is_file() {
                let text = fs::read_to_string("stst.toml").map_err(|e| e.to_string())?;
                let doc: toml::Table = toml::from_str(&text).map_err(|e| e.to_string())?;
                if doc.contains_key("checks") {
                    validate(&parse_plan(&text)?)?;
                }
            }
            let (code, status) = if report.errors.is_empty() {
                (1, "fail")
            } else {
                (2, "incomplete")
            };
            return Ok((
                code,
                json!({
                    "version":1,"status":status,"phase":"integrity","base":base,
                    "findings":report.findings,"errors":report.errors,"checks":{},
                    "next":"Repair the findings in this task, then repeat the same command."
                }),
            ));
        }
        Some(commit)
    } else {
        None
    };
    let path = config.unwrap_or("stst.toml");
    let mut native = None;
    if session.is_none() && config.is_none() {
        let (code, mut result, checks) = project::native(staged)?;
        if let Some(commit) = &trusted {
            result["integrity"] = json!({"base":commit,"status":"clear"});
        }
        if staged || !checks || code == 2 {
            if (!contracts.is_empty() || !automatic && result.get("ratchet").is_none()) && !checks {
                return Err("missing trusted checks in stst.toml".into());
            }
            if !contracts.is_empty() {
                result["integrity"] = json!({"status":"unverified","changes":contracts});
            }
            return Ok((code, result));
        }
        native = Some((code, result));
    }
    let (text, mut plan) = load(path)?;
    if let Some(base) = trusted.as_deref()
        && (!automatic || !contracts.is_empty())
    {
        crate::integrity::validate_plan(base, &text)?;
    }
    if let Some(id) = session {
        return session::serve(path, &text, id, plan.checks.get(id).ok_or("unknown check")?);
    }
    let graph = graph::expand(&mut plan)?;
    let full = !contracts.is_empty() || needs_full_run(&plan, &changed);
    let (mut code, mut result) = evaluate(plan, path, &text, &changed, full)?;
    if let Some((native_code, mut v)) = native {
        code = code.max(native_code);
        result["status"] = json!(["pass", "fail", "incomplete"][code as usize]);
        for key in [
            "checked",
            "languages",
            "policy",
            "findings",
            "errors",
            "baseline",
            "ratchet",
        ] {
            if let Some(value) = v.get_mut(key) {
                result[key] = value.take();
            }
        }
    }
    result["dependencies"] = json!(graph);
    if let Some(base) = trusted {
        result["integrity"] = json!({"base":base,"status":"clear"});
        if !contracts.is_empty() {
            result["integrity"] = json!({"base":base,"status":if code==0 {"verified_by_plan"}else{"unverified"},"changes":contracts});
        }
    }
    Ok((code, result))
}

fn owns(c: &Check, p: &Path) -> bool {
    c.inputs
        .iter()
        .any(|i| i == Path::new(".") || p.starts_with(i))
}

fn needs_full_run(plan: &Plan, changed: &[&Path]) -> bool {
    changed.is_empty()
        || changed.iter().any(|p| {
            !plan
                .checks
                .values()
                .any(|c| c.severity != Severity::Off && owns(c, p))
        })
}

fn evaluate(
    plan: Plan,
    path: &str,
    text: &str,
    changed: &[&Path],
    full: bool,
) -> Result<(u8, Value)> {
    let mut results = BTreeMap::new();
    let mut tasks = vec![];
    for (id, c) in &plan.checks {
        let state = if c.severity == Severity::Off {
            "off"
        } else if !full && !changed.iter().any(|p| owns(c, p)) {
            "out_of_scope"
        } else {
            let hash = snapshot::digest(path, text, id, c)?;
            tasks.push((id, c, hash));
            continue;
        };
        results.insert(id, json!({"status":state,"severity":c.severity}));
    }
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(plan.jobs.unwrap_or(1))
        .build()
        .map_err(|e| e.to_string())?;
    let rows = pool.install(|| {
        tasks
            .par_iter()
            .map(|(id, c, key)| execution::execute(id, c, key))
            .collect::<Vec<_>>()
    });
    let empty = tasks.is_empty();
    let mut code = if empty { 2 } else { 0 };
    for ((id, c, key), row) in tasks.into_iter().zip(rows) {
        let mut item = match row {
            Ok(v) => v,
            Err(e) => json!({"status":"incomplete","reason":e}),
        };
        if snapshot::digest(path, text, id, c).as_ref() != Ok(&key) {
            item["status"] = json!("stale");
            item["reason"] = json!("inputs changed, rerun verification")
        }
        item["snapshot"] = json!(key);
        item["severity"] = json!(c.severity);
        item["inputs"] = json!(c.inputs);
        item["cwd"] = json!(c.cwd());
        item["program"] = json!(c.command[0]);
        if let (Some(n), Some(b)) = (item["count"].as_u64(), c.baseline) {
            item["next_baseline"] = json!(n.min(b));
        }
        code = code.max(match item["status"].as_str() {
            Some("pass" | "warning") => 0,
            Some("fail") => 1,
            _ => 2,
        });
        results.insert(id, item);
    }
    let status = ["pass", "fail", "incomplete"][code as usize];
    if empty {
        return Ok((
            2,
            json!({"version":1,"plan":path,"status":status,"checks":results,"reason":"no enabled checks, enable at least one check"}),
        ));
    }
    Ok((
        code,
        json!({"version":1,"status":status,"plan":path,"scope":if full{"full"}else{"focused"},"checks":results}),
    ))
}

pub(super) fn cli(args: &[String]) -> ExitCode {
    let (code, v) =
        run(args).unwrap_or_else(|e| (2, json!({"version":1,"status":"incomplete","reason":e})));
    if !v.is_null() {
        if args
            .iter()
            .take_while(|s| *s != "--")
            .any(|s| s == "--json")
            || args[0] == "session"
        {
            println!("{v}")
        } else if args[0] == "verify" {
            project::brief(&v);
        } else if args[0] == "setup" {
            setup::print(&v);
        } else if args[0] == "init" {
            if let Some(labels) = v["detected"].as_object() {
                for (name, summary) in labels {
                    let enabled = v["selected"].as_array().unwrap().iter().any(|s| s == name);
                    eprintln!(
                        "[{}] {name}  {}",
                        if enabled { "x" } else { " " },
                        summary.as_str().unwrap_or_default()
                    );
                }
                if v["status"] == "preview" {
                    eprintln!("Choose sections with stst init --base <names> (comma-separated).");
                }
            }
            if v["status"] == "preview"
                && let Some(text) = v["config"].as_str()
            {
                print!("{text}");
            }
            if v["status"] != "preview" {
                eprintln!(
                    "{}",
                    v["next"]
                        .as_str()
                        .or(v["reason"].as_str())
                        .unwrap_or_default()
                );
            }
            if code == 0 && v["status"] != "cancelled" {
                eprintln!("Preview shared agent instructions with stst setup agents --dry-run.");
            }
        } else {
            println!("{v:#}")
        }
    }
    ExitCode::from(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rust_snapshot_covers_compiled_examples_and_policy_fixtures() {
        let (text, plan) = load("stst.toml").unwrap();
        let mut files = std::collections::BTreeSet::new();
        snapshot::digest_with(
            "stst.toml",
            &text,
            "rust",
            &plan.checks["rust"],
            |path, _| {
                files.insert(path);
            },
        )
        .unwrap();
        for path in [
            ".github/workflows/ci.yml",
            "examples/native.rs",
            "examples/team.toml",
            "examples/presets/services.toml",
            "skills/stst-mode/SKILL.md",
            "skills/stst-review/SKILL.md",
            "skills/stst-correct/SKILL.md",
        ] {
            assert!(
                files.contains(Path::new(path)),
                "add {path} to checks.rust.inputs in stst.toml"
            );
        }
    }

    #[test]
    fn shared_files_reach_every_declared_consumer() {
        let p:Plan=toml::from_str("[checks.a]\ncommand=['a']\ninputs=['a','shared']\n[checks.b]\ncommand=['b']\ninputs=['b','shared']").unwrap();
        let shared = Path::new("shared/type.ts");
        assert!(p.checks.values().all(|c| owns(c, shared)));
        assert!(!owns(&p.checks["a"], Path::new("another")));
        assert!(needs_full_run(&p, &[shared, Path::new("lockfile")]));
        assert!(!needs_full_run(&p, &[shared]));
    }
}

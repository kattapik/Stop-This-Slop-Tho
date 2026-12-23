mod baseline;
mod ci;
mod execution;
mod graph;
mod impact;
mod init;
mod mutation;
mod performance;
mod profile;
mod project;
mod proof;
mod proof_files;
mod ratchet;
mod references;
mod repair;
mod replay;
mod rule;
mod session;
mod setup;
mod snapshot;
mod staged_cache;
mod suite;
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
    #[serde(default, deserialize_with = "profile::read")]
    proof: BTreeMap<String, Check>,
    #[serde(default)]
    replay: BTreeMap<String, replay::Replay>,
    checks: BTreeMap<String, Check>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Check {
    #[serde(skip)]
    bundled: Option<profile::Runner>,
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
    #[serde(default)]
    proof_sources: Vec<PathBuf>,
    #[serde(default)]
    proof_tests: Vec<PathBuf>,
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
    if (table.contains_key("proof") || table.contains_key("replay"))
        && !table.contains_key("checks")
    {
        table.insert("checks".into(), toml::Value::Table(toml::Table::new()));
    }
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
    let mut suites = std::collections::BTreeSet::new();
    if let Some(checks) = table.get_mut("checks").and_then(toml::Value::as_table_mut) {
        for (id, row) in checks.iter_mut() {
            if let Some(suite) = row.get("suite") {
                if row.as_table().is_none_or(|t| t.len() != 1) || suite.as_str() != Some(id) {
                    return Err(format!(
                        "{id}: use only suite = \"{id}\" to select the matching proof runner"
                    ));
                }
                suites.insert(id.to_owned());
                continue;
            }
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
        checks.retain(|id, _| !suites.contains(id));
    }
    let mut plan: Plan = table
        .try_into()
        .map_err(|e: toml::de::Error| e.to_string())?;
    for id in suites {
        let mut check = plan
            .proof
            .get(&id)
            .ok_or_else(|| format!("missing proof.{id}"))?
            .clone();
        if !matches!(
            check.bundled,
            Some(profile::Runner::Node | profile::Runner::Pytest | profile::Runner::Unittest)
        ) {
            return Err(format!("{id}: use an explicit command for this runner"));
        }
        check.proof_sources.clear();
        check.proof_tests.clear();
        plan.checks.insert(id, check);
    }
    Ok(plan)
}
fn load(path: &str) -> Result<(String, Plan)> {
    let text = fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    let plan = parse_plan(&text)?;
    validate(&plan)?;
    Ok((text, plan))
}

fn validate(plan: &Plan) -> Result<()> {
    validate_checks(plan)?;
    if let Some(ci) = &plan.ci {
        ci.validate(&plan.checks)?;
    }
    Ok(())
}

fn validate_checks(plan: &Plan) -> Result<()> {
    if !(1..=64).contains(&plan.jobs.unwrap_or(1)) {
        return Err("jobs must be 1..64".into());
    }
    for (id, c) in &plan.checks {
        proof::validate(c).map_err(|e| format!("{id}: {e}"))?;
        if !c.proof_tests.is_empty() && plan.proof.contains_key(id) {
            return Err(format!("duplicate proof check {id}"));
        }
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
    replay::validate(plan)
}

fn run(args: &[String]) -> Result<(u8, Value)> {
    if matches!(args[0].as_str(), "preserve" | "prove" | "challenge") {
        return proof::run(args);
    }
    if args[0] == "replay" {
        return replay::run(args);
    }
    if args[0] == "repair" {
        return repair::run(args);
    }
    if args[0] == "rule" {
        return rule::run(&args[1..]);
    }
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
    let mut impact = false;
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
            "--impact" if !impact && session.is_none() => impact = true,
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
    let mut changes = vec![];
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
            let mut integrity = json!({"base":commit,"status":status});
            if !contracts.is_empty() {
                integrity["changes"] = json!(contracts);
            }
            let evidence = impact.then(|| {
                impact::Request {
                    staged,
                    changes: Some(&changes),
                    focus: &changed,
                }
                .pending(
                    if contracts.is_empty() {
                        &report.findings
                    } else {
                        &contracts
                    },
                    "integrity_blocked",
                )
            });
            return Ok(impact::attach(
                (
                    code,
                    json!({
                        "version":1,"status":status,"phase":"integrity","base":base,
                        "integrity":integrity,
                        "findings":report.findings,"errors":report.errors,"checks":{},
                        "next":"Repair the findings in this task, then repeat the same command."
                    }),
                ),
                evidence,
            ));
        }
        Some(commit)
    } else {
        None
    };
    let path = config.unwrap_or("stst.toml");
    let request = impact.then_some(impact::Request {
        staged,
        changes: trusted.as_ref().map(|_| changes.as_slice()),
        focus: &changed,
    });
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
                result["integrity"] =
                    json!({"base":trusted,"status":"unverified","changes":contracts});
            }
            let evidence = request.map(|r| {
                r.pending(
                    &contracts,
                    if staged {
                        "index_only"
                    } else if checks {
                        "source_incomplete"
                    } else {
                        "sources_only"
                    },
                )
            });
            return Ok(impact::attach((code, result), evidence));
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
    let graph = graph::Graph::new(Some(&plan), &graph::Workspace::default())?;
    let mut evidence =
        request.map(|r| r.analyze(&graph, Some(&plan), &contracts, &[], "full_plan"));
    graph.expand(&mut plan)?;
    let full = !contracts.is_empty() || needs_full_run(&plan, &changed);
    if let Some(Ok(row)) = &mut evidence {
        row["selection"] = json!(if !contracts.is_empty() {
            "contract_checks"
        } else if !full {
            "matched_inputs"
        } else if !changed.is_empty() {
            "unknown_input"
        } else {
            "full_plan"
        });
    }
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
    result["dependencies"] = json!(graph.edges);
    if let Some(base) = trusted {
        result["integrity"] = json!({"base":base,"status":"clear"});
        if !contracts.is_empty() {
            result["integrity"] = json!({"base":base,"status":if code==0 {"verified_by_plan"}else{"unverified"},"changes":contracts});
        }
    }
    Ok(impact::attach((code, result), evidence))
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
    let (code, mut v) =
        run(args).unwrap_or_else(|e| (2, json!({"version":1,"status":"incomplete","reason":e})));
    if matches!(
        args[0].as_str(),
        "preserve" | "prove" | "challenge" | "replay"
    ) && v.get("action").is_none()
    {
        v["action"] = json!(args[0]);
        if args[0] == "replay" {
            v["rule"] = json!("replay/incomplete");
        } else {
            v["trials"] = json!({});
            v["rule"] = json!("proof/incomplete");
        }
        v["next"] = json!(
            "Check the base revision and run stst context --checks to inspect the local plan."
        );
    }
    if args[0] == "verify" {
        project::summarize(&mut v, args.iter().any(|arg| arg == "--staged"));
    }
    if !v.is_null() {
        if args
            .iter()
            .take_while(|s| *s != "--")
            .any(|s| s == "--json")
            || args[0] == "session"
        {
            println!("{v}")
        } else if matches!(args[0].as_str(), "preserve" | "prove" | "challenge") {
            proof::print(&v);
        } else if args[0] == "replay" {
            replay::print(&v);
        } else if args[0] == "repair" {
            repair::print(&v);
        } else if args[0] == "rule" {
            rule::print(&v);
        } else if args[0] == "verify" {
            project::brief(&v);
            impact::print(&v);
        } else if args[0] == "setup" {
            setup::print(&v);
        } else if args[0] == "init" {
            for row in v["runners"].as_array().into_iter().flatten() {
                let id = row["id"].as_str().unwrap_or_default();
                if row["status"] == "configured" {
                    eprintln!("  Proof {id}  |  after committing the plan, run stst preserve {id}");
                } else if let Some(reason) = row["reason"].as_str() {
                    eprintln!("  Proof {id} unavailable  |  {reason}");
                }
            }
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

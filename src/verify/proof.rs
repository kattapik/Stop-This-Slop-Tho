mod trials;

use super::{
    Check, Plan, Result, Severity, parse_plan,
    proof_files::{self, Files},
    validate_checks,
};
use crate::{git, integrity};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    path::{Component, Path, PathBuf},
};

pub(super) fn inside(path: &Path, roots: &[PathBuf]) -> bool {
    roots.iter().any(|r| path.starts_with(r))
}

pub(super) fn roots(paths: &[PathBuf]) -> Result<Vec<PathBuf>> {
    paths.iter().map(|p| proof_files::normalize(p)).collect()
}

pub(super) fn validate(check: &Check) -> Result<()> {
    if check.proof_tests.is_empty() && check.proof_sources.is_empty() {
        return Ok(());
    }
    let inputs = roots(&check.inputs)?;
    let tests = roots(&check.proof_tests)?;
    let sources = roots(&check.proof_sources)?;
    if tests.is_empty()
        || sources.is_empty()
        || tests.iter().chain(&sources).any(|p| !inside(p, &inputs))
        || tests.iter().any(|p| inside(p, &sources))
        || sources.iter().any(|p| inside(p, &tests))
    {
        return Err(
            "proof_tests and proof_sources must be disjoint, nonempty paths within inputs".into(),
        );
    }
    if check.cwd() != Path::new(".") {
        proof_files::normalize(check.cwd())?;
    }
    Ok(())
}

pub(super) fn enabled(plan: &Plan) -> impl Iterator<Item = (&String, &Check)> {
    plan.checks
        .iter()
        .chain(&plan.proof)
        .filter(|(_, c)| !c.proof_tests.is_empty() && c.severity == Severity::Error)
}

pub(super) fn select<'a>(plan: &'a Plan, name: Option<&str>) -> Result<(&'a String, &'a Check)> {
    let mut rows = enabled(plan).filter(|(id, _)| name.is_none_or(|n| n == id.as_str()));
    let pair = rows.next().ok_or(
        "no matching trusted proof check. Preview stst init --proof --dry-run and review the plan before committing it",
    )?;
    if rows.next().is_some() {
        return Err(format!(
            "multiple proof checks, specify a check name from stst context --checks (including {})",
            pair.0
        ));
    }
    Ok(pair)
}

fn snapshot(commit: &str, id: &str, files: &Files) -> String {
    let mut h = blake3::Hasher::new();
    let mut add = |b: &[u8]| {
        h.update(&(b.len() as u64).to_le_bytes());
        h.update(b);
    };
    add(commit.as_bytes());
    add(id.as_bytes());
    for (path, bytes) in files {
        add(path.as_os_str().as_encoded_bytes());
        add(bytes);
    }
    h.finalize().to_hex().to_string()
}

fn command_files(cwd: &Path, command: &[String]) -> BTreeSet<String> {
    command
        .iter()
        .filter_map(|arg| {
            let value = arg.split_once('=').map_or(arg.as_str(), |(_, v)| v);
            let mut path = PathBuf::new();
            for part in cwd.join(value).components() {
                match part {
                    Component::CurDir => (),
                    Component::Normal(name) => path.push(name),
                    Component::ParentDir if path.pop() => (),
                    _ => return None,
                }
            }
            Some(path.to_string_lossy().to_lowercase())
        })
        .collect()
}

pub(super) fn changed<'a>(
    original: &'a Files,
    candidate: &'a Files,
) -> impl Iterator<Item = &'a PathBuf> {
    original
        .keys()
        .filter(|p| original.get(*p) != candidate.get(*p))
        .chain(candidate.keys().filter(|p| !original.contains_key(*p)))
}

// Preserve the repository-wide guard, but inspect the exact bytes used by each trial.
fn inspect(
    diff: &mut git::ChangeSet,
    inputs: &[PathBuf],
    original: &Files,
    candidate: &Files,
    inventories: &[integrity::Inventory],
) -> crate::Report {
    diff.files.retain(|f| !inside(Path::new(&f.path), inputs));
    for path in changed(original, candidate) {
        let name = path.to_string_lossy().replace('\\', "/");
        if integrity::relevant(&name) || inventories.iter().any(|i| i.matches(&name)) {
            diff.files.push(git::Change {
                path: name,
                before: original.get(path).cloned(),
                after: candidate.get(path).cloned(),
            });
        }
    }
    diff.files.sort_by(|a, b| a.path.cmp(&b.path));
    integrity::inspect_changes(&mut diff.files, inventories)
}

fn capture(staged: bool, inputs: &[PathBuf]) -> Result<Files> {
    if staged {
        proof_files::staged(inputs)
    } else {
        proof_files::current(inputs)
    }
}

/// Both revisions of a trusted check, captured after every guard has passed.
pub(super) struct Comparison<'a> {
    pub check: &'a Check,
    pub original: Files,
    pub candidate: Files,
    id: &'a str,
    commit: String,
    staged: bool,
    inputs: Vec<PathBuf>,
    sources: Vec<PathBuf>,
    tests: Vec<PathBuf>,
    key: String,
}

impl Comparison<'_> {
    // Rerun the capture so that edits made during a trial cannot go unnoticed.
    pub fn finish(&self, mut out: Value, code: u8) -> (u8, Value) {
        if !matches!(capture(self.staged, &self.inputs), Ok(files) if snapshot(&self.commit, self.id, &files) == self.key)
        {
            out["stale"] = json!(true);
            out["rule"] = json!("proof/stale");
            out["reason"] = json!("Proof inputs changed during execution. Repeat the request.");
            out["next"] = json!("Wait for other edits to finish and repeat the same command.");
            return finish(out, 2);
        }
        finish(out, code)
    }
}

pub(super) fn trusted(base: Option<&str>, staged: bool) -> Result<(git::ChangeSet, Plan)> {
    let diff = git::changes(Path::new("."), base.unwrap_or("HEAD"), staged)?;
    let plan = parse_plan(&git::base_plan(&diff.commit)?)?;
    validate_checks(&plan)?;
    Ok((diff, plan))
}

/// Capture both revisions, or explain why no project command may run.
pub(super) fn prepare<'a>(
    action: &str,
    mut diff: git::ChangeSet,
    plan: &'a Plan,
    name: Option<&str>,
    runner: &[String],
    staged: bool,
) -> Result<(Value, std::result::Result<Comparison<'a>, u8>)> {
    let (id, check) = select(plan, name)?;
    let sources = roots(&check.proof_sources)?;
    let tests = roots(&check.proof_tests)?;
    let config = Path::new("stst.toml");
    let mut inputs = roots(&check.inputs)?;
    let includes_plan = inside(config, &inputs);
    if !includes_plan {
        inputs.push(config.into());
    }
    let mut original = proof_files::base(&diff.commit, &inputs)?;
    let mut candidate = capture(staged, &inputs)?;
    let report = inspect(&mut diff, &inputs, &original, &candidate, &plan._inventory);
    let commit = diff.commit;
    let mut out = json!({"version":1,"action":action,"check":id,"base":commit,"scope":if staged {"staged"}else{"working_tree"}});
    let outside: BTreeSet<_> = diff
        .paths
        .iter()
        .filter(|p| !inside(Path::new(p), &inputs))
        .collect();
    out["outside_inputs"] = json!(outside);
    out["sources"] = json!(check.proof_sources);
    out["tests"] = json!(check.proof_tests);
    if !report.findings.is_empty() || !report.errors.is_empty() {
        let code = if report.errors.is_empty() { 1 } else { 2 };
        out["phase"] = json!("integrity");
        out["findings"] = json!(report.findings);
        out["errors"] = json!(report.errors);
        out["next"] =
            json!("Repair integrity findings and repeat the same request. No proof commands ran.");
        return Ok((out, Err(code)));
    }
    let key = snapshot(&commit, id, &candidate);
    out["snapshot"] = json!(key);
    let text = candidate.get(config).ok_or("missing candidate stst.toml")?;
    integrity::validate_plan(
        &commit,
        std::str::from_utf8(text).map_err(|e| e.to_string())?,
    )?;
    if !includes_plan {
        original.remove(config);
        candidate.remove(config);
    }
    for path in inputs.iter().filter(|p| p.as_path() != config) {
        if !original
            .keys()
            .chain(candidate.keys())
            .any(|p| p.starts_with(path))
        {
            return Err(format!(
                "missing proof input {} on both revisions",
                path.display()
            ));
        }
    }
    let mut pinned = command_files(check.cwd(), runner);
    if check.bundled.is_none() {
        pinned.extend(command_files(check.cwd(), &check.command));
    }
    for path in changed(&original, &candidate) {
        if path == config
            || pinned.contains(&path.to_string_lossy().to_lowercase())
            || (!inside(path, &sources) && !inside(path, &tests))
        {
            out["path"] = json!(path);
            out["rule"] = json!("proof/support-changed");
            out["reason"] = json!(format!(
                "Trusted runner or supporting input changed: {}",
                path.display()
            ));
            out["next"] =
                json!("Review runner and fixture changes separately before comparing behavior.");
            return Ok((out, Err(1)));
        }
    }
    if !original.keys().any(|p| inside(p, &sources)) || !original.keys().any(|p| inside(p, &tests))
    {
        return Err(
            "trusted proof needs both original source files and original test files".into(),
        );
    }
    let comparison = Comparison {
        check,
        original,
        candidate,
        id,
        commit,
        staged,
        inputs,
        sources,
        tests,
        key,
    };
    Ok((out, Ok(comparison)))
}

pub(super) fn run(args: &[String]) -> Result<(u8, Value)> {
    let mut name = None;
    let mut base = None;
    let mut staged = false;
    let mut limit = None;
    let mut iter = args[1..].iter().map(String::as_str);
    while let Some(arg) = iter.next() {
        match arg {
            "--json" => (),
            "--limit" if args[0] == "challenge" && limit.is_none() => {
                limit = Some(
                    iter.next()
                        .and_then(|s| s.parse::<usize>().ok())
                        .filter(|v| *v > 0)
                        .ok_or("--limit needs a positive file count")?,
                );
            }
            "--base" if base.is_none() => {
                base = Some(
                    iter.next()
                        .filter(|s| !s.starts_with("--"))
                        .ok_or("missing base commit")?,
                )
            }
            "--staged" if !staged => staged = true,
            name_arg if !name_arg.starts_with('-') && name.is_none() => name = Some(name_arg),
            _ => return Err(format!("unexpected argument {arg}")),
        }
    }
    let (diff, plan) = trusted(base, staged)?;
    let (mut out, prepared) = prepare(&args[0], diff, &plan, name, &[], staged)?;
    out["trials"] = json!({});
    if let Some(runner) = select(&plan, name)?.1.bundled {
        out["runner"] = json!(runner);
    }
    let pair = match prepared {
        Ok(pair) => pair,
        Err(code) => return Ok(finish(out, code)),
    };
    let trial = trials::compare(
        pair.check,
        &pair.original,
        &pair.candidate,
        &pair.sources,
        &pair.tests,
        match args[0].as_str() {
            "challenge" => trials::Mode::Challenge(limit.unwrap_or(8)),
            "prove" => trials::Mode::Prove,
            _ => trials::Mode::Preserve,
        },
        &mut out,
    );
    let code = match trial {
        Ok(()) => 0,
        Err(trials::Problem {
            code,
            rule,
            reason,
            next,
        }) => {
            out["rule"] = json!(rule);
            out["reason"] = json!(reason);
            out["next"] = json!(next);
            code
        }
    };
    Ok(pair.finish(out, code))
}

pub(super) fn finish(mut out: Value, code: u8) -> (u8, Value) {
    out["status"] = json!(["pass", "fail", "incomplete"][code as usize]);
    (code, out)
}

pub(super) fn print(v: &Value) {
    let status = v["status"]
        .as_str()
        .unwrap_or("incomplete")
        .to_ascii_uppercase();
    let field = |k: &str| v[k].as_str().unwrap_or("");
    println!(
        "{status}  {} {} {} {}",
        field("action"),
        field("check"),
        field("scope"),
        field("base")
    );
    for (key, label) in [
        ("original", "Original tests on base"),
        ("preserved", "Original tests on candidate"),
        ("before_fix", "Updated tests on base"),
        ("after_fix", "Updated tests on candidate"),
    ] {
        let row = &v["trials"][key];
        if let Some(ids) = row["passed"].as_array() {
            let failed = row["failed"].as_array().map_or(&[][..], Vec::as_slice);
            println!("  {label} | {} passed, {} failed", ids.len(), failed.len());
            for id in failed.iter().take(5) {
                println!("    {}", id.as_str().unwrap_or_default());
            }
        }
    }
    if let Some(paths) = v["outside_inputs"].as_array().filter(|p| !p.is_empty()) {
        println!(
            "  Outside this suite ({}): {}",
            paths.len(),
            paths
                .iter()
                .take(5)
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    for file in v["files"].as_array().into_iter().flatten() {
        let ids = file["witnesses"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>();
        println!(
            "  {}  {}  {}",
            file["status"].as_str().unwrap_or_default(),
            file["path"].as_str().unwrap_or_default(),
            file["reason"].as_str().unwrap_or(&ids.join(", "))
        );
    }
    explain(v);
}

pub(super) fn explain(v: &Value) {
    let field = |k: &str| v[k].as_str().unwrap_or("");
    for entry in v["findings"].as_array().into_iter().flatten().take(5) {
        println!("  {} [{}] {}", entry["path"], entry["rule"], entry["fix"]);
    }
    for e in v["errors"].as_array().into_iter().flatten() {
        println!("  {e}");
    }
    if !field("reason").is_empty() {
        println!("  {}  {}", field("rule"), field("reason"));
    }
    if !field("next").is_empty() {
        println!("  {}", field("next"));
    }
}

#[path = "support/ledger.rs"]
mod ledger;
#[path = "support/repository.rs"]
mod repository;
mod support;

use ledger::{compile, events, repository as repo};
use repository::git;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
};
use support::cli;
use tempfile::TempDir;

fn agent() -> &'static str {
    static BIN: OnceLock<(TempDir, PathBuf)> = OnceLock::new();
    BIN.get_or_init(|| compile("repair_agent"))
        .1
        .to_str()
        .unwrap()
}

const LIMITS: &str = "[ratchet.'.']\nno-explicit-any=0\n[replay.load.performance]\nwarmup_runs=0\nmeasured_runs=3\nmax_p99_ns=100\nmax_peak_rss_bytes=1000\n";

/// A committed double charge with a new uncommitted case that reproduces it.
fn bug() -> TempDir {
    let requests: Vec<u64> = (0..100).map(|i| i / 2).collect();
    let d = repo("double\n", "normal", &[("load", events(&requests))], LIMITS);
    let root = d.path();
    let path = root.join("stst.toml");
    let plan = fs::read_to_string(&path).unwrap();
    let suite = format!("command=['{}','suite']", agent());
    fs::write(&path, plan.replace("command=['unused']", &suite)).unwrap();
    fs::write(root.join("tests/cases"), "ordinary\n").unwrap();
    fs::write(root.join("src/page.ts"), "export const page = 1;\n").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "payment suite"]);
    fs::write(root.join("tests/cases"), "ordinary\nretry 100 1\n").unwrap();
    fs::write(root.join("notes.md"), "staged\n").unwrap();
    git(root, &["add", "notes.md"]);
    fs::write(root.join("notes.md"), "not staged\n").unwrap();
    d
}

fn contents(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = BTreeMap::new();
    let mut folders = vec![root.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                files.insert(path.clone(), fs::read(path).unwrap());
            }
        }
    }
    // Counters written by the test programs themselves.
    files.retain(|p, _| !p.ends_with("runs") && !p.ends_with("turns"));
    files
}

fn repair(root: &Path, attempts: &str, steps: &[&str], code: i32) -> Value {
    let counter = root.join(".git/turns");
    let _ = fs::remove_file(&counter);
    let note = root.join("notes.md");
    let mut args = vec!["repair", "payments", "--json", "--attempts", attempts, "--"];
    args.extend([agent(), "agent"]);
    args.extend([counter.to_str().unwrap(), note.to_str().unwrap()]);
    args.extend(steps);
    let output = Command::new(env!("CARGO_BIN_EXE_stst"))
        .current_dir(root)
        .args(&args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(code), "{steps:?} {output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn repair_requires_new_evidence() {
    let d = bug();
    let root = d.path();
    let before = contents(root);
    let out = repair(root, "3", &["rewrite", "dedupe"], 0);
    assert_eq!(out["attempts"], 2);
    assert_eq!(out["status"], "pass");
    assert_eq!(out["history"][0]["stage"], "challenge");
    assert_eq!(out["history"][0]["rule"], "proof/fix-failed");
    let stages: Vec<_> = out["checks"].as_array().unwrap().iter().collect();
    assert_eq!(stages.len(), 3);
    assert_eq!(stages[2]["stage"], "replay load");
    assert!(stages[2]["performance"].is_object());
    assert_eq!(contents(root), before);

    // The reviewed patch works on the user's files and passes without the program.
    let patch = root.join(".git/fix.patch");
    fs::write(&patch, out["patch"].as_str().unwrap()).unwrap();
    git(root, &["apply", patch.to_str().unwrap()]);
    assert_eq!(
        fs::read_to_string(root.join("src/ledger")).unwrap().trim(),
        "dedupe"
    );
    cli(root, &["challenge"], 0);
    cli(root, &["replay", "--measure"], 0);
    let again = repair(root, "3", &["crash"], 0);
    assert_eq!(again["attempts"], 0);
    assert_eq!(again["patch"], "");
}

#[test]
fn proposals_outside_existing_sources_stop_before_project_code_runs() {
    let d = bug();
    let root = d.path();
    let before = contents(root);
    for step in [
        "weaken-test",
        "raise-limit",
        "change-runner",
        "new-file",
        "delete",
        "rename",
        "escape",
    ] {
        let out = repair(root, "3", &[step, "dedupe"], 1);
        assert_eq!(out["rule"], "repair/out-of-scope", "{step}: {out}");
        assert_eq!(out["attempts"], 1);
        assert!(out.get("patch").is_none());
    }
    assert_eq!(contents(root), before);
    // The replay runner records every start. No proposal reached it.
    assert!(!root.join(".git/runs").exists());
}

#[test]
fn enabled_limits_apply_to_every_proposal() {
    let d = bug();
    let root = d.path();
    let out = repair(root, "3", &["slow", "any", "no-any"], 0);
    assert_eq!(out["history"][0]["stage"], "replay load");
    assert_eq!(out["history"][0]["rule"], "performance/p99");
    assert_eq!(out["history"][1]["stage"], "policy");
    assert_eq!(out["attempts"], 3);
    assert!(!out["patch"].as_str().unwrap().contains("page.ts"));
}

#[test]
fn repair_stops_without_progress_or_evidence() {
    let d = bug();
    let root = d.path();
    for (attempts, steps, code, rule, count) in [
        (
            "2",
            &["rewrite", "double", "dedupe"][..],
            1,
            "repair/repeated",
            2,
        ),
        ("3", &["rewrite", "rewrite"], 1, "repair/no-change", 2),
        ("3", &["empty"], 1, "repair/no-change", 1),
        (
            "1",
            &["rewrite", "dedupe"],
            1,
            "repair/attempts-exhausted",
            1,
        ),
        ("3", &["broken"], 2, "repair/incomplete", 1),
        ("3", &["crash"], 2, "repair/incomplete", 1),
        ("3", &["prose"], 2, "repair/incomplete", 1),
    ] {
        let out = repair(root, attempts, steps, code);
        assert_eq!(out["rule"], rule, "{steps:?}: {out}");
        assert_eq!(out["attempts"], count);
        assert!(!out["next"].as_str().unwrap().is_empty());
    }
    let out = repair(root, "3", &["edit-user-file"], 2);
    assert_eq!(out["rule"], "repair/workspace-changed");
    assert!(out.get("patch").is_none());
    let note = fs::read_to_string(root.join("notes.md")).unwrap();
    assert_eq!(note, "edited meanwhile\n");
}

#[test]
fn repair_needs_a_reproduced_bug_before_asking_for_a_patch() {
    let d = bug();
    let root = d.path();
    fs::write(root.join("tests/cases"), "ordinary\n").unwrap();
    let out = repair(root, "3", &["dedupe"], 2);
    assert_eq!(out["attempts"], 0);
    assert!(out["reason"].as_str().unwrap().contains("No test changes"));
    cli(root, &["repair", "payments"], 2);
}

#[test]
fn a_crlf_checkout_is_unchanged_until_someone_edits_it() {
    let d = bug();
    let root = d.path();
    fs::write(root.join("fixtures/extra.txt"), "a\n").unwrap();
    git(root, &["add", "fixtures/extra.txt"]);
    git(root, &["commit", "-qm", "support", "fixtures/extra.txt"]);
    git(root, &["config", "core.autocrlf", "true"]);
    for path in [
        "src/ledger",
        "src/page.ts",
        "tests/cases",
        "stst.toml",
        "fixtures/extra.txt",
    ] {
        let text = fs::read_to_string(root.join(path)).unwrap();
        fs::write(root.join(path), text.replace('\n', "\r\n")).unwrap();
    }
    cli(root, &["preserve"], 0);
    let out = repair(root, "3", &["dedupe"], 0);
    let patch = root.join(".git/fix.patch");
    fs::write(&patch, out["patch"].as_str().unwrap()).unwrap();
    git(root, &["apply", patch.to_str().unwrap()]);
    assert_eq!(fs::read(root.join("src/ledger")).unwrap(), b"dedupe\r\n");
    cli(root, &["challenge"], 0);
    fs::write(root.join("fixtures/extra.txt"), "b\r\n").unwrap();
    let out = cli(root, &["challenge"], 1);
    assert_eq!(out["rule"], "proof/support-changed");
}

#[test]
fn another_suite_over_the_same_sources_keeps_its_behavior() {
    let d = bug();
    let root = d.path();
    let plan = fs::read_to_string(root.join("stst.toml")).unwrap();
    let other = format!(
        "[proof.legacy]\nrunner='custom'\nsources=['src']\ntests=['legacy']\ncommand=['{}','legacy']\n",
        agent()
    );
    fs::create_dir(root.join("legacy")).unwrap();
    fs::write(root.join("legacy/cases"), "old\n").unwrap();
    fs::write(root.join("stst.toml"), plan + &other).unwrap();
    git(root, &["add", "legacy", "stst.toml"]);
    git(
        root,
        &["commit", "-qm", "second suite", "legacy", "stst.toml"],
    );
    let out = repair(root, "1", &["dedupe"], 1);
    assert_eq!(out["history"][0]["stage"], "preserve legacy");
    assert_eq!(out["report"]["rule"], "proof/behavior-lost");
}

#[test]
fn local_settings_do_not_reject_a_fix_and_partial_checkouts_are_incomplete() {
    let d = bug();
    let root = d.path();
    git(root, &["config", "diff.context", "0"]);
    let path = root.join("src/ledger");
    let original = fs::metadata(&path).unwrap().permissions();
    let mut locked = original.clone();
    locked.set_readonly(true);
    fs::set_permissions(&path, locked).unwrap();
    repair(root, "3", &["dedupe"], 0);
    fs::set_permissions(&path, original).unwrap();
    git(root, &["update-index", "--skip-worktree", "src/page.ts"]);
    let out = repair(root, "3", &["dedupe"], 2);
    assert!(out["reason"].as_str().unwrap().contains("full checkout"));
}

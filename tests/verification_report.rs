#[path = "support/repository.rs"]
mod repository;
mod support;

use repository::git;
use serde_json::json;
use std::{fs, path::Path, process::Command};
use support::cli;

fn text(root: &Path, args: &[&str], code: i32) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_stst"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(code), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn staged_report_distinguishes_index_checks_from_the_project_plan() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    git(root, &["init", "-q"]);
    fs::write(
        root.join("stst.toml"),
        "[checks.unit]\ncommand=['missing-stst-tool']\ninputs=['price.test.js']",
    )
    .unwrap();
    let path = root.join("price.test.js");
    let original = "test('price',()=>expect(total()).toBe(85));";
    fs::write(&path, original).unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);
    let args = ["verify", "--staged"];
    fs::write(&path, original.replace("toBe(85)", "toBeDefined()")).unwrap();
    git(root, &["add", "."]);
    fs::write(&path, original).unwrap();
    let blocked = cli(root, &args, 1);
    assert_eq!(blocked["scope"], "staged");
    assert_eq!(blocked["summary"]["integrity"]["status"], "fail");
    assert_eq!(blocked["summary"]["project_commands"], "blocked_integrity");
    assert_eq!(blocked["summary"]["checks"]["pass"], 0);
    assert!(text(root, &args, 1).contains("blocked by integrity"));

    fs::write(&path, format!("{original}\nconst value = 1;")).unwrap();
    git(root, &["add", "."]);
    fs::write(&path, "debugger;").unwrap();
    let clean = cli(root, &args, 0);
    let summary = &clean["summary"];
    assert_eq!(summary["integrity"]["status"], "clear");
    assert_eq!(summary["integrity"]["base"], clean["integrity"]["base"]);
    assert_eq!(summary["project_commands"], "not_run_staged");
    assert_eq!(summary["checks"]["total"], 0);
    let report = text(root, &args, 0);
    assert!(report.contains("staged changes") && report.contains("Project commands not run"));
    assert!(report.contains("stst verify"));
}

#[test]
fn focused_summary_separates_failures_warnings_incomplete_and_skipped_checks() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    fs::write(root.join("a"), "one\n").unwrap();
    fs::write(root.join("b"), "two\n").unwrap();
    fs::write(
        root.join("stst.toml"),
        r#"[defaults]
inputs = ["a"]
[checks]
good = ["git", "--version"]
bad = ["git", "diff", "--no-index", "a", "b"]
missing = ["missing-stst-tool"]
[checks.lint]
command = ["git", "diff", "--no-index", "--stat", "a", "b"]
severity = "warn"
[checks.other]
command = ["git", "--version"]
inputs = ["b"]
[checks.disabled]
command = ["git", "--version"]
severity = "off"
"#,
    )
    .unwrap();
    let args = ["verify", "--changed", "a"];
    let result = cli(root, &args, 2);
    assert_eq!(
        result["summary"]["checks"],
        json!({"total":6, "pass":1, "fail":1, "warning":1, "incomplete":1, "off":1, "out_of_scope":1})
    );
    assert_eq!(result["summary"]["integrity"]["status"], "not_run");
    let report = text(root, &args, 2);
    assert!(
        report.contains("1 out of scope") && report.contains("1 off"),
        "{report}"
    );
    let focused = cli(root, &["verify", "--changed", "b"], 0);
    assert_eq!(focused["summary"]["checks"]["out_of_scope"], 4);
    assert!(focused["next"].as_str().unwrap().contains("stst verify"));
}

#[test]
fn changed_inputs_invalidate_an_otherwise_passing_command() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    fs::write(root.join("input"), "contents\n").unwrap();
    fs::write(root.join("record"), "unchanged\n").unwrap();
    fs::write(
        root.join("stst.toml"),
        r#"[checks.compare]
command = ["git", "diff", "--no-index", "--output=record", "input", "input"]
inputs = ["input", "record"]
"#,
    )
    .unwrap();
    let result = cli(root, &["verify"], 2);
    assert_eq!(result["checks"]["compare"]["exit"], 0);
    assert_eq!(result["checks"]["compare"]["status"], "stale");
    assert_eq!(result["summary"]["checks"]["incomplete"], 1);
    assert_eq!(result["summary"]["checks"]["pass"], 0);
}

#[test]
fn source_only_and_invalid_plans_do_not_claim_project_commands() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    fs::write(root.join("ok.js"), "const n = 1;").unwrap();
    let args = ["verify"];
    let clean = cli(root, &args, 0);
    assert_eq!(clean["summary"]["project_commands"], "not_configured");
    assert!(text(root, &args, 0).contains("No project commands configured"));
    fs::write(root.join("stst.toml"), "[checks").unwrap();
    let invalid = cli(root, &args, 2);
    assert_eq!(invalid["summary"]["project_commands"], "unconfirmed");
    assert_eq!(invalid["summary"]["integrity"]["status"], "unconfirmed");
    assert!(!text(root, &args, 2).contains("full project"));
}

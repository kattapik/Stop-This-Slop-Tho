#[path = "support/repository.rs"]
mod repository;
mod support;

use repository::git;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
};
use support::cli;
use tempfile::TempDir;

fn runner() -> &'static Path {
    static BIN: OnceLock<(TempDir, PathBuf)> = OnceLock::new();
    &BIN.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir
            .path()
            .join(format!("price-runner{}", std::env::consts::EXE_SUFFIX));
        assert!(
            Command::new("rustc")
                .arg("tests/fixtures/proof_runner.rs")
                .arg("-o")
                .arg(&bin)
                .status()
                .unwrap()
                .success()
        );
        (dir, bin)
    })
    .1
}

fn fixture(mode: &str) -> TempDir {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    git(root, &["init", "-q"]);
    fs::create_dir(root.join("src")).unwrap();
    fs::create_dir(root.join("tests")).unwrap();
    fs::write(root.join("src/price"), "90").unwrap();
    fs::write(root.join("tests/cases"), "cheap 80\n").unwrap();
    fs::write(root.join("runner.config"), "trusted").unwrap();
    let timeout = if mode == "timeout" { 50 } else { 10000 };
    let plan = format!(
        r#"[checks.price]
command=['{}','{}','{}']
inputs=['src','tests','runner.config']
proof_sources=['src']
proof_tests=['tests']
timeout_ms={timeout}
"#,
        runner().display(),
        mode,
        root.join("src/price").display()
    );
    fs::write(root.join("stst.toml"), plan).unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "original behavior"]);
    d
}

fn fix(root: &Path) {
    fs::write(root.join("src/price"), "100").unwrap();
    fs::write(root.join("tests/cases"), "cheap 80\nboundary 100\n").unwrap();
}

#[test]
fn challenge_isolates_unexplained_edits_and_never_hides_a_partial_run() {
    let d = fixture("normal");
    let root = d.path();
    fix(root);
    let single = cli(root, &["challenge"], 0);
    assert_eq!(single["files"][0]["reused"], "before_fix");
    assert_eq!(single["files"][0]["witnesses"][0], "boundary");
    fs::write(root.join("src/extra"), "unrelated").unwrap();
    git(root, &["add", "."]);
    fs::remove_file(root.join("src/extra")).unwrap();
    let staged = cli(root, &["challenge", "--staged"], 1);
    assert_eq!(staged["rule"], "proof/unproven-change");
    assert_eq!(staged["files"][0]["path"], "src/extra");
    assert_eq!(staged["files"][0]["status"], "unproven");
    assert_eq!(staged["files"][1]["path"], "src/price");
    assert_eq!(staged["files"][1]["witnesses"][0], "boundary");
    let partial = cli(root, &["challenge", "--staged", "--limit", "1"], 2);
    assert_eq!(partial["files"][1]["status"], "incomplete");
    assert!(
        partial["files"][1]["reason"]
            .as_str()
            .unwrap()
            .contains("limit")
    );
    cli(root, &["challenge", "--limit", "0"], 2);
    cli(root, &["prove", "--limit", "2"], 2);
    cli(root, &["challenge"], 0);
    assert!(!root.join("src/extra").exists());
    assert_eq!(fs::read_to_string(root.join("src/price")).unwrap(), "100");
}

#[test]
fn challenge_handles_deleted_files_and_reports_invalid_rollbacks() {
    for mode in ["normal", "rollback"] {
        let d = fixture(mode);
        let root = d.path();
        fs::write(root.join("src/obsolete"), "old").unwrap();
        git(root, &["add", "."]);
        git(root, &["commit", "-qm", "old file"]);
        fix(root);
        fs::remove_file(root.join("src/obsolete")).unwrap();
        let v = cli(root, &["challenge"], if mode == "rollback" { 2 } else { 1 });
        assert_eq!(v["files"][0]["path"], "src/obsolete");
        assert_eq!(
            v["files"][0]["status"],
            if mode == "rollback" {
                "incomplete"
            } else {
                "unproven"
            }
        );
        assert_eq!(v["files"][1]["status"], "witnessed");
        assert!(!root.join("src/obsolete").exists());
    }
}

#[test]
fn custom_proof_setup_connects_an_unknown_language_without_replacing_the_plan() {
    for existing in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q"]);
        for folder in ["src", "tests"] {
            fs::create_dir(root.join(folder)).unwrap();
        }
        fs::write(root.join("src/price"), "90").unwrap();
        fs::write(root.join("tests/cases"), "cheap 80\n").unwrap();
        let path = root.join("stst.toml");
        let prior = "# keep this\n[checks.old]\ncommand=['git','--version']\ninputs=['src']\n";
        if existing {
            fs::write(&path, prior).unwrap();
        }
        let mut args = [
            "init",
            "--json",
            "--proof",
            "--check",
            "native",
            "--source",
            "src",
            "--tests",
            "tests",
            "--",
            runner().to_str().unwrap(),
            "normal",
        ];
        let v = cli(root, &args, 0);
        assert_eq!(v["status"], if existing { "updated" } else { "created" });
        let saved = fs::read_to_string(&path).unwrap();
        if existing {
            assert!(saved.starts_with(prior));
        }
        assert!(!root.join("trial.marker").exists());
        assert_eq!(cli(root, &args, 0)["status"], "exists");
        args[11] = "crash";
        cli(root, &args, 2);
        assert_eq!(fs::read_to_string(path).unwrap(), saved);
        git(root, &["add", "."]);
        git(root, &["commit", "-qm", "approved custom runner"]);
        fix(root);
        let result = cli(root, &["challenge", "native"], 0);
        assert_eq!(result["files"][0]["witnesses"][0], "boundary");
    }
}

#[test]
fn real_red_green_and_preservation_use_clean_copies() {
    let d = fixture("normal");
    let root = d.path();
    let context = Command::new(env!("CARGO_BIN_EXE_stst"))
        .args(["context", "--checks"])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(context.status.success());
    let text = String::from_utf8(context.stdout).unwrap();
    assert!(text.contains("stst preserve price") && text.contains("stst prove price"));
    fix(root);
    let v = cli(root, &["prove", "--base", "HEAD"], 0);
    assert_eq!(v["check"], "price");
    assert_eq!(v["new_tests"], serde_json::json!(["boundary"]));
    assert_eq!(v["trials"]["before_fix"]["failed"][0], "boundary");
    assert_eq!(
        v["trials"]["after_fix"]["passed"].as_array().unwrap().len(),
        2
    );
    assert_eq!(v["trials"]["preserved"]["passed"][0], "cheap");
    assert_eq!(v["scope"], "working_tree");
    assert_eq!(v["snapshot"].as_str().unwrap().len(), 64);
    assert!(!root.join("trial.marker").exists());
    let p = cli(root, &["preserve", "price"], 0);
    assert_eq!(p["trials"].as_object().unwrap().len(), 2);
    let result = Command::new(env!("CARGO_BIN_EXE_stst"))
        .current_dir(root)
        .arg("prove")
        .output()
        .unwrap();
    let output = String::from_utf8(result.stdout).unwrap();
    assert!(
        result.status.success() && output.contains("boundary") && output.contains("PASS"),
        "{output}"
    );
}

#[test]
fn original_cases_still_run_when_replacements_hide_a_regression() {
    let d = fixture("normal");
    let root = d.path();
    fs::write(root.join("src/price"), "50").unwrap();
    fs::write(root.join("tests/cases"), "cheap 30\n").unwrap();
    for command in ["preserve", "prove"] {
        let v = cli(root, &[command], 1);
        assert_eq!(v["trials"]["preserved"]["failed"][0], "cheap");
        assert_eq!(v["rule"], "proof/behavior-lost");
    }
}

#[test]
fn staged_proof_never_uses_unstaged_repairs_or_worktree_plan() {
    let d = fixture("normal");
    let root = d.path();
    fix(root);
    git(root, &["add", "."]);
    fs::write(root.join("src/price"), "10").unwrap();
    fs::write(root.join("tests/cases"), "").unwrap();
    fs::write(root.join("stst.toml"), "invalid").unwrap();
    let v = cli(root, &["prove", "price", "--staged", "--base", "HEAD"], 0);
    assert_eq!(v["scope"], "staged");
    git(root, &["add", "src/price"]);
    fs::write(root.join("src/price"), "100").unwrap();
    assert_eq!(
        cli(root, &["preserve", "--staged"], 1)["rule"],
        "proof/behavior-lost"
    );
}

#[test]
fn vacuous_tests_missing_cases_and_partial_fixes_cannot_prove_a_fix() {
    let d = fixture("normal");
    let root = d.path();
    fix(root);
    for (cases, code) in [
        ("cheap 80\n", 2),
        ("cheap 80\nalready 85\n", 1),
        ("cheap 80\nboundary 100\nalready 85\n", 1),
        ("cheap 80\nstill_bad 101\n", 1),
        ("boundary 100\n", 2),
        ("cheap 80\ncheap 100\n", 2),
        ("cheap 99\nboundary 100\n", 1),
    ] {
        fs::write(root.join("tests/cases"), cases).unwrap();
        cli(root, &["prove"], code);
    }
}

#[test]
fn runner_failures_and_stale_evidence_are_incomplete() {
    for mode in [
        "timeout",
        "invalid",
        "crash",
        "skipped",
        "wrong_exit",
        "huge",
        "changed",
        "tamper",
    ] {
        let d = fixture(mode);
        fix(d.path());
        let v = cli(d.path(), &["prove"], 2);
        assert_eq!(v["status"], "incomplete", "{mode}");
        if mode == "tamper" {
            assert_eq!(v["stale"], true)
        }
    }
}

#[test]
fn untrusted_commands_and_changed_support_files_never_run() {
    let d = fixture("normal");
    let root = d.path();
    fix(root);
    fs::write(root.join("runner.config"), "swapped").unwrap();
    let v = cli(root, &["prove"], 1);
    assert_eq!(v["rule"], "proof/support-changed");
    assert!(v["trials"].as_object().unwrap().is_empty());
    let path = root.join("stst.toml");
    let plan = fs::read_to_string(&path).unwrap();
    fs::write(path, plan.replace("normal", "tamper")).unwrap();
    let v = cli(root, &["prove"], 1);
    assert_eq!(v["phase"], "integrity");
    assert_eq!(fs::read_to_string(root.join("src/price")).unwrap(), "100");
}

#[test]
fn support_bytes_and_local_runner_arguments_are_pinned() {
    let d = fixture("normal");
    let root = d.path();
    git(root, &["config", "core.autocrlf", "false"]);
    fs::write(root.join("runner.config"), "trusted\n").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "pin fixture bytes"]);
    fs::write(root.join("runner.config"), "trusted\r\n").unwrap();
    git(root, &["add", "."]);
    for args in [&["preserve"][..], &["preserve", "--staged"]] {
        let v = cli(root, args, 1);
        assert_eq!(v["rule"], "proof/support-changed");
        assert_eq!(v["path"], "runner.config");
    }
    let path = root.join("stst.toml");
    let plan = fs::read_to_string(&path).unwrap();
    for (dir, arg, cwd) in [
        ("src", "src/runner.cjs", "."),
        ("tests", "./runner.cjs", "tests"),
    ] {
        let file = root.join(dir).join("runner.cjs");
        fs::write(&file, "trusted").unwrap();
        let config = plan.replace("'normal'", &format!("'{arg}'"));
        fs::write(&path, format!("{config}cwd='{cwd}'\n")).unwrap();
        git(root, &["add", "."]);
        git(root, &["commit", "-qm", "runner in shared directory"]);
        fs::write(&file, "changed").unwrap();
        let v = cli(root, &["preserve"], 1);
        assert_eq!(v["rule"], "proof/support-changed");
        assert!(v["trials"].as_object().unwrap().is_empty());
    }
}

#[test]
fn an_ignored_test_cannot_supply_the_only_evidence() {
    let d = fixture("normal");
    let root = d.path();
    fs::write(root.join(".gitignore"), "tests/cases\n").unwrap();
    git(root, &["rm", "--cached", "tests/cases"]);
    fix(root);
    cli(root, &["prove"], 2);
}

#[test]
fn a_proof_uses_the_named_check_and_resolved_base_after_a_commit() {
    let d = fixture("normal");
    let root = d.path();
    let path = root.join("stst.toml");
    let plan = fs::read_to_string(&path).unwrap();
    let second = plan.replace("checks.price", "checks.other").replace(
        &runner().display().to_string(),
        "stst-missing-test-executable",
    );
    fs::write(path, format!("{plan}\n{second}")).unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "two test commands"]);
    fix(root);
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "fix threshold"]);
    cli(root, &["prove", "--base", "HEAD~1"], 2);
    let missing = cli(root, &["prove", "other", "--base", "HEAD~1"], 2);
    assert_eq!(missing["rule"], "proof/incomplete");
    cli(root, &["prove", "price"], 2);
    let v = cli(root, &["prove", "price", "--base", "HEAD~1"], 0);
    assert_eq!(v["new_tests"][0], "boundary");
}

#[test]
fn invalid_selection_or_untrusted_base_is_not_evidence() {
    let d = fixture("normal");
    let root = d.path();
    for args in [
        &["prove", "missing"][..],
        &["prove", "--base", "missing-base"],
        &["prove", "--staged", "--staged"],
        &["preserve", "--base"],
        &["prove", "price", "extra"],
    ] {
        cli(root, args, 2);
    }
    let path = root.join("stst.toml");
    let plan = fs::read_to_string(&path).unwrap();
    for bad in [
        plan.replace("proof_tests=['tests']", "proof_tests=['src']"),
        plan.replace("proof_sources=['src']", "proof_sources=['../outside']"),
        plan.replace("proof_sources=['src']", "proof_sources=['missing']"),
        plan.replace("proof_tests=['tests']", "proof_tests=[]"),
    ] {
        fs::write(&path, bad).unwrap();
        git(root, &["add", "stst.toml"]);
        git(root, &["commit", "-qm", "invalid inputs"]);
        cli(root, &["prove"], 2);
        cli(root, &["verify"], 2);
    }
}

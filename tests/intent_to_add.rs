#[path = "support/repository.rs"]
mod repository;
mod support;

use repository::git;
use serde_json::json;
use std::{fs, path::Path, process::Command};
use support::cli;

fn objects(root: &Path) -> Vec<u8> {
    let out = Command::new("git")
        .current_dir(root)
        .arg("count-objects")
        .output()
        .unwrap();
    assert!(out.status.success());
    out.stdout
}

#[test]
fn staged_proof_requires_a_real_file_for_a_marker_based_fix() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    git(root, &["config", "core.autocrlf", "false"]);
    fs::create_dir(root.join("src")).unwrap();
    fs::create_dir(root.join("tests")).unwrap();
    fs::write(root.join("src/base"), "").unwrap();
    fs::write(root.join("tests/base"), "").unwrap();
    fs::write(
        root.join("stst.toml"),
        r#"[checks.marker]
command = ["git", "-c", "alias.suite=!sh suite.sh", "suite"]
inputs = ["src", "tests", "suite.sh"]
proof_sources = ["src"]
proof_tests = ["tests"]
"#,
    )
    .unwrap();
    fs::write(
        root.join("suite.sh"),
        r#"if ! test -f tests/new; then
  echo '{"passed":["base"],"failed":[]}'
elif test -f "src/feature enabled"; then
  echo '{"passed":["base","feature"],"failed":[]}'
else
  echo '{"passed":["base"],"failed":["feature"]}'
  exit 1
fi
"#,
    )
    .unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "marker suite"]);
    let marker = "src/feature enabled";
    fs::write(root.join("tests/new"), "").unwrap();
    fs::write(root.join(marker), "").unwrap();
    git(root, &["add", "tests/new"]);
    git(root, &["add", "-N", marker]);
    let index = fs::read(root.join(".git/index")).unwrap();
    let count = objects(root);
    let args = ["prove", "--staged"];
    let result = cli(root, &args, 1);
    assert_eq!(result["rule"], "proof/fix-failed");
    assert_eq!(fs::read(root.join(".git/index")).unwrap(), index);
    assert_eq!(objects(root), count);
    assert_eq!(fs::read(root.join(marker)).unwrap(), b"");

    git(root, &["add", marker]);
    fs::remove_file(root.join(marker)).unwrap();
    assert_eq!(cli(root, &args, 0)["new_tests"], json!(["feature"]));
}

#[test]
fn initial_and_incremental_staged_inputs_exclude_only_placeholders() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    fs::write(root.join("stst.toml"), "[ratchet.'.']\nno-explicit-any=0\n").unwrap();
    fs::write(root.join("empty.ts"), "").unwrap();
    fs::write(root.join("later.ts"), "invalid !!!").unwrap();
    git(root, &["add", "stst.toml", "empty.ts"]);
    git(root, &["add", "-N", "later.ts"]);
    let args = ["verify", "--staged", "--impact"];
    let initial = cli(root, &args, 0);
    assert_eq!(initial["checked"], 1);
    assert_eq!(
        initial["impact"]["inputs"],
        json!(["empty.ts", "stst.toml"])
    );

    git(root, &["commit", "-qm", "initial"]);
    fs::write(root.join("another.ts"), "").unwrap();
    git(root, &["add", "another.ts"]);
    let next = cli(root, &args, 0);
    assert_eq!(next["checked"], 2);
    assert_eq!(next["impact"]["inputs"], json!(["another.ts"]));
}

#[test]
fn a_policy_placeholder_neither_overrides_nor_supplies_a_staged_policy() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    fs::write(root.join("app.ts"), "export const ok = true;").unwrap();
    fs::write(root.join("stst.toml"), "[levels]\nno-debugger='warn'\n").unwrap();
    fs::write(root.join("policy.toml"), "").unwrap();
    git(root, &["add", "stst.toml", "app.ts"]);
    git(root, &["add", "-N", "policy.toml"]);
    let args = ["verify", "--staged"];
    assert_eq!(cli(root, &args, 0)["policy"], "stst.toml");

    fs::write(root.join("stst.toml"), "extends='policy.toml'\n").unwrap();
    git(root, &["add", "stst.toml"]);
    let missing = cli(root, &args, 2);
    assert!(missing["reason"].as_str().unwrap().contains("policy.toml"));
    git(root, &["add", "policy.toml"]);
    assert_eq!(cli(root, &args, 0)["policy"], "stst.toml");
}

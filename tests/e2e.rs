mod support;
use std::{fs, process::Command};
use support::cli;

#[test]
fn real_index_partial_staging_rename_and_deletion() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .current_dir(root)
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=.disabled",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    };
    git(&["init", "-q"]);
    let check = |code| cli(root, &["check", "--staged"], code);
    let file = root.join("first file.ts");
    fs::write(&file, "type T = any;").unwrap();
    git(&["add", "."]);
    fs::write(&file, "type T = unknown;").unwrap();
    assert_eq!(check(1)["findings"][0]["rule"], "no-explicit-any");
    git(&["add", "."]);
    fs::write(&file, "debugger;").unwrap();
    assert_eq!(check(0)["checked"], 1);
    git(&["commit", "-qm", "base"]);
    git(&["mv", "first file.ts", "next.ts"]);
    git(&["add", "."]);
    assert_eq!(check(1)["findings"][0]["path"], "next.ts");
    git(&["rm", "-f", "next.ts"]);
    assert_eq!(check(0)["status"], "no_sources");
    fs::write(root.join("policy.toml"), "forbidden_literals = ['legacy']").unwrap();
    fs::write(root.join("mode.ts"), "export const mode = 'legacy';").unwrap();
    git(&["add", "."]);
    fs::write(root.join("policy.toml"), "forbidden_literals = []").unwrap();
    let result = cli(root, &["check", "--staged", "--config", "policy.toml"], 1);
    assert_eq!(result["findings"][0]["rule"], "forbidden-literal");
    git(&["add", "."]);
    git(&["commit", "-qm", "allow previous value"]);
    fs::write(root.join("policy.toml"), "forbidden_literals = ['legacy']").unwrap();
    git(&["add", "policy.toml"]);
    let result = cli(root, &["check", "--staged", "--config", "policy.toml"], 1);
    assert_eq!(result["findings"][0]["path"], "mode.ts");
    let updated = include_str!("../examples/rules.toml");
    fs::write(root.join("policy.toml"), updated).unwrap();
    fs::write(root.join("mode.ts"), "export const x = { mode: 'safe' };").unwrap();
    git(&["add", "."]);
    fs::write(root.join("policy.toml"), "").unwrap();
    let result = cli(root, &["check", "--staged", "--config", "policy.toml"], 1);
    assert_eq!(result["findings"][0]["rule"], "team/no-inline-mode");
}

#[test]
fn explicit_policy_is_enforced_by_the_binary() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("app.ts"), "export const mode = 'legacy';").unwrap();
    fs::write(
        dir.path().join("policy.toml"),
        "forbidden_literals = ['legacy']",
    )
    .unwrap();
    assert_eq!(
        cli(
            dir.path(),
            &["lint", "--config", "policy.toml", "app.ts"],
            1
        )["findings"][0]["rule"],
        "forbidden-literal"
    );
}

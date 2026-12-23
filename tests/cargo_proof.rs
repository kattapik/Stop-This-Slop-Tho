#[path = "support/repository.rs"]
mod repository;
mod support;

use repository::git;
use serde_json::json;
use std::fs;
use support::cli;

const BEFORE: &str = "pub fn price(n: u32) -> u32 { if n > 500 { n } else { n + 30 } }";
const AFTER: &str = "pub fn price(n: u32) -> u32 { if n >= 500 { n } else { n + 30 } }";

fn fixture() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    git(root, &["init", "-q"]);
    git(root, &["config", "core.autocrlf", "false"]);
    fs::create_dir(root.join("src")).unwrap();
    fs::create_dir(root.join("tests")).unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname='ship'\nversion='0.1.0'\nedition='2024'\n",
    )
    .unwrap();
    fs::write(root.join("src/lib.rs"), BEFORE).unwrap();
    fs::write(
        root.join("tests/above.rs"),
        "#[test] fn check() { assert_eq!(ship::price(600), 600); }",
    )
    .unwrap();
    let plan = cli(root, &["init"], 0);
    let config: toml::Table = toml::from_str(plan["config"].as_str().unwrap()).unwrap();
    assert_eq!(config["proof"]["cargo"]["runner"].as_str(), Some("cargo"));
    assert_eq!(config["checks"]["rust"][0].as_str(), Some("cargo"));
    assert!(!root.join("target").exists());
    assert!(!root.join("Cargo.lock").exists());
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "trusted Cargo integration suite"]);
    d
}

#[test]
fn cargo_proof_tracks_identical_case_names_in_distinct_binaries() {
    let d = fixture();
    let root = d.path();
    fs::write(root.join("src/lib.rs"), AFTER).unwrap();
    fs::write(
        root.join("tests/threshold.rs"),
        "#[test] fn check() { assert_eq!(ship::price(500), 500); }",
    )
    .unwrap();
    git(root, &["add", "."]);
    fs::write(root.join("src/lib.rs"), BEFORE).unwrap();
    let proof = cli(root, &["prove", "--staged"], 0);
    assert_eq!(
        proof["trials"]["preserved"]["passed"],
        json!(["above::check"])
    );
    assert_eq!(
        proof["trials"]["before_fix"]["failed"],
        json!(["threshold::check"])
    );
    assert_eq!(
        proof["trials"]["after_fix"]["passed"],
        json!(["above::check", "threshold::check"])
    );
    assert!(!root.join("target").exists());
    assert!(!root.join("Cargo.lock").exists());
}

#[test]
fn failed_build_and_runtime_panic_are_incomplete_but_lost_behavior_is_a_failure() {
    let d = fixture();
    let root = d.path();
    for body in ["missing_symbol()", "panic!(\"missing fixture\")", "0"] {
        fs::write(
            root.join("src/lib.rs"),
            format!("pub fn price(_: u32) -> u32 {{ {body} }}"),
        )
        .unwrap();
        if body == "0" {
            let result = cli(root, &["preserve"], 1);
            assert_eq!(result["rule"], "proof/behavior-lost");
            assert_eq!(
                result["trials"]["preserved"]["failed"],
                json!(["above::check"])
            );
        } else {
            let result = cli(root, &["preserve"], 2);
            assert_eq!(result["rule"], "proof/incomplete");
            assert!(result["reason"].as_str().unwrap().contains("preserved"));
        }
    }
}

#[path = "support/repository.rs"]
mod repository;
mod support;

use std::fs;
use support::cli;

const RULE: &str = r#"
[[rule]]
id = "team/legacy"
kind = "call"
pattern = "^legacy$"
reason = "Legacy API"
fix = "Use current()"
"#;

#[test]
fn inherits_nested_policy_and_tracks_staged_parents() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir(root.join("presets")).unwrap();
    let write = |name: &str, text: &str| fs::write(root.join(name), text).unwrap();
    write("presets/base.toml", RULE);
    write(
        "presets/team.toml",
        "extends = 'base.toml'\n[levels]\n 'team/legacy' = 'off'",
    );
    write(
        "stst.toml",
        "extends = ['presets/team.toml', 'presets/base.toml']\n[levels]\n 'team/legacy' = 'warn'\n[checks.test]\ncommand=['test']",
    );
    write("app.ts", "legacy()");

    let context = cli(root, &["context", "app.ts", "--config", "stst.toml"], 0);
    let rule = context["rules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == "team/legacy")
        .unwrap();
    assert_eq!(rule["source"], "presets/base.toml");
    assert_eq!(rule["severity"], "warn");

    repository::git(root, &["init", "-q"]);
    repository::git(root, &["add", "."]);
    repository::git(root, &["commit", "-qm", "base"]);
    write(
        "presets/base.toml",
        &RULE.replace("Legacy API", "Staged reason"),
    );
    repository::git(root, &["add", "presets/base.toml"]);
    write("presets/base.toml", "");
    let staged = cli(root, &["check", "--staged", "--config", "stst.toml"], 0);
    assert_eq!(staged["checked"], 1);
    assert_eq!(staged["findings"][0]["reason"], "Staged reason");
}

#[test]
fn rejects_cycles_and_supplied_origins() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::write(root.join("app.ts"), "legacy()").unwrap();
    fs::write(root.join("policy.toml"), "extends = 'base.toml'").unwrap();
    for (contents, error) in [
        ("extends = './policy.toml'".to_owned(), "cycle"),
        (format!("{RULE}\norigin = 'other.toml'"), "origin"),
    ] {
        fs::write(root.join("base.toml"), contents).unwrap();
        let report = cli(root, &["lint", "app.ts", "--config", "policy.toml"], 2);
        assert!(report["errors"][0].as_str().unwrap().contains(error));
    }
}

#[test]
fn explain_and_enforcement_agree_for_project_module_and_file() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    for dir in ["src/legacy", "presets", "src/payment/domain"] {
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    fs::write(
        root.join("stst.toml"),
        include_str!("../examples/stst.toml"),
    )
    .unwrap();
    let preset = root.join("presets/services.toml");
    fs::write(&preset, include_str!("../examples/presets/services.toml")).unwrap();
    for (file, level, exit) in [
        ("src/cart.service.ts", "error", 1),
        ("src/legacy/cart.service.ts", "warn", 0),
        ("src/legacy/mock.service.ts", "off", 0),
    ] {
        fs::write(root.join(file), "import axios from 'axios'").unwrap();
        let v = cli(root, &["explain", file, "--config", "stst.toml"], 0);
        let row = v["rules"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["id"] == "team/http")
            .unwrap();
        assert_eq!(row["severity"], level);
        assert_eq!(row["source"], "presets/services.toml");
        let report = cli(
            root,
            &["lint", file, "--config", "stst.toml", "--cache", "cache"],
            exit,
        );
        assert_eq!(
            report["findings"].as_array().unwrap().len(),
            usize::from(level != "off")
        );
    }
    let args = ["lint", "src", "--config", "stst.toml", "--cache", "cache"];
    cli(root, &args, 1);
    fs::write(
        preset,
        include_str!("../examples/presets/services.toml").replace("axios", "other"),
    )
    .unwrap();
    assert_eq!(cli(root, &args, 0)["findings"], serde_json::json!([]));
    fs::write(
        root.join("src/payment/domain/pay.ts"),
        "import '../data/query'",
    )
    .unwrap();
    assert_eq!(
        cli(root, &args, 1)["findings"][0]["rule"],
        "architecture/src/payment/domain/data"
    );
}

#[test]
fn combined_config_executes_lint_and_protects_shared_policy() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir(root.join(".stst")).unwrap();
    let base = root.join(".stst/services.toml");
    fs::write(&base, include_str!("../examples/presets/services.toml")).unwrap();
    fs::create_dir(root.join("src")).unwrap();
    let source = root.join("src/app.service.ts");
    fs::write(&source, "export const list = () => client.list()").unwrap();
    let plan = format!(
        "extends=['.stst/services.toml']\n[checks.team]\ncommand=['{}','lint','src','--config','stst.toml']\ninputs=['src','.stst','stst.toml']",
        env!("CARGO_BIN_EXE_stst")
    );
    fs::write(root.join("stst.toml"), plan).unwrap();
    repository::git(root, &["init", "-q"]);
    repository::git(root, &["add", "."]);
    repository::git(root, &["commit", "-qm", "base"]);
    let args = ["verify", "--base", "HEAD"];
    assert_eq!(cli(root, &args, 0)["checks"]["team"]["status"], "pass");
    fs::write(source, "import http from 'axios'").unwrap();
    assert_eq!(cli(root, &args, 1)["checks"]["team"]["status"], "fail");
    fs::write(base, "").unwrap();
    assert_eq!(cli(root, &args, 1)["phase"], "integrity");
}

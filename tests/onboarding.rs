#[path = "support/repository.rs"]
mod repository;
mod support;
use std::fs;
use support::cli;

#[test]
fn preview_and_init_pin_ci_without_running_or_overwriting() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    fs::write(root.join("Cargo.toml"), "[package]").unwrap();
    fs::create_dir(root.join("src")).unwrap();
    fs::create_dir_all(root.join(".github/workflows")).unwrap();
    let workflow = root.join(".github/workflows/ci.yml");
    fs::write(
        &workflow,
        "jobs:\n  build:\n    steps:\n      - run: git --version\n",
    )
    .unwrap();
    let path = root.join("stst.toml");
    let preview = cli(root, &["init", "--dry-run"], 0);
    assert!(!path.exists());
    assert_eq!(cli(root, &["init"], 0)["status"], "created");
    let text = fs::read_to_string(&path).unwrap();
    assert_eq!(preview["config"], text);
    assert!(text.contains("test_inventory"));
    assert_eq!(cli(root, &["verify"], 0)["status"], "pass");
    fs::write(
        workflow,
        "jobs:\n  build:\n    steps:\n      - run: git status\n",
    )
    .unwrap();
    assert_eq!(cli(root, &["init"], 0)["status"], "exists");
    assert_eq!(fs::read_to_string(path).unwrap(), text);
    assert!(
        cli(root, &["verify"], 2)["reason"]
            .as_str()
            .unwrap()
            .contains("git status")
    );
}

#[test]
fn shared_inputs_allow_explicit_overrides_and_reject_typos() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    for file in ["a", "b"] {
        fs::write(root.join(file), "data").unwrap();
    }
    let plan = "[defaults]\ninputs=['a']\ntimeout_ms=15000\n[checks]\nfirst=['git','--version']\n[checks.second]\ninputs=['b']\ncommand=['git','--version']";
    let path = root.join("stst.toml");
    fs::write(&path, plan).unwrap();
    let out = cli(root, &["verify", "--changed", "a"], 0);
    assert_eq!(out["checks"]["first"]["status"], "pass");
    assert_eq!(out["checks"]["second"]["status"], "out_of_scope");
    fs::write(path, plan.replace("timeout_ms", "timout_ms")).unwrap();
    assert!(
        cli(root, &["verify"], 2)["reason"]
            .as_str()
            .unwrap()
            .contains("timout_ms")
    );
}

#[test]
fn detects_cargo_and_package_scripts_without_a_workflow() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    cli(root, &["init"], 2);
    assert!(!root.join("stst.toml").exists());
    fs::write(root.join("Cargo.toml"), "[package]").unwrap();
    fs::write(root.join("Cargo.lock"), "").unwrap();
    let preview = cli(root, &["init", "--dry-run"], 0);
    let config: toml::Table = toml::from_str(preview["config"].as_str().unwrap()).unwrap();
    assert_eq!(config["checks"]["rust"][2].as_str(), Some("--locked"));
    fs::remove_file(root.join("Cargo.toml")).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"scripts":{"test":"never run this","deploy":"never deploy"}}"#,
    )
    .unwrap();
    fs::write(root.join("pnpm-lock.yaml"), "").unwrap();
    let config = cli(root, &["init"], 0)["config"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(config.contains("pnpm"));
    assert!(!config.contains("deploy"));
}
#[test]
fn multiple_jobs_require_selection_and_init_does_not_execute_steps() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    fs::create_dir_all(root.join(".github/workflows")).unwrap();
    fs::write(root.join("index.ts"), "const value = 1;").unwrap();
    fs::write(root.join(".github/workflows/ci.yaml"), "jobs:\n  build:\n    steps:\n      - run: git init unexpected\n  other:\n    steps:\n      - run: another-tool\n").unwrap();
    cli(root, &["init"], 2);
    cli(root, &["init", "--job", "missing"], 2);
    assert!(!root.join("stst.toml").exists());
    let v = cli(root, &["init", "--job", "build"], 0);
    let text = v["config"].as_str().unwrap();
    assert!(text.contains("unexpected") && text.contains("index.ts"));
    assert!(!text.contains("another-tool"));
    assert!(!root.join("unexpected").exists());
}

#[test]
fn compact_plan_cannot_hide_a_changed_command_or_defaults() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let path = root.join("stst.toml");
    let plan = "[defaults]\ninputs=['src']\n[checks]\nunit=['git','--version']";
    fs::write(&path, plan).unwrap();
    repository::git(root, &["init", "-q"]);
    repository::git(root, &["add", "."]);
    repository::git(root, &["commit", "-qm", "base"]);
    for change in [
        plan.replace("--version", "status"),
        plan.replace("src", "tests"),
    ] {
        fs::write(&path, change).unwrap();
        assert_eq!(
            cli(root, &["integrity"], 1)["findings"][0]["rule"],
            "policy/protected-change"
        );
    }
}

#[cfg(windows)]
#[test]
fn windows_package_and_compiler_shims_run_from_path() {
    use std::process::Command;
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let bin = root.join("tools with spaces");
    fs::create_dir(&bin).unwrap();
    fs::write(root.join("tsconfig.json"), "{}").unwrap();
    let run = |args: &[&str], exit| {
        let result = Command::new(env!("CARGO_BIN_EXE_stst"))
            .current_dir(root)
            .env("PATH", &bin)
            .args(args)
            .arg("--json")
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(exit), "{result:?}");
        serde_json::from_slice::<serde_json::Value>(&result.stdout).unwrap()
    };
    for manager in ["npm", "pnpm", "yarn"] {
        fs::write(bin.join(format!("{manager}.cmd")), "@if not \"%~1\"==\"run\" exit /b 2\r\n@if not \"%~2\"==\"test\" exit /b 2\r\n@exit /b 0\r\n").unwrap();
        fs::write(
            root.join("stst.toml"),
            format!(
                "[defaults]\ninputs=['tsconfig.json']\n[checks]\ntest=['{manager}','run','test']"
            ),
        )
        .unwrap();
        assert_eq!(run(&["verify"], 0)["checks"]["test"]["exit"], 0);
    }
    fs::write(
        bin.join("tsc.cmd"),
        "@echo error TS2322: invalid assignment\r\n@exit /b 2\r\n",
    )
    .unwrap();
    assert_eq!(
        run(&["typecheck", "--compiler", "tsc"], 1)["status"],
        "fail"
    );
}

#[test]
fn package_manager_declaration_and_lockfiles_must_agree() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    fs::write(
        root.join("package.json"),
        r#"{"packageManager":"pnpm@9.0.0","scripts":{"test":"node test.js"}}"#,
    )
    .unwrap();
    let preview = cli(root, &["init", "--dry-run"], 0);
    assert!(preview["config"].as_str().unwrap().contains("pnpm"));
    fs::write(root.join("yarn.lock"), "").unwrap();
    cli(root, &["init"], 2);
    assert!(!root.join("stst.toml").exists());
    fs::write(
        root.join("package.json"),
        r#"{"scripts":{"test":"node test.js"}}"#,
    )
    .unwrap();
    fs::write(root.join("package-lock.json"), "{}").unwrap();
    cli(root, &["init"], 2);
    assert!(!root.join("stst.toml").exists());
}

#[test]
fn generated_inputs_track_test_sources_but_not_runner_output() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    fs::create_dir_all(root.join(".github/workflows")).unwrap();
    fs::write(
        root.join(".github/workflows/ci.yml"),
        "jobs:\n  check:\n    steps:\n      - run: git --version\n",
    )
    .unwrap();
    fs::write(root.join("package.json"), "{}").unwrap();
    let files = [
        "__tests__/fee.test.cjs",
        "e2e/price.spec.ts",
        "tests/fee.test.js",
        "spec/unit.ts",
        "scripts/check.js",
        "tsconfig.base.json",
        "cypress/e2e/fee.cy.ts",
    ];
    for file in files {
        let path = root.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "{}").unwrap();
    }
    fs::create_dir(root.join("test-results")).unwrap();
    cli(root, &["init"], 0);
    let snapshot = || {
        cli(root, &["verify"], 0)["checks"]["step_1"]["snapshot"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let mut prior = snapshot();
    for file in files {
        fs::write(root.join(file), "{ }").unwrap();
        let next = snapshot();
        assert_ne!(prior, next, "missing input {file}");
        prior = next;
    }
    fs::write(root.join("test-results/output.json"), "{}").unwrap();
    assert_eq!(prior, snapshot());
}

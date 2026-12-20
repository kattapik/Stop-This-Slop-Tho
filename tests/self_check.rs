#[path = "support/repository.rs"]
mod repository;
mod support;

use repository::git;
use std::fs;
use support::cli;

#[test]
fn inventory_uses_trusted_patterns_and_staged_bytes() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    git(root, &["init", "-q"]);
    fs::create_dir(root.join("tests")).unwrap();
    let file = root.join("tests/quality.rs");
    let source = "#[test]\nfn first() {}\n#[test]\nfn second() {}\n";
    fs::write(&file, source).unwrap();
    fs::write(
        root.join("stst.toml"),
        r#"
[[test_inventory]]
include = ["tests/**/*.rs"]
pattern = '(?m)^#\[test\]\s+fn\s+(?P<name>\w+)'
[[test_inventory]]
include = ["**/*_test.go"]
[checks.unit]
command = ["git","--version"]
inputs = ["tests"]
"#,
    )
    .unwrap();
    fs::write(root.join("math_test.go"), "package math").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);
    fs::remove_file(&file).unwrap();
    let result = cli(root, &["verify", "--base", "HEAD"], 1);
    assert_eq!(result["findings"].as_array().unwrap().len(), 2);
    assert_eq!(result["findings"][0]["rule"], "test/removed");
    fs::write(&file, source.replace("second", "unrelated")).unwrap();
    git(root, &["add", "."]);
    fs::write(&file, source.replace("{}", "{ assert!(true); }")).unwrap();
    cli(root, &["integrity"], 0);
    let result = cli(root, &["integrity", "--staged"], 1);
    assert!(
        result["findings"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("second")
    );
    git(root, &["add", "."]);
    fs::rename(&file, root.join("tests/renamed.rs")).unwrap();
    fs::write(root.join("tests/renamed.rs"), source).unwrap();
    cli(root, &["integrity"], 0);
    fs::remove_file(root.join("math_test.go")).unwrap();
    assert_eq!(
        cli(root, &["integrity"], 1)["findings"][0]["path"],
        "math_test.go"
    );
}

#[test]
fn ci_requires_the_same_blocking_commands_before_execution() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    fs::write(root.join("workflow.yml"), "jobs:\n  check:\n    steps:\n      - uses: actions/checkout@v4\n      - run: git --version\n").unwrap();
    let plan = "[ci]\nworkflow='workflow.yml'\njob='check'\n[checks.tools]\ncommand=['git','--version']\ninputs=['workflow.yml']\n";
    let verify = |text: &str, code| {
        fs::write(root.join("stst.toml"), text).unwrap();
        cli(root, &["verify"], code)
    };
    verify(plan, 0);
    let extra = format!(
        "{plan}[checks.format]\ncommand=['cargo','fmt','--check']\ninputs=['workflow.yml']\n"
    );
    assert!(
        verify(&extra, 2)["reason"]
            .as_str()
            .unwrap()
            .contains("checks.format")
    );
    for candidate in [
        plan.replace("--version", "status"),
        format!("{plan}severity='warn'\n"),
        format!("{plan}severity='off'\n"),
    ] {
        let blocked = verify(&candidate, 2);
        assert!(
            blocked["reason"]
                .as_str()
                .unwrap()
                .contains("git --version")
        );
    }
    fs::write(
        root.join("workflow.yml"),
        "jobs:\n  check:\n    steps:\n      - run: git --version\n      - run: cargo fmt --check\n",
    )
    .unwrap();
    assert!(
        verify(plan, 2)["reason"]
            .as_str()
            .unwrap()
            .contains("cargo fmt --check")
    );
}

#[test]
fn invalid_or_conditional_ci_cannot_report_parity() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    fs::write(root.join("stst.toml"), "[ci]\nworkflow='workflow.yml'\njob='check'\n[checks.unit]\ncommand=['git','--version']\ninputs=['workflow.yml']").unwrap();
    for run in [
        "run: git --version\n        if: false",
        "run: git --version\n        continue-on-error: true",
        "run: git --version && echo ok",
        "uses: actions/checkout@v4",
        "run: git --version\n        working-directory: sub",
    ] {
        fs::write(
            root.join("workflow.yml"),
            format!("jobs:\n  check:\n    steps:\n      - {run}\n"),
        )
        .unwrap();
        let failure = cli(root, &["verify"], 2);
        assert!(failure["reason"].as_str().unwrap().contains("ci/parity"));
    }
}

#[test]
fn removing_the_inventory_cannot_hide_a_deleted_case() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    git(root, &["init", "-q"]);
    let plan = "[checks.unit]\ncommand=['git','--version']\ninputs=['spec.py']";
    let inventory = "[[test_inventory]]\ninclude=['*.py']\npattern='(?m)^def (?P<name>test_\\w+)'";
    fs::write(root.join("stst.toml"), format!("{inventory}\n{plan}")).unwrap();
    fs::write(root.join("spec.py"), "def test_math(): pass\n").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);
    fs::write(root.join("stst.toml"), plan).unwrap();
    fs::write(root.join("spec.py"), "def helper(): pass\n").unwrap();
    let result = cli(root, &["verify", "--base", "HEAD"], 1);
    let findings = result["findings"].as_array().unwrap();
    assert!(findings.iter().any(|f| f["rule"] == "test/removed"));
    assert!(
        findings
            .iter()
            .any(|f| f["rule"] == "policy/protected-change")
    );
}

#[test]
fn repository_policy_catches_missing_rust_cases_and_ci_steps() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    git(root, &["init", "-q"]);
    fs::create_dir(root.join("tests")).unwrap();
    fs::create_dir_all(root.join(".github/workflows")).unwrap();
    fs::copy("stst.toml", root.join("stst.toml")).unwrap();
    let file = root.join("tests/quality.rs");
    fs::write(&file, "#[test]\nfn protected_case() {}\n").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);
    fs::remove_file(&file).unwrap();
    let result = cli(root, &["verify", "--base", "HEAD"], 1);
    assert!(
        result["findings"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("protected_case")
    );
    assert_eq!(result["checks"], serde_json::json!({}));

    let workflow = ".github/workflows/ci.yml";
    let actual = fs::read_to_string(workflow).unwrap();
    fs::write(
        root.join(workflow),
        actual.replace("cargo fmt --check", "cargo fmt --all --check"),
    )
    .unwrap();
    let result = cli(root, &["verify"], 2);
    assert!(
        result["reason"]
            .as_str()
            .unwrap()
            .contains("cargo fmt --all --check")
    );
}

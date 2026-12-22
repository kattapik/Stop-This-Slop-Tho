mod support;
use serde_json::Value;
use std::{fs, path::Path, process::Command};
use support::cli;

fn config(result: &Value) -> toml::Table {
    toml::from_str(result["config"].as_str().unwrap()).unwrap()
}

fn strings(value: &toml::Value) -> Vec<&str> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap())
        .collect()
}

#[test]
fn initializes_go_from_the_root_module() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("go.mod"), "module example.com/calc\n").unwrap();
    fs::write(root.join("go.sum"), "").unwrap();
    fs::write(root.join("calc_test.go"), "package calc\n").unwrap();
    fs::create_dir(root.join("build")).unwrap();
    fs::write(root.join("build/calc.go"), "package build\n").unwrap();
    fs::create_dir(root.join("target")).unwrap();
    fs::write(root.join("target/output.log"), "generated output").unwrap();

    let result = cli(root, &["init", "--dry-run"], 0);
    assert!(!root.join("stst.toml").exists());
    let plan = config(&result);
    assert_eq!(strings(&plan["checks"]["go"]), ["go", "test", "./..."]);
    let inputs = strings(&plan["defaults"]["inputs"]);
    for path in ["go.mod", "go.sum", "calc_test.go", "build"] {
        assert!(inputs.contains(&path), "missing input {path}: {inputs:?}");
    }
    assert!(!inputs.contains(&"target"));
}

#[test]
fn initializes_pytest_when_the_project_declares_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let manifest = root.join("pyproject.toml");
    fs::create_dir_all(root.join("tests/__pycache__")).unwrap();
    fs::write(root.join("tests/test_calc.py"), "def test_calc(): pass\n").unwrap();
    fs::write(root.join("tests/__pycache__/test_calc.pyc"), "cached").unwrap();
    fs::create_dir_all(root.join("venv/lib/site-packages")).unwrap();
    fs::write(root.join("venv/pyvenv.cfg"), "").unwrap();
    fs::write(root.join("venv/lib/site-packages/pytest.py"), "").unwrap();

    for declaration in [
        "[tool.pytest.ini_options]\n",
        "[project.optional-dependencies]\ntest = ['PyTest>=8']\n",
        "[dependency-groups]\ndev = ['pytest']\n",
        "[tool.poetry.group.test.dependencies]\npytest = '^8'\n",
    ] {
        fs::write(&manifest, declaration).unwrap();
        let plan = config(&cli(root, &["init", "--dry-run"], 0));
        assert_eq!(
            strings(&plan["checks"]["python"]),
            ["python", "-B", "-m", "pytest"]
        );
        assert_eq!(
            strings(&plan["defaults"]["inputs"]),
            ["pyproject.toml", "tests/test_calc.py"]
        );
    }
}

#[test]
fn a_pytest_plugin_does_not_set_the_runner() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("go.mod"), "module example.com/calc\n").unwrap();
    fs::write(
        root.join("pyproject.toml"),
        "[dependency-groups]\ndev = ['pytest-cov']\n",
    )
    .unwrap();
    let plan = config(&cli(root, &["init", "--dry-run"], 0));
    assert_eq!(
        plan["checks"]
            .as_table()
            .unwrap()
            .keys()
            .collect::<Vec<_>>(),
        ["go"]
    );
}

fn explicit_init(root: &Path, args: &[&str], code: i32) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_stst"))
        .current_dir(root)
        .args(["init", "--json"])
        .args(args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn generates_and_runs_an_explicit_check_in_an_unrecognized_project() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("source with spaces.custom"), "synthetic source").unwrap();
    fs::write(root.join("project.custom"), "synthetic settings").unwrap();

    let args = [
        "--check",
        "custom.check",
        "--input",
        "source with spaces.custom",
        "--input",
        "project.custom",
        "--",
        "git",
        "init",
        "created repo",
    ];
    let mut preview_args = vec!["--dry-run"];
    preview_args.extend(args);
    let preview = explicit_init(root, &preview_args, 0);
    assert!(!root.join("stst.toml").exists());
    let plan = config(&preview);
    assert_eq!(
        strings(&plan["checks"]["custom.check"]),
        ["git", "init", "created repo"]
    );
    assert_eq!(
        strings(&plan["defaults"]["inputs"]),
        ["source with spaces.custom", "project.custom"]
    );
    let created = explicit_init(root, &args, 0);
    assert_eq!(created["config"], preview["config"]);
    assert!(!root.join("created repo").exists());
    assert_eq!(
        cli(root, &["verify"], 0)["checks"]["custom.check"]["status"],
        "pass"
    );
    assert!(root.join("created repo/.git").is_dir());
}

#[test]
fn keeps_program_flags_verbatim_and_rejects_missing_inputs() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let result = explicit_init(
        root,
        &[
            "--dry-run",
            "--check",
            "custom",
            "--input",
            "source.custom",
            "--",
            "check-tool",
            "--json",
            "--dry-run",
            "--",
            "one; two",
            "",
        ],
        0,
    );
    assert_eq!(
        strings(&config(&result)["checks"]["custom"]),
        ["check-tool", "--json", "--dry-run", "--", "one; two", ""]
    );
    explicit_init(root, &["--check", "custom", "--", "check-tool"], 2);
    assert!(!root.join("stst.toml").exists());
}

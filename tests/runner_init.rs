mod support;
use std::{fs, path::Path};
use support::cli;

fn layout(root: &Path) {
    for dir in ["tests", "src"] {
        fs::create_dir(root.join(dir)).unwrap();
    }
}

#[test]
fn init_requires_a_real_node_test_import_and_keeps_package_commands() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    layout(root);
    fs::write(root.join("src/price.js"), "export const price = 10;").unwrap();
    let test = root.join("tests/price.spec.js");
    fs::write(&test, "// migrated from 'node:test'\ntest('a',()=>{});").unwrap();
    fs::write(root.join("package.json"), r#"{"scripts":{"test":"jest"}}"#).unwrap();
    let v = cli(root, &["init", "--proof"], 2);
    assert_eq!(v["runners"][0]["status"], "unconfigured");
    assert!(!root.join("stst.toml").exists());
    fs::write(
        root.join("package.json"),
        r#"{"scripts":{"test":"node --test"}}"#,
    )
    .unwrap();
    fs::write(&test, "import {test} from 'node:test'; test('a',()=>{});").unwrap();
    let preview = cli(root, &["init", "--dry-run"], 0);
    assert_eq!(preview["runners"][0]["runner"], "node");
    let doc: toml::Table = toml::from_str(preview["config"].as_str().unwrap()).unwrap();
    assert_eq!(doc["checks"]["test"][0].as_str(), Some("npm"));
    assert_eq!(doc["proof"]["node"]["tests"][0].as_str(), Some("tests"));
    assert!(!root.join("stst.toml").exists());
    fs::write(root.join("tests/mixed.test.ts"), "test('b',()=>{});").unwrap();
    cli(root, &["init", "--proof"], 2);
}

#[test]
fn standalone_node_and_multiple_python_roots_use_bundled_suites() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    layout(root);
    fs::create_dir(root.join("test")).unwrap();
    fs::write(root.join("src/api.cjs"), "module.exports=5;").unwrap();
    fs::write(
        root.join("tests/api.spec.js"),
        "const {test}=require('node:test');test('a',()=>{});",
    )
    .unwrap();
    fs::write(root.join("src/calc.py"), "x=1\n").unwrap();
    for folder in ["test", "tests"] {
        fs::write(
            root.join(format!("{folder}/test_{folder}.py")),
            "import unittest\nclass A(unittest.TestCase):\n    def test_x(self): pass\n",
        )
        .unwrap();
    }
    let v = cli(root, &["init", "--base", "checks"], 0);
    let doc: toml::Table = toml::from_str(v["config"].as_str().unwrap()).unwrap();
    assert_eq!(
        doc["proof"]["unittest"]["tests"].as_array().unwrap().len(),
        2
    );
    for id in ["node", "unittest"] {
        assert_eq!(doc["checks"][id]["suite"].as_str(), Some(id));
    }
    let ctx = cli(root, &["context", "--checks"], 0);
    assert_eq!(ctx["proof"]["node"]["sources"][0], "src");
    assert_eq!(cli(root, &["init", "--proof"], 0)["status"], "exists");
}

#[test]
fn upgrades_preserve_comments_and_custom_profiles_and_never_execute_project_code() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    layout(root);
    fs::write(root.join("src/main.js"), "const n=1;").unwrap();
    fs::write(root.join("tests/main.test.js"), "require('node:test');").unwrap();
    let plan = "# keep this\n[proof.other]\nrunner='custom'\nsources=['src']\ntests=['tests']\ncommand=['git','init','unexpected']\n";
    let path = root.join("stst.toml");
    fs::write(&path, plan).unwrap();
    let preview = cli(root, &["init", "--proof", "--dry-run"], 0);
    assert_eq!(fs::read_to_string(&path).unwrap(), plan);
    let saved = cli(root, &["init", "--proof"], 0);
    assert_eq!(saved["status"], "updated");
    assert_eq!(saved["config"], preview["config"]);
    assert!(fs::read_to_string(&path).unwrap().starts_with(plan));
    assert_eq!(cli(root, &["init", "--proof"], 0)["status"], "exists");
    assert!(!root.join("unexpected").exists());
    for bad in [
        plan.replace("tests=['tests']", "tests=['src']"),
        plan.replace("src", "../src"),
        plan.replace("custom", "node"),
        plan.replace("command=", "typo="),
    ] {
        fs::write(&path, &bad).unwrap();
        cli(root, &["init", "--proof"], 2);
        assert_eq!(fs::read_to_string(&path).unwrap(), bad);
    }
}

mod support;
use serde_json::json;
use std::fs;
use support::cli;

#[test]
fn json_schema_exit_codes_and_partial_results() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("clean.ts"), "const x: unknown = 1;").unwrap();
    let actual = cli(root, &["lint", "clean.ts"], 0);
    assert_eq!(
        actual,
        json!({"version":1,"status":"pass","checked":1,"errors":[],"findings":[]})
    );
    fs::write(root.join("bad.ts"), "let x: any;").unwrap();
    let report = cli(root, &["lint", "bad.ts"], 1);
    assert_eq!(report["status"], "fail");
    let f = &report["findings"][0];
    assert_eq!(f["path"], "bad.ts");
    assert_eq!(f["rule"], "no-explicit-any");
    assert_eq!(f["line"], 1);
    assert_eq!(f["column"], 8);
    for key in ["reason", "fix"] {
        assert!(!f[key].as_str().unwrap().is_empty());
    }
    fs::write(root.join("syntax.ts"), "const = ;").unwrap();
    let mixed = cli(root, &["lint", "."], 2);
    assert_eq!(mixed["status"], "incomplete");
    assert_eq!(mixed["checked"], 2);
    assert_eq!(mixed["findings"].as_array().unwrap().len(), 1);
    assert!(mixed["errors"][0].as_str().unwrap().contains("syntax.ts"));
}

#[test]
fn invalid_input_never_passes() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("broken.toml"), "forbiden_literals = []").unwrap();
    for args in [
        &["lint", "."][..],
        &["lint", "missing.ts"],
        &["lint", "--config", "broken.toml", "."],
        &["check", "--staged"],
        &["lint", "--unknown"],
    ] {
        assert_eq!(cli(dir.path(), args, 2)["status"], "incomplete");
    }
}

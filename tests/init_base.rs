mod support;
use std::fs;
use support::cli;

#[test]
fn preview_and_select_discovered_sections() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for folder in ["client/src/views", "client/src/common", "server/src"] {
        fs::create_dir_all(root.join(folder)).unwrap();
    }
    for pkg in ["client", "server"] {
        fs::write(
            root.join(pkg).join("package.json"),
            r#"{"scripts":{"test":"never-execute"}} "#,
        )
        .unwrap();
    }
    fs::write(
        root.join("client/src/common/calc.ts"),
        "export const double=(value:number)=>value*2",
    )
    .unwrap();
    for file in ["first", "second"] {
        fs::write(
            root.join(format!("client/src/views/{file}.ts")),
            "import {double} from '../common/calc'; double(4)",
        )
        .unwrap();
    }
    fs::write(root.join("server/src/main.ts"), "debugger;").unwrap();
    let defaults = cli(root, &["init", "--dry-run"], 0);
    assert!(defaults["detected"]["utility"].is_string());
    assert!(!defaults["config"].as_str().unwrap().contains("[utilities"));
    let preview = cli(root, &["init", "--dry-run", "--base", "all"], 0);
    let doc: toml::Table = toml::from_str(preview["config"].as_str().unwrap()).unwrap();
    assert!(
        doc["checks"]
            .as_table()
            .unwrap()
            .contains_key("server.test")
    );
    assert_eq!(
        doc["ratchet"]["server"]["no-debugger"].as_integer(),
        Some(1)
    );
    assert_eq!(
        doc["architecture"][0]["dependencies"]["views"][0].as_str(),
        Some("common")
    );
    assert!(
        doc["utilities"]["double"]["example"]
            .as_str()
            .unwrap()
            .ends_with("first.ts")
    );
    assert!(!root.join(".stst-cache").exists());
    assert!(!root.join("stst.toml").exists());
    cli(root, &["init", "--base", "unknown"], 2);
    let result = cli(root, &["init", "--base", "architecture,utility,ratchet"], 0);
    let selected: toml::Table = toml::from_str(result["config"].as_str().unwrap()).unwrap();
    assert!(!selected.contains_key("checks") && !selected.contains_key("policy"));
    fs::write(
        root.join("client/src/common/calc.spec.ts"),
        "import '../views/first';",
    )
    .unwrap();
    assert_eq!(cli(root, &["verify"], 0)["findings"], serde_json::json!([]));
    fs::write(
        root.join("client/src/common/calc.ts"),
        "import '../views/first'; export const double=(value:number)=>value*2",
    )
    .unwrap();
    let changed = cli(root, &["verify"], 0);
    assert_eq!(changed["findings"][0]["severity"], "warn");
    fs::write(root.join("client/src/views/third.ts"), "debugger;").unwrap();
    cli(root, &["verify"], 1);
}

#[test]
fn native_only_init_never_accepts_debt_by_default() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("app.ts"), "debugger;").unwrap();
    let v = cli(root, &["init"], 0);
    assert!(!v["config"].as_str().unwrap().contains("[ratchet"));
    cli(root, &["verify"], 1);
    let prior = fs::read(root.join("stst.toml")).unwrap();
    assert_eq!(cli(root, &["init", "--base", "all"], 0)["status"], "exists");
    assert_eq!(prior, fs::read(root.join("stst.toml")).unwrap());
}

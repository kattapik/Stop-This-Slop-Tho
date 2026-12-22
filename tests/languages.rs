#[path = "support/repository.rs"]
mod repository;
mod support;

use repository::git;
use std::fs;
use support::cli;

const POLICY: &str = r#"
[[rule]]
id = "team/no-direct"
kind = "call"
pattern = "^direct$"
reason = "Use the shared client."
fix = "Call the shared client."
[[rule]]
id = "team/comment"
kind = "comment"
pattern = "TODO"
severity = "warn"
"#;

#[test]
fn one_policy_checks_four_languages_without_treating_strings_as_code() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("stst.toml"), POLICY).unwrap();
    for (name, source) in [
        ("web.ts", "// TODO\nfunction web(){ direct(); }"),
        ("app.rs", "// TODO\nfn rust_helper(){ direct(); }"),
        ("app.py", "# TODO\ndef python_helper(): direct()\n"),
        (
            "app.go",
            "package app\n// TODO\nfunc GoHelper() { direct() }\n",
        ),
    ] {
        fs::write(root.join(name), source).unwrap();
    }
    let result = cli(root, &["verify"], 1);
    assert_eq!(
        result["languages"],
        serde_json::json!({"js_ts":1,"rust":1,"python":1,"go":1})
    );
    let items = result["findings"].as_array().unwrap();
    assert_eq!(items.len(), 8);
    for pair in items.as_chunks::<2>().0 {
        assert_eq!(pair[0]["severity"], "warn");
        assert_eq!(pair[1]["rule"], "team/no-direct");
        assert_eq!(pair[1]["line"], pair[0]["line"].as_u64().unwrap() + 1);
    }
    for name in ["rust_helper", "python_helper", "GoHelper"] {
        let row = &cli(root, &["context", "--utility", name], 0)["utility"][0];
        assert_eq!(row["name"], name);
        assert_eq!(row["analysis"], "definition");
        assert!(row.get("consumers").is_none());
    }
    for (name, source) in [
        ("web.ts", r#"const s = "direct() // TODO";"#),
        ("app.rs", r#"fn f(){ let s = "direct() // TODO"; }"#),
        ("app.py", "s = 'direct() # TODO'\n"),
        ("app.go", "package app\nvar s = \"direct() // TODO\"\n"),
    ] {
        fs::write(root.join(name), source).unwrap();
    }
    assert_eq!(cli(root, &["verify"], 0)["findings"], serde_json::json!([]));
}

#[test]
fn parse_failures_and_unsupported_rules_are_incomplete() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for (name, source) in [
        ("x.rs", "fn bad("),
        ("x.py", "def bad(:"),
        ("x.go", "package x\nfunc bad("),
    ] {
        fs::write(root.join(name), source).unwrap();
        let v = cli(root, &["lint", name], 2);
        assert!(v["errors"][0].as_str().unwrap().contains(name));
        fs::remove_file(root.join(name)).unwrap();
    }
    fs::write(root.join("x.py"), "ok = 1").unwrap();
    let rule = "[[rule]]\nid='web/check'\nkind='forbid-call'\nfrom='pkg'\nsymbol='unsafeCall'\n";
    fs::write(root.join("stst.toml"), rule).unwrap();
    let v = cli(root, &["verify"], 2);
    assert!(v["errors"][0].as_str().unwrap().contains("web/check"));
    fs::write(root.join("stst.toml"), format!("{rule}include=['**/*.ts']")).unwrap();
    cli(root, &["verify"], 0);
}

#[test]
fn non_js_syntax_setup_and_staged_content_use_the_same_policy() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    fs::write(root.join("main.rs"), "fn main() {}").unwrap();
    let v = cli(root, &["init", "--base", "convention"], 0);
    assert_eq!(v["languages"]["rust"], 1);
    assert!(!v["config"].as_str().unwrap().contains("no-explicit-any"));
    fs::write(root.join("stst.toml"), POLICY).unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);
    fs::write(root.join("main.rs"), "fn main() { direct(); }").unwrap();
    git(root, &["add", "main.rs"]);
    fs::write(root.join("main.rs"), "fn main() {}").unwrap();
    assert_eq!(
        cli(root, &["verify", "--staged"], 1)["findings"][0]["rule"],
        "team/no-direct"
    );
    cli(root, &["verify"], 0);
}

#[test]
fn direct_imports_obey_layer_boundaries() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("src/domain")).unwrap();
    fs::write(
        root.join("stst.toml"),
        r#"
[aliases]
"example.com/app/" = "src/"
[[architecture]]
scope = "src"
[architecture.layers]
domain = "domain/**"
infra = "infra/**"
[architecture.dependencies]
domain = []
infra = ["domain"]
"#,
    )
    .unwrap();
    for (name, source) in [
        ("main.rs", "use crate::infra::database;"),
        ("main.py", "from src.infra import database"),
        (
            "main.go",
            "package domain\nimport \"example.com/app/infra\"\n",
        ),
    ] {
        fs::write(root.join("src/domain").join(name), source).unwrap();
    }
    let v = cli(root, &["verify"], 1);
    assert_eq!(v["findings"].as_array().unwrap().len(), 3);
    assert!(
        v["findings"]
            .as_array()
            .unwrap()
            .iter()
            .all(|f| f["rule"] == "architecture/src/domain/infra")
    );
    for name in ["main.rs", "main.py", "main.go"] {
        let path = root.join("src/domain").join(name);
        fs::write(
            &path,
            fs::read_to_string(&path)
                .unwrap()
                .replace("infra", "domain"),
        )
        .unwrap();
    }
    cli(root, &["verify"], 0);
}

#[test]
fn ratchet_counts_portable_rules_and_ignores_warnings() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("policy.toml"), POLICY).unwrap();
    fs::write(root.join("app.py"), "# TODO\ndirect()\n").unwrap();
    let v = cli(root, &["init", "--base", "ratchet"], 0);
    assert_eq!(v["counts"]["."], serde_json::json!({"team/no-direct":1}));
    assert_eq!(cli(root, &["verify"], 0)["findings"][0]["severity"], "warn");
    fs::write(
        root.join("main.go"),
        "package main\nfunc main() { direct() }\n",
    )
    .unwrap();
    assert_eq!(
        cli(root, &["verify"], 1)["ratchet"]["counts"]["."]["team/no-direct"],
        2
    );
}

#[test]
fn syntax_only_and_missing_tool_are_distinct() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("main.py"), "def greet(): return 'hello'\n").unwrap();
    cli(root, &["init"], 0);
    assert_eq!(cli(root, &["verify"], 0)["languages"]["python"], 1);
    fs::write(
        root.join("stst.toml"),
        "[checks.custom]\ninputs=['main.py']\ncommand=['stst-missing-tool-for-test']",
    )
    .unwrap();
    assert_eq!(
        cli(root, &["verify"], 2)["checks"]["custom"]["status"],
        "incomplete"
    );
}

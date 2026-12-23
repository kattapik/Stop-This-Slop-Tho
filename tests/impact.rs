#[path = "support/repository.rs"]
mod repository;
mod support;

use repository::git;
use std::{fs, path::Path, process::Command};
use support::cli;

const PROVIDER: &str = "packages/core/src/receipt.ts";
const CALLER: &str = "packages/ui/src/summary.ts";
const CHANGED: &str = "export interface Receipt { note?: string }\n";
const PLAN: &str = r#"
[checks.ui]
command = ["git", "--version"]
inputs = ["packages/ui/src"]

[checks.other]
command = ["git", "--version"]
inputs = ["packages/other/src"]
"#;

fn staged_repo(plan: &str) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    git(root, &["init", "-q"]);
    fs::write(root.join("stst.toml"), plan).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"workspaces":["./packages/*"]}"#,
    )
    .unwrap();
    for name in ["core", "middle", "ui", "other"] {
        let package = root.join("packages").join(name);
        fs::create_dir_all(package.join("src")).unwrap();
        let dependencies = if name == "ui" {
            r#","dependencies":{"@demo/middle":"*"}"#
        } else {
            ""
        };
        fs::write(
            package.join("package.json"),
            format!(r#"{{"name":"@demo/{name}"{dependencies}}}"#),
        )
        .unwrap();
        fs::write(package.join("src/index.ts"), "export {}").unwrap();
    }
    fs::write(
        root.join("packages/middle/tsconfig.json"),
        r#"{"references":[{"path":"../core"}]}"#,
    )
    .unwrap();
    fs::write(root.join("packages/core/tsconfig.json"), "{}").unwrap();
    fs::write(
        root.join(PROVIDER),
        "export interface Receipt { total: number }\n",
    )
    .unwrap();
    fs::write(root.join(CALLER), "import type {Receipt as Row} from '@demo/core';\nexport function summary(row: Row) { return row.total; }\n").unwrap();
    git(root, &["add", "."]);
    d
}

fn repo(plan: &str) -> tempfile::TempDir {
    let d = staged_repo(plan);
    git(d.path(), &["commit", "-qm", "trusted"]);
    d
}

fn output(root: &Path, args: &[&str]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_stst"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn blocked_contract_reports_untouched_caller_using_only_the_index() {
    let d = repo(PLAN);
    let root = d.path();
    fs::write(root.join(PROVIDER), CHANGED).unwrap();
    git(root, &["add", PROVIDER]);
    fs::write(root.join(CALLER), "export {}").unwrap();
    fs::write(root.join("packages/ui/package.json"), "{}").unwrap();
    fs::write(root.join("stst.toml"), "invalid").unwrap();
    let args = ["verify", "--staged", "--impact"];
    let v = cli(root, &args, 1);
    assert_eq!(v["phase"], "integrity");
    assert_eq!(v["findings"][0]["repair"]["expected"], "total: number");
    assert_eq!(v["checks"], serde_json::json!({}));
    let impact = &v["impact"];
    assert_eq!(impact["source"], "index");
    let site = &impact["usages"][0];
    assert_eq!(site["target"], "Receipt.total");
    assert_eq!(site["path"], CALLER);
    assert_eq!(site["line"], 2);
    assert_eq!(site["function"], "summary");
    assert_eq!(site["changed"], false);
    assert_eq!(site["checks"]["ui"], "not_run");
    assert_eq!(
        site["discovery"],
        serde_json::json!(["stst", "context", "--utility", "--for", CALLER])
    );
    let route = &impact["consumers"][1];
    assert_eq!(
        route["path"],
        serde_json::json!(["packages/core", "packages/middle", "packages/ui"])
    );
    assert_eq!(
        route["via"],
        serde_json::json!(["ts_reference", "dependency"])
    );
    let text = output(root, &args);
    assert!(
        text.contains("Receipt.total")
            && text.contains("summary.ts:2")
            && text.contains("ui not run")
            && text.contains("total: number"),
        "{text}"
    );
}

#[test]
fn first_index_uses_staged_paths_without_claiming_a_trusted_base() {
    let d = staged_repo(PLAN);
    let v = cli(d.path(), &["verify", "--staged", "--impact"], 0);
    assert_eq!(v["summary"]["integrity"]["status"], "not_run");
    assert_eq!(v["impact"]["consumers"][1]["changed"], true);
    assert_eq!(v["impact"]["consumers"][1]["checks"]["ui"], "not_run");
}

#[test]
fn independent_block_keeps_allowed_contracts_separate_from_violations() {
    let d = repo(&format!("contract_checks=['ui']\n{PLAN}"));
    let root = d.path();
    fs::write(root.join(PROVIDER), CHANGED).unwrap();
    fs::write(root.join("new.test.ts"), "test.skip('hidden',()=>{});").unwrap();
    let v = cli(root, &["verify", "--impact"], 1);
    assert_eq!(v["findings"], cli(root, &["verify"], 1)["findings"]);
    assert_eq!(
        v["integrity"]["changes"][0]["repair"]["target"],
        "Receipt.total"
    );
    assert_eq!(v["impact"]["usages"][0]["checks"]["ui"], "not_run");
}

#[test]
fn bad_graph_keeps_the_original_failure_and_cannot_return_success() {
    let d = repo(PLAN);
    let root = d.path();
    fs::write(root.join("packages/middle/tsconfig.json"), "{").unwrap();
    git(root, &["add", "packages/middle/tsconfig.json"]);
    let blocked = cli(root, &["verify", "--staged", "--impact"], 2);
    assert_eq!(blocked["findings"][0]["rule"], "policy/protected-change");
    git(
        root,
        &["commit", "-qm", "fixture with unreadable project graph"],
    );
    let v = cli(root, &["verify", "--staged", "--impact"], 2);
    assert!(
        v["reason"]
            .as_str()
            .unwrap()
            .contains("No staged supported sources")
    );
    assert_eq!(v["impact"]["status"], "incomplete");
    assert!(
        v["impact"]["reason"]
            .as_str()
            .unwrap()
            .contains("tsconfig.json")
    );
    fs::write(root.join("new.ts"), "export const ok = 1").unwrap();
    git(root, &["add", "new.ts"]);
    cli(root, &["verify", "--staged"], 0);
    assert_eq!(
        cli(root, &["verify", "--staged", "--impact"], 2)["impact"]["status"],
        "incomplete"
    );
}

#[test]
fn cycles_stop_at_the_provider_and_keep_the_failing_consumer_visible() {
    let d = staged_repo(&PLAN.replace(
        "command = [\"git\", \"--version\"]",
        "command = [\"git\", \"diff\", \"--exit-code\", \"--\", \"packages/core\"]",
    ));
    let root = d.path();
    fs::write(
        root.join("packages/core/package.json"),
        r#"{"name":"@demo/core","peerDependencies":{"@demo/ui":"*"}}"#,
    )
    .unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "cycle"]);
    fs::write(
        root.join(PROVIDER),
        "export interface Receipt {total:number; fee?:number}",
    )
    .unwrap();
    let v = cli(root, &["verify", "--quick", "--impact"], 1);
    let routes = v["impact"]["consumers"].as_array().unwrap();
    assert_eq!(routes.len(), 2);
    assert_eq!(routes[1]["checks"]["ui"], "fail");
    assert_eq!(v["summary"]["checks"]["fail"], 1);
    assert_eq!(v["checks"]["other"]["status"], "out_of_scope");
}

#[test]
fn graph_distinguishes_unchecked_consumers_and_actual_check_results() {
    let d = repo(PLAN);
    let root = d.path();
    fs::write(
        root.join(PROVIDER),
        "export interface Receipt { total:number; note?:string }",
    )
    .unwrap();
    let v = cli(root, &["verify", "--quick", "--impact"], 0);
    assert_eq!(v["scope"], "focused");
    assert_eq!(v["checks"]["other"]["status"], "out_of_scope");
    let routes = v["impact"]["consumers"].as_array().unwrap();
    assert_eq!(routes.len(), 2);
    assert_eq!(routes[0]["checks"], serde_json::json!({}));
    assert_eq!(routes[1]["checks"]["ui"], "pass");
    assert_eq!(routes[1]["changed"], false);
    assert_eq!(v["impact"]["usages"], serde_json::json!([]));
    assert_eq!(v["impact"]["selection"], "matched_inputs");
    let text = output(root, &["verify", "--quick", "--impact"]);
    assert!(
        text.contains("packages/core -> packages/middle -> packages/ui")
            && text.contains("no declared check"),
        "{text}"
    );
    let broad = cli(root, &["verify", "--changed", "unowned", "--impact"], 0);
    assert_eq!(broad["scope"], "full");
    assert_eq!(broad["impact"]["selection"], "unknown_input");
}

#[test]
fn trusted_contract_requires_full_plan_and_links_checks_to_field_reads() {
    let d = repo(&format!("contract_checks=['ui']\n{PLAN}"));
    let root = d.path();
    fs::write(root.join(PROVIDER), CHANGED).unwrap();
    let v = cli(root, &["verify", "--quick", "--impact"], 0);
    assert_eq!(v["scope"], "full");
    assert_eq!(v["integrity"]["status"], "verified_by_plan");
    assert_eq!(v["impact"]["selection"], "contract_checks");
    assert_eq!(v["impact"]["usages"][0]["checks"]["ui"], "pass");
    assert_eq!(v["checks"]["other"]["status"], "pass");
    fs::write(
        root.join(CALLER),
        "type Cart = {total: number}; function summary(row: Cart) { return row.total; }",
    )
    .unwrap();
    let v = cli(root, &["verify", "--quick", "--impact"], 0);
    assert_eq!(v["impact"]["usages"], serde_json::json!([]));
    assert_eq!(v["impact"]["consumers"][1]["changed"], true);
}

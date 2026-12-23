#[path = "support/repository.rs"]
mod repository;
mod support;

use repository::git;
use serde_json::json;
use std::{fs, path::Path, process::Command};
use support::cli;

fn write(root: &Path, path: &str, source: &str) {
    let file = root.join(path);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, source).unwrap();
}

#[test]
fn utility_lookup_works_when_the_git_cache_cannot_be_created() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    let cache = ".git/stst-context";
    write(root, cache, "keep");
    write(root, "src/page.ts", "export function paginate() {}");

    let context = ["context", "--utility", "paginate", "--for", "src/list.ts"];
    let found = cli(root, &context, 0);
    assert_eq!(found["utility"][0]["route"]["from"], "./page");
    assert_eq!(found["index"]["reused"], 0);
    assert!(!root.join(".stst-cache").exists());
    assert_eq!(fs::read_to_string(root.join(cache)).unwrap(), "keep");

    cli(root, &["lint", "src", "--cache", cache], 2);
    write(root, "src/page.ts", "const = ;");
    let invalid = cli(root, &context, 2);
    assert!(invalid["errors"][0].as_str().unwrap().contains("page.ts"));
}

#[test]
fn rule_discovery_survives_a_failed_cache_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    let blocked = root.join(".git/stst-context/stst-index-v1.json");
    fs::create_dir_all(&blocked).unwrap();
    write(root, "src/page.ts", "export function paginate() {}");
    let args = ["rule", "discover", "paginate", "--for", "src/list.ts"];
    let found = cli(root, &args, 0);
    assert_eq!(found["utility"][0]["route"]["from"], "./page");
    assert!(blocked.is_dir());
    cli(root, &["lint", "src", "--cache", ".git/stst-context"], 2);
    write(root, "src/page.ts", "export {}");
    assert_eq!(cli(root, &args, 0)["utility"], json!([]));
}

#[test]
fn a_new_caller_sees_the_public_name_and_loses_it_when_the_barrel_changes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "stst.toml",
        r#"
[aliases]
"@/" = "modules/"
[utilities.writer]
from = "@/reports"
symbol = "writeRows"
example = "modules/orders/history.ts"
[[rule]]
id = "architecture/public"
kind = "public-entrypoint"
from = "modules"
"#,
    );
    write(
        root,
        "modules/reports/internal.ts",
        "export const encode = rows => rows.join(',')",
    );
    let barrel = "modules/reports/index.ts";
    write(
        root,
        barrel,
        "export { encode as writeRows } from './internal'",
    );
    write(
        root,
        "tests/writer.ts",
        "export const writeRows = rows => rows",
    );
    write(
        root,
        "modules/orders/manual.ts",
        "const result = rows.join(',')",
    );
    write(
        root,
        "modules/orders/history.ts",
        "import {writeRows} from '@/reports'; writeRows([])",
    );
    let args = [
        "context",
        "--utility",
        "writeRows",
        "--for",
        "modules/orders/new.ts",
    ];
    let cold = cli(root, &args, 0);
    assert_eq!(
        cold["declared"]["writer"]["example"],
        "modules/orders/history.ts"
    );
    assert_eq!(cold["utility"].as_array().unwrap().len(), 1, "{cold}");
    let route = &cold["utility"][0]["route"];
    assert_eq!(route["from"], "@/reports");
    assert_eq!(route["symbol"], "writeRows");
    let output = Command::new(env!("CARGO_BIN_EXE_stst"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let screen = String::from_utf8(output.stdout).unwrap();
    assert!(
        screen.contains("writeRows(rows)")
            && screen.contains("@/reports")
            && !screen.contains("internal.ts")
            && screen.matches("history.ts").count() == 1,
        "{screen}"
    );
    let warm = cli(root, &args, 0);
    assert_eq!(warm["utility"], cold["utility"]);
    assert_eq!(warm["index"]["reused"], cold["index"]["files"]);
    write(root, "modules/orders/history.ts", "export {}");
    assert!(
        cli(root, &args, 0)["declared"]["writer"]
            .get("example")
            .is_none()
    );
    write(root, barrel, "export {}");
    let stale = cli(root, &args, 0);
    assert_eq!(stale["utility"], json!([]));
    assert_eq!(stale["declared"]["writer"]["status"], "unresolved");
    assert_eq!(cli(root, &["verify"], 0)["findings"], json!([]));
    cli(
        root,
        &[
            "context",
            "--utility",
            "--tests",
            "--for",
            "modules/orders/new.ts",
        ],
        2,
    );
    let test = cli(
        root,
        &["context", "--utility", "--tests", "--for", "tests/new.ts"],
        0,
    );
    assert_eq!(test["utility"][0]["name"], "writeRows");
    assert_eq!(test["declared"], json!({}));
}

#[test]
fn isolation_filters_before_the_result_limit_and_does_not_leak_across_callers() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "policy.toml",
        r#"
[[rule]]
id = "architecture/isolated"
kind = "isolate-features"
from = "parts"
"#,
    );
    for i in 0..13 {
        write(
            root,
            &format!("parts/a/f{i}.ts"),
            &format!("export const private{i} = x => x * 3"),
        );
    }
    write(root, "shared/math.ts", "export const scale = x => x * 3");
    let lookup = |file| cli(root, &["context", "--utility", "--for", file], 0);
    assert_eq!(
        lookup("parts/a/new.ts")["utility"]
            .as_array()
            .unwrap()
            .len(),
        12
    );
    let isolated = lookup("parts/b/new.ts");
    assert_eq!(
        isolated["utility"].as_array().unwrap().len(),
        1,
        "{isolated}"
    );
    assert_eq!(isolated["utility"][0]["name"], "scale");
    cli(root, &["context", "--for", "parts/b/new.ts"], 2);
    cli(root, &["context", "--utility", "--for", "../outside.ts"], 2);
}

#[test]
fn duplicate_advice_skips_the_popular_but_private_helper() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, "stst.toml", "extends = 'team.toml'");
    write(
        root,
        "team.toml",
        r#"
[levels]
"reuse/duplicate-logic" = "warn"
[[rule]]
id = "architecture/public"
kind = "public-entrypoint"
from = "units"
"#,
    );
    write(
        root,
        "units/a/private.ts",
        "export const internalCost = (x,y) => (x-1)*y",
    );
    write(
        root,
        "units/a/caller.ts",
        "import {internalCost} from './private'; internalCost(3,4)",
    );
    write(
        root,
        "shared/math.ts",
        "export const discountedCost = (x,y) => (x-1)*y",
    );
    let file = "units/b/cost.ts";
    write(root, file, "const result = count * price - price");
    let explain = cli(root, &["explain", file], 0);
    assert!(
        explain["rules"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["id"] == "reuse/duplicate-logic"
                && r["severity"] == "warn"
                && r["level_source"] == "team.toml"),
        "{explain}"
    );
    let report = cli(root, &["verify"], 0);
    let advice = report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| {
            Path::new(f["path"].as_str().unwrap()) == Path::new(file)
                && f["rule"] == "reuse/duplicate-logic"
        })
        .unwrap_or_else(|| panic!("{report}"));
    let fix = advice["fix"].as_str().unwrap();
    assert!(
        fix.contains("discountedCost") && !fix.contains("internalCost"),
        "{fix}"
    );
    fs::remove_file(root.join("shared/math.ts")).unwrap();
    let blocked = cli(root, &["verify"], 0);
    let warning = &blocked["findings"][0];
    assert_eq!(warning["severity"], "warn");
    assert!(
        warning["fix"]
            .as_str()
            .unwrap()
            .contains("No permitted import")
    );
    assert!(warning.get("repair").is_none());
}

#[test]
fn lookup_checks_explicit_extensions_star_exports_and_future_cycles() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "stst.toml",
        r#"
[levels]
"architecture/no-cycles" = "error"
[utilities.clock]
from = "../clock.ts"
symbol = "now"
[utilities.mixed]
from = "../mixed"
symbol = "now"
"#,
    );
    write(root, "clock.js", "export const now = () => Date.now()");
    write(
        root,
        "mixed.ts",
        "export * from './clock'; export * from 'outside'",
    );
    write(
        root,
        "logger.ts",
        "import './area'; export const log = x => x",
    );
    let lookup = |path| cli(root, &["context", "--utility", "--for", path], 0);
    let before = lookup("area/other.ts");
    assert_eq!(before["declared"]["clock"]["status"], "unresolved");
    assert_eq!(before["declared"]["mixed"]["status"], "unresolved");
    assert!(
        before["utility"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["name"] == "log")
    );
    let after = lookup("area/index.ts");
    assert!(
        !after["utility"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["name"] == "log")
    );
}

#[test]
fn registry_checks_scope_and_requires_a_complete_declaration() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let args = ["context", "--utility", "--for", "app/task.ts"];
    for fields in [
        "from = '../clock'",
        "from = '../clock'\nsymbol = 'now'\nimport = 'ambiguous'",
    ] {
        write(root, "stst.toml", &format!("[utilities.clock]\n{fields}"));
        cli(root, &args, 2);
    }
    write(root, "clock.ts", "export const now = () => Date.now()");
    write(
        root,
        "stst.toml",
        r#"
[utilities.clock]
from = "../clock"
symbol = "now"
[[rule]]
id = "time/no-clock"
kind = "forbid-call"
from = "../clock"
symbol = "now"
include = ["app/**"]
"#,
    );
    let restricted = cli(root, &args, 0);
    assert_eq!(
        restricted["declared"]["clock"]["restricted_by"],
        "time/no-clock"
    );
    assert_eq!(restricted["utility"], json!([]));
    let elsewhere = cli(root, &["context", "--utility", "--for", "jobs/task.ts"], 0);
    assert_eq!(elsewhere["declared"]["clock"]["status"], "available");
}

#[test]
fn staged_repair_and_ratchet_use_the_staged_helper() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    write(
        root,
        "stst.toml",
        r#"
[ratchet."mail"]
"team/message" = 0
[[rule]]
id = "team/message"
kind = "require-utility"
from = "./message"
symbol = "compose"
pattern = '^send$'
properties = ["subject", "body"]
"#,
    );
    write(
        root,
        "mail/message.ts",
        "export const compose = (subject,body) => ({subject,body})",
    );
    let caller = "mail/send.ts";
    write(root, caller, "send({subject,body})");
    git(root, &["add", "."]);
    write(
        root,
        caller,
        "import {compose} from './message'; send(compose(subject,body))",
    );
    cli(root, &["verify"], 0);
    let report = cli(root, &["verify", "--staged"], 1);
    assert_eq!(
        report["ratchet"]["counts"]["mail"]["team/message"], 1,
        "{report}"
    );
    assert_eq!(
        report["findings"][0]["repair"]["action"], "use-utility",
        "{report}"
    );
}

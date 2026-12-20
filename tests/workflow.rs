#[path = "support/repository.rs"]
mod repository;
mod support;
use std::{fs, process::Command};
use support::cli;

const POLICY: &str = r#"
[policy.team]
title = "Shared utilities"
description = "Use the approved page builder"
rules = {"reuse/page" = "error", "no-debugger" = "warn"}

[[rule]]
id = "reuse/page"
kind = "require-utility"
from = "./page"
symbol = "paginate"
pattern = 'findMany$'
properties = ["skip", "take"]
"#;

#[test]
fn one_command_reports_the_fix_and_resolves_local_bindings() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("stst.toml"),
        format!("{POLICY}\n[defaults]\ninputs=['src']\n[checks]\nunit=['git','--version']"),
    )
    .unwrap();
    fs::create_dir(root.join("src")).unwrap();
    let file = root.join("src/a.ts");
    fs::write(
        &file,
        "const opts={skip:page*size-size,take:size}; db.findMany(opts)",
    )
    .unwrap();
    let out = cli(root, &["verify"], 1);
    assert_eq!(out["findings"][0]["rule"], "reuse/page");
    let raw = Command::new(env!("CARGO_BIN_EXE_stst"))
        .current_dir(root)
        .arg("verify")
        .output()
        .unwrap();
    let text = String::from_utf8(raw.stdout).unwrap();
    assert!(
        text.contains("paginate") && text.contains("a.ts:1") && text.lines().count() <= 3,
        "{text}"
    );
    fs::write(
        &file,
        "import {paginate as page} from './page';const opts=page(p,n);db.findMany(opts);debugger;",
    )
    .unwrap();
    let pass = cli(root, &["verify"], 0);
    assert_eq!(pass["checks"]["unit"]["status"], "pass");
    assert_eq!(pass["findings"][0]["severity"], "warn");
    let ctx = cli(root, &["context", "--convention"], 0);
    assert!(ctx.to_string().contains("Shared utilities"));
    assert!(ctx.get("utility").is_none());
}

#[test]
fn index_counts_distinct_consumers_and_refreshes() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    fs::write(
        root.join("page.ts"),
        "export function paginate(page:number,size:number){return (page-1)*size}",
    )
    .unwrap();
    for file in ["x.ts", "y.ts"] {
        fs::write(
            root.join(file),
            "import {paginate as p} from './page';p(1,2);p(2,3);",
        )
        .unwrap();
    }
    let get = || cli(root, &["context", "--utility", "paginate"], 0);
    let v = get();
    assert_eq!(v["utility"][0]["consumers"], 2);
    assert!(v.get("architecture").is_none());
    fs::remove_file(root.join("y.ts")).unwrap();
    assert_eq!(get()["utility"][0]["consumers"], 1);
    assert_eq!(get()["index"]["reused"], 2);
}

#[test]
fn staged_policy_uses_index_not_worktree() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    repository::git(root, &["init", "-q"]);
    fs::write(root.join("policy.toml"), POLICY).unwrap();
    fs::write(root.join("app.ts"), "db.findMany({skip:0,take:5})").unwrap();
    repository::git(root, &["add", "."]);
    fs::write(root.join("policy.toml"), "").unwrap();
    fs::write(root.join("app.ts"), "db.findMany({where:{}})").unwrap();
    assert_eq!(
        cli(root, &["verify", "--staged"], 1)["findings"][0]["rule"],
        "reuse/page"
    );
}

#[test]
fn utility_policy_distinguishes_manual_arithmetic_and_import_provenance() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    fs::write(root.join("policy.toml"), POLICY).unwrap();
    for (source, code) in [
        ("db.findMany({skip:(p-1)*n,take:n})", 1),
        ("db.findMany({take:n,skip:p*n-n})", 1),
        (
            "import {paginate} from './wrong';db.findMany(paginate(p,n))",
            1,
        ),
        (
            "import {paginate} from './page';function list(paginate){db.findMany(paginate(p,n))}",
            1,
        ),
        (
            "import * as pages from './page';db.findMany(pages.paginate(p,n))",
            0,
        ),
        ("db.findMany({cursor:id,take:n})", 0),
        ("const opts={skip:1,take:n};db.findMany({...opts})", 1),
        (
            "import {paginate} from './page';db.findMany({...paginate(p,n),where:{}})",
            0,
        ),
        (
            "import {paginate} from './page';db.findMany({...paginate(p,n),skip:1})",
            1,
        ),
        ("other({skip:0,take:n})", 0),
    ] {
        fs::write(root.join("query.ts"), source).unwrap();
        let v = cli(root, &["verify"], code);
        assert_eq!(
            v["findings"].as_array().unwrap().len(),
            code as usize,
            "{source}"
        );
    }
}

#[test]
fn duplicate_logic_is_opt_in_and_advisory() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    fs::write(
        root.join("page.ts"),
        "export const paginate=(p,n)=>({skip:(p-1)*n,take:n})",
    )
    .unwrap();
    fs::write(root.join("q.ts"), "const offset=(page-1)*size").unwrap();
    assert_eq!(cli(root, &["verify"], 0)["findings"], serde_json::json!([]));
    fs::write(
        root.join("stst.toml"),
        "[levels]\n'reuse/duplicate-logic'='warn'",
    )
    .unwrap();
    let v = cli(root, &["verify"], 0);
    assert_eq!(v["findings"][0]["severity"], "warn");
    assert!(
        v["findings"][0]["fix"]
            .as_str()
            .unwrap()
            .contains("paginate")
    );
    fs::write(root.join("q.ts"), "const offset=(page+1)*size").unwrap();
    assert_eq!(cli(root, &["verify"], 0)["findings"], serde_json::json!([]));
}

#[test]
#[ignore = "creates 5000 consumer files"]
fn five_thousand_consumers() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    fs::write(
        root.join("page.ts"),
        "export function paginate(p:number,n:number){return {skip:(p-1)*n,take:n}}",
    )
    .unwrap();
    fs::write(root.join("policy.toml"), POLICY).unwrap();
    for i in 0..5000 {
        fs::write(
            root.join(format!("query{i}.ts")),
            "import {paginate as page} from './page';db.findMany(page(p,n))",
        )
        .unwrap();
    }
    let get = || cli(root, &["context", "--utility", "paginate"], 0);
    let first = get();
    assert_eq!(first["utility"][0]["consumers"], 5000);
    assert_eq!(first["index"]["reused"], 0);
    assert_eq!(cli(root, &["verify"], 0)["checked"], 5001);
    fs::write(root.join("query42.ts"), "db.findMany({skip:p*n-n,take:n})").unwrap();
    let next = get();
    assert_eq!(next["utility"][0]["consumers"], 4999);
    assert_eq!(next["index"]["reused"], 5000);
    let v = cli(root, &["verify"], 1);
    assert_eq!(v["findings"].as_array().unwrap().len(), 1);
    assert_eq!(v["findings"][0]["path"], "query42.ts");
}

#[test]
fn combined_sections_skip_source_scan_and_show_dependencies() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    fs::write(
        root.join("stst.toml"),
        r#"
[[architecture]]
scope="src/*"
layers={core=["billing/**","cart/**"],db="store/**"}
dependencies={core=[],db=["core"]}
[checks.unit]
command=["git","--version"]
inputs=["src"]
"#,
    )
    .unwrap();
    fs::write(root.join("invalid.ts"), "const = ;").unwrap();
    let v = cli(root, &["context", "--architecture", "--checks"], 0);
    assert_eq!(
        v["architecture"]["layouts"][0]["layers"]["core"][1],
        "cart/**"
    );
    assert_eq!(v["checks"]["unit"]["command"][0], "git");
    assert!(v.get("utility").is_none() && v.get("convention").is_none());
    assert!(!root.join(".stst-cache").exists());
    cli(root, &["context", "--utility", "function"], 2);
}

#[test]
fn compact_output_caps_errors_without_losing_json_findings() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    fs::write(root.join("bad.js"), "debugger;\n".repeat(9)).unwrap();
    let raw = Command::new(env!("CARGO_BIN_EXE_stst"))
        .current_dir(root)
        .arg("verify")
        .output()
        .unwrap();
    let text = String::from_utf8(raw.stdout).unwrap();
    assert_eq!(raw.status.code(), Some(1));
    assert_eq!(text.lines().count(), 6);
    assert!(text.contains("+4 more (--json)"));
    assert_eq!(
        cli(root, &["verify"], 1)["findings"]
            .as_array()
            .unwrap()
            .len(),
        9
    );
}

#[test]
fn quick_uses_git_changes_and_default_runs_all_checks() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    repository::git(root, &["init", "-q"]);
    fs::write(root.join("stst.toml"),"[checks.a]\ninputs=['a']\ncommand=['git','--version']\n[checks.b]\ninputs=['b']\ncommand=['git','--version']").unwrap();
    for f in ["a", "b"] {
        fs::write(root.join(f), "before").unwrap();
    }
    repository::git(root, &["add", "."]);
    repository::git(root, &["commit", "-qm", "base"]);
    fs::write(root.join("a"), "after").unwrap();
    let v = cli(root, &["verify", "--quick"], 0);
    assert_eq!(v["checks"]["b"]["status"], "out_of_scope");
    assert_eq!(v["checks"]["a"]["status"], "pass");
    assert_eq!(cli(root, &["verify"], 0)["checks"]["b"]["status"], "pass");
}

#[test]
fn barrels_rank_pure_candidates_and_refresh() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    fs::create_dir(root.join("shared")).unwrap();
    fs::write(root.join("page.ts"),"export function paginate(p:number,n:number){return {skip:(p-1)*n,take:n}} export const random=()=>Math.random(); export const capture=(x)=>x+globalValue").unwrap();
    fs::write(root.join("shared/index.ts"), "export * from '../bridge'").unwrap();
    fs::write(
        root.join("bridge.ts"),
        "export {paginate as build} from './page';export * from './shared'",
    )
    .unwrap();
    for file in ["x.ts", "y.ts"] {
        fs::write(
            root.join(file),
            "import {build as p} from './shared';p(1,2)",
        )
        .unwrap();
    }
    fs::write(root.join("type.ts"), "import type {build} from './shared'").unwrap();
    let get = || cli(root, &["context", "--utility"], 0);
    let v = get();
    let first = &v["utility"][0];
    assert_eq!(first["consumers"], 2);
    assert_eq!(first["name"], "paginate");
    assert_eq!(first["pure_candidate"], true);
    assert_eq!(first["recommended"], true);
    for other in &v["utility"].as_array().unwrap()[1..] {
        assert_eq!(other["pure_candidate"], false);
    }
    fs::write(root.join("bridge.ts"), "export * from './shared'").unwrap();
    assert_eq!(get()["utility"][0]["consumers"], 0);
}

#[test]
fn utility_origin_crosses_barrels_and_wrappers() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    fs::write(root.join("policy.toml"), POLICY).unwrap();
    fs::write(
        root.join("page.ts"),
        "export const paginate=(p,n)=>({skip:(p-1)*n,take:n})",
    )
    .unwrap();
    fs::write(
        root.join("barrel.ts"),
        "export {paginate as page} from './page'",
    )
    .unwrap();
    fs::write(root.join("query.ts"),"import {options} from './service';function local(){return options(1,2)} db.findMany(local())").unwrap();
    let file = root.join("service.ts");
    fs::write(
        &file,
        "import {page} from './barrel';export const options=(p,n)=>page(p,n)",
    )
    .unwrap();
    cli(root, &["verify"], 0);
    for bad in [
        "export const options=(p,n)=>({skip:p*n-n,take:n})",
        "import {page} from './wrong';export function options(){return page(1,2)}",
        "export function options(){return options()}",
    ] {
        fs::write(&file, bad).unwrap();
        assert_eq!(
            cli(root, &["verify"], 1)["findings"][0]["rule"],
            "reuse/page"
        );
    }
}

#[test]
fn distributed_offsets_warn_without_matching_a_different_offset() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    fs::write(
        root.join("stst.toml"),
        "[levels]\n'reuse/duplicate-logic'='warn'",
    )
    .unwrap();
    fs::write(
        root.join("page.ts"),
        "export const paginate=(p,n)=>({skip:(p-1)*n,take:n})",
    )
    .unwrap();
    for (expr, count) in [
        ("page*size-size", 1),
        ("size*page-size", 1),
        ("size*(page-1)", 1),
        ("page*size+size", 0),
        ("page*size-1", 0),
        ("page*size-other", 0),
    ] {
        fs::write(root.join("x.ts"), format!("const skip={expr}")).unwrap();
        let v = cli(root, &["verify"], 0);
        assert_eq!(v["findings"].as_array().unwrap().len(), count, "{expr}");
    }
}

#[test]
fn approved_wrapper_cannot_be_bypassed_via_its_dependency() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    fs::write(root.join("policy.toml"), POLICY).unwrap();
    fs::write(
        root.join("base.ts"),
        "export const build=(p,n)=>({skip:(p-1)*n,take:n})",
    )
    .unwrap();
    fs::write(
        root.join("page.ts"),
        "import {build} from './base';export const paginate=(p,n)=>build(p,n)",
    )
    .unwrap();
    fs::write(
        root.join("query.ts"),
        "import {build} from './base';db.findMany(build(p,n))",
    )
    .unwrap();
    cli(root, &["verify"], 1);
    fs::write(
        root.join("query.ts"),
        "import {paginate} from './barrel';db.findMany(paginate(p,n))",
    )
    .unwrap();
    fs::write(
        root.join("barrel.ts"),
        "export * from './page';export * from './other'",
    )
    .unwrap();
    fs::write(
        root.join("other.ts"),
        "export const paginate=(p,n)=>({skip:0,take:1})",
    )
    .unwrap();
    cli(root, &["verify"], 1);
    fs::write(
        root.join("barrel.ts"),
        "import {paginate as page} from './page'; export {page as paginate}",
    )
    .unwrap();
    cli(root, &["verify"], 0);
}

#[test]
fn arithmetic_distributes_non_unit_factors() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    fs::write(
        root.join("stst.toml"),
        "[levels]\n'reuse/duplicate-logic'='warn'",
    )
    .unwrap();
    fs::write(root.join("price.ts"), "export const price=(a,b)=>(a-3)*b").unwrap();
    for (expr, count) in [("qty*cost-3*cost", 1), ("qty*cost-2*cost", 0)] {
        fs::write(root.join("q.ts"), format!("const total={expr}")).unwrap();
        assert_eq!(
            cli(root, &["verify"], 0)["findings"]
                .as_array()
                .unwrap()
                .len(),
            count
        );
    }
}

#[test]
fn local_exports_namespace_and_default_reexports_are_indexed() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    fs::write(
        root.join("page.ts"),
        "const build=(p,n)=>({skip:(p-1)*n,take:n});export {build as paginate}",
    )
    .unwrap();
    fs::write(
        root.join("barrel.ts"),
        "export {paginate as default} from './page'",
    )
    .unwrap();
    fs::write(
        root.join("x.ts"),
        "import * as p from './page'; p.paginate(1,2);p.paginate(2,3)",
    )
    .unwrap();
    fs::write(root.join("y.ts"), "import page from './barrel';page(1,2)").unwrap();
    let v = cli(root, &["context", "--utility", "paginate"], 0);
    assert_eq!(v["utility"][0]["consumers"], 2);
}

#[test]
fn staged_origin_uses_staged_wrapper() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    repository::git(root, &["init", "-q"]);
    fs::write(root.join("policy.toml"), POLICY).unwrap();
    fs::write(
        root.join("page.ts"),
        "export const paginate=(p,n)=>({skip:(p-1)*n,take:n})",
    )
    .unwrap();
    fs::write(
        root.join("query.ts"),
        "import {options} from './service';db.findMany(options())",
    )
    .unwrap();
    let service = root.join("service.ts");
    fs::write(
        &service,
        "import {paginate} from './page';export function options(){const v=paginate(1,2);return v}",
    )
    .unwrap();
    repository::git(root, &["add", "."]);
    fs::write(
        &service,
        "export function options(){return {skip:0,take:1}}",
    )
    .unwrap();
    cli(root, &["verify", "--staged"], 0);
    cli(root, &["verify"], 1);
}

#[test]
fn terminal_explains_rules_imports_and_repairs() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    fs::write(root.join("policy.toml"), POLICY).unwrap();
    fs::write(
        root.join("page.ts"),
        "export const paginate=(p,n)=>({skip:(p-1)*n,take:n})",
    )
    .unwrap();
    fs::write(
        root.join("query.ts"),
        "import {paginate} from './page';db.findMany({skip:0,take:10})",
    )
    .unwrap();
    let screen = |args: &[&str], code| {
        let out = Command::new(env!("CARGO_BIN_EXE_stst"))
            .current_dir(root)
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(code));
        String::from_utf8(out.stdout).unwrap()
    };
    let failed = screen(&["verify"], 1);
    assert!(
        failed.contains("query.ts:1")
            && failed.contains("Expected paginate at this call.")
            && failed.contains("Fix: Use paginate from ./page."),
        "{failed}"
    );
    for args in [["context", "--convention"], ["context", "query.ts"]] {
        let text = screen(&args, 0);
        assert!(
            text.contains("Use paginate from ./page.") && text.contains("policy.toml"),
            "{text}"
        );
    }
    let util = screen(&["context", "--utility", "paginate"], 0);
    assert!(
        util.contains("Imported by 1 file") && util.contains("Example: query.ts"),
        "{util}"
    );
    fs::write(
        root.join("query.ts"),
        "import {paginate} from './page';db.findMany(paginate(p,n))",
    )
    .unwrap();
    let pass = screen(&["verify"], 0);
    assert!(
        pass.contains("2 JS/TS files") && pass.contains("PASS"),
        "{pass}"
    );
}

#[test]
fn utility_policy_checks_instance_repository_calls() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    fs::write(
        root.join("policy.toml"),
        POLICY.replace("findMany$", r"^this\.repo\.findMany$"),
    )
    .unwrap();
    let file = root.join("service.ts");
    for (options, code) in [
        ("skip:0,take:10", 1),
        ("...paginate(p,n)", 0),
        ("where:filter", 0),
    ] {
        fs::write(&file,format!("import {{paginate}} from './page';class Service {{list(){{return this.repo.findMany({{{options}}})}}}}")).unwrap();
        let result = cli(root, &["verify"], code);
        if code == 1 {
            assert_eq!(result["findings"][0]["rule"], "reuse/page");
        }
    }
}

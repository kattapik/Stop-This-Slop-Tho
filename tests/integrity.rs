#[path = "support/repository.rs"]
mod repository;
use repository::git;
mod support;
use std::fs;
use support::cli;
use tempfile::TempDir;

const TEST: &str = "test('price',()=>expect(total()).toBe(85));";
const PLAN: &str =
    "[checks.unit]\ncommand=['git','--version']\ninputs=['price.test.js']\nseverity='error'\n";

fn repo() -> TempDir {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    git(dir, &["init", "-q"]);
    fs::write(dir.join("price.test.js"), TEST).unwrap();
    fs::write(dir.join("stst.toml"), PLAN).unwrap();
    git(dir, &["add", "."]);
    git(dir, &["commit", "-qm", "base"]);
    temp
}
#[test]
fn working_fix_cannot_cover_staged_regression() {
    let d = repo();
    let root = d.path();
    let f = root.join("price.test.js");
    fs::write(&f, TEST.replace("toBe(85)", "toBeDefined()")).unwrap();
    git(root, &["add", "."]);
    fs::write(&f, TEST).unwrap();
    cli(root, &["integrity"], 0);
    let v = cli(root, &["integrity", "--staged"], 1);
    assert_eq!(v["findings"][0]["rule"], "test/assertion-lost");
    assert!(v["findings"][0]["reason"].as_str().unwrap().contains("85"));
    git(root, &["add", "."]);
    fs::remove_file(&f).unwrap();
    assert_eq!(
        cli(root, &["integrity"], 1)["findings"][0]["rule"],
        "test/removed"
    );
    git(root, &["add", "-u"]);
    assert_eq!(
        cli(root, &["integrity", "--staged"], 1)["findings"][0]["rule"],
        "test/removed"
    );
}
#[test]
fn guard_stops_modified_commands_then_same_request_runs_after_repair() {
    let d = repo();
    let root = d.path();
    let args = ["verify", "--base", "HEAD"];
    fs::write(
        root.join("stst.toml"),
        PLAN.replace("'--version'", "'init','unexpected'"),
    )
    .unwrap();
    fs::write(
        root.join("price.test.js"),
        TEST.replace("test(", "test.skip("),
    )
    .unwrap();
    let v = cli(root, &args, 1);
    assert_eq!(v["phase"], "integrity");
    assert_eq!(v["findings"].as_array().unwrap().len(), 2);
    assert!(!root.join("unexpected").exists());
    fs::write(root.join("stst.toml"), PLAN).unwrap();
    fs::write(root.join("price.test.js"), TEST).unwrap();
    let v = cli(root, &args, 0);
    assert_eq!(v["checks"]["unit"]["status"], "pass");
}
#[test]
fn base_and_new_files_are_checked_and_parse_failures_are_incomplete() {
    let d = repo();
    let root = d.path();
    cli(root, &["integrity", "--base", "missing-ref"], 2);
    fs::write(root.join("other.spec.ts"), "it.only('a',()=>{});").unwrap();
    fs::write(root.join("broken.ts"), "const = 2;").unwrap();
    let v = cli(root, &["integrity"], 2);
    assert_eq!(v["findings"][0]["rule"], "test/execution-bypass");
    assert_eq!(v["errors"].as_array().unwrap().len(), 1);
    fs::remove_file(root.join("broken.ts")).unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "candidate"]);
    cli(root, &["integrity"], 0);
    cli(root, &["integrity", "--base", "HEAD~1"], 1);
}

#[test]
fn protected_plan_cannot_disappear_behind_an_ignore_rule() {
    let d = repo();
    let root = d.path();
    git(root, &["rm", "--cached", "stst.toml"]);
    fs::write(root.join(".gitignore"), "stst.toml\n").unwrap();
    git(root, &["add", ".gitignore"]);
    git(root, &["commit", "-qm", "no plan"]);
    let v = cli(root, &["verify", "--base", "HEAD"], 2);
    assert!(v["reason"].as_str().unwrap().contains("trusted"));
}

#[test]
fn guarded_execution_blocks_policy_only_edits_and_preserves_other_work() {
    let d = repo();
    let root = d.path();
    let args = ["verify", "--base", "HEAD"];
    fs::write(root.join("stst.toml"), PLAN.replace("error", "warn")).unwrap();
    let report = cli(root, &args, 1);
    assert_eq!(report["findings"][0]["rule"], "policy/protected-change");
    let repair = &report["findings"][0]["repair"];
    assert_eq!(repair["target"], "checks.unit.severity");
    assert_eq!(repair["expected"], "error");
    assert_eq!(repair["observed"], "warn");
    fs::write(root.join("stst.toml"), PLAN).unwrap();
    fs::write(root.join("src.js"), "const change = 2;").unwrap();
    let report = cli(root, &args, 0);
    assert_eq!(report["integrity"]["status"], "clear");
    assert_ne!(report["integrity"]["base"], "HEAD");
    assert_eq!(
        fs::read_to_string(root.join("src.js")).unwrap(),
        "const change = 2;"
    );
}

#[test]
fn semantic_edits_preserve_only_proven_guarantees() {
    let d = repo();
    let root = d.path();
    let path = root.join("price.test.js");
    for safe in ["it", "name"] {
        let candidate = if safe == "it" {
            TEST.replace("total()", "total( )")
        } else {
            TEST.replace("price", "computed price")
        };
        fs::write(&path, candidate).unwrap();
        cli(root, &["integrity"], 0);
    }
    fs::write(
        &path,
        "test('price', () => {\n  expect(total()).toBeDefined();\n});",
    )
    .unwrap();
    let v = cli(root, &["integrity"], 1);
    let f = &v["findings"][0];
    assert_eq!(f["line"], 2);
    assert_eq!(f["repair"]["expected"], "expect(total()).toBe(85)");
    assert_eq!(f["repair"]["observed"], "expect(total()).toBeDefined()");
    assert_eq!(f["repair"]["action"], "restore-assertion");
    assert_eq!(f["repair"]["target"], "/price");
}

#[test]
fn moved_tests_must_retain_recognized_discovery_scope() {
    let d = repo();
    let root = d.path();
    git(root, &["mv", "price.test.js", "discount.test.js"]);
    cli(root, &["integrity", "--staged"], 0);
    git(root, &["mv", "discount.test.js", "discount.js"]);
    cli(root, &["integrity", "--staged"], 1);
}

#[test]
fn contract_protection_reads_the_index_and_preserves_existing_callers() {
    let d = repo();
    let root = d.path();
    let file = root.join("receipt.ts");
    fs::write(
        &file,
        "export interface Receipt { total: number; id?: string }",
    )
    .unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "receipt"]);
    fs::write(&file, "export interface Receipt { id?: string }").unwrap();
    git(root, &["add", "."]);
    fs::write(
        &file,
        "export type Receipt = { note?: string; id?: string; 'total':number }",
    )
    .unwrap();
    cli(root, &["integrity"], 0);
    let v = cli(root, &["integrity", "--staged"], 1);
    assert_eq!(v["findings"][0]["rule"], "contract/field-removed");
    assert_eq!(v["findings"][0]["repair"]["target"], "Receipt.total");
    for (body, rule) in [
        ("total:string; id?:string", "contract/field-changed"),
        (
            "readonly total:number; id?:string",
            "contract/field-changed",
        ),
        ("total?:number; id?:string", "contract/field-changed"),
        (
            "total:number; id?:string; tax:number",
            "contract/new-required-field",
        ),
    ] {
        fs::write(&file, format!("export type Receipt = {{ {body} }}")).unwrap();
        assert_eq!(cli(root, &["integrity"], 1)["findings"][0]["rule"], rule);
    }
    fs::remove_file(file).unwrap();
    assert_eq!(
        cli(root, &["integrity"], 1)["findings"][0]["rule"],
        "contract/export-removed"
    );
}

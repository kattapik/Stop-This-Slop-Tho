#[path = "support/repository.rs"]
mod repository;
mod support;

use repository::git;
use std::{fs, path::Path, process::Command};
use support::cli;

const ID: &str = "maintainability/branches";
const RULE: &str =
    "[[rule]]\nid = \"maintainability/branches\"\nkind = \"max-branches\"\nmax = 5\n";

fn function(name: &str, decisions: usize) -> String {
    let body = "  if (n) n--;\n".repeat(decisions);
    format!("export function {name}(n: number) {{\n{body}  return n;\n}}\n")
}

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn repo(files: &[(&str, &str)]) -> tempfile::TempDir {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    git(root, &["init", "-q"]);
    for (path, text) in files {
        write(root, path, text);
    }
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "baseline"]);
    repo
}

fn plan() -> String {
    format!("{RULE}\n[ratchet.orders]\n\"{ID}\" = 1\n\n[ratchet.payments]\n\"{ID}\" = 1\n")
}

fn budgeted() -> tempfile::TempDir {
    repo(&[
        ("stst.toml", &plan()),
        ("orders/code.ts", &function("order", 6)),
        ("payments/code.ts", &function("charge", 6)),
    ])
}

#[test]
fn branch_budget_is_local_to_package_and_rule() {
    let repo_one = repo(&[("stst.toml", RULE), ("code.ts", &function("five", 5))]);
    let root = repo_one.path();
    assert_eq!(cli(root, &["verify"], 0)["findings"], serde_json::json!([]));
    write(root, "code.ts", &function("six", 6));
    let out = cli(root, &["verify"], 1);
    let findings = out["findings"].as_array().unwrap();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0]["rule"], ID);
    assert_eq!(findings[0]["path"], "code.ts");
    assert_eq!(findings[0]["line"], 1);
    let reason = findings[0]["reason"].as_str().unwrap();
    assert!(reason.contains("six has 6 branches"), "{reason}");
    let fix = findings[0]["fix"].as_str().unwrap();
    assert!(fix.contains("Split responsibilities"), "{fix}");

    let repo = budgeted();
    let root = repo.path();
    cli(root, &["verify"], 0);
    write(root, "orders/code.ts", &function("order", 5));
    write(
        root,
        "payments/code.ts",
        &(function("charge", 6) + &function("refund", 6)),
    );
    let out = cli(root, &["verify"], 1);
    assert_eq!(out["ratchet"]["counts"]["payments"][ID], 2);
    assert_eq!(out["ratchet"]["next_baseline"]["payments"][ID], 1);
    assert_eq!(out["ratchet"]["next_baseline"]["orders"][ID], 0);
    assert_eq!(out["ratchet"]["can_lower"], false);
    assert_eq!(out["findings"].as_array().unwrap().len(), 2);
    cli(root, &["baseline", "--lower"], 1);
    assert_eq!(fs::read_to_string(root.join("stst.toml")).unwrap(), plan());
}

#[test]
fn counts_decisions_per_nearest_function() {
    let source = r#"if (top) {}
export function outer(a: any) {
  if (a) {} else if (a) {}
  for (;;) {}
  for (const k in a) {}
  for (const v of a) {}
  while (a) {}
  do {} while (a ? 1 : 0);
  try { a(); } catch (error) { report(error); }
  switch (a) { case 1: case 2: break; default: break; }
  const text = "if (a) for while catch case ?";
  // if (a) {} while (a) {}
  type T = a extends string ? 1 : 2;
  const nested = () => (a ? 1 : 2);
  return a?.b ?? ((a && a) || [1].map(function () { if (a) {} }));
}
class Cart {
  total(a: number) { return a ? 1 : 2; }
}
const box = { open: (a: number) => (a ? 1 : 2) };
"#;
    let repo = repo(&[
        ("stst.toml", &RULE.replace("max = 5", "max = 0")),
        ("code.ts", source),
    ]);
    let out = cli(repo.path(), &["verify"], 1);
    let found: Vec<(u64, String)> = out["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["rule"] == ID)
        .map(|f| {
            let reason = f["reason"].as_str().unwrap();
            let start = reason.find(". ").unwrap() + 2;
            (f["line"].as_u64().unwrap(), reason[start..].to_owned())
        })
        .collect();
    let expected = [
        (2, "outer has 11 branches, limit 0."),
        (14, "nested has 1 branches, limit 0."),
        (15, "anonymous function has 1 branches, limit 0."),
        (18, "total has 1 branches, limit 0."),
        (20, "open has 1 branches, limit 0."),
    ]
    .map(|(line, text)| (line, text.to_owned()));
    assert_eq!(found, expected);
}

#[test]
fn renaming_a_file_inside_a_package_keeps_the_count() {
    let repo = budgeted();
    let root = repo.path();
    git(root, &["mv", "payments/code.ts", "payments/renamed.ts"]);
    for args in [&["verify"][..], &["verify", "--staged"]] {
        let out = cli(root, args, 0);
        assert_eq!(out["ratchet"]["counts"]["payments"][ID], 1);
        assert_eq!(out["ratchet"]["next_baseline"]["payments"][ID], 1);
    }
}

#[test]
fn an_unstaged_fix_cannot_hide_a_staged_violation() {
    let repo = budgeted();
    let root = repo.path();
    write(root, "payments/extra.ts", &function("refund", 6));
    git(root, &["add", "payments/extra.ts"]);
    write(root, "payments/extra.ts", &function("refund", 5));
    cli(root, &["verify"], 0);
    let out = cli(root, &["verify", "--staged"], 1);
    assert_eq!(out["ratchet"]["counts"]["payments"][ID], 2);
}

#[test]
fn fixing_everything_lowers_to_zero_and_never_raises_a_limit() {
    let repo = budgeted();
    let root = repo.path();
    write(root, "orders/code.ts", &function("order", 5));
    write(root, "payments/code.ts", &function("charge", 5));
    let out = cli(root, &["verify"], 0);
    assert_eq!(out["ratchet"]["next_baseline"]["orders"][ID], 0);
    assert_eq!(out["ratchet"]["next_baseline"]["payments"][ID], 0);
    assert_eq!(out["ratchet"]["can_lower"], true);
    assert_eq!(fs::read_to_string(root.join("stst.toml")).unwrap(), plan());
    assert_eq!(cli(root, &["baseline", "--lower"], 0)["lowered"], true);
    let lowered = plan().replace(&format!("\"{ID}\" = 1"), &format!("\"{ID}\" = 0"));
    assert_eq!(fs::read_to_string(root.join("stst.toml")).unwrap(), lowered);

    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "lower"]);
    write(root, "payments/code.ts", &function("charge", 6));
    let out = cli(root, &["verify"], 1);
    assert_eq!(out["ratchet"]["next_baseline"]["payments"][ID], 0);

    write(root, "payments/code.ts", &function("charge", 5));
    write(root, "stst.toml", &lowered.replace("max = 5", "max = 6"));
    assert_eq!(cli(root, &["verify"], 1)["phase"], "integrity");
}

fn run(root: &Path, args: &[&str]) -> (Option<i32>, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_stst"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    (out.status.code(), text)
}

#[test]
fn invalid_branch_configuration_is_incomplete() {
    let repo = repo(&[("code.ts", &function("five", 5))]);
    let root = repo.path();
    let lint = ["lint", "code.ts", "--config", "policy.toml"];
    write(root, "policy.toml", RULE);
    assert_eq!(run(root, &lint).0, Some(0));
    let global =
        RULE.replace("max-branches", "global") + "pattern = \"x\"\nreason = \"r\"\nfix = \"f\"\n";
    for (policy, expected) in [
        (RULE.replace("max = 5\n", ""), "max"),
        (RULE.replace("max = 5", "max = -1"), "-1"),
        (RULE.replace("max = 5", "max = 1.5"), "1.5"),
        (global, "max is required for max-branches and rejected"),
        (format!("{RULE}pattern = \"x\"\n"), "invalid options"),
        (format!("{RULE}from = \"x\"\n"), "invalid options"),
    ] {
        write(root, "policy.toml", &policy);
        let (code, text) = run(root, &lint);
        assert_eq!(code, Some(2), "{policy}{text}");
        assert!(text.contains(expected), "{policy}{text}");
    }
}

#[test]
fn other_languages_report_the_branch_rule_as_unsupported() {
    let repo = repo(&[("policy.toml", RULE), ("code.py", "x = 1\n")]);
    let (code, text) = run(repo.path(), &["lint", "code.py", "--config", "policy.toml"]);
    assert_eq!(code, Some(2), "{text}");
    assert!(
        text.contains(&format!("{ID} requires JS/TS analysis")),
        "{text}"
    );
}

#[test]
fn preview_drafts_a_branch_limit() {
    let repo = repo(&[("code.ts", &function("five", 5))]);
    let root = repo.path();
    let preview = |id, extra: &[&'static str]| {
        let mut args = vec!["rule", "preview", id, "--for", "code.ts"];
        args.extend(["--kind", "max-branches"]);
        args.extend(extra);
        run(root, &args)
    };
    let (code, text) = preview(ID, &["--max", "5"]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("max = 5"), "{text}");

    for extra in [&[][..], &["--max", "-1"]] {
        let (code, text) = preview(ID, extra);
        assert_eq!(code, Some(2), "{text}");
        assert!(text.contains("max"), "{text}");
    }

    write(root, "policy.toml", RULE);
    let (code, text) = preview("team/other", &["--max", "5"]);
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("already covers"), "{text}");
    let (code, text) = preview("team/other", &["--max", "3"]);
    assert_eq!(code, Some(0), "{text}");
}

mod support;

use std::{fs, path::Path, process::Command};
use support::cli;
use tempfile::TempDir;

const CALLER: &str = "src/orders/list.ts";
const HELPER: &str = "export function paginate(p:number,n:number){return {skip:(p-1)*n,take:n}}";
const INLINE: &str = "db.findMany({skip:(p-1)*n,take:n});";
const REUSE: &str = "import {paginate as page} from './page'; db.findMany(page(p,n));";
const PREVIEW: &[&str] = &[
    "rule",
    "preview",
    "reuse/page",
    "--for",
    CALLER,
    "--utility",
    "paginate",
    "--pattern",
    "findMany$",
    "--property",
    "skip",
    "--property",
    "take",
    "--include",
    "src/orders/*.ts",
];
const TEST: &[&str] = &[
    "rule",
    "test",
    "draft.toml",
    "--for",
    CALLER,
    "--reject",
    "bad.txt",
    "--accept",
    "good.txt",
];
const IMPACT: &[&str] = &["rule", "impact", "draft.toml"];
const RULE: &str = r#"[[rule]]
id = "team/no-old"
kind = "call"
include = ["src/orders/*.ts"]
pattern = "^old$"
reason = "Old calls skip validation."
fix = "Use current()."
"#;

fn write(root: &Path, path: &str, text: &str) {
    let file = root.join(path);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, text).unwrap();
}

fn shop() -> TempDir {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    write(root, "src/orders/page.ts", HELPER);
    write(root, "src/orders/history.ts", REUSE);
    write(root, "src/other/list.ts", INLINE);
    write(root, CALLER, INLINE);
    write(root, "bad.txt", INLINE);
    write(root, "good.txt", REUSE);
    d
}

#[test]
fn discovery_to_policy_uses_a_real_helper_and_preserves_the_active_plan() {
    let d = shop();
    let root = d.path();
    let plan = "extends='team.toml'\n[checks.test]\ncommand=['git','init','should-not-run']\ninputs=['src']";
    write(root, "stst.toml", plan);
    write(
        root,
        "team.toml",
        "[[rule]]\nid='shared/no-http'\nkind='forbid-import'\nfrom='axios'",
    );
    let context = cli(root, &["rule", "discover", "paginate", "--for", CALLER], 0);
    assert_eq!(context["utility"][0]["route"]["from"], "./page");
    assert_eq!(context["utility"][0]["example"], "src/orders/history.ts");
    assert!(
        context["rules"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["id"] == "shared/no-http" && r["source"] == "team.toml")
    );
    let saved = cli(root, &[PREVIEW, &["--out", "draft.toml"]].concat(), 0);
    assert_eq!(saved["helper"]["path"], "src/orders/page.ts");
    let config = fs::read_to_string(root.join("draft.toml")).unwrap();
    assert_eq!(saved["config"], config);
    let red_green = cli(root, TEST, 0);
    assert_eq!(red_green["cases"][0]["findings"][0]["rule"], "reuse/page");
    assert_eq!(
        red_green["cases"][1]["findings"].as_array().unwrap().len(),
        0
    );
    let blocked = cli(root, IMPACT, 1);
    assert_eq!(blocked["affected"], 1);
    assert_eq!(blocked["checked"], 4);
    assert_eq!(blocked["findings"][0]["path"], CALLER);
    assert_eq!(blocked["findings"][0]["repair"]["action"], "use-utility");
    write(root, CALLER, REUSE);
    let clean = cli(root, IMPACT, 0);
    assert_eq!(clean["affected"], 0);
    assert_eq!(fs::read_to_string(root.join("stst.toml")).unwrap(), plan);
    assert!(!root.join("should-not-run").exists());
    assert!(
        cli(root, &["explain", CALLER], 0)["rules"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["id"] != "reuse/page")
    );
    write(
        root,
        "team.toml",
        &format!("[[rule]]\nid='shared/no-http'\nkind='forbid-import'\nfrom='axios'\n{config}"),
    );
    write(root, CALLER, INLINE);
    assert_eq!(
        cli(root, &["lint", CALLER, "--config", "stst.toml"], 1)["findings"][0]["rule"],
        "reuse/page"
    );
    cli(root, PREVIEW, 2);
}

#[test]
fn bundled_pagination_draft_checks_the_callee_and_the_argument_separately() {
    let d = shop();
    let root = d.path();
    let skill = include_str!("../skills/stst-correct/SKILL.md");
    let preview = skill
        .lines()
        .find_map(|line| line.strip_prefix("stst rule preview "))
        .expect("provide a runnable preview in stst-correct");
    let mut args = vec!["rule", "preview"];
    args.extend(preview.split_whitespace().map(|arg| arg.trim_matches('\'')));
    let config = cli(root, &args, 0)["config"].as_str().unwrap().to_owned();
    for allowed in [
        REUSE,
        "db.findMany({cursor: after, take: size});",
        "db.refindMany({skip: 0, take: size});",
        "cache.findMany({skip: 0, take: size});",
        "findMany({skip: 0, take: size});",
    ] {
        write(root, "good.txt", allowed);
        cli(root, TEST, 0);
    }

    write(root, "good.txt", REUSE);
    let mut draft: toml::Table = toml::from_str(&config).unwrap();
    draft["rule"][0]["pattern"] = toml::Value::from(r"db\.findMany\(\{skip:");
    write(root, "draft.toml", &toml::to_string(&draft).unwrap());
    assert_eq!(cli(root, TEST, 1)["cases"][0]["matched"], false);
    for unknown in ["forbid-pattern", "deny-pattern"] {
        draft["rule"][0]["kind"] = toml::Value::from(unknown);
        write(root, "draft.toml", &toml::to_string(&draft).unwrap());
        assert!(
            cli(root, TEST, 2)["reason"]
                .as_str()
                .unwrap()
                .contains(unknown)
        );
    }
}

#[test]
fn blocked_missing_or_ambiguous_utilities_cannot_be_selected_silently() {
    let d = shop();
    let root = d.path();
    write(
        root,
        "policy.toml",
        "[[rule]]\nid='team/private'\nkind='forbid-import'\nfrom='./page'",
    );
    let blocked = cli(root, PREVIEW, 2);
    assert!(
        blocked["reason"]
            .as_str()
            .unwrap()
            .contains("no allowed helper")
    );
    write(root, "policy.toml", "");
    write(root, "src/orders/page2.ts", HELPER);
    let discovery = ["rule", "discover", "paginate", "--for", CALLER];
    let ambiguous = cli(root, &discovery, 0);
    assert_eq!(ambiguous["utility"].as_array().unwrap().len(), 2);
    assert!(ambiguous["reason"].as_str().unwrap().contains("--from"));
    assert!(
        cli(root, PREVIEW, 2)["reason"]
            .as_str()
            .unwrap()
            .contains("ambiguous")
    );
    write(root, "src/orders/page2.ts", "export {}");
    write(root, "src/orders/page.ts", "export {}");
    cli(root, PREVIEW, 2);
    let missing = cli(root, &discovery, 0);
    assert!(missing["utility"].as_array().unwrap().is_empty());
    assert!(
        missing["reason"]
            .as_str()
            .unwrap()
            .contains("no allowed helper")
    );
}

#[test]
fn a_preview_never_activates_or_replaces_a_policy() {
    let d = shop();
    let root = d.path();
    for name in ["policy.toml", "stst.toml", "STST.TOML", "draft.js"] {
        cli(root, &[PREVIEW, &["--out", name]].concat(), 2);
        assert!(!root.join(name).exists());
    }
    write(root, "notes.toml", "keep");
    cli(root, &[PREVIEW, &["--out", "notes.toml"]].concat(), 2);
    assert_eq!(fs::read_to_string(root.join("notes.toml")).unwrap(), "keep");
    let result = Command::new(env!("CARGO_BIN_EXE_stst"))
        .current_dir(root)
        .args(PREVIEW)
        .output()
        .unwrap();
    assert!(result.status.success());
    let text = String::from_utf8(result.stdout).unwrap();
    let _: stst::Policy = toml::from_str(&text).unwrap();
    write(root, "policy.toml", &text);
    let other: Vec<_> = PREVIEW
        .iter()
        .map(|s| {
            if *s == "reuse/page" {
                "reuse/another"
            } else {
                *s
            }
        })
        .collect();
    assert!(
        cli(root, &other, 2)["reason"]
            .as_str()
            .unwrap()
            .contains("already covers")
    );
}

#[test]
fn tests_require_the_intended_rule_and_comparable_in_scope_examples() {
    let d = shop();
    let root = d.path();
    write(root, "draft.toml", RULE);
    for (bad, good, code) in [
        ("old()", "current()", 0),
        ("current()", "current()", 1),
        ("old()", "old()", 1),
        ("debugger;", "current()", 1),
        ("debugger;old()", "current()", 1),
        ("old()", "debugger;", 1),
        ("old()", "const = ;", 2),
        ("old()", " ", 2),
    ] {
        write(root, "bad.txt", bad);
        write(root, "good.txt", good);
        cli(root, TEST, code);
    }
    write(root, "good.txt", "current()");
    write(
        root,
        "draft.toml",
        &RULE.replace("src/orders/*.ts", "src/admin/*.ts"),
    );
    cli(root, TEST, 2);
    cli(root, IMPACT, 2);
    for bad in [
        format!("{RULE}\nseverity='warn'"),
        format!("{RULE}\nseverity='off'"),
        format!("{RULE}\n[levels]\nno-debugger='off'"),
        format!("{RULE}\n{RULE}"),
        RULE.replace("^old$", "["),
        RULE.replace("team/no-old", "no-debugger"),
    ] {
        write(root, "draft.toml", &bad);
        cli(root, TEST, 2);
    }
}

#[test]
fn impact_counts_the_proposal_separately_from_other_existing_issues() {
    let d = shop();
    let root = d.path();
    write(root, "draft.toml", RULE);
    write(root, "src/other/list.ts", "debugger;");
    write(root, CALLER, "old()");
    let v = cli(root, IMPACT, 1);
    assert_eq!(v["other_findings"], 1);
    assert_eq!(v["findings"].as_array().unwrap().len(), 1);
    assert_eq!(v["findings"][0]["rule"], "team/no-old");
    write(root, CALLER, "current()");
    let v = cli(root, IMPACT, 0);
    assert_eq!(v["other_findings"], 1);
    assert_eq!(v["affected"], 0);
}

#[test]
fn unsupported_rules_are_rejected_before_writing_a_preview() {
    let d = tempfile::tempdir().unwrap();
    let v = cli(
        d.path(),
        &[
            "rule",
            "preview",
            "bad/platform",
            "--kind",
            "forbid-call",
            "--from",
            "pkg",
            "--symbol",
            "foo",
            "--for",
            "main.py",
            "--out",
            "wrong.toml",
        ],
        2,
    );
    assert!(v["reason"].as_str().unwrap().contains("requires JS/TS"));
    assert!(!d.path().join("wrong.toml").exists());
}

#[test]
fn portable_review_rule_has_exact_default_scope_and_reports_parse_gaps() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let args = [
        "rule",
        "preview",
        "payments/legacy",
        "--for",
        "src/pay[1].py",
        "--kind",
        "call",
        "--pattern",
        "^old$",
        "--reason",
        "Use validated flow.",
        "--fix",
        "Call current().",
        "--out",
        "draft.toml",
    ];
    cli(root, &args, 0);
    cli(root, IMPACT, 2);
    write(root, "src/pay[1].py", "old()\nold()\n");
    write(root, "src/pay1.py", "old()\n");
    let v = cli(root, IMPACT, 1);
    assert_eq!(v["affected"], 1);
    assert_eq!(v["findings"].as_array().unwrap().len(), 2);
    assert_eq!(v["findings"][0]["path"], "src/pay[1].py");
    write(root, "src/pay1.py", "def broken(:");
    let incomplete = cli(root, IMPACT, 2);
    assert_eq!(incomplete["errors"].as_array().unwrap().len(), 1);
    assert_eq!(incomplete["findings"].as_array().unwrap().len(), 2);
}

#[test]
fn malformed_or_missing_input_never_generates_evidence() {
    let d = shop();
    let root = d.path();
    write(root, "draft.toml", RULE);
    for args in [
        vec!["rule"],
        vec!["rule", "discover"],
        vec!["rule", "discover", "--for", "../secret.ts"],
        vec![
            "rule",
            "test",
            "draft.toml",
            "--for",
            CALLER,
            "--reject",
            "missing",
        ],
        vec!["rule", "impact", "draft.toml", "--for", CALLER],
        vec![
            "rule",
            "preview",
            "foo",
            "--utility",
            "paginate",
            "--kind",
            "call",
            "--for",
            CALLER,
        ],
        vec![
            "rule", "preview", "foo", "--kind", "call", "--for", CALLER, "--for", CALLER,
        ],
    ] {
        cli(root, &args, 2);
    }
}

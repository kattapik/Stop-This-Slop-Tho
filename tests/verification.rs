#[path = "support/repository.rs"]
mod repository;
use repository::git;
mod support;
use serde_json::Value;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::OnceLock,
    thread,
    time::Duration,
};
use support::cli;
use tempfile::TempDir;

fn tool() -> String {
    static TOOL: OnceLock<(TempDir, PathBuf)> = OnceLock::new();
    let (_, path) = TOOL.get_or_init(|| {
        let d = tempfile::tempdir().unwrap();
        let path = d
            .path()
            .join(format!("tool{}", std::env::consts::EXE_SUFFIX));
        assert!(
            Command::new("rustc")
                .args(["tests/fixtures/tool.rs", "-o"])
                .arg(&path)
                .status()
                .unwrap()
                .success()
        );
        (d, path)
    });
    path.to_str().unwrap().to_owned()
}
fn check(name: &str, action: &str, extra: &str) -> String {
    format!(
        "[checks.{name}]\ncommand=[ '{}', '{action}']\ninputs=['{name}']\n{extra}\n",
        tool()
    )
}
fn setup(plan: String) -> TempDir {
    let d = tempfile::tempdir().unwrap();
    for name in ["a", "b", "c"] {
        fs::write(d.path().join(name), "original").unwrap()
    }
    fs::write(d.path().join("stst.toml"), plan).unwrap();
    d
}
fn verify(d: &Path, code: i32) -> Value {
    cli(d, &["verify"], code)
}
#[test]
fn policy_keeps_failure_and_incomplete_evidence() {
    let d = setup(format!(
        "jobs=2\n{}{}{}",
        check("a", "fail", ""),
        check("b", "fail", "severity='warn'"),
        check("c", "unknown", "severity='warn'")
    ));
    let v = verify(d.path(), 2);
    assert_eq!(v["checks"]["a"]["status"], "fail");
    assert_eq!(v["checks"]["b"]["status"], "warning");
    assert_eq!(v["checks"]["c"]["status"], "incomplete");
}
#[test]
fn count_requires_valid_evidence_and_independent_limits() {
    for (action, limit, code) in [("count", 2, 0), ("count", 1, 1), ("ok", 2, 2)] {
        let d = setup(check(
            "a",
            action,
            &format!("severity='ratchet'\nbaseline={limit}"),
        ));
        verify(d.path(), code);
    }
}
#[test]
fn unknown_changes_widen_and_off_is_never_success() {
    let d = setup(check("a", "ok", "") + &check("b", "fail", ""));
    let v = cli(d.path(), &["verify", "--changed", "a"], 0);
    assert_eq!(v["checks"]["b"]["status"], "out_of_scope");
    assert_eq!(
        cli(d.path(), &["verify", "--changed", "shared"], 1)["scope"],
        "full"
    );
    verify(setup(check("a", "ok", "severity='off'")).path(), 2);
}
#[test]
fn stale_missing_timeout_and_invalid_plans_block() {
    let d = setup(check("a", "edit", ""));
    assert_eq!(verify(d.path(), 2)["checks"]["a"]["status"], "stale");
    for plan in [
        check("a", "slow", "timeout_ms=50"),
        check("a", "ok", "typo=true"),
        check("a", "ok", "").replace(&tool(), "absent-stst-tool"),
        check("absent", "ok", ""),
    ] {
        verify(setup(plan).path(), 2);
    }
}
#[test]
fn concurrent_requests_share_one_run_and_later_calls_rerun() {
    let d = setup(check("a", "slow", "share=true"));
    let owner = Command::new(env!("CARGO_BIN_EXE_stst"))
        .current_dir(d.path())
        .args(["verify", "--json"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    for _ in 0..500 {
        if d.path().join("runs").exists() {
            break;
        }
        thread::sleep(Duration::from_millis(10))
    }
    assert_eq!(verify(d.path(), 0)["checks"]["a"]["shared"], true);
    assert!(owner.wait_with_output().unwrap().status.success());
    assert_eq!(verify(d.path(), 0)["checks"]["a"]["shared"], false);
    assert_eq!(fs::read(d.path().join("runs")).unwrap(), b"xx");
}
#[test]
fn adapter_must_return_correlated_results() {
    for mode in ["adapter", "wrong"] {
        let d = setup(check(
            "a",
            "ok",
            &format!("adapter=['{}','{mode}']", tool()),
        ));
        let mut p = Command::new(env!("CARGO_BIN_EXE_stst"))
            .current_dir(d.path())
            .args(["session", "a"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        p.stdin.take().unwrap().write_all(b"run\nrun\n").unwrap();
        let output = p.wait_with_output().unwrap();
        let rows: Vec<Value> = String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect();
        if mode == "wrong" {
            assert_eq!(output.status.code(), Some(2));
            assert_eq!(rows[0]["status"], "incomplete")
        } else {
            assert!(output.status.success());
            assert_eq!(rows[0]["status"], "fail");
            assert_eq!(rows[1]["status"], "pass")
        }
    }
}

#[test]
fn independent_jobs_overlap_only_with_capacity() {
    for (jobs, expected) in [(2, 0), (1, 1)] {
        let d = setup(format!(
            "jobs={jobs}\n{}{}",
            check("a", "left", ""),
            check("b", "right", "")
        ));
        let v = verify(d.path(), expected);
        assert_eq!(v["checks"]["b"]["status"], "pass");
    }
}

#[test]
fn warn_preserves_failure_and_does_not_mask_missing_evidence() {
    let d = setup(check("a", "fail", "severity='warn'"));
    let row = &verify(d.path(), 0)["checks"]["a"];
    assert_eq!(row["status"], "warning");
    assert_eq!(row["exit"], 1);
    let d = setup(check("a", "count", "severity='ratchet'\nbaseline=3"));
    assert_eq!(verify(d.path(), 0)["checks"]["a"]["next_baseline"], 2);
}

#[test]
fn mutation_requires_the_same_tests_and_keeps_the_workspace_intact() {
    let d = setup(format!(
        "[checks.math]\ncommand=['{}','boundary']\ninputs=['math.js','mode.json']\nmutate=['math.js']\n",
        tool()
    ));
    let root = d.path();
    let source = "const eligible = n => n >= 5;\n";
    let file = root.join("math.js");
    let mode = root.join("mode.json");
    fs::write(&file, source).unwrap();
    fs::write(&mode, "weak").unwrap();
    git(root, &["init", "-q"]);
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);
    let args = ["mutate", "math"];
    for (name, code, status) in [
        ("strong", 0, "caught"),
        ("missing", 2, "incomplete"),
        ("crash", 2, "incomplete"),
        ("other", 1, "survived"),
    ] {
        fs::write(&mode, name).unwrap();
        let v = cli(root, &args, code);
        assert_eq!(v["results"][0]["status"], status);
        assert_eq!(fs::read_to_string(&file).unwrap(), source);
        assert!(!root.join("marker").exists());
    }
    fs::write(&file, format!("{source}const next=n=>n+1;")).unwrap();
    let v = cli(root, &["mutate", "math", "--limit", "1"], 2);
    assert_eq!(v["omitted"], 1);
    let stopped = cli(root, &["mutate", "math", "--fail-fast"], 2);
    assert_eq!(stopped["survived"], 1);
    assert_eq!(stopped["omitted"], 1);
    assert_eq!(cli(root, &args, 1)["survived"], 2);
    assert_eq!(v["status"], "incomplete");
    fs::write(&mode, "weak").unwrap();
    let v = cli(root, &args, 1);
    assert_eq!(v["eligible"], 1);
    assert_eq!(v["results"][0]["original"], "+");
}

#[test]
fn only_a_trusted_consumer_plan_can_verify_changed_contracts() {
    for (action, exit) in [("ok", 0), ("fail", 1)] {
        let plan = format!(
            "contract_checks=['consumer']\n[checks.consumer]\ncommand=['{}','{}']\ninputs=['model.ts']\n{}",
            tool(),
            action,
            check("a", "ok", "")
        );
        let d = setup(plan.clone());
        let root = d.path();
        git(root, &["init", "-q"]);
        fs::write(
            root.join("model.ts"),
            "export interface Item { name:string }",
        )
        .unwrap();
        git(root, &["add", "."]);
        git(root, &["commit", "-qm", "base"]);
        fs::write(
            root.join("model.ts"),
            "export interface Item { fullName:string }",
        )
        .unwrap();
        let args = ["verify", "--base", "HEAD", "--changed", "a"];
        let v = cli(root, &args, exit);
        assert_eq!(v["scope"], "full");
        assert_eq!(v["checks"]["consumer"]["exit"], exit);
        assert_eq!(v["integrity"]["changes"].as_array().unwrap().len(), 2);
        fs::write(root.join("stst.toml"), plan.replace("['consumer']", "[]")).unwrap();
        let blocked = cli(root, &args, 1);
        assert_eq!(blocked["phase"], "integrity");
        assert!(
            blocked["findings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f["rule"] == "policy/protected-change")
        );
    }
}

#[test]
fn typecheck_uses_index_and_distinguishes_missing_compiler() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    git(root, &["init", "-q"]);
    fs::write(root.join("tsconfig.json"), "{}").unwrap();
    fs::write(root.join("value.ts"), "const n: number = 'bad';").unwrap();
    git(root, &["add", "."]);
    fs::write(root.join("value.ts"), "const n: number = 1;").unwrap();
    let run = |args: &[&str], code| {
        let mut paths = vec![root.to_owned()];
        if args.contains(&"--staged") {
            paths.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
        }
        let out = Command::new(env!("CARGO_BIN_EXE_stst"))
            .current_dir(root)
            .env("PATH", std::env::join_paths(paths).unwrap())
            .args(["typecheck", "--json"])
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(code), "{out:?}");
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    assert_eq!(run(&[], 2)["status"], "incomplete");
    fs::copy(
        tool(),
        root.join(format!("tsgo{}", std::env::consts::EXE_SUFFIX)),
    )
    .unwrap();
    assert_eq!(run(&[], 0)["status"], "pass");
    assert!(
        run(&["--staged"], 1)["diagnostics"]
            .as_str()
            .unwrap()
            .contains("TS2322")
    );
    let warm = run(&["--staged"], 1);
    assert_eq!(warm["cache"]["reused"], 2);
    assert_eq!(warm["cache"]["written"], 0);
    let tree = root.join(".git/stst-index-v1/tree");
    fs::write(tree.join("value.ts"), "const n:number = 1;").unwrap();
    assert_eq!(run(&["--staged"], 1)["cache"]["written"], 1);
    fs::write(root.join("extra.ts"), "export {};").unwrap();
    git(root, &["add", "value.ts", "extra.ts"]);
    assert_eq!(run(&["--staged"], 0)["cache"]["written"], 2);
    git(root, &["rm", "--cached", "extra.ts"]);
    assert_eq!(run(&["--staged"], 0)["cache"]["written"], 0);
    assert!(!tree.join("extra.ts").exists());
    fs::write(root.join(".git/stst-index-v1/manifest.json"), "corrupt").unwrap();
    assert_eq!(run(&["--staged"], 0)["cache"]["written"], 2);
}

#[test]
fn baseline_checks_each_package_and_rule_in_the_selected_snapshot() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    git(root, &["init", "-q"]);
    for p in ["api", "web"] {
        fs::create_dir(root.join(p)).unwrap();
    }
    let plan = "[suppressions.api]\nno-explicit-any=1\n[suppressions.web]\n'@ts-ignore'=1\n";
    fs::write(root.join("stst.toml"), plan).unwrap();
    fs::write(root.join("api/a.ts"), "const n:any=1;").unwrap();
    fs::write(
        root.join("web/b.ts"),
        "// @ts-ignore reason\nconst s='// @ts-ignore';",
    )
    .unwrap();
    cli(root, &["baseline"], 0);
    fs::write(root.join("api/a.ts"), "// @ts-ignore\nconst n=1;").unwrap();
    fs::write(root.join("web/b.ts"), "const n:any=1;").unwrap();
    git(root, &["add", "."]);
    fs::write(root.join("api/a.ts"), "const n=1;").unwrap();
    fs::write(root.join("web/b.ts"), "const n=1;").unwrap();
    fs::write(root.join("stst.toml"), plan.replace("=1", "=0")).unwrap();
    cli(root, &["baseline"], 0);
    let v = cli(root, &["baseline", "--staged"], 1);
    assert_eq!(v["findings"].as_array().unwrap().len(), 4);
    assert_eq!(v["next_baseline"]["api"]["no-explicit-any"], 0);
    assert_eq!(v["counts"]["web"]["no-explicit-any"], 1);
    let original = format!("# keep this\n{plan}");
    fs::write(root.join("stst.toml"), &original).unwrap();
    assert_eq!(cli(root, &["baseline", "--lower"], 0)["lowered"], true);
    assert_eq!(
        fs::read_to_string(root.join("stst.toml")).unwrap(),
        original.replace("=1", "=0")
    );
    fs::write(
        root.join("api/a.ts"),
        "// eslint-disable-next-line a, b -- reason\nconst n=1;",
    )
    .unwrap();
    let v = cli(root, &["baseline", "--lower"], 1);
    assert_eq!(v["counts"]["api"]["eslint-disable-next-line/a"], 1);
    assert_eq!(v["counts"]["api"]["eslint-disable-next-line/b"], 1);
    assert_eq!(v["lowered"], false);
}

#[test]
fn automatic_graph_follows_workspace_dependencies_and_ts_references() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    fs::write(
        root.join("package.json"),
        r#"{"workspaces":["packages/*"]}"#,
    )
    .unwrap();
    let mut plan = String::new();
    for id in ["app", "middle", "shared", "other"] {
        let dir = root.join("packages").join(id);
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join("src/value.ts"), "export const n=1;").unwrap();
        fs::write(
            dir.join("package.json"),
            format!(r#"{{"name":"@local/{id}"}}"#),
        )
        .unwrap();
        if id != "middle" {
            plan.push_str(&format!(
                "[checks.{id}]\ninputs=['packages/{id}/src']\ncommand=['{}','ok']\n",
                tool()
            ));
        }
    }
    fs::write(
        root.join("packages/app/package.json"),
        r#"{"name":"@local/app","dependencies":{"@local/middle":"workspace:*"}}"#,
    )
    .unwrap();
    fs::write(
        root.join("packages/middle/tsconfig.json"),
        "{// comment\n\"references\":[{\"path\":\"../shared\"},],}",
    )
    .unwrap();
    fs::write(root.join("packages/shared/tsconfig.json"), "{}").unwrap();
    fs::write(root.join("stst.toml"), plan).unwrap();
    let run = |path| cli(root, &["verify", "--changed", path], 0);
    let v = run("packages/shared/src/value.ts");
    assert_eq!(v["scope"], "focused");
    assert_eq!(v["checks"]["app"]["status"], "pass");
    assert_eq!(v["checks"]["shared"]["status"], "pass");
    assert_eq!(v["checks"]["other"]["status"], "out_of_scope");
    assert_eq!(
        run("packages/app/src/value.ts")["checks"]["shared"]["status"],
        "out_of_scope"
    );
    let previous = &v["checks"]["app"]["snapshot"];
    fs::write(
        root.join("packages/shared/src/value.ts"),
        "export const n=2;",
    )
    .unwrap();
    assert_ne!(
        previous,
        &run("packages/shared/src/value.ts")["checks"]["app"]["snapshot"]
    );
    assert_eq!(run("package.json")["checks"]["other"]["status"], "pass");
    fs::write(
        root.join("packages/shared/package.json"),
        r#"{"name":"@local/shared","peerDependencies":{"@local/app":"*"}}"#,
    )
    .unwrap();
    assert_eq!(
        run("packages/app/src/value.ts")["checks"]["shared"]["status"],
        "pass"
    );
}

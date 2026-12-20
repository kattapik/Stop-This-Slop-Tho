#[path = "support/repository.rs"]
mod repository;
mod support;

use repository::git;
use std::fs;
use stst::{Policy, lint};
use support::cli;

const QUALITY: &str = include_str!("../examples/quality.toml");

#[test]
fn feature_entry_and_isolation_have_distinct_boundaries() {
    let path = "src/features/orders/list.ts";
    let public: Policy = toml::from_str(QUALITY).unwrap();
    let isolated: Policy =
        toml::from_str(&QUALITY.replace("public-entrypoint", "isolate-features")).unwrap();
    for src in [
        "export * from '../billing/private'",
        "import('@/features/billing/private')",
    ] {
        for policy in [&public, &isolated] {
            assert_eq!(lint(path, src, policy).unwrap().len(), 1);
        }
    }
    for src in ["import '../billing'", "import '../billing/index.ts'"] {
        assert!(lint(path, src, &public).unwrap().is_empty());
        assert_eq!(lint(path, src, &isolated).unwrap().len(), 1);
    }
    for policy in [&public, &isolated] {
        assert!(
            lint(path, "import './private'; import '@/shared/math'", policy)
                .unwrap()
                .is_empty()
        );
    }
    let outside = "import '@/features/orders/private'";
    assert_eq!(lint("src/main.ts", outside, &public).unwrap().len(), 1);
    assert!(lint("src/main.ts", outside, &isolated).unwrap().is_empty());
}

#[test]
fn weak_assertions_are_scoped_and_respect_local_bindings() {
    let p: Policy = toml::from_str(QUALITY).unwrap();
    let src =
        "const f=jest.fn().mockReturnValue(1); expect(f()).toBe(1); expect((v)).toStrictEqual(v);";
    let rows = lint("src/features/orders/a.test.ts", src, &p).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].rule, "test/mock-subject");
    assert_eq!(rows[1].rule, "test/self-assertion");
    assert!(
        rows.iter()
            .all(|f| f.severity.as_deref() == Some("warn")
                && f.fix.contains("catalog/price.test.ts"))
    );
    assert!(lint("src/main.ts", src, &p).unwrap().is_empty());
    assert!(lint("a.spec.ts","const f=vi.fn(); expect(real(f)).toBe(1); expect(f).toHaveBeenCalled(); function run(f){ expect(f()).toEqual(1) }",&p).unwrap().is_empty());
}

#[test]
fn references_follow_scope_and_origin_and_skip_the_example() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::write(root.join("team.toml"), QUALITY).unwrap();
    fs::write(root.join("stst.toml"), "extends='team.toml'").unwrap();
    let context = |path| cli(root, &["context", path, "--config", "stst.toml"], 0);
    assert_eq!(
        context("src/features/orders/a.test.ts")["references"][0]["origin"],
        "team.toml"
    );
    for file in [
        "src/features/catalog/price.test.ts",
        "src/features/orders/a.ts",
    ] {
        assert_eq!(context(file)["references"], serde_json::json!([]));
    }
    assert!(
        toml::from_str::<Policy>(
            &QUALITY.replace("src/features/catalog/price.test.ts", "../secret.ts")
        )
        .is_err()
    );
}

#[test]
fn cycles_use_unchanged_index_files_and_ignore_unstaged_repairs() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let write = |p: &str, s: &str| fs::write(root.join(p), s).unwrap();
    git(root, &["init", "-q"]);
    fs::create_dir_all(root.join("src/b")).unwrap();
    write(
        "policy.toml",
        "[levels]\n'architecture/no-cycles'='error'\n[aliases]\n'@/'='src/'",
    );
    write("src/a.ts", "export * from './b';");
    write("src/b/index.ts", "export const x=1;");
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);
    let args = ["lint", "src", "--config", "policy.toml", "--cache", "cache"];
    cli(root, &args, 0);
    write("src/b/index.ts", "export const x=1;\nimport '@/a';");
    let result = cli(root, &args, 1);
    assert_eq!(result["findings"][0]["rule"], "architecture/no-cycles");
    assert_eq!(result["findings"][0]["line"], 2);
    assert_eq!(result, cli(root, &args, 1));
    assert_eq!(result, cli(root, &args[..4], 1));
    git(root, &["add", "src/b/index.ts"]);
    write("src/b/index.ts", "export const x=1;");
    cli(root, &args, 0);
    assert_eq!(
        cli(root, &["check", "--staged", "--config", "policy.toml"], 1)["checked"],
        2
    );
}

#[test]
fn cycles_distinguish_packages_and_local_modules_and_allow_warnings() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::write(
        root.join("stst.toml"),
        "[levels]\n'architecture/no-cycles'='warn'",
    )
    .unwrap();
    let args = ["lint", ".", "--config", "stst.toml"];
    fs::write(root.join("events.ts"), "import 'events';").unwrap();
    assert_eq!(cli(root, &args, 0)["findings"], serde_json::json!([]));
    fs::write(root.join("events.ts"), "import './events';").unwrap();
    assert_eq!(cli(root, &args, 0)["findings"][0]["severity"], "warn");
    assert_eq!(cli(root, &args[..2], 0)["findings"], serde_json::json!([]));
}

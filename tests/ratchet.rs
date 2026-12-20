#[path = "support/repository.rs"]
mod repository;
mod support;

use repository::git;
use std::fs;
use support::cli;

const PLAN: &str = r#"# Keep the reviewed limits.
[levels]
no-debugger = "warn"

[ratchet."."]
no-explicit-any = 1

[ratchet."packages/client"]
no-explicit-any = 1

[ratchet."packages/server"]
"#;
const ANY: &str = "const n: any = 1;\n";
const CLEAN: &str = "const n = 1;\n";
const CLIENT: &str = "packages/client/code.ts";
const SERVER: &str = "packages/server/code.ts";

fn repo() -> tempfile::TempDir {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    git(root, &["init", "-q"]);
    for package in ["packages/client", "packages/server"] {
        fs::create_dir_all(root.join(package)).unwrap();
    }
    fs::write(root.join("stst.toml"), PLAN).unwrap();
    fs::write(root.join("index.ts"), ANY).unwrap();
    fs::write(root.join(CLIENT), ANY).unwrap();
    fs::write(root.join(SERVER), CLEAN).unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "baseline"]);
    repo
}

#[test]
fn native_verification_counts_each_package_and_rule() {
    let repo = repo();
    let root = repo.path();
    let report = cli(root, &["verify"], 0);
    assert_eq!(report["findings"], serde_json::json!([]));
    assert_eq!(report["ratchet"]["counts"]["."]["no-explicit-any"], 1);
    assert_eq!(
        report["ratchet"]["counts"]["packages/client"]["no-explicit-any"],
        1
    );
    assert_eq!(
        report["ratchet"]["counts"]["packages/server"],
        serde_json::json!({})
    );

    fs::write(root.join(CLIENT), CLEAN).unwrap();
    fs::write(root.join(SERVER), ANY).unwrap();
    fs::write(root.join("index.ts"), "const n: any = 1; debugger;\n").unwrap();
    let report = cli(root, &["verify"], 1);
    assert_eq!(report["findings"].as_array().unwrap().len(), 2);
    assert_eq!(report["findings"][0]["rule"], "no-debugger");
    assert_eq!(report["findings"][0]["severity"], "warn");
    assert_eq!(report["findings"][1]["rule"], "no-explicit-any");
    assert_eq!(report["findings"][1]["path"], SERVER);
    assert_eq!(
        report["ratchet"]["next_baseline"]["packages/client"]["no-explicit-any"],
        0
    );
    assert_eq!(report["ratchet"]["can_lower"], false);
    cli(root, &["baseline", "--lower"], 1);
    assert_eq!(fs::read_to_string(root.join("stst.toml")).unwrap(), PLAN);

    fs::write(root.join(SERVER), CLEAN).unwrap();
    fs::write(root.join(CLIENT), "const x: number | undefined = 1; x!;").unwrap();
    let report = cli(root, &["verify"], 1);
    assert_eq!(report["findings"][1]["rule"], "no-non-null-assertion");
    assert_eq!(report["findings"][1]["path"], CLIENT);
}

#[test]
fn staged_verification_counts_unchanged_and_changed_index_sources() {
    let repo = repo();
    let root = repo.path();
    let extra = "packages/client/extra.ts";
    fs::write(root.join(extra), ANY).unwrap();
    git(root, &["add", extra]);
    fs::write(root.join(extra), CLEAN).unwrap();

    cli(root, &["verify"], 0);
    let report = cli(root, &["verify", "--staged"], 1);
    assert_eq!(
        report["ratchet"]["counts"]["packages/client"]["no-explicit-any"],
        2
    );
    assert_eq!(report["findings"].as_array().unwrap().len(), 2);
    assert_eq!(report["findings"][1]["path"], extra);

    git(root, &["rm", CLIENT]);
    let report = cli(root, &["verify", "--staged"], 0);
    assert_eq!(
        report["ratchet"]["counts"]["packages/client"]["no-explicit-any"],
        1
    );
    cli(root, &["baseline", "--staged", "--lower"], 2);
}

#[test]
fn lowering_preserves_the_plan_and_protects_limits_from_tampering() {
    let repo = repo();
    let root = repo.path();
    let config = root.join("stst.toml");
    fs::write(root.join(CLIENT), CLEAN).unwrap();
    let report = cli(root, &["verify"], 0);
    assert_eq!(
        report["ratchet"]["next_baseline"]["packages/client"]["no-explicit-any"],
        0
    );
    assert_eq!(report["ratchet"]["can_lower"], true);

    let lowered = PLAN.replacen(
        "[ratchet.\"packages/client\"]\nno-explicit-any = 1",
        "[ratchet.\"packages/client\"]\nno-explicit-any = 0",
        1,
    );
    assert_eq!(cli(root, &["baseline", "--lower"], 0)["lowered"], true);
    assert_eq!(fs::read_to_string(&config).unwrap(), lowered);
    assert_eq!(cli(root, &["baseline", "--lower"], 0)["lowered"], false);
    git(root, &["add", "."]);
    cli(root, &["verify", "--staged"], 0);
    git(root, &["commit", "-qm", "lower limit"]);

    fs::write(&config, PLAN).unwrap();
    git(root, &["add", "stst.toml"]);
    fs::write(&config, &lowered).unwrap();
    cli(root, &["verify"], 0);
    assert_eq!(cli(root, &["verify", "--staged"], 1)["phase"], "integrity");
    git(root, &["add", "stst.toml"]);

    for modified in [
        PLAN.to_owned(),
        lowered.replace(
            "[ratchet.\"packages/server\"]",
            "[ratchet.\"packages/server\"]\nno-explicit-any = 1",
        ),
        lowered.replace("no-explicit-any = 0\n", ""),
        lowered.replace("[ratchet.\"packages/server\"]\n", ""),
        lowered.split("[ratchet.").next().unwrap().to_owned(),
    ] {
        fs::write(&config, &modified).unwrap();
        let report = cli(root, &["verify"], 1);
        assert_eq!(report["phase"], "integrity");
        assert_eq!(report["findings"][0]["rule"], "policy/protected-change");
        cli(root, &["baseline", "--lower"], 2);
        assert_eq!(fs::read_to_string(&config).unwrap(), modified);
    }
}

#[test]
fn baseline_lowers_native_and_suppression_limits_in_one_update() {
    let repo = repo();
    let root = repo.path();
    let config = root.join("stst.toml");
    let plan = format!(
        "{PLAN}\n[suppressions.\"packages/client\"]\nno-explicit-any = 1 # Keep this comment.\n"
    );
    fs::write(&config, &plan).unwrap();
    git(root, &["add", "stst.toml"]);
    git(root, &["commit", "-qm", "track suppression limits"]);

    fs::write(root.join(CLIENT), CLEAN).unwrap();
    let report = cli(root, &["baseline", "--lower"], 0);
    assert_eq!(report["lowered"], true);
    assert_eq!(
        report["next_baseline"]["packages/client"]["no-explicit-any"],
        0
    );
    assert_eq!(
        report["ratchet"]["next_baseline"]["packages/client"]["no-explicit-any"],
        0
    );
    assert_eq!(
        fs::read_to_string(&config).unwrap(),
        plan.replace("no-explicit-any = 1", "no-explicit-any = 0")
            .replacen("no-explicit-any = 0", "no-explicit-any = 1", 1)
    );
    cli(root, &["verify"], 0);
}

#[test]
fn invalid_sources_cannot_lower_limits() {
    let repo = repo();
    let root = repo.path();
    fs::write(root.join(CLIENT), CLEAN).unwrap();
    fs::write(root.join(SERVER), "const = 1;").unwrap();

    let report = cli(root, &["baseline", "--lower"], 2);
    assert_eq!(report["errors"].as_array().unwrap().len(), 1);
    assert_eq!(
        report["ratchet"]["next_baseline"]["packages/client"]["no-explicit-any"],
        1
    );
    assert_eq!(fs::read_to_string(root.join("stst.toml")).unwrap(), PLAN);
}

#[test]
fn empty_scan_cannot_clear_reviewed_limits() {
    let repo = repo();
    let root = repo.path();
    for file in [CLIENT, SERVER, "index.ts"] {
        fs::remove_file(root.join(file)).unwrap();
    }
    cli(root, &["verify"], 2);
    cli(root, &["baseline", "--lower"], 2);
    assert_eq!(fs::read_to_string(root.join("stst.toml")).unwrap(), PLAN);
}

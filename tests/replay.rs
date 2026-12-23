#[path = "support/ledger.rs"]
mod ledger;
#[path = "support/repository.rs"]
mod repository;
mod support;

use ledger::{events, repository as repo};
use repository::git;
use std::fs;
use support::cli;

#[test]
fn first_mismatch_is_reproducible() {
    let burst = [1, 1, 1, 2, 2, 3];
    let sets = [
        ("ordinary", events(&[1, 2, 3])),
        ("burst", events(&burst)),
        ("unordered", events(&[3, 1, 3, 2, 1])),
    ];
    let d = repo("double", "normal", &sets, "");
    let root = d.path();
    fs::write(root.join("src/ledger"), "dedupe").unwrap();
    let first = [None, Some(2), Some(3)];
    for ((name, _), first) in sets.iter().zip(first) {
        let out = cli(root, &["replay", name], 0);
        assert_eq!(out["base_result"]["first_mismatch"].as_u64(), first);
        assert_eq!(out["candidate_result"]["status"], "pass");
        assert_eq!(out["fixture"]["id"].as_str().unwrap().len(), 64);
        assert_eq!(cli(root, &["replay", name], 0), out);
    }
    let out = cli(root, &["replay", "burst"], 0);
    let mismatch = &out["base_result"]["mismatch"];
    assert_eq!(mismatch["event"]["request"], 1);
    assert_eq!(mismatch["expected"]["balance_cents"], 100);
    assert_eq!(mismatch["actual"]["balance_cents"], 200);
    assert_eq!(out["base_result"]["events"], burst.len());
    // Three recordings make an unnamed request ambiguous.
    cli(root, &["replay"], 2);
}

#[test]
fn candidate_errors_fail_and_missing_events_are_incomplete() {
    let d = repo("dedupe", "normal", &[("burst", events(&[1, 1, 2]))], "");
    let root = d.path();
    for (ledger, code, rule) in [
        ("double", 1, "replay/mismatch"),
        ("skip", 2, "replay/incomplete"),
        ("repeat", 2, "replay/incomplete"),
        ("reorder", 2, "replay/incomplete"),
        ("crash", 2, "replay/incomplete"),
    ] {
        fs::write(root.join("src/ledger"), ledger).unwrap();
        let out = cli(root, &["replay"], code);
        assert_eq!(out["rule"], rule, "{ledger}: {out}");
        assert_eq!(out["base_result"]["status"], "pass");
        assert!(!out["next"].as_str().unwrap().is_empty());
    }
}

#[test]
fn changed_recordings_are_blocked_before_any_run() {
    let d = repo("double", "normal", &[("burst", events(&[1, 1]))], "");
    let root = d.path();
    let mut edited = events(&[1, 1]);
    edited["expected"][1]["state"]["balance_cents"] = 200.into();
    fs::write(root.join("fixtures/burst.json"), edited.to_string()).unwrap();
    let out = cli(root, &["replay"], 1);
    assert_eq!(out["rule"], "proof/support-changed");
    assert_eq!(out["replay"], "burst");
    assert!(!root.join(".git/runs").exists());
}

#[test]
fn staged_replay_ignores_an_unstaged_fix() {
    let d = repo("dedupe", "normal", &[("burst", events(&[1, 1]))], "");
    let root = d.path();
    fs::write(root.join("src/ledger"), "double").unwrap();
    git(root, &["add", "."]);
    fs::write(root.join("src/ledger"), "dedupe").unwrap();
    let out = cli(root, &["replay", "--staged"], 1);
    assert_eq!(out["candidate_result"]["first_mismatch"], 2);
    cli(root, &["replay"], 0);
}

#[test]
fn a_replay_must_use_a_fixed_input_of_an_existing_profile() {
    let d = repo("dedupe", "normal", &[("burst", events(&[1, 1]))], "");
    let root = d.path();
    let path = root.join("stst.toml");
    let plan = fs::read_to_string(&path).unwrap();
    for (from, to) in [
        ("fixture='fixtures/burst.json'", "fixture='src/ledger'"),
        ("fixture='fixtures/burst.json'", "fixture='elsewhere.json'"),
        ("proof='payments'", "proof='missing'"),
    ] {
        fs::write(&path, plan.replace(from, to)).unwrap();
        git(root, &["commit", "-qam", "invalid replay"]);
        let out = cli(root, &["replay"], 2);
        assert!(out["reason"].as_str().unwrap().contains("replay.burst"));
    }
}

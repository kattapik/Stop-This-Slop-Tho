#[path = "support/ledger.rs"]
mod ledger;
#[path = "support/repository.rs"]
mod repository;
mod support;

use ledger::{events, repository as repo};
use std::fs;
use support::cli;
use tempfile::TempDir;

const BUDGET: &str = "[replay.load.performance]\nwarmup_runs=1\nmeasured_runs=3\nmax_p99_ns=100\nmax_peak_rss_bytes=1000\n";

fn load(mode: &str, size: u64) -> TempDir {
    let requests: Vec<u64> = (0..size).map(|i| i / 2).collect();
    repo("dedupe", mode, &[("load", events(&requests))], BUDGET)
}

#[test]
fn limits_apply_to_every_measured_run_of_correct_work() {
    let d = load("normal", 100);
    let root = d.path();
    let out = cli(root, &["replay", "--measure"], 0);
    let runs = out["performance"]["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 8);
    assert_eq!(runs[0]["phase"], "warmup");
    // The revision that goes first alternates.
    assert_eq!(runs[0]["side"], "base");
    assert_eq!(runs[2]["side"], "candidate");
    assert_eq!(runs[2]["correct"], 100);
    assert_eq!(runs[2]["incorrect"], 0);
    for (ledger, code, rule) in [
        ("slow", 1, "performance/p99"),
        ("large", 1, "performance/memory"),
        ("unmeasured", 2, "performance/incomplete"),
        ("unsampled", 2, "performance/incomplete"),
        // Both finish within budget without doing the work.
        ("double", 1, "replay/mismatch"),
        ("skip", 2, "replay/incomplete"),
    ] {
        fs::write(root.join("src/ledger"), ledger).unwrap();
        let out = cli(root, &["replay", "--measure"], code);
        assert_eq!(out["rule"], rule, "{ledger}: {out}");
    }
    // Timing stays opt-in.
    fs::write(root.join("src/ledger"), "slow").unwrap();
    assert!(cli(root, &["replay"], 0).get("performance").is_none());
}

#[test]
fn a_slow_warmup_is_reported_without_failing_the_budget() {
    let d = load("cold", 100);
    let out = cli(d.path(), &["replay", "--measure"], 0);
    let runs = out["performance"]["runs"].as_array().unwrap();
    assert_eq!(runs[1]["p99_ns"], 5000);
    assert_eq!(runs[2]["p99_ns"], 100);
}

#[test]
fn measurement_needs_a_budget_and_enough_requests() {
    let small = load("normal", 99);
    let out = cli(small.path(), &["replay", "--measure"], 2);
    assert!(out["reason"].as_str().unwrap().contains("100 events"));
    let none = repo("dedupe", "normal", &[("load", events(&[1]))], "");
    let out = cli(none.path(), &["replay", "--measure"], 2);
    assert!(out["reason"].as_str().unwrap().contains("performance"));
}

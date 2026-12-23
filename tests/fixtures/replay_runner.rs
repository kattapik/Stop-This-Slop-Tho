// Usage: replay_runner MODE COUNTER FIXTURE. Charges once per request unless
// src/ledger says otherwise. Runs without dependencies, so it reads the fixed
// event layout directly.
use std::{collections::BTreeSet, env, fs};

fn number(event: &str, key: &str) -> Option<u64> {
    let rest = event.split(&format!("\"{key}\":")).nth(1)?;
    rest.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
}

fn main() {
    let args: Vec<_> = env::args().collect();
    let ledger = fs::read_to_string("src/ledger").unwrap();
    let ledger = ledger.trim();
    let text = fs::read_to_string(&args[3]).unwrap();
    assert!(!text.contains("expected"), "answers must stay hidden");
    let runs = fs::read_to_string(&args[2]).unwrap_or_default().lines().count();
    fs::write(&args[2], "run\n".repeat(runs + 1)).unwrap();
    if ledger == "crash" {
        std::process::exit(1);
    }
    let mut seen = BTreeSet::new();
    let mut balance = 0;
    let mut rows = Vec::new();
    for event in text.split('{').filter(|e| e.contains("\"seq\":")) {
        let seq = number(event, "seq").unwrap();
        if seen.insert(number(event, "request").unwrap()) || ledger == "double" {
            balance += number(event, "cents").unwrap();
        }
        rows.push(format!(r#"{{"seq":{seq},"state":{{"balance_cents":{balance}}}}}"#));
    }
    match ledger {
        "skip" => drop(rows.remove(1)),
        "repeat" => rows.insert(1, rows[0].clone()),
        "reorder" => rows.swap(0, 1),
        _ => (),
    }
    let mut samples = rows.len();
    let slow = ledger == "slow" || args[1] == "cold" && runs < 2;
    let latency = if slow { 5000 } else { 100 };
    let memory = match ledger {
        "large" => "2000",
        "unmeasured" => "null",
        _ => "1000",
    };
    if ledger == "unsampled" {
        samples -= 1;
    }
    let samples = vec![latency.to_string(); samples].join(",");
    println!(
        r#"{{"observed":[{}],"measurement":{{"samples_ns":[{samples}],"peak_rss_bytes":{memory},"runtime":"fixture"}}}}"#,
        rows.join(",")
    );
}

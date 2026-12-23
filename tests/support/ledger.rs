use super::repository::git;
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
};
use tempfile::TempDir;

pub fn compile(name: &str) -> (TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir
        .path()
        .join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    let status = Command::new("rustc")
        .arg(format!("tests/fixtures/{name}.rs"))
        .arg("-o")
        .arg(&bin)
        .status()
        .unwrap();
    assert!(status.success());
    (dir, bin)
}

fn runner() -> &'static Path {
    static BIN: OnceLock<(TempDir, PathBuf)> = OnceLock::new();
    &BIN.get_or_init(|| compile("replay_runner")).1
}

/// Each request costs 100. A repeated request must leave the balance alone.
pub fn events(requests: &[u64]) -> Value {
    let mut seen = std::collections::BTreeSet::new();
    let rows = requests.iter().enumerate();
    let (events, expected): (Vec<_>, Vec<_>) = rows
        .map(|(i, request)| {
            seen.insert(request);
            (
                json!({"seq":i+1,"request":request,"cents":100}),
                json!({"seq":i+1,"state":{"balance_cents":seen.len()*100}}),
            )
        })
        .unzip();
    json!({"version":1,"initial":{},"events":events,"expected":expected})
}

/// A repository whose committed ledger has the given behavior.
pub fn repository(ledger: &str, mode: &str, fixtures: &[(&str, Value)], extra: &str) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    for folder in ["src", "tests", "fixtures"] {
        fs::create_dir(root.join(folder)).unwrap();
    }
    fs::write(root.join("src/ledger"), ledger).unwrap();
    fs::write(root.join("tests/cases"), "cases").unwrap();
    let mut plan = "[proof.payments]\nrunner='custom'\nsources=['src']\ntests=['tests']\nsupport=['fixtures']\ncommand=['unused']\n".to_owned();
    for (name, events) in fixtures {
        fs::write(
            root.join(format!("fixtures/{name}.json")),
            events.to_string(),
        )
        .unwrap();
        plan += &format!(
            "[replay.{name}]\nproof='payments'\ncommand=['{}','{mode}','{}']\nfixture='fixtures/{name}.json'\n",
            runner().display(),
            root.join(".git/runs").display()
        );
    }
    fs::write(root.join("stst.toml"), plan + extra).unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "recorded events"]);
    dir
}

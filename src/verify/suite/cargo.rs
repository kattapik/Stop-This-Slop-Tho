use super::{Check, Evidence, Result, execution};
use serde::Deserialize;
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, Instant},
};

#[derive(Deserialize)]
struct Metadata {
    packages: Vec<Package>,
}

#[derive(Deserialize)]
struct Package {
    manifest_path: PathBuf,
    targets: Vec<Target>,
}

#[derive(Deserialize)]
struct Target {
    name: String,
    kind: Vec<String>,
    src_path: PathBuf,
}

pub(super) fn run(root: &Path, check: &Check) -> Result<Evidence> {
    let cwd = root.join(check.cwd());
    let start = Instant::now();
    let capture = |args: &[&str]| {
        let mut command = execution::program("cargo");
        command
            .current_dir(&cwd)
            .args(args)
            .arg("--offline")
            .env("CARGO_TARGET_DIR", root.join("target"))
            .env_remove("RUST_TEST_NOCAPTURE")
            .stdin(Stdio::null());
        if cwd.join("Cargo.lock").is_file() {
            command.arg("--locked");
        }
        if args[0] == "test" {
            command.args(["--", "--test-threads=1", "--color=never", "--format=pretty"]);
        }
        let remaining = Duration::from_millis(check.timeout()).saturating_sub(start.elapsed());
        if remaining.is_zero() {
            return Err("Cargo proof timed out".to_string());
        }
        let (status, bytes) = execution::capture(command, remaining.as_millis() as u64)
            .map_err(|e| format!("cargo {}: {e}", args[0]))?;
        if bytes.len() > 65536 {
            return Err(format!("cargo {} report exceeds 64 KiB", args[0]));
        }
        Ok((status.code(), bytes))
    };
    let (exit, bytes) = capture(&["metadata", "--no-deps", "--format-version=1"])?;
    if exit != Some(0) {
        return Err("cargo metadata failed, check the manifest and local dependencies".into());
    }
    let meta: Metadata =
        serde_json::from_slice(&bytes).map_err(|e| format!("cargo metadata: {e}"))?;
    let manifest = cwd
        .join("Cargo.toml")
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let package = meta
        .packages
        .into_iter()
        .find(|p| {
            p.manifest_path
                .canonicalize()
                .is_ok_and(|path| path == manifest)
        })
        .ok_or("Cargo proof requires a package manifest in the check directory")?;
    let mut targets = BTreeSet::new();
    for target in package.targets.into_iter().filter(|t| t.kind == ["test"]) {
        let src = target.src_path.canonicalize().map_err(|e| e.to_string())?;
        if !check.proof_tests.iter().any(|p| {
            root.join(p)
                .canonicalize()
                .is_ok_and(|dir| src.starts_with(dir))
        }) {
            return Err(format!(
                "Cargo target {} is outside the declared test roots",
                target.name
            ));
        }
        targets.insert(target.name);
    }
    if targets.is_empty() {
        return Err("no Cargo integration tests discovered".into());
    }
    let mut report = Evidence {
        passed: vec![],
        failed: vec![],
    };
    // Stable libtest text omits the target name. Run each integration binary
    // separately so identical case names in different binaries stay distinct.
    for target in targets {
        let (exit, bytes) = capture(&["test", "--test", &target, "--color=never"])?;
        let text = std::str::from_utf8(&bytes).map_err(|e| e.to_string())?;
        parse(&target, text, exit, &mut report)
            .map_err(|e| format!("cargo test --test {target}: {e}"))?;
    }
    report.passed.sort();
    report.failed.sort();
    report.names()?;
    Ok(report)
}

fn parse(target: &str, text: &str, exit: Option<i32>, report: &mut Evidence) -> Result<()> {
    let bad = "missing or inconsistent libtest report, inspect build errors and test output";
    let mut lines = text.lines().filter(|line| !line.is_empty());
    let header = lines.next().ok_or(bad)?;
    let count = header
        .strip_prefix("running ")
        .and_then(|v| v.trim_end_matches('s').strip_suffix(" test"))
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|n| *n != 0)
        .ok_or(bad)?;
    let mut failed = vec![];
    for _ in 0..count {
        let (name, status) = lines
            .next()
            .and_then(|s| s.strip_prefix("test "))
            .and_then(|s| s.rsplit_once(" ... "))
            .filter(|(name, _)| !name.trim().is_empty())
            .ok_or(bad)?;
        let id = format!("{target}::{name}");
        match status {
            "ok" => report.passed.push(id),
            "FAILED" => {
                report.failed.push(id);
                failed.push(name);
            }
            _ => return Err(format!("ignored or incomplete case {id}")),
        }
    }
    let (status, code) = if failed.is_empty() {
        ("ok", 0)
    } else {
        ("FAILED", 101)
    };
    let expected = format!(
        "test result: {status}. {} passed; {} failed; 0 ignored; 0 measured; 0 filtered out;",
        count - failed.len(),
        failed.len()
    );
    let details: Vec<_> = lines.collect();
    if exit != Some(code)
        || !details.last().is_some_and(|s| s.starts_with(&expected))
        || (failed.is_empty() && details.len() != 1)
    {
        return Err(bad.into());
    }
    for name in failed {
        let heading = format!("---- {name} stdout ----");
        let start = details.iter().position(|s| *s == heading).ok_or(bad)?;
        let mut body = details[start + 1..]
            .iter()
            .take_while(|s| !s.starts_with("---- "));
        let assertion = body.any(|s| s.starts_with("thread '") && s.contains(" panicked at "))
            && body.next().is_some_and(|s| {
                s.starts_with("assertion failed:")
                    || s.starts_with("assertion `left == right` failed")
                    || s.starts_with("assertion `left != right` failed")
            });
        if !assertion {
            return Err(format!("{name} failed outside a recognized assertion"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cargo_exit_alone_never_proves_a_failure() {
        let trial = |text: &str, code| {
            let mut evidence = Evidence {
                passed: vec![],
                failed: vec![],
            };
            parse("ship", text, Some(code), &mut evidence)
        };
        let failed = "running 1 test\ntest boundary ... FAILED\n\nfailures:\n---- boundary stdout ----\nthread 'boundary' panicked at tests/ship.rs:3:1:\nassertion failed: free(500)\nfailures:\n    boundary\n\ntest result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n";
        trial(failed, 101).unwrap();
        assert!(trial(failed, 0).is_err());
        assert!(trial("", 101).is_err());
        for bad in [
            failed.replace("assertion failed: free(500)", "missing fixture"),
            failed.replace("1 failed", "0 failed"),
            failed.replace("boundary ... FAILED", "boundary ... ignored"),
            failed.replace("boundary stdout", "other stdout"),
            failed.replace("running 1 test", "running 2 tests"),
        ] {
            assert!(trial(&bad, 101).is_err());
        }
    }
}

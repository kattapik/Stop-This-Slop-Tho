mod cargo;
use super::{Check, Result, execution, profile::Runner, proof_files::Files};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, fs, io::Write, path::Path};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Evidence {
    pub(super) passed: Vec<String>,
    pub(super) failed: Vec<String>,
}
impl Evidence {
    pub(super) fn names(&self) -> Result<BTreeSet<&str>> {
        let names: BTreeSet<_> = self
            .passed
            .iter()
            .chain(&self.failed)
            .map(String::as_str)
            .collect();
        if names.is_empty()
            || names.iter().any(|s| s.trim().is_empty())
            || names.len() != self.passed.len() + self.failed.len()
        {
            return Err("expected unique nonempty test IDs".into());
        }
        Ok(names)
    }
}

pub(super) fn run(
    check: &Check,
    files: &Files,
    replacement: Option<(&Path, &[u8])>,
) -> Result<Evidence> {
    run_in(materialize(files, replacement)?.path(), check)
}

pub(super) fn materialize(
    files: &Files,
    replacement: Option<(&Path, &[u8])>,
) -> Result<tempfile::TempDir> {
    let temp = tempfile::tempdir().map_err(|e| e.to_string())?;
    for (path, bytes) in files {
        let dest = temp.path().join(path);
        fs::create_dir_all(dest.parent().unwrap()).map_err(|e| e.to_string())?;
        let data = replacement
            .filter(|(p, _)| *p == path)
            .map_or(bytes.as_slice(), |(_, b)| b);
        fs::File::create_new(&dest)
            .and_then(|mut file| file.write_all(data))
            .map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(temp)
}

pub(super) fn run_in(root: &Path, check: &Check) -> Result<Evidence> {
    if check.bundled == Some(Runner::Cargo) {
        return cargo::run(root, check);
    }
    // node:test propagates eval flags to child processes. Use a separate
    // trusted script outside the project snapshot instead.
    let script;
    let mut cmd = if check.bundled == Some(Runner::Node) {
        script = tempfile::Builder::new()
            .suffix(".cjs")
            .tempfile()
            .map_err(|e| e.to_string())?;
        fs::write(
            script.path(),
            include_bytes!("../../examples/node-proof.cjs"),
        )
        .map_err(|e| e.to_string())?;
        let mut cmd = execution::command(&check.command[..1], check);
        cmd.arg(script.path()).args(&check.command[1..]);
        cmd
    } else {
        execution::command(&check.command, check)
    };
    cmd.current_dir(root.join(check.cwd()));
    let (status, bytes) = execution::capture(cmd, check.timeout()).map_err(|e| e.to_string())?;
    if !matches!(status.code(), Some(0 | 1)) {
        return Err(format!(
            "{} did not complete the suite ({status}). Check the runner diagnostics and dependencies.",
            check.command[0]
        ));
    }
    if bytes.len() > 65536 {
        return Err("test report exceeds 64 KiB".into());
    }
    let mut evidence: Evidence = serde_json::from_slice(&bytes)
        .map_err(|e| format!("expected test report on stdout: {e}"))?;
    evidence.names()?;
    if status.code() != Some(i32::from(!evidence.failed.is_empty())) {
        return Err("runner exit and test report disagree".into());
    }
    evidence.passed.sort();
    evidence.failed.sort();
    Ok(evidence)
}

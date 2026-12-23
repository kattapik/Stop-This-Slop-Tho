use super::{Check, Files, PathBuf, Value, inside, json, proof_files};
use crate::verify::suite::{self, Evidence};

pub(super) struct Problem {
    pub code: u8,
    pub rule: &'static str,
    pub reason: String,
    pub next: &'static str,
}
type Trial<T> = std::result::Result<T, Problem>;

fn incomplete(reason: impl Into<String>) -> Problem {
    Problem {
        code: 2,
        rule: "proof/incomplete",
        reason: reason.into(),
        next: "Check the runner, declared inputs and stable test IDs, then retry.",
    }
}
fn fail(rule: &'static str, reason: &str, next: &'static str) -> Trial<()> {
    Err(Problem {
        code: 1,
        rule,
        reason: reason.into(),
        next,
    })
}

fn overlay(original: &Files, candidate: &Files, roots: &[PathBuf]) -> Files {
    original
        .iter()
        .filter(|(p, _)| !inside(p, roots))
        .chain(candidate.iter().filter(|(p, _)| inside(p, roots)))
        .map(|(path, data)| (path.clone(), data.clone()))
        .collect()
}

fn run(check: &Check, files: &Files, label: &str, out: &mut Value) -> Trial<Evidence> {
    proof_files::validate_paths(files).map_err(incomplete)?;
    let evidence =
        suite::run(check, files, None).map_err(|e| incomplete(format!("{label}: {e}")))?;
    out["trials"][label] = json!(evidence);
    Ok(evidence)
}

pub(super) fn compare(
    check: &Check,
    original: &Files,
    candidate: &Files,
    sources: &[PathBuf],
    tests: &[PathBuf],
    mode: Mode,
    out: &mut Value,
) -> Trial<()> {
    let baseline = run(check, original, "original", out)?;
    if !baseline.failed.is_empty() {
        return Err(incomplete(
            "Original tests must pass against the trusted base before comparison.",
        ));
    }
    let previous = baseline.names().map_err(incomplete)?;
    let updated = overlay(original, candidate, sources);
    let same_source = updated == *original;
    if same_source {
        out["trials"]["preserved"] =
            json!({"passed":baseline.passed,"failed":[],"reused":"original"});
    } else {
        let preserved = run(check, &updated, "preserved", out)?;
        if preserved.names().map_err(incomplete)? != previous {
            return Err(incomplete(
                "Original test IDs changed when run on candidate code.",
            ));
        }
        if !preserved.failed.is_empty() {
            return fail(
                "proof/behavior-lost",
                "Candidate code failed original tests.",
                "Restore the behavior required by the failing original cases.",
            );
        }
    }
    if matches!(mode, Mode::Preserve) {
        return Ok(());
    }

    let before_files = overlay(original, candidate, tests);
    if before_files == *original {
        return Err(incomplete(
            "No test changes. Add a new named case for the bug.",
        ));
    }
    let before = run(check, &before_files, "before_fix", out)?;
    let ids = before.names().map_err(incomplete)?;
    if !previous.is_subset(&ids) {
        return Err(incomplete("The updated suite lost original test IDs."));
    }
    let added = ids.difference(&previous).copied().collect::<Vec<_>>();
    if added.is_empty() {
        return Err(incomplete("No new test IDs. Add a named regression case."));
    }
    out["new_tests"] = json!(added);
    let after = if same_source {
        out["trials"]["after_fix"] =
            json!({"passed":before.passed,"failed":before.failed,"reused":"before_fix"});
        &before
    } else {
        &run(
            check,
            &overlay(&updated, candidate, tests),
            "after_fix",
            out,
        )?
    };
    if after.names().map_err(incomplete)? != ids {
        return Err(incomplete("Updated test IDs differ between revisions."));
    }
    if !after.failed.is_empty() {
        return fail(
            "proof/fix-failed",
            "Updated tests still fail on the candidate.",
            "Fix the implementation and rerun the same cases.",
        );
    }
    if before.failed != added {
        return fail(
            "proof/not-reproduced",
            "Only the new cases must fail on the original code, and each new case must fail.",
            "Keep original checks intact and isolate the regression cases that distinguish the fix.",
        );
    }
    if let Mode::Challenge(limit) = mode {
        challenge(check, &before_files, candidate, &before, limit, out)?;
    }
    Ok(())
}

pub(super) enum Mode {
    Preserve,
    Prove,
    Challenge(usize),
}

fn challenge(
    check: &Check,
    before_files: &Files,
    candidate: &Files,
    before: &Evidence,
    limit: usize,
    out: &mut Value,
) -> Trial<()> {
    let mut paths: Vec<_> = super::changed(before_files, candidate).collect();
    paths.sort();
    let ids = before.names().map_err(incomplete)?;
    let mut rows = Vec::new();
    let mut missing = 0;
    let mut gaps = 0;
    let mut files = candidate.clone();
    for (i, path) in paths.iter().copied().enumerate() {
        let name = path.to_string_lossy().replace('\\', "/");
        let mut row = json!({"path":name,"witnesses":[]});
        let evidence = if i >= limit {
            Err("File limit reached. Increase --limit or split the change.".into())
        } else if paths.len() == 1 {
            row["reused"] = json!("before_fix");
            Ok(before.failed.clone())
        } else {
            match before_files.get(path) {
                Some(data) => {
                    files.insert(path.clone(), data.clone());
                }
                None => {
                    files.remove(path);
                }
            }
            let result = proof_files::validate_paths(&files)
                .and_then(|_| suite::run(check, &files, None))
                .and_then(|e| {
                    if e.names()? != ids {
                        return Err("Case IDs changed after reverting the file.".into());
                    }
                    Ok(e.failed)
                });
            match candidate.get(path) {
                Some(data) => {
                    files.insert(path.clone(), data.clone());
                }
                None => {
                    files.remove(path);
                }
            }
            result
        };
        match evidence {
            Ok(failed) => {
                let witnesses: Vec<_> = failed
                    .iter()
                    .filter(|id| before.failed.binary_search(id).is_ok())
                    .collect();
                if witnesses.is_empty() {
                    gaps += 1;
                    row["status"] = json!("unproven");
                } else {
                    row["status"] = json!("witnessed");
                }
                row["witnesses"] = json!(witnesses);
                row["failed"] = json!(failed);
            }
            Err(reason) => {
                missing += 1;
                row["status"] = json!("incomplete");
                row["reason"] = json!(reason);
            }
        }
        rows.push(row);
    }
    out["files"] = json!(rows);
    if missing > 0 || paths.is_empty() {
        return Err(incomplete(
            "A file rollback could not be evaluated. Inspect the per-file reasons and retry.",
        ));
    }
    if gaps > 0 {
        return fail(
            "proof/unproven-change",
            "Reverting some files left all new regression cases passing.",
            "Review those edits separately, narrow the fix, or add cases for the intended behavior.",
        );
    }
    Ok(())
}

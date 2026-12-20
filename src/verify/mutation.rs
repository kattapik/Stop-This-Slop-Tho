use super::*;
use oxc_ast::AstKind;
use oxc_span::GetSpan;
use std::collections::BTreeSet;
use std::time::Instant;

struct Fault {
    path: PathBuf,
    offset: usize,
    line: usize,
    from: &'static str,
    to: &'static str,
}

fn faults(path: &Path, prior: &str, source: &str, all: bool) -> Result<Vec<Fault>> {
    let lines: BTreeSet<_> = if all {
        BTreeSet::new()
    } else {
        similar::TextDiff::from_lines(&prior.replace("\r\n", "\n"), &source.replace("\r\n", "\n"))
            .iter_all_changes()
            .filter(|c| c.tag() == similar::ChangeTag::Insert)
            .filter_map(|c| c.new_index())
            .collect()
    };
    let starts: Vec<_> = std::iter::once(0)
        .chain(source.match_indices('\n').map(|(n, _)| n + 1))
        .collect();
    crate::lint::analyze(path.to_str().ok_or("expected UTF-8 path")?, source, |ctx| {
        let mut found = vec![];
        for node in ctx.semantic.nodes().iter() {
            let AstKind::BinaryExpression(b) = node.kind() else {
                continue;
            };
            let from = b.operator.as_str();
            let to = match from {
                ">=" => ">",
                ">" => ">=",
                "<=" => "<",
                "<" => "<=",
                "===" => "!==",
                "!==" => "===",
                "+" => "-",
                "-" => "+",
                _ => continue,
            };
            let start = b.left.span().end as usize;
            let end = b.right.span().start as usize;
            let gap = &source[start..end];
            if gap.trim() != from {
                continue;
            }
            let offset = start + gap.len() - gap.trim_start().len();
            let line = starts.partition_point(|n| *n <= offset);
            if all || lines.contains(&(line - 1)) {
                found.push(Fault {
                    path: path.into(),
                    line,
                    offset,
                    from,
                    to,
                })
            }
        }
        found.sort_by_key(|f| f.offset);
        Ok(found)
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Evidence {
    passed: Vec<String>,
    failed: Vec<String>,
}
impl Evidence {
    fn names(&self) -> Result<BTreeSet<&str>> {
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

type Files = BTreeMap<PathBuf, Vec<u8>>;

fn trial(check: &Check, files: &Files, fault: Option<&Fault>) -> Result<Evidence> {
    let temp = tempfile::tempdir().map_err(|e| e.to_string())?;
    for (path, bytes) in files {
        let dest = temp.path().join(path);
        fs::create_dir_all(dest.parent().unwrap()).map_err(|e| e.to_string())?;
        if let Some(f) = fault.filter(|f| f.path == *path) {
            let mut source = String::from_utf8(bytes.clone()).map_err(|e| e.to_string())?;
            source.replace_range(f.offset..f.offset + f.from.len(), &format!(" {} ", f.to));
            fs::write(dest, source).map_err(|e| e.to_string())?;
        } else {
            fs::write(dest, bytes).map_err(|e| e.to_string())?
        }
    }
    let mut cmd = execution::command(&check.command, check);
    cmd.current_dir(temp.path().join(check.cwd()));
    let (status, bytes) = execution::capture(cmd, check.timeout()).map_err(|e| e.to_string())?;
    if bytes.len() > 65536 {
        return Err("test report exceeds 64 KiB".into());
    }
    let evidence: Evidence = serde_json::from_slice(&bytes)
        .map_err(|e| format!("expected test report on stdout: {e}"))?;
    evidence.names()?;
    if status.code() != Some(i32::from(!evidence.failed.is_empty())) {
        return Err("runner exit and test report disagree".into());
    }
    Ok(evidence)
}

pub(super) fn run(args: &[String]) -> Result<(u8, Value)> {
    let start = Instant::now();
    let mut args = args.iter();
    let id = args.next().ok_or("missing mutation check")?;
    let mut base = "HEAD";
    let mut fail_fast = false;
    let mut limit = 8usize;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--base" => base = args.next().ok_or("missing base")?,
            "--fail-fast" => fail_fast = true,
            "--limit" => {
                limit = args
                    .next()
                    .ok_or("missing limit")?
                    .parse()
                    .map_err(|_| "invalid limit")?
            }
            "--json" => (),
            _ => return Err(format!("unknown flag {a}")),
        }
    }
    if limit == 0 {
        return Err("limit must be positive".into());
    }
    let crate::git::ChangeSet {
        commit,
        files: mut changes,
        inventories,
        paths,
    } = crate::git::changes(Path::new("."), base, false)?;
    let report = crate::integrity::inspect_changes(&mut changes, &inventories);
    if !report.errors.is_empty() || !report.findings.is_empty() {
        let (exit, status) = if report.errors.is_empty() {
            (1, "fail")
        } else {
            (2, "incomplete")
        };
        return Ok((
            exit,
            json!({"version":1,"phase":"integrity","status":status,"findings":report.findings,"errors":report.errors}),
        ));
    }
    let config = "stst.toml";
    let (text, plan) = load(config)?;
    crate::integrity::validate_plan(&commit, &text)?;
    let c = plan.checks.get(id).ok_or("unknown check")?;
    if c.mutate.is_empty() || c.severity == Severity::Off {
        return Err("select an enabled check with mutate targets".into());
    }
    let mut files = Files::new();
    let key = snapshot::digest_with(config, &text, id, c, |path, data| {
        files.insert(path, data);
    })?;
    let widen = paths
        .iter()
        .any(|p| owns(c, Path::new(p)) && !c.mutate.contains(&PathBuf::from(p)));
    let mut work = vec![];
    for path in c.mutate.iter().collect::<BTreeSet<_>>() {
        let bytes = files
            .get(path)
            .ok_or("mutation target must be a declared input file")?;
        let change = changes.iter().find(|ch| Path::new(&ch.path) == path);
        if change.is_none() && !widen {
            continue;
        }
        if change.is_some_and(|ch| ch.after.as_ref() != Some(bytes)) {
            return Err("target changed while planning".into());
        }
        let old = change
            .and_then(|ch| ch.before.as_deref())
            .unwrap_or_default();
        let decode = |e: std::str::Utf8Error| e.to_string();
        work.extend(faults(
            path,
            std::str::from_utf8(old).map_err(decode)?,
            std::str::from_utf8(bytes).map_err(decode)?,
            widen,
        )?);
    }
    if work.is_empty() {
        return Err("no eligible changed operators, no mutation claim".into());
    }
    let baseline = trial(c, &files, None)?;
    if !baseline.failed.is_empty() {
        return Err("original tests failed, fix them before mutation testing".into());
    }
    let names = baseline.names()?;
    let total = work.len();
    work.truncate(limit);
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(plan.jobs.unwrap_or(1).min(work.len()))
        .build()
        .map_err(|e| e.to_string())?;
    let mut rows = Vec::new();
    let batch_size = if fail_fast {
        pool.current_num_threads()
    } else {
        work.len()
    };
    for batch in work.chunks(batch_size) {
        let results = pool.install(|| {
            batch
                .par_iter()
                .map(|f| evaluate_fault(c, &files, &names, f))
                .collect::<Vec<_>>()
        });
        let stop = results.iter().any(|v| v["status"] != "caught");
        rows.extend(results);
        if stop {
            break;
        }
    }
    let stale = snapshot::digest(config, &text, id, c).as_ref() != Ok(&key);
    let caught = rows.iter().filter(|r| r["status"] == "caught").count();
    let survived = rows.iter().filter(|r| r["status"] == "survived").count();
    let (code, status) = if stale || caught + survived != total {
        (2, "incomplete")
    } else if survived > 0 {
        (1, "fail")
    } else {
        (0, "pass")
    };
    Ok((
        code,
        json!({"version":1,"status":status,"check":id,"base":commit,"snapshot":key,"stale":stale,"eligible":total,"omitted":total-rows.len(),"caught":caught,"survived":survived,"tests":names.len(),"results":rows,"elapsed_ms":start.elapsed().as_millis()}),
    ))
}

fn evaluate_fault(c: &Check, files: &Files, names: &BTreeSet<&str>, f: &Fault) -> Value {
    let mut row =
        json!({"path":f.path,"line":f.line,"offset":f.offset,"original":f.from,"replacement":f.to});
    let result = trial(c, files, Some(f)).and_then(|v| {
        if &v.names()? != names {
            return Err("test inventory changed".into());
        }
        Ok(v)
    });
    match result {
        Err(e) => {
            row["status"] = json!("incomplete");
            row["reason"] = json!(e);
        }
        Ok(v) if v.failed.is_empty() => {
            row["status"] = json!("survived");
            let fix = if matches!(f.from, ">=" | ">" | "<=" | "<") {
                "Add a test where both sides are equal."
            } else {
                "Use inputs that distinguish the two operators and assert the exact result."
            };
            row["fix"] = json!(fix);
        }
        Ok(v) => {
            row["status"] = json!("caught");
            row["failed"] = json!(v.failed);
        }
    }
    row
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_changed_expressions_are_candidates() {
        let before = "const a=x=>x+1;\n";
        let after = format!("{before}const text='>='; const ok=x=>x<=5; // ===\n");
        let found = faults(Path::new("a.js"), before, &after, false).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].line, found[0].from, found[0].to), (2, "<=", "<"));
    }
    #[test]
    fn empty_duplicate_and_skipped_evidence_is_invalid() {
        for passed in [vec![], vec![" ".into()], vec!["a".into(), "a".into()]] {
            assert!(
                Evidence {
                    passed,
                    failed: vec![]
                }
                .names()
                .is_err()
            );
        }
        assert!(
            serde_json::from_str::<Evidence>(r#"{"passed":["a"],"failed":[],"skipped":["b"]}"#)
                .is_err()
        );
    }
}

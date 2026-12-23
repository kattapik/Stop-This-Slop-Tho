use super::{
    BTreeMap, Check, PathBuf, Plan, Result, execution, performance, proof,
    proof_files::{self, Files},
    suite,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

const REPORT_LIMIT: u64 = 8 << 20;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Replay {
    pub proof: String,
    command: Vec<String>,
    /// Relative to the working directory of the proof profile, like its other paths.
    fixture: PathBuf,
    pub performance: Option<performance::Budget>,
}

impl Replay {
    fn fixture(&self, check: &Check) -> Result<PathBuf> {
        let inner = proof_files::normalize(&self.fixture)?;
        proof_files::normalize(&check.cwd().join(inner))
    }

    fn validate(&self, plan: &Plan) -> Result<()> {
        let (_, check) = proof::select(plan, Some(&self.proof))?;
        if self.command.first().is_none_or(|c| c.trim().is_empty()) {
            return Err("provide a replay command".into());
        }
        let fixture = self.fixture(check)?;
        let within = |roots: &[PathBuf]| -> Result<bool> {
            Ok(proof::inside(&fixture, &proof::roots(roots)?))
        };
        if !within(&check.inputs)? || within(&check.proof_sources)? || within(&check.proof_tests)? {
            return Err(format!(
                "fixture {} must be a support input of proof {}",
                fixture.display(),
                self.proof
            ));
        }
        self.performance
            .as_ref()
            .map_or(Ok(()), performance::Budget::validate)
    }
}

pub(super) fn validate(plan: &Plan) -> Result<()> {
    for (id, replay) in &plan.replay {
        if id.trim().is_empty() {
            return Err("empty replay name".into());
        }
        replay
            .validate(plan)
            .map_err(|e| format!("replay.{id}: {e}"))?;
    }
    Ok(())
}

#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct Step {
    seq: u64,
    state: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Fixture {
    version: u64,
    initial: Value,
    events: Vec<Map<String, Value>>,
    expected: Vec<Step>,
}

impl Fixture {
    fn parse(bytes: &[u8]) -> Result<Self> {
        let fixture: Self = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
        if fixture.version != 1 {
            return Err(format!("unsupported fixture version {}", fixture.version));
        }
        let seqs = fixture
            .events
            .iter()
            .map(|e| e.get("seq").and_then(Value::as_u64))
            .collect::<Option<Vec<_>>>()
            .ok_or("every event needs an integer seq")?;
        if seqs.is_empty() || seqs.windows(2).any(|w| w[0] >= w[1]) {
            return Err("events need increasing seq values, at least one".into());
        }
        if !seqs.iter().eq(fixture.expected.iter().map(|s| &s.seq)) {
            return Err("expected must list every event seq once, in event order".into());
        }
        Ok(fixture)
    }

    /// The runner never receives the answers it is judged against.
    fn questions(&self) -> Vec<u8> {
        json!({"version":self.version,"initial":self.initial,"events":self.events})
            .to_string()
            .into_bytes()
    }
}

/// The first event whose state differs. Missing, extra or reordered events are
/// missing evidence, never a pass.
fn compare(expected: &[Step], observed: &[Step]) -> Result<Option<u64>> {
    for (i, step) in expected.iter().enumerate() {
        match observed.get(i) {
            None => {
                return Err(format!(
                    "event {} was not reported, received {} of {} events",
                    step.seq,
                    observed.len(),
                    expected.len()
                ));
            }
            Some(row) if row.seq != step.seq => {
                return Err(format!(
                    "expected event {} at position {}, received event {}",
                    step.seq,
                    i + 1,
                    row.seq
                ));
            }
            _ => (),
        }
    }
    if observed.len() > expected.len() {
        return Err(format!(
            "received {} events, expected {}",
            observed.len(),
            expected.len()
        ));
    }
    Ok(expected
        .iter()
        .zip(observed)
        .find(|(a, b)| a.state != b.state)
        .map(|(a, _)| a.seq))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Observation {
    observed: Vec<Step>,
    measurement: Option<performance::Measurement>,
}

struct Trial {
    result: Value,
    code: u8,
    correct: usize,
    measurement: Option<performance::Measurement>,
}

struct Runner<'a> {
    replay: &'a Replay,
    check: &'a Check,
    path: PathBuf,
    fixture: Fixture,
    questions: Vec<u8>,
}

impl Runner<'_> {
    fn observe(&self, files: &Files) -> Result<Observation> {
        proof_files::validate_paths(files)?;
        let dir = suite::materialize(files, Some((&self.path, &self.questions)))?;
        let mut cmd = execution::command(&self.replay.command, self.check);
        cmd.arg(&self.replay.fixture)
            .current_dir(dir.path().join(self.check.cwd()));
        let (status, bytes) = execution::capture_limited(cmd, self.check.timeout(), REPORT_LIMIT)
            .map_err(|e| e.to_string())?;
        if !status.success() {
            return Err(format!(
                "{} stopped before completing the events ({status})",
                self.replay.command[0]
            ));
        }
        if bytes.len() as u64 > REPORT_LIMIT {
            return Err("replay report exceeds 8 MiB".into());
        }
        serde_json::from_slice(&bytes).map_err(|e| format!("expected a replay report: {e}"))
    }

    fn trial(&self, files: &Files) -> Trial {
        let expected = &self.fixture.expected;
        let outcome = self.observe(files).and_then(|seen| {
            compare(expected, &seen.observed).map(|first| (first, seen.observed, seen.measurement))
        });
        let (first, observed, measurement) = match outcome {
            Ok(outcome) => outcome,
            Err(reason) => {
                return Trial {
                    result: json!({"status":"incomplete","reason":reason}),
                    code: 2,
                    correct: 0,
                    measurement: None,
                };
            }
        };
        let correct = expected
            .iter()
            .zip(&observed)
            .filter(|(a, b)| a == b)
            .count();
        let mut result = json!({"status":"pass","first_mismatch":first,"events":expected.len(),"correct":correct});
        if let Some(i) = expected.iter().position(|s| Some(s.seq) == first) {
            result["status"] = json!("fail");
            result["mismatch"] = json!({"event":self.fixture.events[i],"expected":expected[i].state,"actual":observed[i].state});
        }
        Trial {
            result,
            code: u8::from(first.is_some()),
            correct,
            measurement,
        }
    }
}

fn select<'a>(plan: &'a Plan, name: Option<&str>) -> Result<(&'a String, &'a Replay)> {
    let mut rows = plan
        .replay
        .iter()
        .filter(|(id, _)| name.is_none_or(|n| n == id.as_str()));
    let row = rows.next().ok_or(
        "no matching trusted replay. Add [replay.<name>] to stst.toml and commit it separately",
    )?;
    if rows.next().is_some() {
        return Err(format!(
            "multiple replays, specify a name such as {}",
            row.0
        ));
    }
    Ok(row)
}

fn verdict(out: &mut Value, rule: &str, reason: String, next: &str) {
    out["rule"] = json!(rule);
    out["reason"] = json!(reason);
    out["next"] = json!(next);
}

pub(super) fn run(args: &[String]) -> Result<(u8, Value)> {
    let mut name = None;
    let mut base = None;
    let mut staged = false;
    let mut measure = false;
    let mut iter = args[1..].iter().map(String::as_str);
    while let Some(arg) = iter.next() {
        match arg {
            "--json" => (),
            "--staged" if !staged => staged = true,
            "--measure" if !measure => measure = true,
            "--base" if base.is_none() => {
                base = Some(
                    iter.next()
                        .filter(|s| !s.starts_with("--"))
                        .ok_or("missing base commit")?,
                );
            }
            value if !value.starts_with('-') && name.is_none() => name = Some(value),
            _ => return Err(format!("unexpected argument {arg}")),
        }
    }
    let (diff, plan) = proof::trusted(base, staged)?;
    let (id, replay) = select(&plan, name)?;
    let budget = if measure {
        Some(
            replay
                .performance
                .as_ref()
                .ok_or(format!("add [replay.{id}.performance] before --measure"))?,
        )
    } else {
        None
    };
    let (mut out, prepared) = proof::prepare(
        "replay",
        diff,
        &plan,
        Some(&replay.proof),
        &replay.command,
        staged,
    )?;
    out["replay"] = json!(id);
    let pair = match prepared {
        Ok(pair) => pair,
        Err(code) => return Ok(proof::finish(out, code)),
    };
    let path = replay.fixture(pair.check)?;
    let bytes = pair
        .original
        .get(&path)
        .ok_or_else(|| format!("missing trusted fixture {}", path.display()))?;
    let fixture = Fixture::parse(bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    out["fixture"] = json!({
        "path": path.to_string_lossy().replace('\\', "/"),
        "id": blake3::hash(bytes).to_hex().to_string(),
        "events": fixture.events.len(),
    });
    let runner = Runner {
        replay,
        check: pair.check,
        path,
        questions: fixture.questions(),
        fixture,
    };
    let sides = [("base", &pair.original), ("candidate", &pair.candidate)];
    let code = match budget {
        Some(budget) => measured(&runner, sides, budget, &mut out)?,
        None => {
            let [base, candidate] = sides.map(|(_, files)| runner.trial(files));
            out["base_result"] = base.result;
            out["candidate_result"] = candidate.result;
            judge(&mut out, base.code, candidate.code)
        }
    };
    Ok(pair.finish(out, code))
}

/// The base shows whether the bug existed. Only the candidate can fail.
fn judge(out: &mut Value, base: u8, candidate: u8) -> u8 {
    for (side, code) in [("candidate", candidate), ("base", base)] {
        if code == 2 {
            let reason = out[format!("{side}_result")]["reason"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            verdict(
                out,
                "replay/incomplete",
                format!("{side}: {reason}"),
                "Check the runner output and its dependencies, then repeat the same replay.",
            );
            return 2;
        }
    }
    if candidate == 1 {
        let seq = &out["candidate_result"]["first_mismatch"];
        let reason = format!("Candidate state first differs from expected at event {seq}.");
        verdict(
            out,
            "replay/mismatch",
            reason,
            "Compare expected and actual state for that event, fix the implementation and replay the same fixture.",
        );
    }
    candidate
}

fn measured(
    runner: &Runner,
    sides: [(&'static str, &Files); 2],
    budget: &performance::Budget,
    out: &mut Value,
) -> Result<u8> {
    let events = runner.fixture.events.len();
    budget.enough(events)?;
    let mut runs = Vec::new();
    let mut worst: BTreeMap<&str, u8> = BTreeMap::new();
    for round in 0..budget.rounds() {
        // Swap which revision goes first so that drift does not favor one side.
        let mut order = sides;
        if round % 2 == 1 {
            order.reverse();
        }
        for (side, files) in order {
            let trial = runner.trial(files);
            let previous = worst.get(side).copied();
            if previous.is_none_or(|code| trial.code > code) {
                worst.insert(side, trial.code);
                out[format!("{side}_result")] = trial.result;
            }
            // Without a complete run there is nothing left to compare.
            if trial.code == 2 {
                let other = if side == "base" { "candidate" } else { "base" };
                if out.get(format!("{other}_result")).is_none() {
                    out[format!("{other}_result")] = json!({"status":"not_run"});
                }
                let code = |s| worst.get(s).copied().unwrap_or(0);
                return Ok(judge(out, code("base"), code("candidate")));
            }
            runs.push(performance::Run {
                side,
                round: round + 1,
                warmup: round < budget.warmup_runs,
                requests: events,
                correct: trial.correct,
                measurement: trial.measurement,
            });
        }
    }
    let report = budget.report(&runs);
    let code = judge(out, worst["base"], worst["candidate"]);
    match report {
        Err(reason) if code == 0 => {
            verdict(
                out,
                "performance/incomplete",
                reason,
                "Report one latency sample per event and the peak memory of every run.",
            );
            Ok(2)
        }
        Err(_) => Ok(code),
        Ok((report, findings)) => {
            out["performance"] = report;
            if code == 0
                && let Some(first) = findings.first()
            {
                verdict(
                    out,
                    first.rule,
                    first.reason(),
                    "Reduce the work or memory used per request, then measure the same fixture on the same machine.",
                );
                return Ok(1);
            }
            Ok(code)
        }
    }
}

pub(super) fn print(v: &Value) {
    let field = |k: &str| v[k].as_str().unwrap_or("");
    println!(
        "{}  replay {} {} {}",
        field("status").to_ascii_uppercase(),
        field("replay"),
        field("scope"),
        field("base")
    );
    if let Some(id) = v["fixture"]["id"].as_str() {
        println!(
            "  Fixture {} ({} events, {})",
            v["fixture"]["path"].as_str().unwrap_or_default(),
            v["fixture"]["events"],
            &id[..12]
        );
    }
    for side in ["base", "candidate"] {
        let row = &v[format!("{side}_result")];
        match row["status"].as_str() {
            Some("pass") => println!("  {side}: all {} events match", row["events"]),
            Some("fail") => println!(
                "  {side}: first mismatch at event {}\n    event    {}\n    expected {}\n    actual   {}",
                row["first_mismatch"],
                row["mismatch"]["event"],
                row["mismatch"]["expected"],
                row["mismatch"]["actual"]
            ),
            Some(status) => println!("  {side}: {status}"),
            None => (),
        }
    }
    for run in v["performance"]["runs"].as_array().into_iter().flatten() {
        println!(
            "  {} round {} {}  p99 {} ns, peak {} bytes, {}/{} correct",
            run["phase"].as_str().unwrap_or_default(),
            run["round"],
            run["side"].as_str().unwrap_or_default(),
            run["p99_ns"],
            run["peak_rss_bytes"],
            run["correct"],
            run["requests"]
        );
    }
    proof::explain(v);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn steps(rows: &[(u64, i64)]) -> Vec<Step> {
        rows.iter()
            .map(|(seq, cents)| Step {
                seq: *seq,
                state: json!({"cents":cents}),
            })
            .collect()
    }

    #[test]
    fn comparison_checks_completeness_before_values() {
        let expected = steps(&[(1, 100), (2, 100), (5, 250)]);
        assert_eq!(compare(&expected, &expected), Ok(None));
        let wrong = steps(&[(1, 100), (2, 200), (5, 350)]);
        assert_eq!(compare(&expected, &wrong), Ok(Some(2)));
        for bad in [
            &[(1, 100), (2, 100)][..],
            &[(1, 999), (5, 250)],
            &[(1, 100), (1, 100), (2, 100), (5, 250)],
            &[(2, 100), (1, 100), (5, 250)],
            &[(1, 100), (2, 100), (5, 250), (6, 1)],
        ] {
            assert!(compare(&expected, &steps(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn fixtures_need_one_expected_state_per_ordered_event() {
        let parse = |events: Value, expected: Value| {
            let v = json!({"version":1,"initial":{},"events":events,"expected":expected});
            Fixture::parse(v.to_string().as_bytes())
        };
        let row = |seq: u64| json!({"seq":seq,"state":0});
        let good = parse(json!([{"seq":1},{"seq":2}]), json!([row(1), row(2)])).unwrap();
        assert!(
            !String::from_utf8(good.questions())
                .unwrap()
                .contains("expected")
        );
        assert!(parse(json!([]), json!([])).is_err());
        assert!(parse(json!([{"seq":2},{"seq":1}]), json!([row(2), row(1)])).is_err());
        assert!(parse(json!([{"seq":1},{"seq":2}]), json!([row(1)])).is_err());
        assert!(parse(json!([{"id":1}]), json!([row(1)])).is_err());
    }
}

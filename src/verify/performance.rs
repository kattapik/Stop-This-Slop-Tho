use super::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const MIN_ROUNDS: usize = 3;
const MIN_REQUESTS: usize = 100;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Budget {
    pub warmup_runs: usize,
    measured_runs: usize,
    max_p99_ns: u64,
    max_peak_rss_bytes: u64,
}

/// What the project's own runner saw from inside its process.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Measurement {
    samples_ns: Vec<u64>,
    peak_rss_bytes: Option<u64>,
    runtime: String,
}

pub(super) struct Run {
    pub side: &'static str,
    pub round: usize,
    pub warmup: bool,
    pub requests: usize,
    pub correct: usize,
    pub measurement: Option<Measurement>,
}

#[derive(Debug, Serialize)]
pub(super) struct Finding {
    pub rule: &'static str,
    round: usize,
    actual: u64,
    limit: u64,
}

impl Finding {
    pub fn reason(&self) -> String {
        let (label, unit) = if self.rule == "performance/p99" {
            ("P99 latency", "ns")
        } else {
            ("Peak memory", "bytes")
        };
        format!(
            "{label} in round {} was {} {unit}, above the limit of {} {unit}.",
            self.round, self.actual, self.limit
        )
    }
}

/// Nearest-rank percentile, so the result is always a latency that occurred.
fn p99_ns(samples: &[u64]) -> Result<u64> {
    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    sorted
        .get((sorted.len() * 99).div_ceil(100).saturating_sub(1))
        .copied()
        .ok_or_else(|| "no latency samples".into())
}

/// (p99, peak memory, runtime) of a run whose every request was measured.
fn complete(run: &Run) -> Result<(u64, u64, &str)> {
    let label = format!("{} round {}", run.side, run.round);
    let seen = run
        .measurement
        .as_ref()
        .ok_or_else(|| format!("{label}: the runner reported no measurement"))?;
    if seen.samples_ns.len() != run.requests {
        return Err(format!(
            "{label}: {} latency samples for {} requests",
            seen.samples_ns.len(),
            run.requests
        ));
    }
    let memory = seen
        .peak_rss_bytes
        .filter(|bytes| *bytes > 0)
        .ok_or_else(|| format!("{label}: missing peak memory"))?;
    Ok((p99_ns(&seen.samples_ns)?, memory, &seen.runtime))
}

fn evaluate(budget: &Budget, runs: &[Run]) -> Result<Vec<Finding>> {
    let mut findings = Vec::new();
    let mut measured = 0;
    for run in runs {
        let (p99, memory, _) = complete(run)?;
        if run.warmup || run.side != "candidate" {
            continue;
        }
        measured += 1;
        for (rule, actual, limit) in [
            ("performance/p99", p99, budget.max_p99_ns),
            ("performance/memory", memory, budget.max_peak_rss_bytes),
        ] {
            if actual > limit {
                findings.push(Finding {
                    rule,
                    round: run.round,
                    actual,
                    limit,
                });
            }
        }
    }
    if measured != budget.measured_runs {
        return Err(format!(
            "{measured} of {} measured runs completed",
            budget.measured_runs
        ));
    }
    Ok(findings)
}

impl Budget {
    pub fn validate(&self) -> Result<()> {
        if self.measured_runs < MIN_ROUNDS || self.rounds() > 100 {
            return Err(format!(
                "performance needs {MIN_ROUNDS} or more measured_runs, 100 runs in total at most"
            ));
        }
        if self.max_p99_ns == 0 || self.max_peak_rss_bytes == 0 {
            return Err("performance limits must be positive".into());
        }
        Ok(())
    }

    pub fn rounds(&self) -> usize {
        self.warmup_runs.saturating_add(self.measured_runs)
    }

    pub fn enough(&self, requests: usize) -> Result<()> {
        if requests < MIN_REQUESTS {
            return Err(format!(
                "a measured fixture needs at least {MIN_REQUESTS} events, found {requests}"
            ));
        }
        Ok(())
    }

    pub fn report(&self, runs: &[Run]) -> Result<(Value, Vec<Finding>)> {
        let findings = evaluate(self, runs)?;
        let rows = runs
            .iter()
            .map(|run| {
                let (p99, memory, runtime) = complete(run)?;
                Ok(json!({
                    "side":run.side,"round":run.round,"phase":if run.warmup {"warmup"} else {"measured"},
                    "p99_ns":p99,"peak_rss_bytes":memory,"runtime":runtime,
                    "requests":run.requests,"correct":run.correct,"incorrect":run.requests-run.correct,
                }))
            })
            .collect::<Result<Vec<_>>>()?;
        let report = json!({
            "budget":self,"os":std::env::consts::OS,"arch":std::env::consts::ARCH,
            "runs":rows,"findings":findings,
        });
        Ok((report, findings))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(round: usize, warmup: bool, samples: Vec<u64>, memory: Option<u64>) -> Run {
        Run {
            side: "candidate",
            round,
            warmup,
            requests: 100,
            correct: 100,
            measurement: Some(Measurement {
                samples_ns: samples,
                peak_rss_bytes: memory,
                runtime: "test".into(),
            }),
        }
    }

    #[test]
    fn budget_boundary_and_missing_work() {
        let samples: Vec<u64> = (1..=100).rev().collect();
        assert_eq!(p99_ns(&samples).unwrap(), 99);
        assert_eq!(p99_ns(&[7]).unwrap(), 7);
        assert!(p99_ns(&[]).is_err());
        let budget = |p99, memory| Budget {
            warmup_runs: 1,
            measured_runs: 3,
            max_p99_ns: p99,
            max_peak_rss_bytes: memory,
        };
        let runs = || {
            let mut rows = vec![run(1, true, vec![9999; 100], Some(9999))];
            rows.extend((2..5).map(|i| run(i, false, (1..=100).collect(), Some(1000))));
            rows
        };
        assert!(evaluate(&budget(99, 1000), &runs()).unwrap().is_empty());
        let slow = evaluate(&budget(98, 1000), &runs()).unwrap();
        assert_eq!(slow.len(), 3);
        assert_eq!((slow[0].rule, slow[0].round), ("performance/p99", 2));
        let large = evaluate(&budget(99, 999), &runs()).unwrap();
        assert!(large.iter().all(|f| f.rule == "performance/memory") && large.len() == 3);

        let limits = budget(99, 1000);
        assert!(evaluate(&limits, &runs()[..3]).is_err());
        for broken in [
            run(3, false, (1..100).collect(), Some(1000)),
            run(3, false, (1..=100).collect(), None),
        ] {
            let mut rows = runs();
            rows[2] = broken;
            assert!(evaluate(&limits, &rows).is_err());
        }
        let mut rows = runs();
        rows[2].measurement = None;
        assert!(evaluate(&limits, &rows).is_err());
    }
}

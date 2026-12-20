use super::*;
use crate::{git, integrity, lint, policy_files};

type Counts = BTreeMap<String, u64>;
use ratchet::Packages;

fn directive_rules(text: &str) -> Vec<String> {
    let mut words = text.trim_end_matches("*/").split_whitespace();
    let kind = words.next().unwrap_or_default();
    if kind.starts_with("eslint-disable") || kind.starts_with("oxlint-disable") {
        let names = words
            .take_while(|w| !w.starts_with("--"))
            .flat_map(|s| s.split(','))
            .filter(|s| !s.is_empty())
            .map(|s| format!("{kind}/{s}"))
            .collect::<Vec<_>>();
        if !names.is_empty() {
            return names;
        }
    }
    vec![kind.trim_end_matches(':').to_owned()]
}

fn count(path: &str, source: &str, policy: &crate::Policy) -> Result<Counts> {
    lint::analyze(path, source, |ctx| {
        let mut counts = Counts::new();
        for finding in lint::evaluate(ctx, ctx.path, policy)? {
            *counts.entry(finding.rule).or_default() += 1;
        }
        for (text, positions) in integrity::suppressions(ctx) {
            for rule in directive_rules(&text) {
                *counts.entry(rule).or_default() += positions.len() as u64;
            }
        }
        Ok(counts)
    })
}

type SpannedPackages = BTreeMap<String, BTreeMap<String, toml::Spanned<u64>>>;

#[derive(Deserialize)]
struct Limits {
    #[serde(default)]
    suppressions: SpannedPackages,
    #[serde(default)]
    ratchet: SpannedPackages,
}

fn lower(text: &str, suppressions: Option<&Packages>, ratchet: Option<&Packages>) -> Result<()> {
    use std::io::Write;

    let limits: Limits = toml::from_str(text).map_err(|e| e.to_string())?;
    let mut edits = vec![];
    for (before, after) in [
        (limits.suppressions, suppressions),
        (limits.ratchet, ratchet),
    ] {
        let Some(after) = after else { continue };
        for (package, row) in before {
            for (rule, value) in row {
                let count = after[&package][&rule];
                if count < *value.get_ref() {
                    edits.push((value.span(), count));
                }
            }
        }
    }
    edits.sort_by_key(|(span, _)| std::cmp::Reverse(span.start));
    let mut updated = text.to_owned();
    for (span, count) in edits {
        updated.replace_range(span, &count.to_string());
    }
    let path = "stst.toml";
    let mut temporary = tempfile::NamedTempFile::new_in(".").map_err(|e| e.to_string())?;
    temporary
        .write_all(updated.as_bytes())
        .map_err(|e| e.to_string())?;
    temporary
        .as_file()
        .set_permissions(fs::metadata(path).map_err(|e| e.to_string())?.permissions())
        .map_err(|e| e.to_string())?;
    if fs::read_to_string(path).as_deref().ok() != Some(text) {
        return Err("plan changed, retry baseline".into());
    }
    temporary.persist(path).map_err(|e| e.to_string())?;
    Ok(())
}

pub(super) struct Suppressions {
    counts: Packages,
    next_baseline: Packages,
    pub findings: Vec<Value>,
    pub increased: bool,
}

impl Suppressions {
    pub fn json(&self, staged: bool, lowered: bool) -> Value {
        let status = if self.findings.is_empty() || lowered {
            "pass"
        } else {
            "fail"
        };
        let findings: &[Value] = if lowered { &[] } else { &self.findings };
        json!({
            "version": 1,
            "status": status,
            "plan": "stst.toml",
            "staged": staged,
            "lowered": lowered,
            "counts": self.counts,
            "next_baseline": self.next_baseline,
            "findings": findings
        })
    }
}

pub(super) fn suppressions(
    text: &str,
    doc: &toml::Table,
    read: &(impl Fn(&str) -> Result<String> + Sync),
    staged: bool,
) -> Result<Suppressions> {
    let packages: Packages = doc["suppressions"]
        .clone()
        .try_into()
        .map_err(|e: toml::de::Error| e.to_string())?;
    if packages.is_empty() {
        return Err("no suppression packages".into());
    }
    let (policy, _, _) = policy_files::load("stst.toml", |p| {
        if p == "stst.toml" {
            Ok(text.to_owned())
        } else {
            read(p)
        }
    })?;
    if policy.cycles() {
        return Err("baseline supports file-local rules only, run cycle checks separately".into());
    }
    let mut findings = vec![];
    let mut increased = false;
    let mut observed = Packages::new();
    let mut next = packages.clone();
    let index = if staged {
        git::all_sources(Path::new("."))?
    } else {
        vec![]
    };
    for (package, limits) in &packages {
        let root = Path::new(package);
        if !valid(root)
            || package.contains('\\')
            || packages
                .keys()
                .any(|other| other != package && (other == "." || root.starts_with(other)))
        {
            return Err(format!(
                "use non-overlapping relative package paths: {package}"
            ));
        }
        let rows = if staged {
            index
                .par_iter()
                .filter(|f| package == "." || Path::new(&f.path).starts_with(root))
                .map(|f| {
                    count(
                        &f.path,
                        std::str::from_utf8(&f.bytes)
                            .map_err(|_| format!("{}: expected UTF-8", f.path))?,
                        &policy,
                    )
                })
                .collect::<Result<Vec<_>>>()?
        } else {
            crate::source_paths(std::slice::from_ref(package))?
                .par_iter()
                .map(|p| count(p, &read(p)?, &policy))
                .collect::<Result<Vec<_>>>()?
        };
        if rows.is_empty() {
            return Err(format!("no staged sources for {package}"));
        }
        let mut totals = Counts::new();
        for row in rows {
            for (rule, n) in row {
                *totals.entry(rule).or_default() += n;
            }
        }
        for rule in limits
            .keys()
            .chain(totals.keys())
            .collect::<std::collections::BTreeSet<_>>()
        {
            let limit = limits.get(rule).copied().unwrap_or(0);
            let actual = totals.get(rule).copied().unwrap_or(0);
            if actual != limit {
                let (reason, fix) = if actual > limit {
                    increased = true;
                    (
                        "limit exceeded",
                        "Remove the extra violations or directives.",
                    )
                } else {
                    next.get_mut(package).unwrap().insert(rule.clone(), actual);
                    (
                        "baseline is stale",
                        "Lower this limit to the observed count.",
                    )
                };
                findings.push(json!({"rule":"policy/suppression-baseline","path":package,"target":rule,"count":actual,"baseline":limit,"reason":reason,"fix":fix}));
            }
        }
        observed.insert(package.clone(), totals);
    }
    Ok(Suppressions {
        counts: observed,
        next_baseline: next,
        findings,
        increased,
    })
}

pub(super) fn run(args: &[String]) -> Result<(u8, Value)> {
    let staged = args.iter().any(|s| s == "--staged");
    let write = args.iter().any(|s| s == "--lower");
    if (staged && write)
        || args
            .iter()
            .any(|s| s != "--json" && s != "--staged" && s != "--lower")
    {
        return Err("expected baseline [--staged | --lower] [--json]".into());
    }
    let read = |p: &str| {
        if staged {
            git::staged_policy(Path::new("."), p)
        } else {
            fs::read_to_string(p).map_err(|e| format!("{p}: {e}"))
        }
    };
    let text = read("stst.toml")?;
    let doc: toml::Table = toml::from_str(&text).map_err(|e| e.to_string())?;
    let limits = ratchet::parse(&doc)?;
    let suppression = doc
        .contains_key("suppressions")
        .then(|| suppressions(&text, &doc, &read, staged))
        .transpose()?;
    if limits.is_none() && suppression.is_none() {
        return Err(
            r#"declare [ratchet."package/path"] or [suppressions."package/path"] in stst.toml"#
                .into(),
        );
    }
    let native = if let Some(limits) = limits {
        if write && git::has_head()? && git::base_plan("HEAD").is_ok() {
            integrity::validate_plan("HEAD", &text)?;
        }
        let config = if staged {
            git::staged_config()?.0
        } else {
            policy_files::default_path()?
        };
        let mut report = project::load_report(
            staged,
            config,
            |path| {
                if path == "stst.toml" {
                    Ok(text.clone())
                } else {
                    read(path)
                }
            },
            true,
        )?;
        let evaluated = ratchet::evaluate(&mut report, &limits);
        Some((report, evaluated))
    } else {
        None
    };
    let mut code = native
        .as_ref()
        .map_or(0, |(report, _)| project::report_code(report));
    let wants_lower = native
        .as_ref()
        .is_some_and(|(_, evaluation)| evaluation.can_lower)
        || suppression.as_ref().is_some_and(|s| !s.findings.is_empty());
    let lowered =
        write && wants_lower && code == 0 && !suppression.as_ref().is_some_and(|s| s.increased);
    if lowered {
        lower(
            &text,
            suppression.as_ref().map(|s| &s.next_baseline),
            native.as_ref().map(|(_, e)| &e.next_baseline),
        )?;
    }
    let mut value = if let Some(suppression) = suppression {
        code = code.max(u8::from(!lowered && !suppression.findings.is_empty()));
        suppression.json(staged, lowered)
    } else {
        json!({"version":1,"plan":"stst.toml","staged":staged,"lowered":lowered,"findings":[]})
    };
    if let Some((report, evaluation)) = native {
        value["errors"] = json!(report.errors);
        value["findings"]
            .as_array_mut()
            .unwrap()
            .extend(report.findings.into_iter().map(|finding| json!(finding)));
        let mut summary = evaluation.summary();
        if lowered {
            summary["can_lower"] = json!(false);
        }
        value["ratchet"] = summary;
        if value.get("counts").is_none() {
            value["counts"] = json!(evaluation.counts);
            value["next_baseline"] = json!(evaluation.next_baseline);
        }
    }
    value["status"] = json!(["pass", "fail", "incomplete"][code as usize]);
    Ok((code, value))
}

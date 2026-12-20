use super::*;
use crate::{git, integrity, lint, policy_files};

type Counts = BTreeMap<String, u64>;
type Packages = BTreeMap<String, Counts>;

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

#[derive(Deserialize)]
struct Limits {
    suppressions: BTreeMap<String, BTreeMap<String, toml::Spanned<u64>>>,
}

fn lower(text: &str, next: &Packages) -> Result<()> {
    let limits: Limits = toml::from_str(text).map_err(|e| e.to_string())?;
    let mut edits = vec![];
    for (package, row) in limits.suppressions {
        for (rule, value) in row {
            let count = next[&package][&rule];
            if count < *value.get_ref() {
                edits.push((value.span(), count));
            }
        }
    }
    edits.sort_by_key(|(span, _)| std::cmp::Reverse(span.start));
    let mut updated = text.to_owned();
    for (span, count) in edits {
        updated.replace_range(span, &count.to_string());
    }
    let path = "stst.toml";
    if fs::read_to_string(path).as_deref().ok() != Some(text) {
        return Err("plan changed, retry baseline".into());
    }
    fs::write(path, updated).map_err(|e| e.to_string())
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
    let mut plan: toml::Table = toml::from_str(&text).map_err(|e| e.to_string())?;
    let packages: Packages = plan
        .remove("suppressions")
        .ok_or("declare [suppressions.\"package/path\"] in stst.toml")?
        .try_into()
        .map_err(|e: toml::de::Error| e.to_string())?;
    if packages.is_empty() {
        return Err("no suppression packages".into());
    }
    let (policy, _, _) = policy_files::load("stst.toml", |p| {
        if p == "stst.toml" {
            Ok(text.clone())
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
    let lowered = write && !increased && !findings.is_empty();
    if lowered {
        lower(&text, &next)?;
        findings.clear();
    }
    let code = u8::from(!findings.is_empty());
    Ok((
        code,
        json!({
            "version": 1,
            "status": if code==0{"pass"}else{"fail"},
            "plan": "stst.toml",
            "staged": staged,
            "lowered": lowered,
            "counts": observed,
            "next_baseline": next,
            "findings": findings
        }),
    ))
}

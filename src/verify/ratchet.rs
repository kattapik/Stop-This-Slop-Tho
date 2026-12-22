use super::*;
use crate::Report;

pub(super) type Packages = BTreeMap<String, BTreeMap<String, u64>>;

pub(super) fn parse(doc: &toml::Table) -> Result<Option<Packages>> {
    let Some(value) = doc.get("ratchet") else {
        return Ok(None);
    };
    let limits: Packages = value
        .clone()
        .try_into()
        .map_err(|e: toml::de::Error| format!("ratchet: {e}"))?;
    if limits.is_empty() {
        return Err("declare at least one package in [ratchet]".into());
    }
    for (package, rules) in &limits {
        if package != "."
            && (!valid(Path::new(package))
                || package.contains(['\\', ':'])
                || package
                    .split('/')
                    .any(|part| matches!(part, "" | "." | "..")))
        {
            return Err(format!("ratchet: invalid package path {package:?}"));
        }
        if rules.keys().any(|rule| rule.trim().is_empty()) {
            return Err(format!("ratchet: empty rule ID for {package}"));
        }
    }
    Ok(Some(limits))
}

fn bucket<'a>(path: &str, packages: impl Iterator<Item = &'a String>) -> &'a str {
    let path = path.replace('\\', "/");
    let path = path.trim_start_matches("./");
    packages
        .filter(|package| package.as_str() != "." && Path::new(path).starts_with(package))
        .max_by_key(|package| package.len())
        .map_or(".", String::as_str)
}

fn count<'a>(report: &Report, packages: impl Iterator<Item = &'a String> + Clone) -> Packages {
    let mut counts: Packages = packages
        .clone()
        .map(|p| (p.clone(), BTreeMap::new()))
        .collect();
    for finding in &report.findings {
        if finding.severity.as_deref() == Some("warn") {
            continue;
        }
        let package = bucket(&finding.path, packages.clone());
        let row = counts.entry(package.into()).or_default();
        *row.entry(finding.rule.clone()).or_default() += 1;
    }
    counts
}

pub(super) fn snapshot(report: &Report, packages: &[String]) -> toml::Table {
    count(report, packages.iter())
        .into_iter()
        .map(|(package, rules)| {
            let rules: toml::Table = rules
                .into_iter()
                .map(|(rule, count)| (rule, toml::Value::Integer(count as i64)))
                .collect();
            (package, rules.into())
        })
        .collect()
}

pub(super) struct Evaluation {
    pub counts: Packages,
    pub next_baseline: Packages,
    pub can_lower: bool,
}

impl Evaluation {
    pub fn summary(&self) -> Value {
        json!({
            "counts": self.counts,
            "next_baseline": self.next_baseline,
            "can_lower": self.can_lower,
        })
    }
}

pub(super) fn evaluate(report: &mut Report, limits: &Packages) -> Evaluation {
    if report.checked == 0 && report.errors.is_empty() {
        report
            .errors
            .push("No supported sources found for the ratchet. Check source paths.".into());
    }
    let counts = count(report, limits.keys());
    let lookup = |rows: &Packages, package: &str, rule: &str| {
        rows.get(package)
            .and_then(|row| row.get(rule))
            .copied()
            .unwrap_or_default()
    };
    report.findings.retain_mut(|finding| {
        if finding.severity.as_deref() == Some("warn") {
            return true;
        }
        let package = bucket(&finding.path, limits.keys());
        let count = lookup(&counts, package, &finding.rule);
        let limit = lookup(limits, package, &finding.rule);
        if count <= limit {
            return false;
        }
        finding.reason = format!(
            "{package} has {count} findings for {} with a baseline of {limit}. {}",
            finding.rule, finding.reason
        );
        true
    });
    let mut next_baseline = limits.clone();
    if report.errors.is_empty() {
        for (package, row) in &mut next_baseline {
            for (rule, limit) in row {
                *limit = (*limit).min(lookup(&counts, package, rule));
            }
        }
    }
    let can_lower = report.errors.is_empty()
        && report
            .findings
            .iter()
            .all(|f| f.severity.as_deref() == Some("warn"))
        && &next_baseline != limits;
    Evaluation {
        counts,
        next_baseline,
        can_lower,
    }
}

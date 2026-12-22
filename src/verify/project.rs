use super::*;
use crate::{git, policy_files};

pub(super) fn load_report(
    staged: bool,
    config: Option<&str>,
    read: impl Fn(&str) -> Result<String>,
    full: bool,
) -> Result<crate::Report> {
    if staged {
        return if full {
            crate::check_staged_all(Path::new("."), config)
        } else {
            crate::check_staged(Path::new("."), config)
        };
    }
    let (policy, text, _) = config
        .map(|p| policy_files::load(p, read))
        .transpose()?
        .unwrap_or_default();
    crate::index::project(&policy, &text)
}

pub(super) fn native(staged: bool) -> Result<(u8, Value, bool)> {
    let (config, has_plan) = if staged {
        git::staged_config()?
    } else {
        (
            policy_files::default_path()?,
            Path::new("stst.toml")
                .try_exists()
                .map_err(|e| e.to_string())?,
        )
    };
    let read = |p: &str| {
        if staged {
            git::staged_policy(Path::new("."), p)
        } else {
            fs::read_to_string(p).map_err(|e| format!("{p}: {e}"))
        }
    };
    let text = if has_plan {
        read("stst.toml")?
    } else {
        String::new()
    };
    let doc: toml::Table = toml::from_str(&text).map_err(|e| e.to_string())?;
    let checks = doc.contains_key("checks");
    if !checks
        && ["jobs", "ci", "defaults", "contract_checks"]
            .iter()
            .any(|k| doc.contains_key(*k))
    {
        return Err("missing [checks] in stst.toml".into());
    }
    let limits = ratchet::parse(&doc)?;
    let mut report = load_report(
        staged,
        config,
        |path| {
            if path == "stst.toml" {
                Ok(text.clone())
            } else {
                read(path)
            }
        },
        limits.is_some(),
    )?;
    let evaluated = limits
        .as_ref()
        .map(|limits| ratchet::evaluate(&mut report, limits));
    let mut code = report_code(&report);
    let mut v = json!({"version":1,"scope":if staged{"staged"}else{"full"},"policy":config,"checked":report.checked,"languages":report.languages,"errors":report.errors,"findings":report.findings,"checks":{}});
    if let Some(evaluated) = evaluated {
        v["ratchet"] = evaluated.summary();
    }
    if doc.contains_key("suppressions") {
        let baseline = baseline::suppressions(&text, &doc, &read, staged)?;
        code = code.max(u8::from(!baseline.findings.is_empty()));
        v["findings"]
            .as_array_mut()
            .unwrap()
            .extend_from_slice(&baseline.findings);
        v["baseline"] = baseline.json(staged, false);
    } else if limits.is_none() && report.checked == 0 && (staged || !checks) && code == 0 {
        code = 2;
        v["reason"] = json!(if staged {
            "No staged supported sources. Run stst verify for project checks."
        } else {
            "No supported sources or checks. Run stst init."
        });
    }
    v["status"] = json!(["pass", "fail", "incomplete"][code as usize]);
    Ok((code, v, checks))
}

pub(super) fn report_code(report: &crate::Report) -> u8 {
    if !report.errors.is_empty() {
        2
    } else {
        u8::from(
            report
                .findings
                .iter()
                .any(|f| f.severity.as_deref() != Some("warn")),
        )
    }
}

fn short(text: &str, limit: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= limit {
        return line;
    }
    format!("{}...", line.chars().take(limit - 3).collect::<String>())
}

pub(super) fn brief(v: &Value) {
    let mut issues = Vec::new();
    let mut warnings = Vec::new();
    let mut passed = Vec::new();
    let findings = v["findings"].as_array().map_or(&[][..], Vec::as_slice);
    for f in findings {
        let warn = f["severity"] == "warn";
        let label = if warn { "WARN" } else { "ERROR" };
        let path = f["path"].as_str().unwrap_or("project");
        let line = f["line"]
            .as_u64()
            .map(|l| format!(":{l}"))
            .unwrap_or_default();
        let id = f["rule"].as_str().unwrap_or("policy");
        let reason = short(f["reason"].as_str().unwrap_or_default(), 120);
        let fix = short(f["fix"].as_str().unwrap_or_default(), 180);
        let sep = if findings.len() > 2 { "  " } else { "\n  " };
        let row = format!("{label} {path}{line} [{id}]  {reason}{sep}Fix: {fix}");
        if warn {
            warnings.push(row)
        } else {
            issues.push(row)
        }
    }
    for (id, row) in v["checks"].as_object().into_iter().flatten() {
        let status = row["status"].as_str().unwrap_or("incomplete");
        match status {
            "pass" => {
                passed.push(id.as_str());
                continue;
            }
            "off" | "out_of_scope" => continue,
            _ => {}
        }
        let reason = row["reason"]
            .as_str()
            .unwrap_or("Inspect the configured command.");
        let detail = row["detail"].as_str().unwrap_or(reason);
        let mut message = format!("{} {id}  {}", status.to_uppercase(), short(detail, 180));
        if let Some(program) = row["program"].as_str() {
            message.push_str(&format!(
                "\n  Check the {program} output for {id} and rerun stst verify."
            ));
        }
        if status == "warning" {
            warnings.push(message)
        } else {
            issues.push(message)
        }
    }
    for reason in v["reason"].as_str().into_iter().chain(
        v["errors"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str),
    ) {
        issues.insert(0, format!("INCOMPLETE  {}", short(reason, 220)));
    }
    let total = issues.len() + warnings.len();
    for line in issues.iter().chain(&warnings).take(5) {
        println!("{line}");
    }
    let scope = match v["scope"].as_str() {
        Some("staged") => "staged changes",
        Some("focused") => "affected checks",
        _ if v["phase"] == "integrity" => "integrity",
        _ => "full project",
    };
    let status = v["status"].as_str().unwrap_or("incomplete").to_uppercase();
    let mut parts = vec![format!("{status}  {scope}")];
    if let Some(n) = v["checked"].as_u64().filter(|n| *n > 0) {
        let label = if v["languages"]
            .as_object()
            .is_some_and(|map| map.keys().any(|key| key != "js_ts"))
        {
            "source"
        } else {
            "JS/TS"
        };
        parts.push(format!("{n} {label} file{}", if n == 1 { "" } else { "s" }));
    }
    if !passed.is_empty() {
        let names = passed
            .iter()
            .take(4)
            .copied()
            .collect::<Vec<_>>()
            .join(", ");
        let extra = if passed.len() > 4 {
            format!(" +{}", passed.len() - 4)
        } else {
            String::new()
        };
        parts.push(format!("Passed: {names}{extra}"));
    }
    if v.get("baseline").is_some() || v.get("ratchet").is_some() {
        parts.push("baseline checked".into());
    }
    if v["ratchet"]["can_lower"] == true {
        parts.push("Lower limits with stst baseline --lower".into());
    }
    if !issues.is_empty() {
        let kind = if status == "INCOMPLETE" {
            "issue"
        } else {
            "error"
        };
        parts.push(format!(
            "{} {kind}{}",
            issues.len(),
            if issues.len() == 1 { "" } else { "s" }
        ));
    }
    if total > 5 {
        parts.push(format!("+{} more (--json)", total - 5));
    }
    if !warnings.is_empty() {
        parts.push(format!(
            "{} warning{}",
            warnings.len(),
            if warnings.len() == 1 { "" } else { "s" }
        ));
    }
    println!("{}", parts.join(" | "));
}

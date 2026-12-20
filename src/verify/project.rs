use super::*;
use crate::{git, policy_files};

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
    let doc: toml::Table = if has_plan {
        toml::from_str(&read("stst.toml")?).map_err(|e| e.to_string())?
    } else {
        Default::default()
    };
    let checks = doc.contains_key("checks");
    if !checks
        && ["jobs", "ci", "defaults", "contract_checks"]
            .iter()
            .any(|k| doc.contains_key(*k))
    {
        return Err("missing [checks] in stst.toml".into());
    }
    let report = if staged {
        crate::check_staged(Path::new("."), config)?
    } else {
        let (policy, text, _) = config
            .map(|p| policy_files::load(p, read))
            .transpose()?
            .unwrap_or_default();
        crate::index::project(&policy, &text, false, "")?.0
    };
    let mut code = if !report.errors.is_empty() {
        2
    } else {
        u8::from(
            report
                .findings
                .iter()
                .any(|f| f.severity.as_deref() != Some("warn")),
        )
    };
    let mut v = json!({"version":1,"scope":if staged{"staged"}else{"full"},"policy":config,"checked":report.checked,"errors":report.errors,"findings":report.findings,"checks":{}});
    if doc.contains_key("suppressions") {
        let (status, row) = baseline::run(&if staged {
            vec!["--staged".into()]
        } else {
            vec![]
        })?;
        code = code.max(status);
        v["findings"]
            .as_array_mut()
            .unwrap()
            .extend_from_slice(row["findings"].as_array().unwrap());
        v["baseline"] = row;
    } else if report.checked == 0 && (staged || !checks) && code == 0 {
        code = 2;
        v["reason"] = json!(if staged {
            "No staged JS/TS sources. Run stst verify for project checks."
        } else {
            "No JS/TS sources or checks. Run stst init."
        });
    }
    v["status"] = json!(["pass", "fail", "incomplete"][code as usize]);
    Ok((code, v, checks))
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
        parts.push(format!("{n} JS/TS file{}", if n == 1 { "" } else { "s" }));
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
    if v.get("baseline").is_some() {
        parts.push("baseline checked".into());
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

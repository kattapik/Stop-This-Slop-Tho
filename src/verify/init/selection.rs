use super::*;
use std::io::{self, IsTerminal};

const SECTIONS: [&str; 5] = ["checks", "architecture", "utility", "convention", "ratchet"];

pub(super) fn prepare(
    job: Option<&str>,
    base: Option<&str>,
    interactive: bool,
    explicit: Option<ExplicitCheck>,
) -> Result<Value> {
    let packages = if explicit.is_some() && base == Some("checks") {
        Vec::new()
    } else {
        package_dirs()?
    };
    let mut parts = BTreeMap::new();
    let mut labels = BTreeMap::new();
    let mut discovery = runners::Discovery::default();
    if base.is_none_or(|s| s == "all" || s.split(',').any(|v| v.trim() == "checks"))
        || job.is_some()
    {
        if explicit.is_none() {
            discovery = runners::discover(&packages)?;
        }
        let mut checks = generate(job, &packages, explicit, &discovery)?;
        if !discovery.profiles.is_empty() {
            checks.push('\n');
            checks.push_str(&discovery.section()?);
        }
        if !checks.is_empty() {
            let doc: toml::Table = toml::from_str(&checks).map_err(|e| e.to_string())?;
            let mut names = doc
                .get("checks")
                .and_then(toml::Value::as_table)
                .into_iter()
                .flat_map(|checks| checks.keys())
                .cloned()
                .collect::<Vec<_>>();
            names.extend(discovery.profiles.keys().map(|id| format!("proof {id}")));
            labels.insert("checks", names.join(", "));
            parts.insert("checks", checks);
        }
    }
    let inherited = Path::new("policy.toml")
        .try_exists()
        .map_err(|e| e.to_string())?;
    let prelude = if inherited {
        "extends = 'policy.toml'\n"
    } else {
        ""
    };
    let policy = load_policy(prelude)?;
    let mut counts = toml::Table::new();
    let mut languages = BTreeMap::new();
    if base != Some("checks") {
        let scan = crate::index::discovery::discover(&policy, &packages)?;
        let report = scan.report;
        if !report.errors.is_empty() {
            return Err(format!(
                "Cannot infer a complete policy: {}. Use --base checks for commands only.",
                report.errors[0]
            ));
        }
        languages = report.languages.clone();
        if report.checked > 0 {
            let js = languages.contains_key("js_ts");
            let detected = languages.keys().cloned().collect::<Vec<_>>().join(", ");
            labels.insert(
                "convention",
                if inherited {
                    "inherit policy.toml".to_string()
                } else if js {
                    format!("{detected} syntax, JS/TS type safety and debugging")
                } else {
                    format!("{detected} syntax")
                },
            );
            let convention = if inherited {
                String::new()
            } else if !js {
                format!("# Native syntax checks: {detected}\n")
            } else {
                r#"[policy.quality]
title = "Type safety and debugging"
[policy.quality.rules]
no-explicit-any = "error"
no-debugger = "error"
no-non-null-assertion = "error"
"#
                .to_owned()
            };
            parts.insert("convention", convention);
            let mut roots = packages.clone();
            roots.push(".".into());
            counts = ratchet::snapshot(&report, &roots);
            let debt = report
                .findings
                .iter()
                .filter(|f| f.severity.is_none())
                .count();
            labels.insert(
                "ratchet",
                format!("{debt} existing errors by package and rule (opt-in)"),
            );
            parts.insert(
                "ratchet",
                toml::to_string(&json!({"ratchet":counts})).map_err(|e| e.to_string())?,
            );
        }
        if !scan.architecture.is_empty() {
            let scopes = scan
                .architecture
                .iter()
                .filter_map(|a| a["scope"].as_str())
                .collect::<Vec<_>>();
            labels.insert(
                "architecture",
                format!("{} (warn on new layer dependencies)", scopes.join(", ")),
            );
            parts.insert(
                "architecture",
                toml::to_string(&json!({"architecture":scan.architecture}))
                    .map_err(|e| e.to_string())?,
            );
        }
        if !scan.utilities.is_empty() {
            labels.insert(
                "utility",
                scan.utilities
                    .keys()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", "),
            );
            parts.insert(
                "utility",
                toml::to_string(&json!({"utilities":scan.utilities})).map_err(|e| e.to_string())?,
            );
        }
    }
    if parts.is_empty() {
        return Err(
            "No checks or supported sources detected. Use stst init --check NAME --input PATH -- PROGRAM [ARG ...].".into(),
        );
    }
    let defaults = SECTIONS
        .iter()
        .copied()
        .filter(|key| !matches!(*key, "ratchet" | "utility") && parts.contains_key(key))
        .collect::<Vec<_>>()
        .join(",");
    let mut choice = base.unwrap_or(&defaults).to_owned();
    if interactive && io::stdin().is_terminal() && io::stderr().is_terminal() {
        eprintln!("Detected project settings");
        for key in SECTIONS {
            if let Some(label) = labels.get(key) {
                eprintln!("  {key:<14} {label}");
            }
        }
        for (pkg, row) in &counts {
            if let Some(values) = row.as_table() {
                for (id, count) in values {
                    eprintln!("    {pkg}  {id}  {count}");
                }
            }
        }
        eprint!(
            "Choose sections separated by commas, all (includes ratchet), or q to cancel [{defaults}]: "
        );
        let mut answer = String::new();
        if io::stdin()
            .read_line(&mut answer)
            .map_err(|e| e.to_string())?
            == 0
            || answer.trim() == "q"
        {
            return Ok(json!({"version":1,"status":"cancelled","next":"No files written."}));
        }
        if !answer.trim().is_empty() {
            choice = answer.trim().to_owned();
        }
    }
    let selected = if choice == "all" {
        SECTIONS
            .iter()
            .copied()
            .filter(|key| parts.contains_key(key))
            .collect::<Vec<_>>()
    } else {
        choice.split(',').map(str::trim).collect::<Vec<_>>()
    };
    if job.is_some() && !selected.contains(&"checks") {
        return Err("--job requires checks in --base".into());
    }
    for key in &selected {
        if !parts.contains_key(key) {
            return Err(format!(
                "Unknown or unavailable section '{key}'. Available: {}",
                labels.keys().copied().collect::<Vec<_>>().join(", ")
            ));
        }
    }
    let mut config = prelude.to_owned();
    for key in SECTIONS {
        if selected.contains(&key) {
            let section = &parts[key];
            if !section.is_empty() {
                if !config.is_empty() {
                    config.push('\n');
                }
                config.push_str(section);
            }
        }
    }
    load_policy(&config)?;
    if selected.contains(&"checks") {
        validate(&parse_plan(&config)?)?;
    } else {
        discovery.reports.clear();
    }
    Ok(
        json!({"version":1,"path":"stst.toml","config":config,"runners":discovery.reports,"detected":labels,"selected":selected,"packages":packages,"languages":languages,"counts":counts}),
    )
}

fn load_policy(text: &str) -> Result<crate::Policy> {
    crate::policy_files::load("stst.toml", |p| {
        if p == "stst.toml" {
            Ok(text.to_owned())
        } else {
            fs::read_to_string(p).map_err(|e| format!("{p}: {e}"))
        }
    })
    .map(|v| v.0)
}

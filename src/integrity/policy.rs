use crate::Diagnostic;

fn name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}
pub(super) fn protected(path: &str) -> bool {
    let n = name(path);
    (path.starts_with(".stst/") && path.ends_with(".toml"))
        || matches!(
            n,
            "stst.toml"
                | "policy.toml"
                | "package.json"
                | ".eslintrc"
                | ".eslintignore"
                | "angular.json"
                | "eslint-suppressions.json"
                | "oxlint.json"
                | ".oxlintrc.json"
        )
        || [
            "jest.config.",
            "vitest.config.",
            "playwright.config.",
            "eslint.config.",
            ".eslintrc.",
            "tsconfig.",
        ]
        .iter()
        .any(|prefix| n.starts_with(prefix))
}

fn protected_change(target: &str, expected: &str, observed: Option<&str>) -> Diagnostic {
    Diagnostic::new(
        "policy/protected-change",
        0,
        &format!("Protected setting {target} changed."),
        &format!(
            "Restore {target} to {expected}. Preserve unrelated edits and rerun verification."
        ),
    )
    .with_repair("restore-policy", target, expected, observed)
}

pub(super) fn plan_changes(old: &str, new: &str) -> Result<Vec<Diagnostic>, String> {
    let mut changes = Vec::new();
    let mut old: toml::Table = toml::from_str(old).map_err(|e| e.to_string())?;
    let new: toml::Table = toml::from_str(new).map_err(|e| e.to_string())?;
    // Only lower existing limits. Adding, removing or moving a bucket needs review.
    for key in ["suppressions", "ratchet"] {
        let (Some(before), Some(after)) = (
            old.get_mut(key).and_then(toml::Value::as_table_mut),
            new.get(key).and_then(toml::Value::as_table),
        ) else {
            continue;
        };
        for (package, row) in before.iter_mut() {
            if let Some(limits) = row.as_table_mut() {
                for (rule, limit) in limits.iter_mut() {
                    if let (Some(a), Some(b)) = (
                        limit.as_integer(),
                        after
                            .get(package)
                            .and_then(|v| v.get(rule))
                            .and_then(toml::Value::as_integer),
                    ) && (0..a).contains(&b)
                    {
                        *limit = b.into();
                    }
                }
            }
        }
    }
    let Some(checks) = old.get("checks").and_then(|v| v.as_table()) else {
        if old != new {
            changes.push(protected_change("stst.toml", "the trusted plan", None))
        }
        return Ok(changes);
    };
    if old.get("contract_checks") != new.get("contract_checks") {
        changes.push(protected_change(
            "contract_checks",
            "the trusted list of consumer checks",
            None,
        ));
    }
    for key in old
        .keys()
        .chain(new.keys())
        .collect::<std::collections::BTreeSet<_>>()
    {
        if !matches!(key.as_str(), "checks" | "jobs" | "contract_checks")
            && old.get(key) != new.get(key)
        {
            changes.push(protected_change(key, "the trusted policy", None));
        }
    }
    let next_checks = new.get("checks").and_then(|v| v.as_table());
    if let Some(rows) = next_checks {
        for id in rows.keys().filter(|id| !checks.contains_key(*id)) {
            changes.push(protected_change(
                &format!("checks.{id}"),
                "absent in the base",
                Some("added"),
            ))
        }
    }
    for (id, prior) in checks {
        let target = format!("checks.{id}");
        let Some(next) = next_checks.and_then(|v| v.get(id)) else {
            changes.push(protected_change(&target, "the original check", None));
            continue;
        };
        if prior == next {
            continue;
        }
        let mut expected = prior.clone();
        if prior.get("severity").and_then(|v| v.as_str()) == Some("warn")
            && next.get("severity").and_then(|v| v.as_str()) == Some("error")
        {
            expected["severity"] = "error".into()
        }
        if let (Some(a), Some(b)) = (
            prior.get("baseline").and_then(|v| v.as_integer()),
            next.get("baseline").and_then(|v| v.as_integer()),
        ) && (0..a).contains(&b)
        {
            expected["baseline"] = b.into()
        }
        if &expected != next {
            let mut rest = expected.clone();
            for field in ["severity", "baseline"] {
                if expected.get(field) != next.get(field) {
                    let display = |v: &toml::Value| {
                        v.as_str()
                            .map(str::to_owned)
                            .unwrap_or_else(|| v.to_string())
                    };
                    let value = expected
                        .get(field)
                        .map(display)
                        .unwrap_or_else(|| "the default".into());
                    changes.push(protected_change(
                        &format!("{target}.{field}"),
                        &value,
                        next.get(field).map(display).as_deref(),
                    ));
                    if let Some(table) = rest.as_table_mut() {
                        if let Some(v) = next.get(field) {
                            table.insert(field.to_owned(), v.clone());
                        } else {
                            table.remove(field);
                        }
                    }
                }
            }
            if &rest != next {
                changes.push(protected_change(
                    &target,
                    "the original check definition",
                    Some("modified"),
                ))
            }
        }
    }
    Ok(changes)
}

fn package(text: &str) -> Result<serde_json::Value, String> {
    let v: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let scripts = v["scripts"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(k, _)| {
            ["test", "lint", "typecheck", "verify", "coverage", "e2e"]
                .iter()
                .any(|p| k.contains(p))
        })
        .collect::<std::collections::BTreeMap<_, _>>();
    Ok(serde_json::json!([
        scripts,
        v["jest"],
        v["eslintConfig"],
        v["nyc"],
        v["c8"]
    ]))
}

pub(super) fn check(
    path: &str,
    old: Option<&str>,
    new: Option<&str>,
    out: &mut Vec<Diagnostic>,
) -> Result<(), String> {
    let Some(old) = old else {
        if name(path) == "stst.toml" {
            out.push(Diagnostic::new(
                "policy/new-plan",
                0,
                "The verification plan has no trusted predecessor.",
                "Introduce the plan separately before running protected verification.",
            ))
        }
        return Ok(());
    };
    let changed = match new {
        None => true,
        Some(new) => match name(path) {
            "stst.toml" => {
                out.extend(plan_changes(old, new).map_err(|e| format!("{path}: {e}"))?);
                return Ok(());
            }
            "package.json" => {
                package(old).map_err(|e| format!("{path}: {e}"))?
                    != package(new).map_err(|e| format!("{path}: {e}"))?
            }
            _ => old.replace("\r\n", "\n") != new.replace("\r\n", "\n"),
        },
    };
    if changed {
        out.push(protected_change(
            path,
            "the original verification settings",
            new.map(|_| "modified"),
        ));
    }
    Ok(())
}

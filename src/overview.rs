use crate::{Policy, index::UtilityScope};
use serde_json::{Value, json};
use std::{fs, path::Path};

pub(crate) struct Search<'a> {
    pub query: &'a str,
    pub scope: UtilityScope,
    pub caller: Option<&'a str>,
}

pub(crate) fn show(
    policy: &Policy,
    policy_text: &str,
    path: Option<&str>,
    sections: &[&str],
    search: Search<'_>,
    json_output: bool,
) -> Result<(), String> {
    let Search {
        query,
        scope,
        caller,
    } = search;
    let selected = |name: &str| sections.is_empty() || sections.contains(&name);
    let mut v = policy.summary(path);
    for name in ["architecture", "convention"] {
        if !selected(name) {
            v.as_object_mut().unwrap().remove(name);
        }
    }
    if selected("utility") {
        let query = if query == "function" { "" } else { query };
        if let Some(map) = v["declared"].as_object_mut() {
            if scope == UtilityScope::Tests {
                map.clear();
            } else if caller.is_none() {
                let search = query.to_lowercase();
                map.retain(|k, val| {
                    k.to_lowercase().contains(&search)
                        || val.to_string().to_lowercase().contains(&search)
                });
            }
        }
        let items = crate::index::lookup(policy, policy_text, query, scope, caller)?;
        v.as_object_mut()
            .unwrap()
            .extend(items.as_object().unwrap().clone());
    } else {
        v.as_object_mut().unwrap().remove("declared");
    }
    if selected("checks") {
        let plan = path
            .map(Path::new)
            .filter(|p| p.file_name().is_some_and(|name| name == "stst.toml"))
            .unwrap_or(Path::new("stst.toml"));
        v["checks"] = if plan.try_exists().map_err(|e| e.to_string())? {
            let doc: toml::Table =
                toml::from_str(&fs::read_to_string(plan).map_err(|e| e.to_string())?)
                    .map_err(|e| e.to_string())?;
            if let Some(proof) = doc.get("proof") {
                v["proof"] = json!(proof);
            }
            if let Some(replay) = doc.get("replay") {
                v["replay"] = json!(replay);
            }
            json!(
                doc.get("checks")
                    .cloned()
                    .unwrap_or_else(|| toml::Value::Table(Default::default()))
            )
        } else {
            json!({})
        };
    }
    if json_output {
        println!("{v}");
        return Ok(());
    }
    if let Some(rows) = v["architecture"]["rules"].as_array() {
        println!("Architecture  |  {}", path.unwrap_or("built-in"));
        let layouts = v["architecture"]["layouts"].as_array().unwrap();
        if rows.is_empty() && layouts.is_empty() {
            println!("  No module boundaries configured.");
        }
        for layout in layouts {
            let level = layout["severity"].as_str().unwrap_or("error");
            let scope = if layout["production_only"] == true {
                " production only"
            } else {
                ""
            };
            println!("  Scope: {} [{level}]{scope}", text(&layout["scope"]));
            for (name, dirs) in layout["layers"].as_object().into_iter().flatten() {
                let allowed = list(&layout["dependencies"][name]);
                println!(
                    "    {name} ({})  may import: {}",
                    list(dirs),
                    if allowed.is_empty() {
                        "no other layers"
                    } else {
                        &allowed
                    }
                );
            }
        }
        for r in rows {
            if layouts.iter().any(|layout| {
                let scope = text(&layout["scope"]).replace('*', "@");
                text(&r["id"]).starts_with(&format!("architecture/{scope}/"))
                    && r["severity"] == layout["severity"].as_str().unwrap_or("error")
            }) {
                continue;
            }
            let scope = list(&r["include"]);
            println!(
                "  [{}] {}  {}",
                text(&r["severity"]),
                text(&r["id"]),
                if scope.is_empty() {
                    "all files"
                } else {
                    &scope
                }
            );
            println!("    {}", text(&r["fix"]));
        }
    }
    if let Some(rows) = v["convention"]["rules"].as_array() {
        println!("Conventions  |  {}", path.unwrap_or("built-in"));
        let mut grouped = std::collections::BTreeSet::new();
        for group in v["convention"]["groups"]
            .as_object()
            .into_iter()
            .flat_map(|g| g.values())
        {
            println!(
                "  {}  {}",
                text(&group["title"]),
                text(&group["description"])
            );
            for (id, level) in group["rules"].as_object().into_iter().flatten() {
                grouped.insert(id.as_str());
                rule(policy, id, text(level), "    ", "");
            }
        }
        for r in rows {
            let mut fields = text(r).rsplitn(3, "  ");
            if let (Some(level), Some(id), Some(origin)) =
                (fields.next(), fields.next(), fields.next())
                && !grouped.contains(id)
            {
                rule(
                    policy,
                    id,
                    level,
                    "  ",
                    if Some(origin) == path { "" } else { origin },
                );
            }
        }
        examples(&v["convention"]);
    }
    if let Some(rows) = v["utility"].as_array() {
        let declared = v["declared"].as_object().unwrap();
        if let Some(file) = caller {
            println!("Caller: {file}");
        }
        println!(
            "{}  |  {} declared, {} discovered in {} files",
            if scope == UtilityScope::Tests {
                "Test utilities"
            } else {
                "Utilities"
            },
            declared.len(),
            v["index"]["matches"],
            v["index"]["files"]
        );
        for (name, item) in declared {
            if item["status"] == "available"
                && rows.iter().any(|r| {
                    r["route"]["from"] == item["from"] && r["route"]["symbol"] == item["symbol"]
                })
            {
                continue;
            }
            match item["status"].as_str() {
                Some("restricted") => {
                    println!("  {name}  restricted by {}", text(&item["restricted_by"]))
                }
                Some("unresolved") => println!("  {name}  no verified import for this caller"),
                _ if item["from"].is_string() => println!(
                    "  {name}  {} from {}",
                    text(&item["symbol"]),
                    text(&item["from"])
                ),
                _ => println!("  {name}  {}", text(&item["import"])),
            }
            if let Some(description) = item["description"].as_str() {
                println!("    {description}");
            }
            if !text(&item["example"]).is_empty() {
                println!("    Example: {}", text(&item["example"]));
            }
        }
        if caller.is_some()
            && rows.is_empty()
            && !declared.values().any(|v| v["status"] == "available")
        {
            println!("  No matching function with a verified import for this caller.");
        } else if declared.is_empty() && rows.is_empty() {
            println!(
                "  No matching exported functions. Try a shorter name or check the module path."
            );
        }
        for r in rows {
            let label = if r["recommended"] == true {
                "[reuse] "
            } else if r["pure_candidate"] == true {
                "[likely pure] "
            } else {
                ""
            };
            if r["analysis"] == "definition" {
                println!(
                    "  {}  in {}  [definition only]",
                    text(&r["name"]),
                    text(&r["path"])
                );
                continue;
            }
            let params = text(&r["signature"]);
            let signature = if params.starts_with('(') {
                params.to_owned()
            } else {
                format!("({params})")
            };
            let name = r["route"]["symbol"].as_str().unwrap_or(text(&r["name"]));
            let test_consumers = r["test_consumers"].as_u64().unwrap_or(0);
            if let Some(module) = r["route"]["from"].as_str() {
                println!("  {label}{name}{signature}");
                println!("    Import: {name} from {module}");
                for (key, item) in declared {
                    if item["from"] == module && item["symbol"] == name {
                        println!("    Registry: {key}  {}", text(&item["description"]));
                    }
                }
            } else {
                println!("  {label}{name}{signature}  in {}", text(&r["path"]));
            }
            let (n, group) = match scope {
                UtilityScope::Production => (r["consumers"].as_u64().unwrap_or(0), ""),
                UtilityScope::Tests => (test_consumers, "test "),
            };
            if n > 0 {
                let example = r["example"]
                    .as_str()
                    .map(|file| format!("  |  Example: {file}"))
                    .unwrap_or_default();
                println!(
                    "    Imported by {n} {group}file{}{example}",
                    if n == 1 { "" } else { "s" }
                );
            } else if scope == UtilityScope::Production && test_consumers > 0 {
                println!("    No production imports found.");
            } else if scope == UtilityScope::Tests {
                println!("    No test imports found.");
            } else {
                println!("    No imports found in this project.");
            }
            if scope == UtilityScope::Production && test_consumers > 0 {
                println!(
                    "    Also imported by {test_consumers} test file{}.",
                    if test_consumers == 1 { "" } else { "s" }
                );
            }
        }
        if v["index"]["matches"].as_u64().unwrap_or(0) > rows.len() as u64 {
            println!(
                "  Showing the first {}. Filter with stst context --utility <name>{}.",
                rows.len(),
                if scope == UtilityScope::Tests {
                    " --tests"
                } else {
                    ""
                }
            );
        }
    }
    if let Some(profiles) = v["proof"].as_object() {
        println!("Behavior checks  |  stst preserve, stst prove, stst challenge");
        for (id, p) in profiles {
            println!(
                "  {id} [{}]  {}  |  sources: {}  tests: {}",
                text(&p["runner"]),
                p["cwd"].as_str().unwrap_or("."),
                list(&p["sources"]),
                list(&p["tests"])
            );
        }
    }
    if let Some(rows) = v["replay"].as_object() {
        println!("Recorded events  |  stst replay");
        for (id, row) in rows {
            let budget = if row.get("performance").is_some() {
                "  |  --measure available"
            } else {
                ""
            };
            println!(
                "  {id}  {}  |  proof: {}{budget}",
                text(&row["fixture"]),
                text(&row["proof"])
            );
        }
    }
    if let Some(rows) = v["checks"].as_object() {
        println!("Verification  |  stst verify");
        if rows.is_empty() {
            println!("  No external commands configured. Built-in JS/TS rules still apply.");
        }
        for (id, row) in rows {
            if let Some(suite) = row["suite"].as_str() {
                println!("  {id} [required]  bundled test suite {suite}");
                continue;
            }
            let command = row
                .get("command")
                .unwrap_or(row)
                .as_array()
                .into_iter()
                .flatten()
                .map(text)
                .collect::<Vec<_>>()
                .join(" ");
            let level = match row["severity"].as_str() {
                Some("warn") => "warn only",
                Some("off") => "disabled",
                Some("ratchet") => "baseline",
                _ => "required",
            };
            println!("  {id} [{level}]  {command}");
            if level == "required"
                && !list(&row["proof_sources"]).is_empty()
                && !list(&row["proof_tests"]).is_empty()
            {
                println!(
                    "    stst preserve {id} / stst prove {id}  |  sources: {}  tests: {}",
                    list(&row["proof_sources"]),
                    list(&row["proof_tests"])
                );
            }
        }
    }
    Ok(())
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn list(v: &Value) -> String {
    v.as_array()
        .map(|items| items.iter().map(text).collect::<Vec<_>>().join(", "))
        .unwrap_or_else(|| text(v).to_owned())
}
fn rule(policy: &Policy, id: &str, level: &str, indent: &str, source: &str) {
    let origin = if source.is_empty() {
        String::new()
    } else {
        format!(" ({source})")
    };
    println!("{indent}[{level}] {id}{origin}  {}", policy.guidance(id));
}
fn examples(v: &Value) {
    for r in v["references"].as_array().into_iter().flatten() {
        println!(
            "  Example: {}  {}",
            text(&r["example"]),
            text(&r["description"])
        );
    }
}
pub(crate) fn show_paths(policy: &Policy, v: &Value) {
    if let Some(files) = v["representative_files"].as_array() {
        println!(
            "{}  |  {} distinct rule sets",
            text(&v["scope"]),
            files.len()
        );
        for file in files {
            show_paths(policy, file);
        }
        return;
    }
    println!(
        "{}  |  {}",
        text(&v["path"]),
        v["config"].as_str().unwrap_or("built-in")
    );
    for r in v["rules"].as_array().into_iter().flatten() {
        let source = r["level_source"]
            .as_str()
            .or_else(|| r["override"]["origin"].as_str())
            .unwrap_or(text(&r["source"]));
        let id = text(&r["id"]);
        let origin = if source == text(&v["config"]) {
            String::new()
        } else {
            format!(" ({source})")
        };
        let fix = r["fix"].as_str().unwrap_or_else(|| policy.guidance(id));
        println!("  [{}] {id}{origin}  {fix}", text(&r["severity"]));
        if r["kind"] == "require-utility" {
            let keys = list(&r["properties"]);
            let when = if keys.is_empty() {
                String::new()
            } else {
                format!(" with {keys}")
            };
            println!("    Applies to {}{when}", text(&r["pattern"]));
        }
        if let Some(name) = r["utility"].as_str()
            && let Some(description) = v["utilities"][name]["description"].as_str()
        {
            println!("    {name}: {description}");
        }
    }
    examples(v);
}

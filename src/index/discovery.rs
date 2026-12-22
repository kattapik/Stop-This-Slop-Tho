use super::*;
use serde_json::{Value, json};

pub(crate) struct Discovery {
    pub report: Report,
    pub architecture: Vec<Value>,
    pub utilities: BTreeMap<String, Value>,
}

pub(crate) fn discover(policy: &Policy, packages: &[String]) -> Result<Discovery, String> {
    let paths = crate::git::project_sources()?;
    let (mut index, mut results, _) = build(paths, policy, "", None, true)?;
    finish(&mut index, policy);
    let current = policy.summary(None);
    let architecture = if current["architecture"]["layouts"]
        .as_array()
        .is_some_and(Vec::is_empty)
    {
        layouts(&index, packages)
    } else {
        Vec::new()
    };
    let overview = symbols::overview(&index, "", 0, UtilityScope::Production, usize::MAX, None);
    let mut utilities = BTreeMap::new();
    for row in overview["utility"].as_array().into_iter().flatten() {
        let name = row["name"].as_str().unwrap_or_default();
        let path = row["path"].as_str().unwrap_or_default();
        let count = row["consumers"].as_u64().unwrap_or(0);
        if count < 2
            || name == "default"
            || current["declared"].get(name).is_some()
            || utilities.contains_key(name)
        {
            continue;
        }
        utilities.insert(
            name.to_owned(),
            json!({
                "symbol":name, "import":format!("{name} from {path}"),"example":row["example"],
                "description":format!("Imported by {count} production files at setup.")
            }),
        );
        if utilities.len() == 12 {
            break;
        }
    }
    results.extend(index.into_values().map(|entry| Ok(entry.findings)));
    Ok(Discovery {
        report: crate::report(results),
        architecture,
        utilities,
    })
}

fn layouts(index: &Index, packages: &[String]) -> Vec<Value> {
    let mut scopes = BTreeMap::<String, BTreeMap<String, BTreeSet<String>>>::new();
    for (path, entry) in index {
        let file = normalized(path);
        if is_test_path(&file) {
            continue;
        }
        let root = packages
            .iter()
            .filter(|p| Path::new(&file).starts_with(p))
            .max_by_key(|p| p.len());
        let prefix = root.map_or(String::new(), |p| format!("{p}/"));
        let Some(relative) = file.strip_prefix(&prefix) else {
            continue;
        };
        let Some(base) = ["src/app/", "src/", "lib/", "app/"]
            .into_iter()
            .find(|base| relative.starts_with(base))
        else {
            continue;
        };
        let scope = format!("{prefix}{base}");
        let Some((layer, _)) = file[scope.len()..].split_once('/') else {
            continue;
        };
        if !scope.split('/').chain([layer]).all(|part| {
            part.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        }) {
            continue;
        }
        let deps = scopes
            .entry(scope.clone())
            .or_default()
            .entry(layer.into())
            .or_default();
        for edge in &entry.edges {
            if let Some((target, _)) = edge
                .target
                .strip_prefix(&scope)
                .and_then(|p| p.split_once('/'))
                && target != layer
            {
                deps.insert(target.to_owned());
            }
        }
    }
    let mut out = Vec::new();
    for (scope, mut dependencies) in scopes {
        if !(2..=24).contains(&dependencies.len()) {
            continue;
        }
        let layers: BTreeMap<_, _> = dependencies
            .keys()
            .map(|name| (name.clone(), format!("{name}/**")))
            .collect();
        for targets in dependencies.values_mut() {
            targets.retain(|t| layers.contains_key(t));
        }
        out.push(json!({"scope":scope.trim_end_matches('/'),"layers":layers,"dependencies":dependencies,"severity":"warn","production_only":true}));
    }
    out
}

use super::*;
use std::collections::BTreeSet;
type Paths = BTreeSet<PathBuf>;

#[derive(Default)]
struct Package {
    name: Option<String>,
    dependencies: BTreeSet<String>,
    references: Paths,
    inputs: Paths,
}

fn read(path: &Path) -> Result<Value> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    jsonc_parser::parse_to_serde_value(text.trim_start_matches('\u{feff}'), &Default::default())
        .map_err(|e| format!("{}: {e}", path.display()))
}

fn resolve(root: &Path, path: &str) -> Result<PathBuf> {
    let mut result = PathBuf::new();
    for part in root.join(path).components() {
        match part {
            std::path::Component::Normal(name) => result.push(name),
            std::path::Component::CurDir => (),
            std::path::Component::ParentDir if result.pop() => (),
            _ => return Err(format!("project reference outside workspace: {path}")),
        }
    }
    Ok(result)
}

fn workspace_roots() -> Result<Paths> {
    let mut roots = Paths::new();
    let manifest = Path::new("package.json");
    let mut patterns = vec![];
    if manifest.is_file() {
        let value = read(manifest)?;
        let ws = &value["workspaces"];
        if let Some(list) = ws.as_array().or_else(|| ws["packages"].as_array()) {
            patterns.extend(list.iter().filter_map(Value::as_str).map(str::to_owned));
        }
    }
    if Path::new("pnpm-workspace.yaml").is_file() {
        #[derive(Deserialize)]
        struct Workspace {
            #[serde(default)]
            packages: Vec<String>,
        }
        let ws: Workspace = serde_yaml_ng::from_str(
            &fs::read_to_string("pnpm-workspace.yaml").map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        patterns.extend(ws.packages);
    }
    for pattern in patterns {
        if pattern.starts_with('!') {
            continue;
        }
        if !valid(Path::new(&pattern)) {
            return Err(format!("invalid workspace path {pattern}"));
        }
        for item in glob::glob(&format!("{pattern}/package.json")).map_err(|e| e.to_string())? {
            let path = item.map_err(|e| e.to_string())?;
            let root = path.parent().unwrap();
            if !root.as_os_str().is_empty()
                && !root.components().any(|c| c.as_os_str() == "node_modules")
            {
                roots.insert(resolve(root, "")?);
            }
        }
    }
    Ok(roots)
}

fn owner(path: &Path) -> Option<&Path> {
    path.ancestors().find(|p| {
        !p.as_os_str().is_empty()
            && *p != Path::new(".")
            && (p.join("package.json").is_file() || p.join("tsconfig.json").is_file())
    })
}

fn discover(plan: &Plan) -> Result<BTreeMap<PathBuf, Package>> {
    let mut packages = BTreeMap::new();
    let mut pending = workspace_roots()?;
    for c in plan.checks.values().filter(|c| c.severity != Severity::Off) {
        for input in &c.inputs {
            if let Some(root) = owner(input) {
                let root = resolve(root, "")?;
                pending.insert(root.clone());
                packages
                    .entry(root)
                    .or_insert_with(Package::default)
                    .inputs
                    .insert(input.clone());
            }
        }
    }
    let mut seen = Paths::new();
    while let Some(root) = pending.pop_first() {
        if !seen.insert(root.clone()) {
            continue;
        }
        let node = packages.entry(root.clone()).or_default();
        if node.inputs.is_empty() {
            let src = root.join("src");
            if src.is_dir() {
                node.inputs.insert(src);
            } else {
                node.inputs.insert(root.clone());
            }
        }
        let manifest = root.join("package.json");
        if manifest.is_file() {
            let pkg = read(&manifest)?;
            node.inputs.insert(manifest);
            node.name = pkg["name"].as_str().map(str::to_owned);
            for field in [
                "dependencies",
                "devDependencies",
                "peerDependencies",
                "optionalDependencies",
            ] {
                if let Some(deps) = pkg[field].as_object() {
                    node.dependencies.extend(deps.keys().cloned());
                }
            }
        }
        let config = root.join("tsconfig.json");
        if config.is_file() {
            let ts = read(&config)?;
            node.inputs.insert(config);
            if let Some(refs) = ts["references"].as_array() {
                for item in refs {
                    let mut target = resolve(
                        &root,
                        item["path"]
                            .as_str()
                            .ok_or("missing tsconfig reference path")?,
                    )?;
                    if target.extension().is_some_and(|e| e == "json") {
                        node.inputs.insert(target.clone());
                        target.pop();
                    }
                    if target.as_os_str().is_empty() || !target.is_dir() {
                        return Err(format!(
                            "unresolved project reference from {}",
                            root.display()
                        ));
                    }
                    pending.insert(target.clone());
                    node.references.insert(target);
                }
            }
            if let Some(base) = ts["extends"].as_str().filter(|s| s.starts_with('.')) {
                let mut path = resolve(&root, base)?;
                if !path.is_file() {
                    path.set_extension("json");
                }
                node.inputs.insert(path);
            }
        }
    }
    Ok(packages)
}

pub(super) fn expand(plan: &mut Plan) -> Result<BTreeMap<PathBuf, Paths>> {
    let packages = discover(plan)?;
    let mut names = BTreeMap::new();
    for (root, node) in &packages {
        if let Some(name) = &node.name
            && names.insert(name, root).is_some()
        {
            return Err(format!("ambiguous workspace package {name}"));
        }
    }
    let mut edges = BTreeMap::new();
    for (root, node) in &packages {
        let mut targets = node.references.clone();
        for dep in &node.dependencies {
            if let Some(target) = names.get(dep) {
                targets.insert((*target).clone());
            }
        }
        edges.insert(root.clone(), targets);
    }
    for c in plan
        .checks
        .values_mut()
        .filter(|c| c.severity != Severity::Off)
    {
        let mut queue = c
            .inputs
            .iter()
            .filter_map(|p| owner(p))
            .map(|p| resolve(p, ""))
            .collect::<Result<Vec<_>>>()?;
        if queue.is_empty() {
            continue;
        }
        let mut seen = Paths::new();
        let mut inputs = Paths::new();
        while let Some(root) = queue.pop() {
            if !seen.insert(root.clone()) {
                continue;
            }
            let node = packages
                .get(&root)
                .ok_or("workspace changed during graph discovery")?;
            inputs.extend(node.inputs.iter().cloned());
            queue.extend(edges[&root].iter().cloned());
        }
        for name in [
            "package.json",
            "package-lock.json",
            "pnpm-lock.yaml",
            "pnpm-workspace.yaml",
            "yarn.lock",
            "bun.lock",
            "tsconfig.json",
            "tsconfig.base.json",
        ] {
            if Path::new(name).is_file() {
                inputs.insert(name.into());
            }
        }
        inputs.retain(|p| !owns(c, p));
        c.inputs.extend(inputs);
    }
    Ok(edges)
}

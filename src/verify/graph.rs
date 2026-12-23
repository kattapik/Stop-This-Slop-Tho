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

#[derive(Default)]
pub(super) struct Workspace<'a> {
    index: Option<BTreeMap<&'a Path, &'a [u8]>>,
    directories: Paths,
}

impl<'a> Workspace<'a> {
    pub(super) fn staged(files: &'a [crate::File], directories: Paths) -> Self {
        Self {
            directories,
            index: Some(
                files
                    .iter()
                    .map(|f| (Path::new(&f.path), f.bytes.as_slice()))
                    .collect(),
            ),
        }
    }
    pub(super) fn exists(&self, path: &Path) -> bool {
        self.index
            .as_ref()
            .map_or_else(|| path.is_file(), |files| files.contains_key(path))
    }
    fn directory(&self, path: &Path) -> bool {
        self.index
            .as_ref()
            .map_or_else(|| path.is_dir(), |_| self.directories.contains(path))
    }
    pub(super) fn text(&self, path: &Path) -> Result<String> {
        if let Some(files) = &self.index {
            let bytes = files
                .get(path)
                .ok_or_else(|| format!("missing staged {}", path.display()))?;
            return String::from_utf8(bytes.to_vec())
                .map_err(|e| format!("{}: {e}", path.display()));
        }
        fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
    }
    fn read(&self, path: &Path) -> Result<Value> {
        let text = self.text(path)?;
        jsonc_parser::parse_to_serde_value(text.trim_start_matches('\u{feff}'), &Default::default())
            .map_err(|e| format!("{}: {e}", path.display()))
    }
    fn owner<'p>(&self, path: &'p Path) -> Option<&'p Path> {
        path.ancestors().find(|p| {
            !p.as_os_str().is_empty()
                && *p != Path::new(".")
                && (self.exists(&p.join("package.json")) || self.exists(&p.join("tsconfig.json")))
        })
    }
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

pub(super) fn workspace_roots() -> Result<Paths> {
    roots(&Workspace::default())
}

fn roots(workspace: &Workspace) -> Result<Paths> {
    let mut roots = Paths::new();
    let manifest = Path::new("package.json");
    let mut patterns = vec![];
    if workspace.exists(manifest) {
        let value = workspace.read(manifest)?;
        let ws = &value["workspaces"];
        if let Some(list) = ws.as_array().or_else(|| ws["packages"].as_array()) {
            patterns.extend(list.iter().filter_map(Value::as_str).map(str::to_owned));
        }
    }
    let pnpm = Path::new("pnpm-workspace.yaml");
    if workspace.exists(pnpm) {
        #[derive(Deserialize)]
        struct Pnpm {
            #[serde(default)]
            packages: Vec<String>,
        }
        let ws: Pnpm =
            serde_yaml_ng::from_str(&workspace.text(pnpm)?).map_err(|e| e.to_string())?;
        patterns.extend(ws.packages);
    }
    for pattern in patterns {
        if pattern.starts_with('!') {
            continue;
        }
        if !valid(Path::new(&pattern)) {
            return Err(format!("invalid workspace path {pattern}"));
        }
        let pattern = format!("{pattern}/package.json");
        let mut add = |path: &Path| -> Result<()> {
            let root = path.parent().unwrap();
            if !root.as_os_str().is_empty()
                && !root.components().any(|c| c.as_os_str() == "node_modules")
            {
                roots.insert(resolve(root, "")?);
            }
            Ok(())
        };
        if let Some(index) = &workspace.index {
            let pattern =
                glob::Pattern::new(pattern.trim_start_matches("./")).map_err(|e| e.to_string())?;
            let options = glob::MatchOptions {
                require_literal_separator: true,
                ..glob::MatchOptions::new()
            };
            for path in index
                .keys()
                .filter(|p| pattern.matches_path_with(p, options))
            {
                add(path)?;
            }
        } else {
            for item in glob::glob(&pattern).map_err(|e| e.to_string())? {
                add(&item.map_err(|e| e.to_string())?)?;
            }
        }
    }
    Ok(roots)
}

fn discover(plan: Option<&Plan>, workspace: &Workspace) -> Result<BTreeMap<PathBuf, Package>> {
    let mut packages = BTreeMap::new();
    let mut pending = roots(workspace)?;
    for c in plan
        .into_iter()
        .flat_map(|p| p.checks.values())
        .filter(|c| c.severity != Severity::Off)
    {
        for input in &c.inputs {
            if let Some(root) = workspace.owner(input) {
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
            if workspace.directory(&src) {
                node.inputs.insert(src);
            } else {
                node.inputs.insert(root.clone());
            }
        }
        let manifest = root.join("package.json");
        if workspace.exists(&manifest) {
            let pkg = workspace.read(&manifest)?;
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
        if workspace.exists(&config) {
            let ts = workspace.read(&config)?;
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
                    if target.as_os_str().is_empty() || !workspace.directory(&target) {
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
                if !workspace.exists(&path) {
                    path.set_extension("json");
                }
                node.inputs.insert(path);
            }
        }
    }
    Ok(packages)
}

pub(super) struct Graph {
    pub edges: BTreeMap<PathBuf, Paths>,
    packages: BTreeMap<PathBuf, Package>,
}

impl Graph {
    pub(super) fn new(plan: Option<&Plan>, workspace: &Workspace) -> Result<Self> {
        let packages = discover(plan, workspace)?;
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
        Ok(Self { edges, packages })
    }

    pub(super) fn names(&self) -> BTreeMap<PathBuf, String> {
        self.packages
            .iter()
            .filter_map(|(root, p)| Some((root.clone(), p.name.clone()?)))
            .collect()
    }

    pub(super) fn edge_kind(&self, consumer: &Path, provider: &Path) -> &'static str {
        if self.packages[consumer].references.contains(provider) {
            "ts_reference"
        } else {
            "dependency"
        }
    }

    pub(super) fn expand(&self, plan: &mut Plan) -> Result<()> {
        let workspace = Workspace::default();
        for c in plan
            .checks
            .values_mut()
            .filter(|c| c.severity != Severity::Off)
        {
            let mut queue = c
                .inputs
                .iter()
                .filter_map(|p| workspace.owner(p))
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
                let node = self
                    .packages
                    .get(&root)
                    .ok_or("workspace changed during graph discovery")?;
                inputs.extend(node.inputs.iter().cloned());
                queue.extend(self.edges[&root].iter().cloned());
            }
            for name in [
                "package.json",
                "pnpm-workspace.yaml",
                "tsconfig.json",
                "tsconfig.base.json",
            ]
            .into_iter()
            .chain(init::LOCKFILES.map(|(file, _)| file))
            {
                if Path::new(name).is_file() {
                    inputs.insert(name.into());
                }
            }
            inputs.retain(|p| !owns(c, p));
            c.inputs.extend(inputs);
        }
        Ok(())
    }
}

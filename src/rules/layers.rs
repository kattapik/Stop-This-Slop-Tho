use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize, serde::Serialize, Clone)]
#[serde(deny_unknown_fields)]
pub(super) struct Architecture {
    scope: String,
    #[serde(default)]
    production_only: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    severity: Option<super::Level>,
    #[serde(default)]
    origin: Option<String>,
    layers: BTreeMap<String, Directories>,
    dependencies: BTreeMap<String, Vec<String>>,
}

#[derive(Deserialize, serde::Serialize, Clone)]
#[serde(untagged)]
enum Directories {
    One(String),
    Many(Vec<String>),
}

impl Directories {
    fn paths(&self) -> &[String] {
        match self {
            Self::One(path) => std::slice::from_ref(path),
            Self::Many(paths) => paths,
        }
    }
}

impl Architecture {
    pub(super) fn expand(self) -> Result<Vec<super::Definition>, String> {
        let scope_parts: Vec<_> = self.scope.split('/').collect();
        if scope_parts.is_empty()
            || scope_parts
                .iter()
                .any(|part| *part != "*" && !component(part))
        {
            return Err(format!("unsupported architecture scope {:?}", self.scope));
        }
        if self.layers.is_empty() {
            return Err("architecture must define layers".into());
        }
        let mut paths = BTreeMap::new();
        let mut owners = BTreeMap::new();
        for (name, directories) in &self.layers {
            if !component(name) || directories.paths().is_empty() {
                return Err(format!(
                    "expected a valid layer name and at least one directory for {name:?}"
                ));
            }
            let mut dirs = Vec::new();
            for path in directories.paths() {
                let dir = path
                    .strip_suffix("/**")
                    .ok_or_else(|| format!("layer {name}: expected a directory followed by /**"))?;
                if dir.split('/').any(|part| !component(part)) {
                    return Err(format!("layer {name}: unsupported path {path:?}"));
                }
                if let Some(other) = owners.insert(dir, name) {
                    return Err(format!("duplicate directory {dir} in {other} and {name}"));
                }
                dirs.push(dir);
            }
            paths.insert(name, dirs);
        }
        for (dir, name) in &owners {
            for (i, _) in dir.match_indices('/') {
                if let Some(other) = owners.get(&dir[..i]) {
                    return Err(format!(
                        "overlapping directory {dir} in layers {name} and {other}"
                    ));
                }
            }
        }
        if self.dependencies.len() != self.layers.len() {
            return Err("architecture dependencies must list each layer".into());
        }
        for (name, allowed) in &self.dependencies {
            if !self.layers.contains_key(name) {
                return Err(format!("unknown architecture layer {name}"));
            }
            let mut seen = BTreeSet::new();
            for target in allowed {
                if !self.layers.contains_key(target) {
                    return Err(format!("unknown architecture layer {target}"));
                }
                if !seen.insert(target) {
                    return Err(format!(
                        "duplicate architecture dependency {name} -> {target}"
                    ));
                }
            }
        }
        let scope_regex = scope_parts
            .iter()
            .map(|p| {
                if *p == "*" {
                    "[^/]+".into()
                } else {
                    regex::escape(p)
                }
            })
            .collect::<Vec<String>>()
            .join("/");

        let scope_id = self.scope.replace('*', "@");
        let mut definitions = Vec::new();
        for (source, source_dirs) in &paths {
            let include: Vec<_> = source_dirs
                .iter()
                .map(|dir| format!("{}/{dir}/**", self.scope))
                .collect();
            let allowed = &self.dependencies[*source];
            for (target, target_dirs) in &paths {
                if source == target || allowed.contains(target) {
                    continue;
                }
                let targets = target_dirs
                    .iter()
                    .map(|dir| regex::escape(dir))
                    .collect::<Vec<_>>()
                    .join("|");
                let mut definition = super::Definition::boundary(
                    format!("architecture/{scope_id}/{source}/{target}"),
                    include.clone(),
                    format!("^{scope_regex}/(?:{targets})(?:/|$)"),
                    format!("The {source} layer cannot depend on the {target} layer."),
                    format!("Move the dependency out of {source} or use an allowed layer."),
                );
                definition.production_only = self.production_only;
                definition.severity = self.severity;
                definition.origin = self.origin.clone();
                definitions.push(definition);
            }
        }
        Ok(definitions)
    }
}

fn component(value: &str) -> bool {
    !value.is_empty()
        && value != "."
        && value != ".."
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}

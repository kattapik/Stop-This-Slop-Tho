use super::*;
use graph::{Graph, stem};

#[derive(Serialize, Clone)]
pub(super) struct Route {
    pub from: String,
    pub symbol: String,
}

pub(super) struct Routes {
    files: BTreeMap<String, Option<String>>,
    exports: BTreeMap<Binding, Binding>,
    choices: BTreeMap<Binding, Vec<Binding>>,
    reverse: BTreeMap<String, Vec<String>>,
}

impl Routes {
    pub fn new(index: &Index, policy: &Policy) -> Self {
        let graph = Graph::new(index);
        let mut files = BTreeMap::new();
        for path in index.keys().filter(|p| crate::javascript(Path::new(p))) {
            let file = normalized(path);
            files
                .entry(stem(&file).to_owned())
                .and_modify(|slot| *slot = None)
                .or_insert(Some(file));
        }
        let mut routes = Self {
            files,
            exports: BTreeMap::new(),
            choices: BTreeMap::new(),
            reverse: BTreeMap::new(),
        };
        let mut stars = BTreeMap::<_, Vec<_>>::new();
        let mut pending = Vec::new();
        for (path, e) in index
            .iter()
            .filter(|(p, _)| crate::javascript(Path::new(p)))
        {
            let module = stem(&normalized(path)).to_owned();
            let facts = &e.symbols;
            for symbol in facts
                .exports
                .iter()
                .map(|f| &f.name)
                .chain(facts.named.keys())
            {
                pending.push((module.clone(), symbol.clone()));
            }
            for spec in &facts.stars {
                stars
                    .entry(routes.module(spec))
                    .or_default()
                    .push(module.clone());
            }
            if policy.cycles() {
                for edge in &e.edges {
                    routes
                        .reverse
                        .entry(routes.module(&edge.target))
                        .or_default()
                        .push(module.clone());
                }
            }
        }
        while let Some(binding) = pending.pop() {
            if routes.exports.contains_key(&binding) {
                continue;
            }
            let Some(target) =
                graph.resolve_if(&binding, |spec, module| routes.exists(spec, module))
            else {
                continue;
            };
            if binding.1 != "default"
                && let Some(barrels) = stars.get(&binding.0)
            {
                pending.extend(barrels.iter().map(|path| (path.clone(), binding.1.clone())));
            }
            routes
                .choices
                .entry(target.clone())
                .or_default()
                .push(binding.clone());
            routes.exports.insert(binding, target);
        }
        routes
    }

    fn exists(&self, spec: &str, module: &str) -> bool {
        matches!(self.files.get(module), Some(Some(file)) if !crate::javascript(Path::new(spec)) || file == spec)
    }

    fn module(&self, path: &str) -> String {
        let file = stem(path);
        if !self.files.contains_key(file) && self.files.contains_key(&format!("{file}/index")) {
            format!("{file}/index")
        } else {
            file.to_owned()
        }
    }

    pub fn caller<'a>(
        &'a self,
        policy: &'a Policy,
        path: &'a str,
        scope: UtilityScope,
    ) -> Caller<'a> {
        let mut blocked = BTreeSet::new();
        let mut pending = vec![stem(path)];
        if policy.cycles()
            && let Some(dir) = stem(path).strip_suffix("/index")
            && !self.files.contains_key(dir)
        {
            pending.push(dir);
        }
        while let Some(file) = pending.pop() {
            if blocked.insert(file)
                && let Some(users) = self.reverse.get(file)
            {
                pending.extend(users.iter().map(String::as_str));
            }
        }
        let mut caller = Caller {
            routes: self,
            path,
            policy,
            blocked,
            scope,
            preferred: BTreeMap::new(),
        };
        for (from, symbol) in policy.utility_routes(path) {
            if let Some(target) = caller.resolve(from, symbol) {
                let route = Route {
                    from: from.into(),
                    symbol: symbol.into(),
                };
                caller.preferred.entry(target.clone()).or_insert(route);
            }
        }
        caller
    }
}

pub(super) struct Caller<'a> {
    routes: &'a Routes,
    path: &'a str,
    policy: &'a Policy,
    blocked: BTreeSet<&'a str>,
    scope: UtilityScope,
    preferred: BTreeMap<Binding, Route>,
}

impl Caller<'_> {
    pub fn prefers(&self, key: &Binding) -> bool {
        self.preferred.contains_key(key)
    }

    pub fn resolve(&self, from: &str, symbol: &str) -> Option<&Binding> {
        let module = patterns::utility_module(self.path, from, &self.policy.aliases);
        let key = (self.routes.module(&module), symbol.to_owned());
        let target = self.routes.exports.get(&key)?;
        if !self.routes.exists(&module, &key.0)
            || self.blocked.contains(key.0.as_str())
            || self.blocked.contains(target.0.as_str())
            || UtilityScope::for_path(&format!("{}.ts", key.0)) != self.scope
            || UtilityScope::for_path(&format!("{}.ts", target.0)) != self.scope
            || self
                .policy
                .import_restriction(self.path, from, symbol)
                .is_some()
        {
            return None;
        }
        Some(target)
    }

    pub fn pick(&self, target: &Binding, search: &str) -> Option<Route> {
        if let Some(route) = self.preferred.get(target)
            && route.symbol.to_lowercase().contains(search)
        {
            return Some(route.clone());
        }
        self.routes
            .choices
            .get(target)?
            .iter()
            .filter_map(|(module, symbol)| {
                if !symbol.to_lowercase().contains(search) {
                    return None;
                }
                let path = module
                    .strip_suffix("/index")
                    .filter(|dir| !self.routes.files.contains_key(*dir))
                    .unwrap_or(module);
                let from = self
                    .policy
                    .aliases
                    .iter()
                    .filter_map(|(key, value)| {
                        path.strip_prefix(value)
                            .map(|suffix| (value.len(), format!("{key}{suffix}")))
                    })
                    .max()
                    .map(|(_, s)| s)
                    .unwrap_or_else(|| relative(self.path, path));
                (self.resolve(&from, symbol)? == target).then(|| Route {
                    from,
                    symbol: symbol.clone(),
                })
            })
            .min_by_key(|route| (route.from.len(), route.from.clone(), route.symbol.clone()))
    }
}

fn relative(caller: &str, target: &str) -> String {
    let mut dirs = caller.split('/').collect::<Vec<_>>();
    dirs.pop();
    let parts = target.split('/').collect::<Vec<_>>();
    let same = dirs.iter().zip(&parts).take_while(|(a, b)| a == b).count();
    let prefix = if same == dirs.len() {
        "./".to_owned()
    } else {
        "../".repeat(dirs.len() - same)
    };
    format!("{prefix}{}", parts[same..].join("/"))
}

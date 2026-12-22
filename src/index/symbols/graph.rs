use super::*;

pub(super) fn stem(module: &str) -> &str {
    if crate::javascript(Path::new(module)) {
        module.rsplit_once('.').unwrap().0
    } else {
        module
    }
}

pub(super) struct Graph<'a> {
    files: BTreeMap<String, &'a Facts>,
}

impl<'a> Graph<'a> {
    pub(super) fn new(index: &'a Index) -> Self {
        let files = index
            .iter()
            .filter(|(path, _)| crate::javascript(Path::new(path)))
            .map(|(path, e)| (stem(&normalized(path)).to_owned(), &e.symbols))
            .collect();
        Self { files }
    }
    fn reaches(&self, actual: &Binding, expected: &Binding) -> bool {
        let target = self.resolve(expected).unwrap_or_else(|| expected.clone());
        let mut current = actual;
        for _ in 0..16 {
            if *current == target {
                return true;
            }
            let Some(key) = self.resolve(current) else {
                return false;
            };
            if key == target {
                return true;
            }
            let Some(next) = self.files[&key.0]
                .exports
                .iter()
                .find(|f| f.name == key.1)
                .and_then(|f| f.forwards.as_ref())
            else {
                return false;
            };
            current = next;
        }
        false
    }
    fn resolve(&self, start: &Binding) -> Option<Binding> {
        self.resolve_if(start, |_, _| true)
    }
    pub(super) fn resolve_if(
        &self,
        start: &Binding,
        accepts: impl Fn(&str, &str) -> bool,
    ) -> Option<Binding> {
        let mut stack = vec![start.clone()];
        let mut seen = BTreeSet::new();
        let mut result = None;
        while let Some((module, name)) = stack.pop() {
            let mut path = stem(&module).to_owned();
            if !self.files.contains_key(&path) {
                path.push_str("/index");
            }
            if !accepts(&module, &path) {
                return None;
            }
            let Some(facts) = self.files.get(&path) else {
                continue;
            };
            if !seen.insert((path.clone(), name.clone())) {
                continue;
            }
            if seen.len() > 128 {
                return None;
            }
            if let Some(next) = facts.named.get(&name) {
                stack.push(next.clone());
            } else if facts.exports.iter().any(|f| f.name == name) {
                let found = (path, name);
                if result.as_ref().is_some_and(|r| r != &found) {
                    return None;
                }
                result = Some(found);
            } else if name != "default" {
                stack.extend(facts.stars.iter().map(|m| (m.clone(), name.clone())));
            }
        }
        result
    }
}

#[derive(Default)]
pub(super) struct Consumers<'a> {
    pub(super) production: BTreeSet<&'a str>,
    pub(super) tests: BTreeSet<&'a str>,
}

impl<'a> Consumers<'a> {
    fn in_scope_mut(&mut self, scope: UtilityScope) -> &mut BTreeSet<&'a str> {
        match scope {
            UtilityScope::Production => &mut self.production,
            UtilityScope::Tests => &mut self.tests,
        }
    }
}

pub(super) fn users(index: &Index) -> BTreeMap<Binding, Consumers<'_>> {
    let graph = Graph::new(index);
    let mut cache = BTreeMap::new();
    let mut users = BTreeMap::<_, Consumers<'_>>::new();
    for (path, e) in index {
        let scope = UtilityScope::for_path(path);
        for binding in &e.symbols.imports {
            if let Some(key) = cache
                .entry(binding)
                .or_insert_with(|| graph.resolve(binding))
            {
                users
                    .entry(key.clone())
                    .or_default()
                    .in_scope_mut(scope)
                    .insert(path);
            }
        }
    }
    users
}

pub(in crate::index) fn resolve_traces(index: &mut Index) {
    let mut approved = BTreeMap::new();
    {
        let graph = Graph::new(index);
        for trace in index.values().flat_map(|e| &e.symbols.traces) {
            approved
                .entry((trace.actual.clone(), trace.expected.clone()))
                .or_insert_with(|| graph.reaches(&trace.actual, &trace.expected));
        }
    }
    for entry in index.values_mut() {
        let valid: BTreeSet<_> = entry
            .symbols
            .traces
            .iter()
            .filter(|t| approved[&(t.actual.clone(), t.expected.clone())])
            .map(|t| (t.rule.as_str(), t.line, t.column))
            .collect();
        if !valid.is_empty() {
            entry
                .findings
                .retain(|f| !valid.contains(&(f.rule.as_str(), f.line, f.column)));
        }
    }
}

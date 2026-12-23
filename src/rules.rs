use crate::{Context, Diagnostic};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use oxc_ast::{AstKind, ast::Expression};
use oxc_span::GetSpan;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;
mod branches;
mod checks;
mod definition;
mod layers;
pub(crate) mod patterns;
mod portable;
use std::collections::BTreeSet;

pub type NativeRule = fn(&Context<'_>, &mut Vec<Diagnostic>);
const RESERVED: [&str; 4] = [
    "no-explicit-any",
    "no-debugger",
    "no-non-null-assertion",
    "forbidden-literal",
];

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_./@".contains(&b))
}

#[derive(Default, Deserialize)]
#[serde(try_from = "Config")]
pub struct Policy {
    architecture: Vec<layers::Architecture>,
    groups: BTreeMap<String, Group>,
    pub forbidden_literals: BTreeSet<String>,
    custom: Vec<Rule>,
    references: Vec<(GlobSet, Reference)>,
    overrides: Vec<(GlobSet, Override)>,
    levels: BTreeMap<String, Level>,
    pub(crate) level_sources: BTreeMap<String, String>,
    pub(crate) aliases: BTreeMap<String, String>,
    utilities: BTreeMap<String, Utility>,
    native: Vec<(Vec<String>, NativeRule)>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Config {
    policy: BTreeMap<String, Group>,
    forbidden_literals: BTreeSet<String>,
    rule: Vec<Definition>,
    presets: Vec<String>,
    architecture: Vec<layers::Architecture>,
    reference: Vec<Reference>,
    #[serde(rename = "override")]
    overrides: Vec<Override>,
    scopes: BTreeMap<String, Vec<String>>,
    levels: BTreeMap<String, Level>,
    aliases: BTreeMap<String, String>,
    utilities: BTreeMap<String, Utility>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Group {
    title: String,
    description: Option<String>,
    rules: BTreeMap<String, Level>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Reference {
    scope: String,
    example: String,
    description: String,
    origin: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Override {
    include: Vec<String>,
    levels: BTreeMap<String, Level>,
    origin: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Utility {
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    symbol: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    import: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    from: Option<String>,
    #[serde(default)]
    example: String,
}

#[derive(Default, Deserialize, Serialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
enum Level {
    #[default]
    Error,
    Warn,
    Off,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Definition {
    #[serde(skip)]
    production_only: bool,
    #[serde(default, alias = "recommend")]
    utility: Option<String>,
    origin: Option<String>,
    severity: Option<Level>,
    from: Option<String>,
    symbol: Option<String>,
    target: Option<String>,
    argument_from: Option<String>,
    #[serde(default)]
    argument_symbols: Vec<String>,
    #[serde(default)]
    properties: Vec<String>,
    max: Option<u32>,
    id: String,
    kind: Kind,
    #[serde(default)]
    pattern: String,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    fix: String,
    #[serde(default)]
    include: Vec<String>,
    #[serde(default)]
    exclude: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Kind {
    Call,
    New,
    Import,
    Literal,
    Template,
    StringProperty,
    Global,
    Comment,
    Boundary,
    ImportedCall,
    RequireExtends,
    RequireDecorator,
    #[serde(alias = "pagination")]
    ObjectShape,
    RequireUtility,
    ForbidCall,
    ForbidImport,
    PublicEntrypoint,
    IsolateFeatures,
    SelfAssertion,
    MockSubject,
    MaxBranches,
}

impl Definition {
    fn requirement(&self) -> Option<(&str, &str)> {
        if self.kind != Kind::RequireUtility {
            return None;
        }
        self.from.as_deref().zip(self.symbol.as_deref())
    }
}

struct Rule {
    definition: Definition,
    pattern: Regex,
    include: GlobSet,
    exclude: GlobSet,
}

pub(crate) fn globs(values: &[String]) -> Result<GlobSet, String> {
    let mut set = GlobSetBuilder::new();
    for value in values {
        if value.trim().is_empty() {
            return Err("empty path glob".into());
        }
        set.add(
            GlobBuilder::new(value)
                .literal_separator(true)
                .build()
                .map_err(|e| e.to_string())?,
        );
    }
    set.build().map_err(|e| e.to_string())
}

impl TryFrom<Config> for Policy {
    type Error = String;
    fn try_from(mut config: Config) -> Result<Self, String> {
        let mut ids = BTreeSet::from(RESERVED.map(String::from));
        ids.insert("architecture/no-cycles".into());
        ids.insert("reuse/duplicate-logic".into());
        for (name, group) in &config.policy {
            if group.title.trim().is_empty() || group.rules.is_empty() {
                return Err(format!("policy.{name} needs a title and rules"));
            }
            for (id, level) in &group.rules {
                if config.levels.insert(id.clone(), *level).is_some() {
                    return Err(format!("duplicate level for {id} in policy.{name}"));
                }
            }
        }
        let mut references = vec![];
        for r in config.reference {
            if r.description.trim().is_empty()
                || r.example.contains([':', '\\'])
                || r.example.split('/').any(|s| matches!(s, "" | "." | ".."))
                || !crate::supported(Path::new(&r.example))
            {
                return Err("reference needs a relative source example and description".into());
            }
            references.push((globs(std::slice::from_ref(&r.scope))?, r));
        }
        let mut custom = Vec::new();
        for arch in config.architecture.iter().cloned() {
            config.rule.extend(arch.expand()?);
        }
        if !config.presets.is_empty() {
            let mut catalog = BTreeMap::from([
                ("clean", include_str!("../examples/presets/clean.toml")),
                ("nestjs", include_str!("../examples/presets/nestjs.toml")),
                ("react", include_str!("../examples/presets/react.toml")),
            ]);
            for name in config.presets {
                let text = catalog
                    .remove(name.as_str())
                    .ok_or_else(|| format!("unknown or repeated preset {name}"))?;
                let pack: Config =
                    toml::from_str(text).map_err(|e| format!("preset {name}: {e}"))?;
                for mut d in pack.rule {
                    d.origin = Some(name.clone());
                    config.rule.push(d);
                }
            }
        }
        if config.aliases.iter().any(|(k, v)| {
            k.is_empty()
                || v.is_empty()
                || !k.ends_with('/')
                || !v.ends_with('/')
                || v.starts_with('/')
                || v.contains("..")
        }) {
            return Err("aliases need a prefix and relative target ending in /".into());
        }
        for (name, u) in &config.utilities {
            match (&u.import, &u.from, &u.symbol) {
                (Some(text), None, _) if !text.trim().is_empty() => {}
                (None, Some(from), Some(symbol))
                    if !from.trim().is_empty()
                        && !from.contains(char::is_control)
                        && !symbol.trim().is_empty()
                        && !symbol.contains(char::is_whitespace) => {}
                _ => {
                    return Err(format!(
                        "utilities.{name}: provide either import or both from and symbol"
                    ));
                }
            }
        }
        for mut definition in config.rule {
            definition.prepare()?;
            if let Some(level) = definition.severity {
                config.levels.entry(definition.id.clone()).or_insert(level);
            }
            if let Some(scope) = config.scopes.remove(&definition.id) {
                if scope.is_empty() || !definition.include.is_empty() {
                    return Err(format!("{}: define one nonempty scope", definition.id));
                }
                definition.include = scope;
            }
            let id = &definition.id;
            if !valid_id(id) || !ids.insert(id.clone()) {
                return Err(format!("invalid, reserved or repeated rule id {id:?}"));
            }
            if [&definition.pattern, &definition.reason, &definition.fix]
                .iter()
                .any(|s| s.trim().is_empty())
            {
                return Err(format!("{id}: pattern, reason and fix must be non-empty"));
            }
            if let Some(name) = &definition.utility {
                let u = config
                    .utilities
                    .get(name)
                    .ok_or_else(|| format!("unknown utility {name}"))?;
                if let Some(import) = &u.import {
                    definition
                        .fix
                        .push_str(&format!(" Registry note (unverified): {import}."));
                }
                if !u.example.is_empty() {
                    definition.fix.push_str(&format!(" See {}.", u.example));
                }
            }
            custom.push(Rule {
                pattern: Regex::new(&definition.pattern).map_err(|e| format!("{id}: {e}"))?,
                include: globs(&definition.include)?,
                exclude: globs(&definition.exclude)?,
                definition,
            });
        }
        if let Some(id) = config.scopes.keys().next() {
            return Err(format!("unknown scoped rule {id}"));
        }
        for id in config.levels.keys() {
            if !ids.contains(id) {
                return Err(format!("unknown rule {id}"));
            }
        }
        if matches!(
            config.levels.get("reuse/duplicate-logic"),
            Some(Level::Error)
        ) {
            return Err("reuse/duplicate-logic is advisory, choose warn or off".into());
        }
        let mut overrides = Vec::new();
        for row in config.overrides {
            if row.levels.contains_key("reuse/duplicate-logic") {
                return Err("reuse/duplicate-logic is a project level".into());
            }
            if row.levels.contains_key("architecture/no-cycles") {
                return Err("cycle checking is a graph-wide level".into());
            }
            if row.include.is_empty()
                || row.levels.is_empty()
                || row.levels.keys().any(|k| !ids.contains(k))
            {
                return Err("override requires paths and known rules".into());
            }
            overrides.push((globs(&row.include)?, row));
        }
        Ok(Self {
            architecture: config.architecture,
            groups: config.policy,
            references,
            overrides,
            levels: config.levels,
            level_sources: BTreeMap::new(),
            aliases: config.aliases,
            utilities: config.utilities,
            forbidden_literals: config.forbidden_literals,
            custom,
            native: Vec::new(),
        })
    }
}

impl Policy {
    fn references_for<'a>(&'a self, path: &'a str) -> impl Iterator<Item = &'a Reference> {
        self.references
            .iter()
            .filter(move |(glob, r)| glob.is_match(path) && r.example != path)
            .map(|(_, r)| r)
    }
    pub(crate) fn needs_index(&self) -> bool {
        self.cycles() || self.suggest_duplicates() || self.tracks_origins()
    }
    pub(crate) fn tracks_origins(&self) -> bool {
        self.custom
            .iter()
            .any(|r| r.definition.kind == Kind::RequireUtility)
    }
    pub(crate) fn suggest_duplicates(&self) -> bool {
        matches!(self.levels.get("reuse/duplicate-logic"), Some(Level::Warn))
    }
    pub(crate) fn cycles(&self) -> bool {
        self.levels
            .get("architecture/no-cycles")
            .is_some_and(|l| *l != Level::Off)
    }
    fn scoped<'a>(&'a self, path: &str) -> impl Iterator<Item = &'a Rule> {
        let test = std::cell::OnceCell::new();
        self.custom.iter().filter(move |r| {
            (r.include.is_empty() || r.include.is_match(path))
                && !r.exclude.is_match(path)
                && (!r.definition.production_only
                    || !*test.get_or_init(|| crate::index::is_test_path(path)))
                && (!matches!(r.definition.kind, Kind::SelfAssertion | Kind::MockSubject)
                    || crate::integrity::is_test_file(path)
                    || (!crate::javascript(Path::new(path)) && crate::index::is_test_path(path)))
        })
    }
    pub(crate) fn import_restriction(
        &self,
        caller: &str,
        spec: &str,
        symbol: &str,
    ) -> Option<(&str, bool)> {
        let mut warning = None;
        if self.forbidden_literals.contains(spec) {
            match self.effective("forbidden-literal", caller).0 {
                Level::Error => return Some(("forbidden-literal", true)),
                Level::Warn => warning = Some(("forbidden-literal", false)),
                Level::Off => {}
            }
        }
        for r in self.scoped(caller) {
            let id = r.definition.id.as_str();
            let level = self.effective(id, caller).0;
            if level == Level::Off {
                continue;
            }
            let blocked = match r.definition.kind {
                Kind::Import | Kind::Literal => r.pattern.is_match(spec),
                Kind::Call => r.pattern.is_match(symbol),
                Kind::ImportedCall | Kind::ForbidCall => {
                    r.pattern.is_match(&format!("{spec}#{symbol}"))
                }
                _ => patterns::blocks_dependency(r, caller, spec, &self.aliases),
            };
            if blocked {
                if level == Level::Error {
                    return Some((id, true));
                }
                warning.get_or_insert((id, false));
            }
        }
        warning
    }

    pub(crate) fn required_utility(&self, id: &str) -> Option<(&str, &str)> {
        let r = self.custom.iter().find(|r| r.definition.id == id)?;
        r.definition.requirement()
    }

    pub(crate) fn checked_utilities(
        &self,
        caller: &str,
        query: &str,
        lookup: impl Fn(&str, &str, &str) -> Option<bool>,
    ) -> serde_json::Value {
        let search = query.to_lowercase();
        let mut rows = serde_json::Map::new();
        for (name, item) in &self.utilities {
            let mut row = serde_json::json!(item);
            if !name.to_lowercase().contains(&search)
                && !row.to_string().to_lowercase().contains(&search)
            {
                continue;
            }
            let mut status = "unresolved";
            let mut example = false;
            if let (Some(from), Some(symbol)) = (&item.from, &item.symbol) {
                if let Some((rule, _)) = self.import_restriction(caller, from, symbol) {
                    status = "restricted";
                    row["restricted_by"] = rule.into();
                } else if let Some(uses_helper) = lookup(from, symbol, &item.example) {
                    status = "available";
                    example = uses_helper;
                }
            }
            row["status"] = status.into();
            row.as_object_mut()
                .unwrap()
                .retain(|k, _| match k.as_str() {
                    "from" | "import" => status == "available",
                    "example" => example,
                    _ => true,
                });
            rows.insert(name.clone(), row);
        }
        rows.into()
    }

    pub(crate) fn utility_routes(&self, caller: &str) -> Vec<(&str, &str)> {
        self.scoped(caller)
            .filter(|r| self.effective(&r.definition.id, caller).0 != Level::Off)
            .filter_map(|r| r.definition.requirement())
            .chain(
                self.utilities
                    .values()
                    .filter_map(|u| u.from.as_deref().zip(u.symbol.as_deref())),
            )
            .collect()
    }

    fn scoped_fix<'a>(&self, d: &'a Definition, caller: &str) -> std::borrow::Cow<'a, str> {
        let declared = d
            .utility
            .as_ref()
            .and_then(|key| self.utilities.get(key))
            .and_then(|u| u.from.as_deref().zip(u.symbol.as_deref()));
        if let Some((spec, symbol)) = d.requirement().or(declared) {
            if let Some((id, error)) = self.import_restriction(caller, spec, symbol) {
                let level = if error { "error" } else { "warning" };
                return format!("Review {symbol} with the policy owner. Its configured import triggers {id} ({level}) here.").into();
            }
            if d.kind != Kind::RequireUtility {
                return format!("{} Configured utility: {symbol} from {spec}.", d.fix).into();
            }
        }
        (&d.fix).into()
    }

    fn effective(&self, id: &str, path: &str) -> (Level, Option<&Override>) {
        self.overrides
            .iter()
            .rev()
            .find_map(|(glob, row)| {
                let level = row.levels.get(id)?;
                glob.is_match(path).then_some((*level, Some(row)))
            })
            .unwrap_or((self.level(id), None))
    }
    fn level(&self, id: &str) -> Level {
        self.levels.get(id).copied().unwrap_or_default()
    }
    pub(crate) fn apply_levels(&self, items: &mut Vec<crate::Finding>) {
        items.retain_mut(|f| {
            match self
                .effective(&f.rule, f.path.replace('\\', "/").trim_start_matches("./"))
                .0
            {
                Level::Error => true,
                Level::Off => false,
                Level::Warn => {
                    f.severity = Some("warn".into());
                    true
                }
            }
        })
    }
    pub(crate) fn summary(&self, config: Option<&str>) -> serde_json::Value {
        let mut architecture = Vec::new();
        for rule in &self.custom {
            let d = &rule.definition;
            if matches!(
                d.kind,
                Kind::Boundary | Kind::PublicEntrypoint | Kind::IsolateFeatures
            ) {
                architecture.push(serde_json::json!({"id":d.id,"include":d.include,"reason":d.reason,"fix":d.fix,"source":d.origin,"severity":self.level(&d.id)}));
            }
        }
        if self.cycles() {
            architecture.push(serde_json::json!({"id":"architecture/no-cycles","severity":self.level("architecture/no-cycles"),"fix":"Break circular imports.","include":["**"]}));
        }
        serde_json::json!({
            "architecture":{"layouts":self.architecture,"rules":architecture},
            "convention":{"groups":self.groups,"rules":self.list_rules(config,false),"references":self.references.iter().map(|(_,r)|r).collect::<Vec<_>>()},
            "declared":self.utilities
        })
    }

    pub(crate) fn guidance(&self, id: &str) -> &str {
        match id {
            "no-explicit-any" => "Use a specific type or narrow unknown before use.",
            "no-debugger" => "Remove debugger statements.",
            "no-non-null-assertion" => "Check for null or undefined before use.",
            "forbidden-literal" => "Replace literals forbidden by the team policy.",
            "reuse/duplicate-logic" => "Check for an existing helper before repeating arithmetic.",
            "architecture/no-cycles" => "Break circular imports.",
            _ => self
                .custom
                .iter()
                .find(|r| r.definition.id == id)
                .map_or("", |r| r.definition.fix.as_str()),
        }
    }

    pub(crate) fn listing(&self, config: Option<&str>) -> Vec<String> {
        self.list_rules(config, true)
    }
    fn list_rules(&self, config: Option<&str>, all: bool) -> Vec<String> {
        let mut rows = Vec::new();
        let mut add = |source: &str, id: &str| {
            let level = match self.level(id) {
                Level::Error => "error",
                Level::Warn => "warn",
                Level::Off => "off",
            };
            rows.push(format!("{source}  {id}  {level}"));
        };
        for id in RESERVED {
            if id != "forbidden-literal" || !self.forbidden_literals.is_empty() {
                add(
                    if id == "forbidden-literal" {
                        config.unwrap_or("built-in")
                    } else {
                        "built-in"
                    },
                    id,
                )
            }
        }
        if self.suggest_duplicates() {
            add(config.unwrap_or("policy"), "reuse/duplicate-logic");
        }
        if all && self.cycles() {
            add("graph", "architecture/no-cycles")
        }
        for r in &self.custom {
            let d = &r.definition;
            if !all
                && matches!(
                    d.kind,
                    Kind::Boundary | Kind::PublicEntrypoint | Kind::IsolateFeatures
                )
            {
                continue;
            }
            add(d.origin.as_deref().or(config).unwrap_or("policy"), &d.id);
        }
        rows
    }
    pub(crate) fn describe(
        &self,
        path: &str,
        config: Option<&str>,
    ) -> Result<serde_json::Value, String> {
        let mut v = self.explain(path, config)?;
        v["rules"]
            .as_array_mut()
            .unwrap()
            .retain(|r| r["severity"] != "off");
        Ok(v)
    }
    pub(crate) fn explain(
        &self,
        path: &str,
        config: Option<&str>,
    ) -> Result<serde_json::Value, String> {
        use serde_json::json;
        let path = path.replace('\\', "/");
        let path = path.trim_start_matches("./");
        if path.is_empty()
            || Path::new(path).is_absolute()
            || path.split('/').any(|v| matches!(v, ".." | "."))
        {
            return Err("context expects a normalized repository-relative path".into());
        }
        let mut rules: Vec<_> = RESERVED
            .iter()
            .filter(|id| {
                if **id == "forbidden-literal" { !self.forbidden_literals.is_empty() } else { crate::javascript(Path::new(path)) }
            })
            .map(|id| json!({"id":id,"severity":self.effective(id,path).0,"override":self.effective(id,path).1,"source":"built-in"}))
            .collect();
        for (ids, _) in &self.native {
            for id in ids {
                rules.push(json!({"id":id,"severity":"error","source":"native"}))
            }
        }
        if self.cycles() {
            rules.push(json!({"id":"architecture/no-cycles","severity":self.level("architecture/no-cycles"),"source":config.unwrap_or("graph")}))
        }
        if self.suggest_duplicates() && !crate::index::is_test_path(path) {
            rules.push(json!({"id":"reuse/duplicate-logic","severity":"warn","source":"graph"}));
        }
        for r in self.scoped(path) {
            let d = &r.definition;
            rules.push(json!({
                "id":d.id,"severity":self.effective(&d.id,path).0,"override":self.effective(&d.id,path).1,"source":d.origin.as_deref().or(config),
                "reason":d.reason,"fix":self.scoped_fix(d,path),"pattern":d.pattern,"utility":d.utility,
                "include":d.include,"exclude":d.exclude,"from":d.from,"symbol":d.symbol,"properties":d.properties,"kind":d.kind,"argument_from":d.argument_from,"argument_symbols":d.argument_symbols,"max":d.max
            }));
        }
        for row in &mut rules {
            row["level_source"] = row["override"]["origin"]
                .as_str()
                .or_else(|| {
                    self.level_sources
                        .get(row["id"].as_str()?)
                        .map(String::as_str)
                })
                .or_else(|| row["source"].as_str())
                .into();
        }
        Ok(
            json!({"path":path,"config":config,"rules":rules,"utilities":self.utilities,"aliases":self.aliases,"references":self.references_for(path).collect::<Vec<_>>()}),
        )
    }
    pub fn configured_ids(&self) -> impl Iterator<Item = &str> {
        self.custom.iter().map(|r| r.definition.id.as_str())
    }

    pub fn add_rule(&mut self, id: &str, check: NativeRule) -> Result<(), String> {
        self.add_pack(&[id], check)
    }

    pub fn add_pack(&mut self, ids: &[&str], check: NativeRule) -> Result<(), String> {
        if ids.is_empty() {
            return Err("a native pack must declare its rule IDs".into());
        }
        let mut seen: BTreeSet<_> = RESERVED
            .into_iter()
            .chain(self.configured_ids())
            .chain(
                self.native
                    .iter()
                    .flat_map(|(ids, _)| ids.iter().map(String::as_str)),
            )
            .collect();
        seen.insert("architecture/no-cycles");
        for &id in ids {
            if !valid_id(id) || !seen.insert(id) {
                return Err(format!("invalid, reserved or repeated rule id {id:?}"));
            }
        }
        self.native
            .push((ids.iter().map(|id| id.to_string()).collect(), check));
        Ok(())
    }

    pub(crate) fn evaluate(
        &self,
        ctx: &Context<'_>,
        out: &mut Vec<Diagnostic>,
    ) -> Result<(), String> {
        let active: Vec<_> = self
            .scoped(ctx.path)
            .filter(|r| self.effective(&r.definition.id, ctx.path).0 != Level::Off)
            .collect();
        for r in active.iter().filter(|r| r.definition.kind == Kind::Comment) {
            let d = &r.definition;
            for c in ctx.semantic.comments() {
                if r.matches_text(Kind::Comment, c.span.source_text(ctx.source)) {
                    out.push(Diagnostic::new(
                        &d.id,
                        c.span.start,
                        &d.reason,
                        &self.scoped_fix(d, ctx.path),
                    ));
                }
            }
        }
        let mut counts = None;
        for r in &active {
            let d = &r.definition;
            if let Some(max) = d.max {
                let counts =
                    counts.get_or_insert_with(|| branches::count_branches(ctx.semantic.nodes()));
                let fix = self.scoped_fix(d, ctx.path);
                branches::check(ctx, counts, max, &d.id, &d.reason, &fix, out);
            }
        }
        for node in ctx.semantic.nodes().iter() {
            let kind = node.kind();
            match kind {
                AstKind::TSAnyKeyword(n) => out.push(Diagnostic::new(
                    "no-explicit-any",
                    n.span.start,
                    "The explicit any type disables type checking for this value.",
                    "Use a specific type or narrow unknown before use.",
                )),
                AstKind::DebuggerStatement(n) => out.push(Diagnostic::new(
                    "no-debugger",
                    n.span.start,
                    "A debugger statement can pause execution.",
                    "Remove the debugger statement.",
                )),
                AstKind::TSNonNullExpression(n) => out.push(Diagnostic::new(
                    "no-non-null-assertion",
                    n.span.end - 1,
                    "A non-null assertion bypasses the compiler's null check.",
                    "Check for null or undefined before using the value.",
                )),
                AstKind::StringLiteral(n)
                    if n.value
                        .as_str()
                        .is_some_and(|s| self.forbidden_literals.contains(s)) =>
                {
                    out.push(Diagnostic::new(
                        "forbidden-literal",
                        n.span.start,
                        "The policy forbids this string literal.",
                        "Replace it with an allowed value.",
                    ))
                }
                _ => {}
            }
            if active.is_empty() {
                continue;
            }
            let simple = subject(kind, ctx);
            for rule in &active {
                let d = &rule.definition;
                let offset = if let Some((target, text, pos)) = simple
                    && rule.matches_text(target, text)
                {
                    pos
                } else if patterns::matches(ctx, rule, &self.aliases, kind) {
                    kind.span().start
                } else {
                    continue;
                };
                let fix = self.scoped_fix(d, ctx.path);
                let mut diagnostic = Diagnostic::new(&d.id, offset, &d.reason, &fix);
                let action = match d.kind {
                    Kind::Boundary => Some("remove-forbidden-dependency"),
                    Kind::PublicEntrypoint => Some("use-public-entrypoint"),
                    Kind::IsolateFeatures => Some("remove-cross-feature-import"),
                    _ => None,
                };
                if let Some(action) = action
                    && let Some(spec) = patterns::dependency(kind)
                {
                    diagnostic = diagnostic.with_repair(action, ctx.path, &fix, Some(spec));
                }
                out.push(diagnostic);
            }
        }
        if let Some(reference) = self.references_for(ctx.path).next() {
            for item in out.iter_mut() {
                item.suggest_example(&reference.example);
            }
        }
        let mut emitted = Vec::new();
        for (ids, check) in &self.native {
            check(ctx, &mut emitted);
            if let Some(item) = emitted.iter().find(|item| !ids.contains(&item.rule)) {
                return Err(format!(
                    "{}: native rule emitted an undeclared ID {:?}",
                    ctx.path, item.rule
                ));
            }
            out.append(&mut emitted);
        }
        Ok(())
    }
}

fn subject<'a>(kind: AstKind<'a>, ctx: &Context<'a>) -> Option<(Kind, &'a str, u32)> {
    Some(match kind {
        AstKind::StringLiteral(n) => (Kind::Literal, n.value.as_str()?, n.span.start),
        AstKind::TemplateElement(n) => (Kind::Template, n.value.raw.as_str(), n.span.start),
        AstKind::ImportDeclaration(n) => (Kind::Import, n.source.value.as_str()?, n.span.start),
        AstKind::CallExpression(n) => (
            Kind::Call,
            n.callee.span().source_text(ctx.source),
            n.span.start,
        ),
        AstKind::NewExpression(n) => (
            Kind::New,
            n.callee.span().source_text(ctx.source),
            n.span.start,
        ),
        AstKind::ObjectProperty(n)
            if matches!(n.value.without_parentheses(), Expression::StringLiteral(_)) =>
        {
            let key = match &n.key {
                oxc_ast::ast::PropertyKey::StaticIdentifier(k) => k.name.as_str(),
                oxc_ast::ast::PropertyKey::StaticStringLiteral(k) => k.value.as_str()?,
                _ => return None,
            };
            (Kind::StringProperty, key, n.value.span().start)
        }
        AstKind::IdentifierReference(n)
            if ctx.semantic.is_unresolved_reference(n.node_id.get()) =>
        {
            (Kind::Global, n.name.as_str(), n.span.start)
        }
        _ => return None,
    })
}

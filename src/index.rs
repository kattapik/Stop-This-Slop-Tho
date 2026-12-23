use crate::{Finding, Policy, Report, lint, rules::patterns};
use oxc_span::GetSpan;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

#[derive(Serialize, Deserialize, Clone)]
struct Entry {
    hash: String,
    symbols: symbols::Facts,
    edges: Vec<Edge>,
    findings: Vec<Finding>,
}
type Index = BTreeMap<String, Entry>;

fn normalized(path: &str) -> String {
    path.replace('\\', "/").trim_start_matches("./").to_owned()
}

pub(crate) fn is_test_path(path: &str) -> bool {
    let path = normalized(path);
    let file = path.rsplit('/').next().unwrap_or(&path);
    if file.ends_with("_test.go")
        || file.ends_with("_test.py")
        || (file.starts_with("test_") && file.ends_with(".py"))
        || crate::integrity::is_test_file(&path)
    {
        return true;
    }
    let (dir, file) = path.rsplit_once('/').unwrap_or(("", &path));
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    dir.split('/').any(|part| {
        matches!(
            part,
            "testing"
                | "__fixtures__"
                | "fixtures"
                | "e2e"
                | "spec"
                | "specs"
                | "test-utils"
                | "test-helpers"
                | "test-fixtures"
                | "cypress"
                | "playwright"
        )
    }) || ["-spec", "-test", ".e2e", ".fixture", ".fixtures"]
        .iter()
        .any(|suffix| stem.ends_with(suffix))
        || matches!(stem, "test-utils" | "test-helpers" | "test-fixtures")
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum UtilityScope {
    Production,
    Tests,
}

impl UtilityScope {
    fn for_path(path: &str) -> Self {
        if is_test_path(path) {
            Self::Tests
        } else {
            Self::Production
        }
    }
}

fn affected(index: &Index, changed: &[String]) -> BTreeSet<String> {
    let paths: BTreeMap<_, _> = index.keys().map(|p| (normalized(p), p)).collect();
    let all = || index.keys().cloned().collect();
    if changed.is_empty() || index.keys().any(|p| !crate::javascript(Path::new(p))) {
        return all();
    }
    let mut queue = Vec::new();
    for p in changed {
        let Some(path) = paths.get(&normalized(p)) else {
            return all();
        };
        queue.push(*path);
    }
    let mut reverse: BTreeMap<String, Vec<&String>> = BTreeMap::new();
    for (path, item) in index {
        for Edge { target: edge, .. } in &item.edges {
            let key = if crate::supported(Path::new(edge)) {
                edge.rsplit_once('.').unwrap().0
            } else {
                edge
            };
            reverse.entry(key.into()).or_default().push(path);
        }
    }
    let mut seen = BTreeSet::new();
    while let Some(path) = queue.pop() {
        if !seen.insert(path.clone()) {
            continue;
        }
        let file = normalized(path);
        let key = file.rsplit_once('.').unwrap().0;
        for name in [Some(key), key.strip_suffix("/index")]
            .into_iter()
            .flatten()
        {
            if let Some(users) = reverse.get(name) {
                queue.extend(users)
            }
        }
    }
    seen
}

fn io(e: std::io::Error) -> String {
    e.to_string()
}

pub(crate) fn check(
    inputs: &[String],
    policy: &Policy,
    text: &str,
    cache: Option<&Path>,
    changed: &[String],
) -> Result<Report, String> {
    let paths = crate::source_paths(inputs)?;
    let (mut index, mut results, hits) = build(paths, policy, text, cache, false)?;
    finish(&mut index, policy);
    let selected = affected(&index, changed);
    eprintln!(
        "STST indexed {} files, reused {hits}, selected {}",
        index.len(),
        selected.len()
    );
    for (path, entry) in index {
        if selected.contains(&path) {
            results.push(Ok(entry.findings))
        }
    }
    Ok(crate::report(results))
}

pub(crate) mod discovery;
mod symbols;
type Rows = Vec<Result<Vec<Finding>, String>>;

fn save_index(file: &Path, index: &Index) -> Result<(), String> {
    use std::io::Write;
    let mut tmp = tempfile::NamedTempFile::new_in(file.parent().unwrap()).map_err(io)?;
    let bytes = serde_json::to_vec(index).map_err(|e| e.to_string())?;
    tmp.write_all(blake3::hash(&bytes).as_bytes()).map_err(io)?;
    tmp.write_all(&bytes).map_err(io)?;
    tmp.persist(file).map_err(|e| e.to_string())?;
    Ok(())
}

fn build(
    paths: BTreeSet<String>,
    policy: &Policy,
    text: &str,
    cache: Option<&Path>,
    context: bool,
) -> Result<(Index, Rows, usize), String> {
    let mut salt = blake3::Hasher::new();
    // Lookup caches are opportunistic. An explicit lint --cache must still work.
    let cache = match cache {
        Some(dir) => match fs::create_dir_all(dir) {
            Ok(()) => Some(dir),
            Err(_) if context => None,
            Err(e) => return Err(io(e)),
        },
        None => None,
    };
    let file = if let Some(dir) = cache {
        let binary = fs::read(std::env::current_exe().map_err(io)?).map_err(io)?;
        salt.update(&[context as u8]);
        salt.update(blake3::hash(&binary).as_bytes());
        salt.update(blake3::hash(text.as_bytes()).as_bytes());
        Some(dir.join("stst-index-v1.json"))
    } else {
        None
    };
    let old: Index = file
        .as_ref()
        .and_then(|p| fs::read(p).ok())
        .and_then(|data| {
            let (digest, body) = data.split_at_checked(32)?;
            if blake3::hash(body).as_bytes() != digest {
                return None;
            }
            serde_json::from_slice(body).ok()
        })
        .unwrap_or_default();
    let rows: Vec<_> = paths
        .par_iter()
        .map(|path| -> Result<_, String> {
            let source = fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
            let hash = salt
                .clone()
                .update(blake3::hash(path.as_bytes()).as_bytes())
                .update(source.as_bytes())
                .finalize()
                .to_hex()
                .to_string();
            if let Some(hit) = old.get(path).filter(|e| e.hash == hash) {
                return Ok((path.clone(), hit.clone(), true));
            }
            analyze(path, &source, policy, hash, context).map(|entry| (path.clone(), entry, false))
        })
        .collect();
    let mut index = Index::new();
    let mut results = vec![];
    let mut hits = 0;
    for row in rows {
        match row {
            Ok((path, entry, hit)) => {
                hits += usize::from(hit);
                index.insert(path, entry);
            }
            Err(e) => results.push(Err(e)),
        }
    }
    if let Some(file) = file
        && (hits != index.len() || old.len() != hits)
    {
        let saved = save_index(&file, &index);
        if !context {
            saved?;
        }
    }
    Ok((index, results, hits))
}

fn indexed_report(index: Index, mut results: Rows) -> Report {
    let mut counts = BTreeMap::new();
    for (path, entry) in index {
        let language =
            crate::languages::Language::detect(Path::new(&path)).expect("indexed source");
        *counts.entry(language.name().to_owned()).or_default() += 1;
        results.push(Ok(entry.findings));
    }
    let mut report = crate::report(results);
    report.languages = counts;
    report
}

pub(crate) fn project(policy: &Policy, text: &str) -> Result<Report, String> {
    let (mut index, results, _) = build(crate::git::project_sources()?, policy, text, None, false)?;
    finish(&mut index, policy);
    Ok(indexed_report(index, results))
}

pub(crate) fn lookup(
    policy: &Policy,
    text: &str,
    query: &str,
    scope: UtilityScope,
    caller: Option<&str>,
) -> Result<serde_json::Value, String> {
    let paths = crate::git::project_sources()?;
    let cache = if Path::new(".git").is_dir() {
        Path::new(".git/stst-context")
    } else {
        Path::new(".stst-cache")
    };
    let (index, results, hits) = build(paths, policy, text, Some(cache), true)?;
    let errors = crate::report(results).errors;
    if !errors.is_empty() {
        return Err(errors.join("\n"));
    }
    Ok(symbols::overview(
        &index,
        query,
        hits,
        scope,
        12,
        caller.map(|path| (policy, path)),
    ))
}

fn finish(index: &mut Index, policy: &Policy) {
    if policy.cycles() {
        cycles::check(index, policy);
    }
    if policy.tracks_origins() {
        symbols::resolve_traces(index);
    }
    if policy.suggest_duplicates() || policy.tracks_origins() {
        symbols::suggest(index, policy);
    }
}

mod cycles;

#[derive(Serialize, Deserialize, Clone)]
struct Edge {
    target: String,
    line: usize,
    column: usize,
}

fn analyze(
    path: &str,
    source: &str,
    policy: &Policy,
    hash: String,
    context: bool,
) -> Result<Entry, String> {
    if !crate::javascript(Path::new(path)) {
        use crate::languages::{self, Kind};
        let facts = languages::parse(path, source)?;
        let findings = policy.evaluate_facts(path, &facts)?;
        let file = normalized(path);
        let edges = facts
            .iter()
            .filter(|f| f.kind == Kind::Import)
            .map(|f| Edge {
                target: languages::module(&file, &f.text, policy),
                line: f.line,
                column: f.column,
            })
            .collect();
        let symbols = if context {
            symbols::definitions(facts)
        } else {
            Default::default()
        };
        return Ok(Entry {
            hash,
            symbols,
            edges,
            findings,
        });
    }
    lint::analyze(path, source, |ctx| {
        let mut position = lint::Position::default();
        let mut edges = Vec::new();
        for node in ctx.semantic.nodes().iter() {
            let Some(spec) = patterns::dependency(node.kind()) else {
                continue;
            };
            if policy.cycles()
                && !spec.starts_with("./")
                && !spec.starts_with("../")
                && !policy.aliases.keys().any(|prefix| spec.starts_with(prefix))
            {
                continue;
            }
            let (line, column) = if policy.cycles() {
                position.advance(source, node.kind().span().start as usize)
            } else {
                (0, 0)
            };
            edges.push(Edge {
                target: patterns::module_path(ctx.path, spec, &policy.aliases),
                line,
                column,
            });
        }
        let findings = lint::evaluate(ctx, path, policy)?;
        Ok(Entry {
            hash,
            symbols: if context || policy.suggest_duplicates() || policy.tracks_origins() {
                symbols::collect(ctx, policy, &findings)
            } else {
                Default::default()
            },
            edges,
            findings,
        })
    })
}

pub(crate) fn staged(files: &[crate::File], policy: &Policy) -> Report {
    let rows: Vec<_> = files
        .par_iter()
        .map(|file| {
            let source =
                std::str::from_utf8(&file.bytes).map_err(|e| format!("{}: {e}", file.path))?;
            analyze(&file.path, source, policy, String::new(), false)
                .map(|entry| (file.path.clone(), entry))
        })
        .collect();
    let mut index = Index::new();
    let mut results = vec![];
    for row in rows {
        match row {
            Ok((path, entry)) => {
                index.insert(path, entry);
            }
            Err(e) => results.push(Err(e)),
        }
    }
    finish(&mut index, policy);
    indexed_report(index, results)
}

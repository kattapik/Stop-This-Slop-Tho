use crate::{Finding, Policy, Report, lint, rules::patterns};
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
    edges: Vec<String>,
    findings: Vec<Finding>,
}
type Index = BTreeMap<String, Entry>;

fn normalized(path: &str) -> String {
    path.replace('\\', "/").trim_start_matches("./").to_owned()
}

fn affected(index: &Index, changed: &[String]) -> BTreeSet<String> {
    let paths: BTreeMap<_, _> = index.keys().map(|p| (normalized(p), p)).collect();
    let all = || index.keys().cloned().collect();
    if changed.is_empty() {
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
        for edge in &item.edges {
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
    let mut salt = blake3::Hasher::new();
    let file = if let Some(dir) = cache {
        fs::create_dir_all(dir).map_err(io)?;
        let binary = fs::read(std::env::current_exe().map_err(io)?).map_err(io)?;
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
            lint::analyze(path, &source, |ctx| {
                let edges = ctx
                    .semantic
                    .nodes()
                    .iter()
                    .filter_map(|n| patterns::dependency(n.kind()))
                    .map(|s| patterns::module_path(ctx.path, s, &policy.aliases))
                    .collect();
                Ok((
                    path.clone(),
                    Entry {
                        hash,
                        edges,
                        findings: lint::evaluate(ctx, path, policy)?,
                    },
                    false,
                ))
            })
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
        use std::io::Write;
        let mut tmp = tempfile::NamedTempFile::new_in(file.parent().unwrap()).map_err(io)?;
        let bytes = serde_json::to_vec(&index).map_err(|e| e.to_string())?;
        tmp.write_all(blake3::hash(&bytes).as_bytes()).map_err(io)?;
        tmp.write_all(&bytes).map_err(io)?;
        tmp.persist(file).map_err(|e| e.to_string())?;
    }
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

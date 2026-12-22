mod cli;
mod git;
mod index;
mod integrity;
mod languages;
mod lint;
mod overview;
mod policy_files;
mod rules;
mod verify;

use rayon::prelude::*;
use serde::Serialize;
use std::{collections::BTreeSet, fs, path::Path};

pub use cli::run_cli;
pub use lint::{Context, Diagnostic, lint};
pub use rules::{NativeRule, Policy};

#[derive(Debug, Serialize, serde::Deserialize, Clone)]
pub struct Finding {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub severity: Option<String>,
    pub rule: String,
    pub path: String,
    pub line: usize,
    pub column: usize,
    pub reason: String,
    pub fix: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repair: Option<Repair>,
}

#[derive(Debug, Serialize, serde::Deserialize, Clone)]
pub struct Repair {
    pub action: String,
    pub target: String,
    pub expected: String,
    pub observed: Option<String>,
}

struct File {
    path: String,
    bytes: Vec<u8>,
}

#[derive(Serialize)]
pub struct Report {
    pub checked: usize,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub languages: std::collections::BTreeMap<String, usize>,
    pub findings: Vec<Finding>,
    pub errors: Vec<String>,
}

fn javascript(path: &Path) -> bool {
    languages::Language::detect(path) == Some(languages::Language::JavaScript)
}

fn supported(path: &Path) -> bool {
    languages::Language::detect(path).is_some()
}

fn collect(path: &Path, paths: &mut BTreeSet<String>) -> Result<(), String> {
    let error = |e| format!("{}: {e}", path.display());
    let kind = path.symlink_metadata().map_err(error)?.file_type();
    if kind.is_dir() {
        for entry in fs::read_dir(path).map_err(error)? {
            let entry = entry.map_err(error)?;
            let item = entry.path();
            if matches!(
                item.file_name().and_then(|x| x.to_str()),
                Some(".git" | "node_modules")
            ) || (entry.file_type().map_err(error)?.is_dir()
                && (item.join("pyvenv.cfg").is_file()
                    || (item.file_name().is_some_and(|n| n == "target")
                        && item.join("CACHEDIR.TAG").is_file())))
            {
                continue;
            }
            collect(&item, paths)?;
        }
    } else if kind.is_symlink() {
        return Err(format!(
            "{}: use a real file or directory instead of a symlink",
            path.display()
        ));
    } else if supported(path) {
        if !kind.is_file() {
            return Err(format!("{}: expected a regular file", path.display()));
        }
        paths.insert(path.to_str().ok_or("expected UTF-8 path")?.to_owned());
    }
    Ok(())
}

pub fn check_paths(inputs: &[String], policy: &Policy) -> Result<Report, String> {
    if policy.needs_index() {
        return index::check(inputs, policy, "", None, &[]);
    }
    let paths = source_paths(inputs)?;
    run_paths(&paths, policy)
}
fn source_paths(inputs: &[String]) -> Result<BTreeSet<String>, String> {
    let mut paths = BTreeSet::new();
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    for input in inputs {
        let absolute = std::path::absolute(input).map_err(|e| format!("{input}: {e}"))?;
        if absolute
            .components()
            .any(|part| part == std::path::Component::ParentDir)
        {
            return Err(format!(
                "{input}: use a normalized path without parent components"
            ));
        }
        let path = absolute.strip_prefix(&cwd).unwrap_or(&absolute);
        let path = if path.as_os_str().is_empty() {
            Path::new(".")
        } else {
            path
        };
        collect(path, &mut paths)?;
        if !supported(path) && !path.is_dir() {
            return Err(format!("{input}: unsupported source file"));
        }
    }
    if paths.is_empty() {
        return Err("no supported source files found".into());
    }
    Ok(paths)
}
fn run_paths(paths: &BTreeSet<String>, policy: &Policy) -> Result<Report, String> {
    let read = |path: &String| {
        let source = fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
        lint(path, &source, policy)
    };
    Ok(report(if paths.len() == 1 {
        paths.iter().map(read).collect()
    } else {
        paths.par_iter().map(read).collect()
    }))
}

pub fn check_staged(root: &Path, config: Option<&str>) -> Result<Report, String> {
    staged_with_rules(root, config, &[])
}

pub(crate) fn check_staged_all(root: &Path, config: Option<&str>) -> Result<Report, String> {
    let policy = match config {
        Some(path) => policy_files::load(path, |p| git::staged_policy(root, p))?.0,
        None => Policy::default(),
    };
    Ok(index::staged(&git::all_sources(root)?, &policy))
}

fn staged_with_rules(
    root: &Path,
    config: Option<&str>,
    packs: &[(&str, NativeRule)],
) -> Result<Report, String> {
    let (files, mut policy) = git::staged(root, config)?;
    for &(name, check) in packs {
        policy.add_rule(name, check)?;
    }
    if policy.needs_index() || files.iter().any(|f| !javascript(Path::new(&f.path))) {
        return Ok(index::staged(&files, &policy));
    }
    let read = |file: &File| {
        let source = std::str::from_utf8(&file.bytes).map_err(|e| format!("{}: {e}", file.path))?;
        lint(&file.path, source, &policy)
    };
    Ok(report(if files.len() < 2 {
        files.iter().map(read).collect()
    } else {
        files.par_iter().map(read).collect()
    }))
}

fn report(results: Vec<Result<Vec<Finding>, String>>) -> Report {
    let mut findings = Vec::new();
    let mut errors = Vec::new();
    let total = results.len();
    for result in results {
        match result {
            Ok(items) => findings.extend(items),
            Err(error) => errors.push(error),
        }
    }
    findings.sort_unstable_by(|a, b| {
        (&a.path, a.line, a.column, &a.rule).cmp(&(&b.path, b.line, b.column, &b.rule))
    });
    errors.sort();
    Report {
        checked: total - errors.len(),
        languages: Default::default(),
        findings,
        errors,
    }
}

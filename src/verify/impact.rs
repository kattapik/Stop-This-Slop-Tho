use super::{
    graph::{Graph, Workspace},
    references, *,
};
use crate::{File, Finding, git};
use std::collections::{BTreeSet, VecDeque};

fn slash(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

fn relative(p: &Path) -> &Path {
    p.strip_prefix(".").unwrap_or(p)
}

fn typescript(p: &Path) -> bool {
    matches!(
        p.extension().and_then(|s| s.to_str()),
        Some("ts" | "tsx" | "mts" | "cts")
    )
}

fn needs_sources(findings: &[Finding]) -> bool {
    findings.iter().any(|f| {
        f.rule.starts_with("contract/") && f.repair.as_ref().is_some_and(|r| r.target.contains('.'))
    })
}

pub(super) struct Request<'a> {
    pub staged: bool,
    pub changes: Option<&'a [String]>,
    pub focus: &'a [&'a Path],
}

impl Request<'_> {
    // Staged and blocked verification never enter the command scheduler.
    pub fn pending(&self, findings: &[Finding], selection: &str) -> Result<Value> {
        let mut directories = BTreeSet::new();
        let mut initial = vec![];
        let files = if self.staged {
            let sites = needs_sources(findings);
            git::index_files(Path::new("."), |p| {
                if self.changes.is_none() {
                    initial.push(slash(p));
                }
                for parent in p.ancestors().skip(1) {
                    if !directories.insert(parent.to_owned()) {
                        break;
                    }
                }
                !p.components().any(|c| c.as_os_str() == "node_modules")
                    && (matches!(
                        p.file_name().and_then(|n| n.to_str()),
                        Some(
                            "package.json" | "tsconfig.json" | "pnpm-workspace.yaml" | "stst.toml"
                        )
                    ) || sites && typescript(p))
            })?
        } else {
            vec![]
        };
        let workspace = if self.staged {
            Workspace::staged(&files, directories)
        } else {
            Workspace::default()
        };
        let path = Path::new("stst.toml");
        let mut plan = None;
        if workspace.exists(path) {
            let text = workspace.text(path)?;
            if toml::from_str::<toml::Table>(&text)
                .map_err(|e| e.to_string())?
                .contains_key("checks")
            {
                plan = Some(parse_plan(&text)?);
            }
        }
        let graph = Graph::new(plan.as_ref(), &workspace)?;
        let request = Request {
            changes: self
                .changes
                .or_else(|| self.staged.then_some(initial.as_slice())),
            ..*self
        };
        request.analyze(&graph, plan.as_ref(), findings, &files, selection)
    }

    pub fn analyze(
        &self,
        graph: &Graph,
        plan: Option<&Plan>,
        findings: &[Finding],
        index: &[File],
        selection: &str,
    ) -> Result<Value> {
        let paths: BTreeSet<&Path> = self.changes.into_iter().flatten().map(Path::new).collect();
        let seeds: BTreeSet<_> = paths
            .iter()
            .copied()
            .chain(self.focus.iter().map(|p| relative(p)))
            .collect();
        let owner = |p: &Path| {
            p.ancestors()
                .find_map(|a| graph.edges.get_key_value(a).map(|(k, _)| k))
        };
        let providers: BTreeSet<_> = seeds.iter().filter_map(|p| owner(p)).collect();
        let changed_packages: BTreeSet<_> = paths.iter().filter_map(|p| owner(p)).collect();
        let unmapped: Vec<_> = seeds
            .iter()
            .filter(|p| owner(p).is_none())
            .map(|p| slash(p))
            .collect();
        let mut reverse: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for (consumer, deps) in &graph.edges {
            for provider in deps {
                reverse.entry(provider).or_default().push(consumer);
            }
        }
        // Only original input declarations associate a check with a caller.
        // Expanded scheduler inputs also contain the caller's dependencies.
        let mut declared = BTreeMap::<&Path, BTreeMap<_, _>>::new();
        let mut package_checks = BTreeMap::<&Path, BTreeMap<_, _>>::new();
        for (id, check) in plan.into_iter().flat_map(|p| &p.checks) {
            let status = if check.severity == Severity::Off {
                "off"
            } else {
                "not_run"
            };
            for input in &check.inputs {
                let input = relative(input);
                declared.entry(input).or_default().insert(id, status);
                if let Some(root) = owner(input) {
                    package_checks.entry(root).or_default().insert(id, status);
                }
            }
        }
        let checks = |p: &Path, package: bool| {
            let mut rows = if package {
                package_checks.get(p).cloned().unwrap_or_default()
            } else {
                BTreeMap::new()
            };
            for ancestor in p.ancestors() {
                if let Some(ids) = declared.get(ancestor) {
                    rows.extend(ids.iter().map(|(&id, &status)| (id, status)));
                }
            }
            rows
        };
        let mut consumers = vec![];
        for provider in providers {
            let mut visited = BTreeSet::from([provider]);
            let mut queue = VecDeque::from([(provider, vec![slash(provider)], Vec::<&str>::new())]);
            while let Some((parent, path, via)) = queue.pop_front() {
                for &consumer in reverse.get(parent).into_iter().flatten() {
                    if !visited.insert(consumer) {
                        continue;
                    }
                    let mut route = path.clone();
                    route.push(slash(consumer));
                    let mut kinds = via.clone();
                    kinds.push(graph.edge_kind(consumer, parent));
                    consumers.push(json!({
                        "path":route, "via":kinds,
                        "changed":self.changes.map(|_| changed_packages.contains(consumer)),
                        "checks":checks(consumer,true)
                    }));
                    queue.push_back((consumer, route, kinds));
                }
            }
        }
        let files;
        let sources = if !self.staged && needs_sources(findings) {
            files = git::project_sources()?
                .into_iter()
                .filter(|p| typescript(Path::new(p)))
                .map(|path| {
                    let bytes = fs::read(&path).map_err(|e| format!("{path}: {e}"))?;
                    Ok(File { path, bytes })
                })
                .collect::<Result<Vec<_>>>()?;
            &files[..]
        } else {
            index
        };
        let mut usages = vec![];
        for site in references::collect(findings, &graph.names(), sources)? {
            let p = Path::new(&site.path);
            let mut row = json!(site);
            row["changed"] = json!(self.changes.map(|_| paths.contains(p)));
            row["checks"] = json!(checks(p, false));
            row["discovery"] = json!(["stst", "context", "--utility", "--for", site.path]);
            usages.push(row);
        }
        Ok(json!({
            "source": if self.staged {"index"} else {"working_tree"},
            "field_scan": if needs_sources(findings) {"direct_references"} else {"no_field_findings"},
            "selection":selection, "inputs":seeds.iter().map(|p|slash(p)).collect::<Vec<_>>(),
            "unmapped":unmapped, "consumers":consumers, "usages":usages,
            "scope":"Declared package dependencies and direct typed field references only. Check inputs do not prove runtime coverage."
        }))
    }
}

pub(super) fn attach(
    (code, mut report): (u8, Value),
    evidence: Option<Result<Value>>,
) -> (u8, Value) {
    let Some(evidence) = evidence else {
        return (code, report);
    };
    let mut impact = match evidence {
        Ok(v) => v,
        Err(e) => {
            report["status"] = json!("incomplete");
            report["impact"] = json!({"status":"incomplete","reason":e});
            let reason = report["reason"]
                .as_str()
                .map(|s| format!("{s} "))
                .unwrap_or_default();
            report["reason"] = json!(format!("{reason}Impact analysis incomplete: {e}"));
            return (2, report);
        }
    };
    for group in ["consumers", "usages"] {
        for row in impact[group].as_array_mut().into_iter().flatten() {
            for (id, status) in row["checks"].as_object_mut().into_iter().flatten() {
                if let Some(actual) = report["checks"][id]["status"].as_str() {
                    *status = json!(actual);
                }
            }
        }
    }
    report["impact"] = impact;
    (code, report)
}

pub(super) fn print(report: &Value) {
    let impact = &report["impact"];
    let Some(scope) = impact["scope"].as_str() else {
        return;
    };
    let rows = |key: &str| impact[key].as_array().map_or(&[][..], Vec::as_slice);
    let selection = impact["selection"]
        .as_str()
        .unwrap_or_default()
        .replace('_', " ");
    let fields = if impact["field_scan"] == "direct_references" {
        format!("Possible field uses: {}", rows("usages").len())
    } else {
        "No field findings to trace".into()
    };
    println!(
        "Impact ({selection}) | Consumer paths: {} | {fields} | Inputs outside packages: {}",
        rows("consumers").len(),
        rows("unmapped").len()
    );
    for (key, limit) in [("usages", 5), ("consumers", 5)] {
        for row in rows(key).iter().take(limit) {
            let label = if let Some(path) = row["path"].as_array() {
                path.iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" -> ")
            } else {
                let name = row["function"]
                    .as_str()
                    .map(|s| format!(" {s}()"))
                    .unwrap_or_default();
                format!(
                    "{} in {}:{}{}",
                    row["target"].as_str().unwrap_or_default(),
                    row["path"].as_str().unwrap_or_default(),
                    row["line"],
                    name
                )
            };
            let checked = row["checks"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(id, status)| {
                    format!(
                        "{id} {}",
                        status.as_str().unwrap_or("unknown").replace('_', " ")
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            let touched = match row["changed"].as_bool() {
                Some(false) => " (unchanged)",
                Some(true) => " (changed)",
                None => "",
            };
            println!(
                "  {label}{touched} | {}",
                if checked.is_empty() {
                    "no declared check"
                } else {
                    &checked
                }
            );
        }
        if rows(key).len() > limit {
            println!("  +{} more {key} (--json)", rows(key).len() - limit);
        }
    }
    println!("  {scope}");
    if !rows("usages").is_empty() {
        println!(
            "  Find existing helpers in the working tree with stst context --utility --for <caller>"
        );
    }
}

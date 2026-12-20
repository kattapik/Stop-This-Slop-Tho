use super::{Finding, Index, Policy, normalized};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn check(index: &mut Index, policy: &Policy) {
    let mut files = BTreeMap::new();
    for path in index.keys() {
        let file = normalized(path);
        let stem = file.rsplit_once('.').unwrap().0;
        files.entry(stem.to_owned()).or_insert(path);
        files.insert(file, path);
    }
    let mut done = BTreeSet::new();
    let mut active = BTreeMap::new();
    let mut findings = vec![];
    for start in index.keys() {
        if done.contains(start) {
            continue;
        }
        let mut stack = vec![(start, index[start].edges.iter())];
        active.insert(start, 0);
        while let Some((path, edges)) = stack.last_mut() {
            let Some(edge) = edges.next() else {
                done.insert(*path);
                active.remove(*path);
                stack.pop();
                continue;
            };
            let Some(&target) = files
                .get(&edge.target)
                .or_else(|| files.get(&format!("{}/index", edge.target)))
            else {
                continue;
            };
            if done.contains(target) {
                continue;
            }
            if let Some(&pos) = active.get(target) {
                let source = (*path).clone();
                let chain = stack[pos..]
                    .iter()
                    .map(|(file, _)| normalized(file))
                    .chain([normalized(target)])
                    .collect::<Vec<_>>()
                    .join(" -> ");
                findings.push(Finding {
                    path: source,
                    line: edge.line,
                    column: edge.column,
                    severity: None,
                    rule: "architecture/no-cycles".into(),
                    reason: format!("Circular dependency: {chain}"),
                    fix: "Remove this dependency or move the shared code to a separate module."
                        .into(),
                    repair: None,
                });
            } else {
                active.insert(target, stack.len());
                stack.push((target, index[target].edges.iter()));
            }
        }
    }
    policy.apply_levels(&mut findings);
    for finding in findings {
        index.get_mut(&finding.path).unwrap().findings.push(finding);
    }
}

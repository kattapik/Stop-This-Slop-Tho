mod contracts;
mod declared;
pub(crate) use declared::Inventory;
mod inventory;
pub(crate) use inventory::{is_test_file, member_path, suppressions};
pub(crate) use semantics::canonical;
mod policy;
mod semantics;

pub(crate) fn validate_plan(base: &str, candidate: &str) -> Result<(), String> {
    let prior = git::base_plan(base)?;
    if !policy::plan_changes(&prior, candidate)?.is_empty() {
        return Err("plan differs from the trusted checks, restore the base plan and retry".into());
    }
    Ok(())
}

use crate::{Finding, Report, git, lint};
use std::path::Path;

pub(super) fn relevant(path: &str) -> bool {
    crate::javascript(Path::new(path)) || policy::protected(path)
}

fn compare(change: &git::Change, inventories: &[Inventory]) -> Result<Vec<Finding>, String> {
    let path = &change.path;
    let decode = |bytes: &Option<Vec<u8>>| -> Result<String, String> {
        String::from_utf8(bytes.clone().unwrap_or_default())
            .map_err(|_| format!("{path}: expected UTF-8"))
    };
    let old = decode(&change.before)?;
    let new = decode(&change.after)?;
    let mut out = vec![];
    if policy::protected(path) {
        policy::check(
            path,
            change.before.as_ref().map(|_| old.as_str()),
            change.after.as_ref().map(|_| new.as_str()),
            &mut out,
        )?;
    }
    if crate::javascript(Path::new(path)) {
        inventory::check(path, &old, &new, &mut out)?;
    }
    for rule in inventories.iter().filter(|rule| rule.matches(path)) {
        rule.check(&old, &new, &mut out)
            .map_err(|e| format!("{path}: {e}"))?;
    }
    lint::render(path, &new, out)
}

fn pair_file_renames(changes: &mut Vec<git::Change>, inventories: &[Inventory]) {
    let mut groups = std::collections::BTreeMap::<_, (Vec<usize>, Vec<usize>)>::new();
    for (i, change) in changes.iter().enumerate() {
        let path = Path::new(&change.path);
        let Some(file) = path.file_name().and_then(|x| x.to_str()) else {
            continue;
        };
        let Some((_, suffix)) = file.split_once('.') else {
            continue;
        };
        let scopes: Vec<_> = inventories
            .iter()
            .enumerate()
            .filter_map(|(i, rule)| rule.matches(&change.path).then_some(i))
            .collect();
        if (scopes.is_empty()
            && !(crate::javascript(path) && inventory::is_test_file(&change.path)))
            || policy::protected(&change.path)
        {
            continue;
        }
        let (bytes, deleted) = match (&change.before, &change.after) {
            (Some(bytes), None) => (bytes, true),
            (None, Some(bytes)) => (bytes, false),
            _ => continue,
        };
        let key = (
            path.parent().map(Path::to_owned),
            suffix.to_owned(),
            scopes,
            *blake3::hash(bytes).as_bytes(),
        );
        let pair = groups.entry(key).or_default();
        if deleted {
            pair.0.push(i)
        } else {
            pair.1.push(i)
        }
    }
    let mut removed = std::collections::BTreeSet::new();
    for (old, new) in groups.into_values() {
        if let ([a], [b]) = (old.as_slice(), new.as_slice()) {
            changes[*b].before = changes[*a].before.take();
            removed.insert(changes[*a].path.clone());
        }
    }
    changes.retain(|change| !removed.contains(&change.path));
}

pub(super) fn check(base: &str, staged: bool) -> Result<(String, Report), String> {
    let mut changes = git::changes(Path::new("."), base, staged)?;
    Ok((
        changes.commit,
        inspect_changes(&mut changes.files, &changes.inventories),
    ))
}

pub(crate) fn inspect_changes(changes: &mut Vec<git::Change>, inventories: &[Inventory]) -> Report {
    pair_file_renames(changes, inventories);
    crate::report(
        changes
            .iter()
            .map(|change| compare(change, inventories))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn rules(path: &str, base: &str, next: &str) -> Vec<String> {
        let change = git::Change {
            path: path.into(),
            before: Some(base.as_bytes().to_vec()),
            after: Some(next.as_bytes().to_vec()),
        };
        compare(&change, &[])
            .unwrap()
            .into_iter()
            .map(|f| f.rule)
            .collect()
    }
    #[test]
    fn suppression_limits_can_only_decrease_in_a_trusted_plan() {
        let plan = "[suppressions.api]\nno-explicit-any=2\n[suppressions.web]\nno-explicit-any=1";
        assert!(rules("stst.toml", plan, &plan.replace("=2", "=1")).is_empty());
        assert_eq!(
            rules("stst.toml", plan, &plan.replace("=2", "=3")),
            ["policy/protected-change"]
        );
    }

    #[test]
    fn suppressions_and_test_modifiers_are_syntax_aware() {
        for modifier in [
            "it.only",
            "test.skip",
            "describe.only",
            "xit",
            "fit",
            "test['skip']",
            "test.todo",
        ] {
            let code = format!("{modifier}('case',()=>{{}})");
            assert_eq!(rules("file.spec.ts", "", &code), ["test/execution-bypass"]);
            assert!(rules("file.spec.ts", &code, &code).is_empty());
        }
        for directive in [
            "@ts-ignore",
            "eslint-disable-next-line no-console",
            "oxlint-disable",
            "istanbul ignore next",
        ] {
            let comment = format!("// {directive}\nconst n=1;");
            assert_eq!(rules("app.ts", "", &comment), ["policy/suppression"]);
            assert!(rules("app.ts", &comment, "const n=1;").is_empty());
        }
        assert!(
            rules(
                "file.spec.ts",
                "",
                "const text='test.skip() // @ts-ignore'; // it.only()"
            )
            .is_empty()
        );
    }
    #[test]
    fn comparison_is_scoped_to_case_and_literal() {
        let base = "it('a',()=>expect(n).toBe(1));it('b',()=>{});";
        for candidate in [
            "it('a',()=>expect(1).toBe(1));it('b',()=>{});",
            "it('a',()=>{});it('b',()=>expect(n).toBe(1));",
            "it('a',()=>expect(n).toBe(2));it('b',()=>{});",
            "it('a',()=>expect(n).toBeDefined());it('b',()=>{});",
        ] {
            assert_eq!(rules("a.test.js", base, candidate), ["test/assertion-lost"])
        }
        assert!(rules("a.test.js", base, &base.replace("toBe(1)", "toBe( 1 )")).is_empty());
        assert!(rules("a.test.js", &base.replace("toBe(1)", "toBeDefined()"), base).is_empty());
    }
    #[test]
    fn policy_limits_and_scripts() {
        let plan = "[checks.api]\nseverity='ratchet'\nbaseline=2";
        assert_eq!(
            rules("stst.toml", plan, &plan.replace("=2", "=3")),
            ["policy/protected-change"]
        );
        assert!(rules("stst.toml", plan, &plan.replace("=2", "=1")).is_empty());
        let pkg = r#"{"version":"1","scripts":{"test":"jest"},"jest":{"coverageThreshold":{"global":{"lines":90}}}}"#;
        for next in [
            pkg.replace("90", "50"),
            pkg.replace(":\"jest\"", ":\"true\""),
        ] {
            assert_eq!(
                rules("package.json", pkg, &next),
                ["policy/protected-change"]
            )
        }
        assert!(rules("package.json", pkg, &pkg.replace('1', "2")).is_empty());
    }
}

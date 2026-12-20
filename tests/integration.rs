use std::fs;
use stst::{Policy, check_paths};

#[test]
fn mixed_workspace_applies_one_policy_in_stable_order() {
    let dir = tempfile::tempdir().unwrap();
    for (name, text) in [
        ("b.tsx", "const x = <b>{value!}</b>;"),
        ("a.js", "debugger; const k='legacy';"),
        ("c.mts", "type T = any;"),
        ("guide.md", "debugger;"),
    ] {
        fs::write(dir.path().join(name), text).unwrap();
    }
    let policy: Policy = toml::from_str("forbidden_literals = ['legacy']").unwrap();
    let report = check_paths(&[dir.path().to_str().unwrap().into()], &policy).unwrap();
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert_eq!(report.checked, 3);
    assert_eq!(
        report
            .findings
            .iter()
            .map(|f| f.rule.as_str())
            .collect::<Vec<_>>(),
        [
            "no-debugger",
            "forbidden-literal",
            "no-non-null-assertion",
            "no-explicit-any"
        ]
    );
}

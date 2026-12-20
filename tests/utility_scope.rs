mod support;

use serde_json::Value;
use std::{fs, path::Path, process::Command};
use support::cli;

fn write(root: &Path, path: &str, source: &str) {
    let file = root.join(path);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, source).unwrap();
}

fn row<'a>(overview: &'a Value, name: &str) -> &'a Value {
    overview["utility"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == name)
        .unwrap_or_else(|| panic!("missing {name}: {overview}"))
}

#[test]
fn utility_discovery_does_not_count_test_importers_as_production_reuse() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "src/math.ts",
        "export const offset = (a, b) => (a - 1) * b",
    );
    write(
        root,
        "src/query.ts",
        "import {offset} from './math'; offset(1, 2)",
    );
    write(
        root,
        "src/query.int-spec.ts",
        "import {offset} from './math'; offset(1, 2); offset(2, 3)",
    );
    write(
        root,
        "src/fixtures/offset.ts",
        "export const fixtureOffset = (a, b) => (a - 1) * b",
    );
    for path in ["test", "tests", "__tests__", "e2e", "test-utils"] {
        write(
            root,
            &format!("{path}/cases.ts"),
            "import {fixtureOffset} from '../src/fixtures/offset'; fixtureOffset(1, 2)",
        );
    }
    write(
        root,
        "src/query.spec.ts",
        "import {offset} from './math'; offset(1, 2)",
    );

    let production = cli(root, &["context", "--utility"], 0);
    assert_eq!(production["index"]["matches"], 1);
    let offset = row(&production, "offset");
    assert_eq!(offset["consumers"], 1);
    assert_eq!(offset["test_consumers"], 2);
    assert_eq!(offset["recommended"], false);
    assert_eq!(offset["example"], "src/query.ts");

    let tests = cli(root, &["context", "--utility", "fixture", "--tests"], 0);
    assert_eq!(tests["index"]["matches"], 1);
    let fixture = row(&tests, "fixtureOffset");
    assert_eq!(fixture["consumers"], 0);
    assert_eq!(fixture["test_consumers"], 5);
    assert_eq!(fixture["recommended"], true);
    assert_eq!(fixture["example"], "__tests__/cases.ts");

    let screen = Command::new(env!("CARGO_BIN_EXE_stst"))
        .current_dir(root)
        .args(["context", "--utility", "offset"])
        .output()
        .unwrap();
    assert!(screen.status.success(), "{screen:?}");
    let screen = String::from_utf8(screen.stdout).unwrap();
    assert!(screen.contains("Imported by 1 file"), "{screen}");
    assert!(screen.contains("Also imported by 2 test files"), "{screen}");
    cli(root, &["context", "--tests"], 2);
}

#[test]
fn production_duplicate_suggestions_ignore_test_utility_candidates_and_sites() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "stst.toml",
        "[levels]\n'reuse/duplicate-logic'='warn'",
    );
    write(
        root,
        "test-utils/offset.ts",
        "export const fixtureOffset = (p, n) => (p - 1) * n",
    );
    write(root, "query.ts", "const offset = (p - 1) * n");
    assert_eq!(cli(root, &["verify"], 0)["findings"], serde_json::json!([]));

    write(
        root,
        "math.ts",
        "export const sharedOffset = (p, n) => (p - 1) * n",
    );
    write(root, "query.spec.ts", "const offset = (p - 1) * n");

    let report = cli(root, &["verify"], 0);
    let findings = report["findings"].as_array().unwrap();
    assert_eq!(findings.len(), 1, "{report}");
    assert_eq!(findings[0]["rule"], "reuse/duplicate-logic");
    assert_eq!(findings[0]["path"], "query.ts");
    assert!(
        findings[0]["fix"]
            .as_str()
            .unwrap()
            .contains("sharedOffset")
    );
}

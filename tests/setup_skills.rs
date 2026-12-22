mod support;

use std::{fs, path::Path};
use support::cli;

#[test]
fn bundled_skills_round_trip_without_changing_project_instructions() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let setup = ["setup", "skills"];
    let preview = cli(root, &["setup", "skills", "--dry-run"], 0);
    assert_eq!(preview["status"], "preview");
    assert_eq!(preview["files"].as_array().unwrap().len(), 3);
    assert!(!root.join(".agents").exists());
    let installed = cli(root, &setup, 0);
    assert!(!root.join(".claude").exists());
    assert!(!root.join("AGENTS.md").exists());
    for name in ["stst-mode", "stst-review", "stst-correct"] {
        let relative = format!("skills/{name}/SKILL.md");
        let file = root.join(".agents").join(&relative);
        let source = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(relative))
            .unwrap()
            .replace("\r\n", "\n");
        assert_eq!(fs::read_to_string(&file).unwrap(), source);
        let (header, body) = source
            .strip_prefix("---\n")
            .unwrap()
            .split_once("\n---\n")
            .unwrap();
        let meta: serde_json::Value = serde_yaml_ng::from_str(header).unwrap();
        assert_eq!(meta["name"], name);
        assert!(!meta["description"].as_str().unwrap().is_empty());
        assert!(body.contains("stst context") && body.contains("stst verify"));
        assert!(
            preview["files"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f["block"] == source)
        );
        fs::write(file, source.replace('\n', "\r\n")).unwrap();
    }
    assert!(
        installed["files"]
            .as_array()
            .unwrap()
            .iter()
            .all(|f| f["action"] == "create")
    );
    assert!(
        cli(root, &setup, 0)["files"]
            .as_array()
            .unwrap()
            .iter()
            .all(|f| f["action"] == "unchanged")
    );
    let extra = root.join(".agents/skills/stst-mode/team.md");
    fs::write(&extra, "team").unwrap();
    cli(root, &["setup", "skills", "--remove", "--dry-run"], 0);
    assert!(extra.with_file_name("SKILL.md").exists());
    for _ in 0..2 {
        cli(root, &["setup", "skills", "--remove"], 0);
    }
    assert!(!extra.with_file_name("SKILL.md").exists());
    assert_eq!(fs::read_to_string(extra).unwrap(), "team");
    assert!(!root.join(".agents/skills/stst-review").exists());
}

#[test]
fn claude_detection_and_conflicts_are_checked_before_writes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let all = cli(root, &["setup", "skills", "--all", "--dry-run"], 0);
    assert_eq!(all["files"].as_array().unwrap().len(), 6);
    let claude = root.join("CLAUDE.md");
    fs::write(&claude, "team").unwrap();
    let setup = ["setup", "skills"];
    let installed = cli(root, &setup, 0);
    assert_eq!(installed["files"].as_array().unwrap().len(), 6);
    assert_eq!(fs::read_to_string(&claude).unwrap(), "team");
    fs::remove_file(claude).unwrap();
    let conflict = root.join(".claude/skills/stst-correct/SKILL.md");
    let first = root.join(".agents/skills/stst-mode/SKILL.md");
    fs::write(&conflict, "custom").unwrap();
    cli(root, &["setup", "skills", "--remove"], 2);
    assert!(first.exists());
    fs::remove_file(&first).unwrap();
    let error = cli(root, &setup, 2);
    assert!(error["reason"].as_str().unwrap().contains("stst-correct"));
    assert!(!first.exists());
    assert_eq!(fs::read_to_string(conflict).unwrap(), "custom");
}

#[cfg(any(unix, windows))]
#[test]
fn linked_skill_directories_cannot_redirect_setup() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let link = dir.path().join(".agents");
    #[cfg(unix)]
    std::os::unix::fs::symlink(outside.path(), &link).unwrap();
    #[cfg(windows)]
    assert!(
        std::process::Command::new("cmd")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(&link)
            .arg(outside.path())
            .output()
            .unwrap()
            .status
            .success()
    );
    cli(dir.path(), &["setup", "skills"], 2);
    assert!(!outside.path().join("skills").exists());
}

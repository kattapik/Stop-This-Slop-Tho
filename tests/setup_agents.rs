mod support;

use std::{fs, process::Command};
use support::cli;

#[test]
fn preview_setup_repeat_and_remove_preserve_team_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let agents = root.join("AGENTS.md");
    let claude = root.join("CLAUDE.md");
    let gemini = root.join("GEMINI.md");
    let original = "\u{feff}# Team\r\n\r\nKeep this instruction.";
    let linked = "# Claude\n@./AGENTS.md\n";
    fs::write(&agents, original).unwrap();
    fs::write(&claude, linked).unwrap();
    let preview = cli(root, &["setup", "agents", "--all", "--dry-run"], 0);
    assert_eq!(preview["status"], "preview");
    assert_eq!(preview["files"][1]["action"], "linked");
    assert!(!gemini.exists());
    assert_eq!(fs::read_to_string(&agents).unwrap(), original);
    let setup = ["setup", "agents", "--all"];
    let first = cli(root, &setup, 0);
    assert_eq!(first["files"][0]["action"], "append");
    let installed = fs::read_to_string(&agents).unwrap();
    assert!(installed.starts_with(original));
    assert!(!installed.replace("\r\n", "").contains('\n'));
    for command in [
        "stst context <file>",
        "stst context --utility --for <file>",
        "stst verify",
    ] {
        assert_eq!(installed.matches(command).count(), 1);
    }
    let second = cli(root, &setup, 0);
    assert_eq!(second["files"][0]["action"], "unchanged");
    assert_eq!(fs::read_to_string(&agents).unwrap(), installed);
    assert_eq!(fs::read_to_string(&claude).unwrap(), linked);
    assert_eq!(
        fs::read_to_string(&gemini)
            .unwrap()
            .matches("@AGENTS.md")
            .count(),
        1
    );
    cli(root, &["setup", "agents", "--remove", "--dry-run"], 0);
    assert!(gemini.exists());
    assert_eq!(fs::read_to_string(&agents).unwrap(), installed);
    for _ in 0..2 {
        cli(root, &["setup", "agents", "--remove"], 0);
    }
    assert_eq!(fs::read_to_string(&agents).unwrap(), original);
    assert_eq!(fs::read_to_string(&claude).unwrap(), linked);
    assert!(!gemini.exists());
}

#[test]
fn default_detects_local_agents_and_preserves_subsequent_edits() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join(".gemini")).unwrap();
    fs::write(root.join("GEMINI.md"), "").unwrap();
    let setup = ["setup", "agents"];
    let output = Command::new(env!("CARGO_BIN_EXE_stst"))
        .current_dir(root)
        .args(setup)
        .output()
        .unwrap();
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("AGENTS.md  create") && text.contains("GEMINI.md  append"));
    assert!(!root.join("CLAUDE.md").exists());
    assert!(!root.join("stst.toml").exists());
    let file = root.join("AGENTS.md");
    let mut contents = fs::read_to_string(&file).unwrap();
    contents.push_str("Team notes\n");
    fs::write(&file, contents).unwrap();
    cli(root, &["setup", "agents", "--remove"], 0);
    assert_eq!(fs::read_to_string(file).unwrap(), "Team notes\n");
    assert_eq!(fs::read(root.join("GEMINI.md")).unwrap(), b"");
}

#[test]
fn invalid_or_edited_targets_stop_before_writing_other_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for args in [
        &["setup", "agents", "--unknown"][..],
        &["setup", "global"],
        &["setup", "agents", "--all", "--all"],
    ] {
        cli(root, args, 2);
    }
    let file = root.join("GEMINI.md");
    fs::write(&file, "<!-- stst:agents end -->").unwrap();
    cli(root, &["setup", "agents", "--all"], 2);
    assert!(!root.join("AGENTS.md").exists());
    assert!(!root.join("CLAUDE.md").exists());
    fs::write(&file, "Keep me").unwrap();
    cli(root, &["setup", "agents", "--all"], 0);
    let changed = fs::read_to_string(&file)
        .unwrap()
        .replace("@AGENTS.md", "Team edit");
    fs::write(&file, &changed).unwrap();
    cli(root, &["setup", "agents", "--remove"], 2);
    assert_eq!(fs::read_to_string(file).unwrap(), changed);
    assert!(root.join("CLAUDE.md").exists());
    assert!(root.join("AGENTS.md").exists());
}

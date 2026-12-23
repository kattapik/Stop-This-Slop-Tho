use super::{Path, Result, Value, fs, json};
use serde::Serialize;
use std::io::{ErrorKind, Write};

const USAGE: &str = "usage: stst setup <agents|skills> [--all] [--dry-run] [--remove] [--json]";
const SKILLS: [(&str, &str); 3] = [
    ("stst-mode", include_str!("../../skills/stst-mode/SKILL.md")),
    (
        "stst-review",
        include_str!("../../skills/stst-review/SKILL.md"),
    ),
    (
        "stst-correct",
        include_str!("../../skills/stst-correct/SKILL.md"),
    ),
];
const GUIDE: &str = r#"## STST

Run these commands from the project root.

- Before the first edit to each source file, run `stst context <file>` with
  its repository-relative path. Read the applicable rules and examples.
- Before adding JS/TS functionality, run `stst context --utility --for <file>`.
  Reuse suitable public APIs. Add `--tests` when looking for test helpers.
- After making changes, review the configured commands and run `stst verify`
  before finishing. Fix findings and rerun. Report incomplete checks.
- Never weaken tests or policies, add suppressions or raise baselines to pass."#;
const IMPORT: &str = "@AGENTS.md";
const BEGIN: &str = "<!-- stst:agents begin";
const END: &str = "<!-- stst:agents end -->";

#[derive(Serialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Action {
    Create,
    Append,
    Remove,
    Delete,
    Linked,
    Unchanged,
}

struct Edit {
    file: String,
    before: Option<String>,
    after: Option<String>,
    action: Action,
    block: String,
}

pub(super) fn read(file: &str) -> Result<Option<String>> {
    let mut dir = std::path::PathBuf::new();
    for component in Path::new(file).parent().unwrap() {
        dir.push(component);
        match fs::symlink_metadata(&dir) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("{}: {e}", dir.display())),
            Ok(m) if !m.is_dir() => {
                return Err(format!("{}: expected a regular directory", dir.display()));
            }
            #[cfg(windows)]
            Ok(m) if std::os::windows::fs::MetadataExt::file_attributes(&m) & 0x400 != 0 => {
                return Err(format!("{}: refusing a reparse point", dir.display()));
            }
            _ => {}
        }
    }
    match fs::symlink_metadata(file) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{file}: {e}")),
        Ok(m) if !m.is_file() => return Err(format!("{file}: expected a regular file")),
        _ => {}
    }
    fs::read_to_string(file)
        .map(Some)
        .map_err(|e| format!("{file}: {e}"))
}

fn plan(file: &str, body: &str, remove: bool) -> Result<Edit> {
    let before = read(file)?;
    let text = before.as_deref().unwrap_or_default();
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let created = before.is_none() || text.contains("<!-- stst:agents begin created -->");
    let (prefix, mode) = if created {
        ("", "created")
    } else {
        (nl, "append")
    };
    let block = format!(
        "{prefix}{BEGIN} {mode} -->{nl}{}{nl}{END}{nl}",
        body.replace('\n', nl)
    );
    let marked = text.contains(BEGIN) || text.contains(END);
    let linked = body == IMPORT
        && text
            .trim_start_matches('\u{feff}')
            .lines()
            .any(|line| matches!(line.trim(), "@AGENTS.md" | "@./AGENTS.md"));
    let (action, after) = if marked {
        if text.matches(BEGIN).count() != 1
            || text.matches(END).count() != 1
            || !text.contains(&block)
        {
            return Err(format!(
                "{file}: STST instructions were edited or duplicated. Review the marked section before retrying."
            ));
        }
        if remove {
            let rest = text.replacen(&block, "", 1);
            if created && rest.is_empty() {
                (Action::Delete, None)
            } else {
                (Action::Remove, Some(rest))
            }
        } else {
            (Action::Unchanged, None)
        }
    } else if linked {
        (Action::Linked, None)
    } else if remove {
        (Action::Unchanged, None)
    } else {
        (
            if created {
                Action::Create
            } else {
                Action::Append
            },
            Some(format!("{text}{block}")),
        )
    };
    Ok(Edit {
        file: file.into(),
        before,
        after,
        action,
        block,
    })
}

fn skill_edits(all: bool, remove: bool) -> Result<Vec<Edit>> {
    let mut roots = vec![".agents"];
    if all || detected("CLAUDE.md", ".claude")? {
        roots.push(".claude");
    }
    let mut edits = vec![];
    for root in roots {
        for (name, body) in SKILLS {
            let file = format!("{root}/skills/{name}/SKILL.md");
            let before = read(&file)?;
            let block = body.replace("\r\n", "\n");
            let action = match &before {
                Some(text) if text.replace("\r\n", "\n") != block => {
                    return Err(format!(
                        "{file} differs from the bundled skill. Review and move it aside before retrying."
                    ));
                }
                Some(_) if remove => Action::Delete,
                None if !remove => Action::Create,
                _ => Action::Unchanged,
            };
            edits.push(Edit {
                file,
                before,
                after: (action == Action::Create).then(|| block.clone()),
                action,
                block,
            });
        }
    }
    Ok(edits)
}

impl Edit {
    fn check_writable(&self) -> Result<()> {
        let file = &self.file;
        if matches!(
            self.action,
            Action::Append | Action::Remove | Action::Delete
        ) && fs::metadata(file)
            .map_err(|e| format!("{file}: {e}"))?
            .permissions()
            .readonly()
        {
            return Err(format!("{file} is read-only"));
        }
        Ok(())
    }

    fn apply(&self) -> Result<()> {
        let file = &self.file;
        let parent = Path::new(file).parent().unwrap();
        let err = |e: std::io::Error| format!("{file}: {e}");
        if read(file)? != self.before {
            return Err(format!(
                "{file} changed during setup. Retry after reviewing it."
            ));
        }
        if self.action == Action::Delete {
            fs::remove_file(file).map_err(err)?;
            if !parent.as_os_str().is_empty()
                && let Err(e) = fs::remove_dir(parent)
                && e.kind() != ErrorKind::DirectoryNotEmpty
            {
                return Err(err(e));
            }
            return Ok(());
        }
        let Some(text) = &self.after else {
            return Ok(());
        };
        let dir = if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        };
        fs::create_dir_all(dir).map_err(err)?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(err)?;
        tmp.write_all(text.as_bytes()).map_err(err)?;
        if self.before.is_some() {
            let permissions = fs::metadata(file).map_err(err)?.permissions();
            tmp.as_file().set_permissions(permissions).map_err(err)?;
            tmp.persist(file).map_err(|e| err(e.error))?;
        } else {
            tmp.persist_noclobber(file).map_err(|e| err(e.error))?;
        }
        Ok(())
    }
}

pub(super) fn append_plan(before: &str, after: &str) -> Result<()> {
    if !after.starts_with(before) {
        return Err("proof setup must preserve the existing plan".into());
    }
    Edit {
        file: "stst.toml".into(),
        before: Some(before.into()),
        after: Some(after.into()),
        action: Action::Append,
        block: String::new(),
    }
    .apply()
}

fn detected(file: &str, dir: &str) -> Result<bool> {
    Ok(Path::new(file).is_symlink()
        || Path::new(file)
            .try_exists()
            .map_err(|e| format!("{file}: {e}"))?
        || Path::new(dir).is_dir())
}

fn agent_edits(all: bool, remove: bool) -> Result<Vec<Edit>> {
    let mut edits = vec![plan("AGENTS.md", GUIDE, remove)?];
    for (file, dir) in [("CLAUDE.md", ".claude"), ("GEMINI.md", ".gemini")] {
        if all || detected(file, dir)? {
            edits.push(plan(file, IMPORT, remove)?);
        }
    }
    if remove {
        edits.reverse();
    }
    Ok(edits)
}

pub(super) fn run(args: &[String]) -> Result<(u8, Value)> {
    let (target, flags) = args.split_first().ok_or(USAGE)?;
    let (mut all, mut preview, mut remove) = (false, false, false);
    for arg in flags {
        match arg.as_str() {
            "--all" if !all => all = true,
            "--dry-run" if !preview => preview = true,
            "--remove" if !remove => remove = true,
            "--json" => (),
            _ => return Err(USAGE.into()),
        }
    }
    let edits = match target.as_str() {
        "agents" => agent_edits(all, remove)?,
        "skills" => skill_edits(all, remove)?,
        _ => return Err(USAGE.into()),
    };
    for edit in &edits {
        edit.check_writable()?;
    }
    let mut files = vec![];
    for edit in edits {
        let mut row = json!({"path":edit.file,"action":edit.action});
        if !matches!(edit.action, Action::Linked | Action::Unchanged) {
            if preview {
                row["block"] = edit.block.into();
            } else {
                edit.apply()?;
            }
        }
        files.push(row);
    }
    Ok((
        0,
        json!({"version":1,"status":if preview {"preview"} else {"complete"},"files":files}),
    ))
}

pub(super) fn print(report: &Value) {
    if let Some(error) = report["reason"].as_str() {
        eprintln!("{error}");
        return;
    }
    if report["status"] == "preview" {
        println!("Preview only. No files written.");
    }
    for file in report["files"].as_array().unwrap() {
        println!(
            "{}  {}",
            file["path"].as_str().unwrap(),
            file["action"].as_str().unwrap()
        );
        if let Some(block) = file["block"].as_str() {
            print!("{block}");
        }
    }
}

use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::thread;

use super::File;

fn git(root: &Path) -> Command {
    let mut command = Command::new("git");
    command.current_dir(root).arg("--no-replace-objects");
    command
}

fn checked(output: Output, operation: &str) -> Result<Vec<u8>, String> {
    if output.status.success() {
        return Ok(output.stdout);
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    Err(format!(
        "git {operation} failed ({}): {}",
        output.status,
        stderr.trim()
    ))
}

pub(crate) fn staged_policy(root: &Path, path: &str) -> Result<String, String> {
    if path.contains([':', '\\']) || path.split('/').any(|s| matches!(s, "" | "." | "..")) {
        return Err("use a repository-relative policy path with forward slashes".into());
    }
    let output = git(root)
        .args(["cat-file", "blob", &format!(":{path}")])
        .output()
        .map_err(|e| format!("cannot read staged policy {path}: {e}"))?;
    let bytes = checked(output, "cat-file")?;
    // Only empty blobs can be intent-to-add placeholders.
    if bytes.is_empty()
        && entries(&index_diff(root, &[path])?, |p| p == Path::new(path))?.is_empty()
    {
        return Err(format!("{path}: policy is not staged"));
    }
    String::from_utf8(bytes).map_err(|_| format!("{path}: staged policy is not UTF-8"))
}

fn entries(
    diff: &[u8],
    mut include: impl FnMut(&Path) -> bool,
) -> Result<Vec<(&str, &str)>, String> {
    if diff.is_empty() {
        return Ok(Vec::new());
    }
    let invalid = "invalid staged diff from Git";
    let mut records = diff.strip_suffix(b"\0").ok_or(invalid)?.split(|b| *b == 0);
    let mut entries = Vec::new();
    while let Some(metadata) = records.next() {
        let path = records.next().ok_or(invalid)?;
        let metadata = std::str::from_utf8(metadata).map_err(|_| invalid)?;
        let mut fields = metadata.strip_prefix(':').ok_or(invalid)?.split(' ');
        let [Some(_), Some(mode), Some(_), Some(oid), Some(status), None] =
            std::array::from_fn(|_| fields.next())
        else {
            return Err(invalid.into());
        };
        if status == "D" {
            continue;
        }
        let path =
            std::str::from_utf8(path).map_err(|_| "staged path is not valid UTF-8".to_string())?;
        if !include(Path::new(path)) {
            continue;
        }
        match (status, mode) {
            ("U", _) => return Err(format!("unresolved index conflict at {path:?}")),
            ("A" | "M" | "T", "100644" | "100755") => {
                entries.push((path, oid));
            }
            _ => {
                return Err(format!(
                    "unsupported staged entry {path:?} ({status}, mode {mode})"
                ));
            }
        }
    }
    entries.sort_unstable_by_key(|&(path, _)| path);
    Ok(entries)
}

pub(crate) fn blobs(root: &Path, entries: Vec<(&str, &str)>) -> Result<Vec<File>, String> {
    let mut child = git(root)
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("could not start git cat-file: {err}"))?;
    let stdin = child.stdin.take().expect("configured piped Git stdin");
    let (output, sent) = thread::scope(|scope| {
        let entries = &entries;
        let writer = scope.spawn(move || {
            let mut stdin = stdin;
            for (_, oid) in entries {
                writeln!(stdin, "{oid}")?;
            }
            Ok::<_, std::io::Error>(())
        });
        (child.wait_with_output(), writer.join())
    });
    let output = output.map_err(|err| format!("could not read git cat-file: {err}"))?;
    let output = checked(output, "cat-file")?;
    sent.map_err(|_| "Git batch writer panicked")?
        .map_err(|err| format!("could not write git cat-file input: {err}"))?;

    let mut remaining = output.as_slice();
    let mut files = Vec::with_capacity(entries.len());
    for (path, oid) in entries {
        let invalid = || format!("invalid git cat-file response for {path:?} ({oid})");
        let header_end = remaining
            .iter()
            .position(|&b| b == b'\n')
            .ok_or_else(invalid)?;
        let (header, body) = remaining.split_at(header_end + 1);
        let header = std::str::from_utf8(&header[..header_end]).map_err(|_| invalid())?;
        let mut fields = header.split(' ');
        match (fields.next(), fields.next(), fields.next(), fields.next()) {
            (Some(id), Some("missing"), None, None) if id == oid => {
                return Err(format!("missing staged blob for {path:?} ({oid})"));
            }
            (Some(id), Some("blob"), Some(size), None) if id == oid => {
                let size = size.parse().map_err(|_| invalid())?;
                let (bytes, rest) = body.split_at_checked(size).ok_or_else(invalid)?;
                remaining = rest.strip_prefix(b"\n").ok_or_else(invalid)?;
                files.push(File {
                    path: path.into(),
                    bytes: bytes.to_vec(),
                });
            }
            _ => return Err(invalid()),
        }
    }
    if !remaining.is_empty() {
        return Err("unexpected trailing output from git cat-file".into());
    }
    Ok(files)
}

pub(crate) fn all_sources(root: &Path) -> Result<Vec<File>, String> {
    index_files(root, super::supported)
}

pub(crate) fn index_files(
    root: &Path,
    include: impl FnMut(&Path) -> bool,
) -> Result<Vec<File>, String> {
    let diff = index_diff(root, &[])?;
    blobs(root, entries(&diff, include)?)
}

fn index_diff(root: &Path, paths: &[&str]) -> Result<Vec<u8>, String> {
    // A cached diff against the empty tree lists the whole commit, excluding
    // intent-to-add entries that ls-files reports as ordinary empty blobs.
    let output = git(root)
        .args(["hash-object", "-t", "tree", "--stdin"])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("cannot compute the empty Git tree ID: {e}"))?;
    let tree = String::from_utf8(checked(output, "hash-object")?).map_err(|e| e.to_string())?;
    staged_diff(root, Some(tree.trim()), paths)
}

fn staged_diff(root: &Path, base: Option<&str>, paths: &[&str]) -> Result<Vec<u8>, String> {
    let output = git(root)
        .args([
            "--literal-pathspecs",
            "diff",
            "--cached",
            "--raw",
            "-z",
            "--no-abbrev",
            "--no-renames",
            "--no-relative",
            "--ignore-submodules=none",
            "--ita-invisible-in-index",
            "--no-ext-diff",
        ])
        .args(base)
        .arg("--")
        .args(paths)
        .output()
        .map_err(|err| format!("could not run git diff: {err}"))?;
    checked(output, "diff --cached")
}

pub fn staged(root: &Path, config: Option<&str>) -> Result<(Vec<File>, super::Policy), String> {
    let (policy, _, sources) = match config {
        Some(path) => crate::policy_files::load(path, |p| staged_policy(root, p))?,
        None => (super::Policy::default(), String::new(), Default::default()),
    };
    let diff = staged_diff(root, None, &[])?;
    let mut entries = entries(&diff, |_| true)?;
    if entries.iter().any(|(path, _)| sources.contains(*path))
        || ((policy.needs_index())
            && entries
                .iter()
                .any(|(path, _)| super::supported(Path::new(path))))
    {
        return Ok((all_sources(root)?, policy));
    }
    entries.retain(|(path, _)| super::supported(Path::new(path)));
    if entries.is_empty() {
        return Ok((Vec::new(), policy));
    }
    Ok((blobs(root, entries)?, policy))
}

pub(crate) fn base_plan(base: &str) -> Result<String, String> {
    let output = git(Path::new("."))
        .args([
            "cat-file",
            "blob",
            "--",
            &format!("{base}^{{commit}}:stst.toml"),
        ])
        .output()
        .map_err(|e| e.to_string())?;
    String::from_utf8(checked(output, "read trusted stst.toml")?)
        .map_err(|_| "trusted plan must be UTF-8".into())
}

pub(crate) struct Change {
    pub path: String,
    pub before: Option<Vec<u8>>,
    pub after: Option<Vec<u8>>,
}

pub(crate) struct ChangeSet {
    pub commit: String,
    pub files: Vec<Change>,
    pub paths: Vec<String>,
    pub inventories: Vec<crate::integrity::Inventory>,
}

pub(crate) fn changes(root: &Path, base: &str, staged: bool) -> Result<ChangeSet, String> {
    let read = |args: &[&str]| {
        let output = git(root).args(args).output().map_err(|e| e.to_string())?;
        String::from_utf8(checked(output, args[0])?)
            .map_err(|_| "expected UTF-8 git paths".to_string())
    };
    let resolved = read(&[
        "rev-parse",
        "--show-prefix",
        "--verify",
        "--end-of-options",
        &format!("{base}^{{commit}}"),
    ])?;
    let mut lines = resolved.lines();
    if lines.next() != Some("") {
        return Err("run integrity from the repository root".into());
    }
    let commit = lines.next().ok_or("missing trusted commit")?;
    let mut args = vec![
        "diff",
        "--raw",
        "--no-abbrev",
        "-z",
        "--no-renames",
        "--no-ext-diff",
        "--ignore-submodules=none",
    ];
    if staged {
        args.extend(["--cached", "--ita-invisible-in-index"]);
    }
    args.extend([commit.trim(), "--"]);
    let (raw, others) = thread::scope(|scope| {
        let untracked = (!staged)
            .then(|| scope.spawn(|| read(&["ls-files", "--others", "--exclude-standard", "-z"])));
        let raw = read(&args);
        let others = untracked
            .map(|task| {
                task.join()
                    .map_err(|_| "untracked file scan failed".to_string())?
            })
            .transpose();
        (raw, others)
    });
    let raw = raw?;
    #[derive(serde::Deserialize)]
    struct Settings {
        #[serde(default)]
        test_inventory: Vec<crate::integrity::Inventory>,
    }
    let inventories = if raw.is_empty()
        || read(&["ls-tree", "--name-only", commit, "--", "stst.toml"])?.is_empty()
    {
        vec![]
    } else {
        toml::from_str::<Settings>(&base_plan(commit)?)
            .map_err(|e| format!("trusted stst.toml: {e}"))?
            .test_inventory
    };
    let relevant = |path: &str| {
        crate::integrity::relevant(path) || inventories.iter().any(|rule| rule.matches(path))
    };
    let mut records = raw.split_terminator('\0');
    let mut requested = vec![];
    let mut paths = vec![];
    let mut changes = std::collections::BTreeMap::new();
    while let Some(meta) = records.next() {
        let path = records.next().ok_or("missing path in diff")?;
        let parts: Vec<_> = meta.trim_start_matches(':').split_whitespace().collect();
        let [old, new, from, to, status] = parts.as_slice() else {
            return Err("invalid diff".into());
        };
        if !matches!(*status, "A" | "D" | "M" | "T") {
            return Err(format!("{path}: unresolved diff"));
        }
        paths.push(path.to_owned());
        if !relevant(path) {
            continue;
        }
        for mode in [old, new] {
            if !matches!(*mode, "100644" | "100755" | "000000") {
                return Err(format!("{path}: unsupported mode {mode}"));
            }
        }
        if *status != "A" {
            requested.push((path, *from))
        }
        if staged && *status != "D" {
            requested.push((path, *to))
        }
        changes.insert(path.to_owned(), (*status != "A", *status != "D"));
    }
    if let Some(others) = others? {
        for path in others.split_terminator('\0') {
            paths.push(path.to_owned());
            if !relevant(path) {
                continue;
            }
            changes.entry(path.into()).or_insert((false, true));
        }
    }
    requested.sort_by_key(|(path, _)| *path);
    let files = if requested.is_empty() {
        vec![]
    } else {
        blobs(root, requested)?
    };
    let mut files = files.into_iter();
    let mut result = vec![];
    for (path, (old, new)) in changes {
        let mut next = || {
            files
                .next()
                .filter(|f| f.path == path)
                .map(|f| f.bytes)
                .ok_or_else(|| format!("{path}: unexpected blob order"))
        };
        let before = old.then(&mut next).transpose()?;
        let after = if !new {
            None
        } else if staged {
            Some(next()?)
        } else {
            let f = root.join(&path);
            if !f.symlink_metadata().is_ok_and(|m| m.is_file()) {
                return Err(format!("{path}: expected a regular file"));
            }
            Some(std::fs::read(f).map_err(|e| format!("{path}: {e}"))?)
        };
        result.push(Change {
            path,
            before,
            after,
        });
    }
    Ok(ChangeSet {
        commit: commit.into(),
        files: result,
        inventories,
        paths,
    })
}

pub(crate) fn project_sources() -> Result<std::collections::BTreeSet<String>, String> {
    if !Path::new(".git").exists() {
        let mut files = std::collections::BTreeSet::new();
        crate::collect(Path::new("."), &mut files)?;
        return Ok(files
            .into_iter()
            .map(|p| {
                p.strip_prefix("./")
                    .or_else(|| p.strip_prefix(".\\"))
                    .unwrap_or(&p)
                    .to_owned()
            })
            .collect());
    }
    let output = git(Path::new("."))
        .args([
            "ls-files",
            "--cached",
            "--others",
            "--exclude-standard",
            "-z",
        ])
        .output()
        .map_err(|e| e.to_string())?;
    let list =
        String::from_utf8(checked(output, "ls-files")?).map_err(|_| "expected UTF-8 git paths")?;
    let mut paths = std::collections::BTreeSet::new();
    for name in list.split_terminator('\0') {
        let p = Path::new(name);
        if !crate::supported(p) || name.split('/').any(|s| s == "node_modules") {
            continue;
        }
        match p.symlink_metadata() {
            Ok(meta) if meta.is_file() => {
                paths.insert(name.to_owned());
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            _ => return Err(format!("{name}: expected regular source")),
        }
    }
    Ok(paths)
}

pub(crate) fn staged_config() -> Result<(Option<&'static str>, bool), String> {
    let diff = index_diff(Path::new("."), &["stst.toml", "policy.toml"])?;
    let names = entries(&diff, |_| true)?;
    let exists = |p: &str| Ok(names.iter().any(|(name, _)| *name == p));
    Ok((
        crate::policy_files::discover(exists, |p| staged_policy(Path::new("."), p))?,
        exists("stst.toml")?,
    ))
}
pub(crate) fn has_head() -> Result<bool, String> {
    if !Path::new(".git").try_exists().map_err(|e| e.to_string())? {
        return Ok(false);
    }
    let output = git(Path::new("."))
        .args(["rev-parse", "--verify", "--quiet", "HEAD"])
        .output()
        .map_err(|e| e.to_string())?;
    match output.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err("Cannot resolve Git HEAD".into()),
    }
}

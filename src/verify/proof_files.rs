use super::{BTreeMap, Path, PathBuf, Result, fs, valid};
use crate::{File, git};
use std::{
    collections::BTreeSet,
    io::{ErrorKind, Seek, Write},
    process::Command,
};

pub(super) type Files = BTreeMap<PathBuf, Vec<u8>>;

pub(super) fn normalize(path: &Path) -> Result<PathBuf> {
    let path = path.strip_prefix(".").unwrap_or(path);
    let invalid =
        || format!("invalid proof input {path:?}, use an explicit repository-relative path");
    if !valid(path) {
        return Err(invalid());
    }
    for part in path.iter() {
        let name = part.to_str().ok_or_else(invalid)?;
        if name.eq_ignore_ascii_case(".git")
            || name.contains([':', '\\', '\0'])
            || cfg!(windows) && windows_alias(name)
        {
            return Err(invalid());
        }
    }
    Ok(path.components().collect())
}

fn windows_alias(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    name.ends_with([' ', '.'])
        || matches!(
            stem.as_str(),
            "GIT~1" | "CON" | "NUL" | "PRN" | "AUX" | "CONIN$" | "CONOUT$"
        )
        || ["COM", "LPT"].iter().any(|prefix| {
            stem.strip_prefix(prefix)
                .is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit())
        })
}

// A base file and a current directory can each be valid in isolation but
// collide when combined into a single test tree.
pub(super) fn validate_paths(files: &Files) -> Result<()> {
    let mut seen = BTreeMap::new();
    for path in files.keys() {
        normalize(path)?;
        for part in path.ancestors().filter(|p| !p.as_os_str().is_empty()) {
            let entry = (part, part == path);
            if let Some(previous) = seen.insert(part.to_string_lossy().to_lowercase(), entry) {
                if previous != entry {
                    return Err(format!(
                        "conflicting proof paths {:?} and {part:?}",
                        previous.0
                    ));
                }
                break;
            }
        }
    }
    Ok(())
}

fn roots(inputs: &[PathBuf]) -> Result<BTreeSet<PathBuf>> {
    if inputs.is_empty() {
        return Err("declare at least one proof input".into());
    }
    inputs.iter().map(|p| normalize(p)).collect()
}

// Include ancestors so that a link or gitlink above an input cannot masquerade
// as a missing file on one side of a comparison.
fn relevant(path: &Path, inputs: &BTreeSet<PathBuf>) -> bool {
    path.ancestors().any(|p| inputs.contains(p)) || inputs.iter().any(|p| p.starts_with(path))
}

fn from_blobs(blobs: Vec<File>, inputs: &BTreeSet<PathBuf>) -> Result<Files> {
    let mut files = Files::new();
    for file in blobs {
        let path = normalize(Path::new(&file.path))?;
        if file.path.contains('\\')
            || inputs.iter().any(|p| p != &path && p.starts_with(&path))
            || files.insert(path, file.bytes).is_some()
        {
            return Err(format!("invalid or conflicting Git path {:?}", file.path));
        }
    }
    validate_paths(&files)?;
    Ok(files)
}

pub(super) fn staged(inputs: &[PathBuf]) -> Result<Files> {
    let inputs = roots(inputs)?;
    let files = git::index_files(Path::new("."), |p| relevant(p, &inputs))?;
    from_blobs(files, &inputs)
}

pub(super) fn base(commit: &str, inputs: &[PathBuf]) -> Result<Files> {
    let inputs = roots(inputs)?;
    if !matches!(commit.len(), 40 | 64) || !commit.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("expected a resolved base commit".into());
    }
    let output = Command::new("git")
        .args([
            "--no-replace-objects",
            "ls-tree",
            "-rz",
            "--full-tree",
            commit,
            "--",
        ])
        .output()
        .map_err(|e| format!("cannot enumerate trusted files: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "git ls-tree: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let text = std::str::from_utf8(&output.stdout).map_err(|_| "expected UTF-8 Git paths")?;
    let mut entries = Vec::new();
    for entry in text.split_terminator('\0') {
        let (header, path) = entry.split_once('\t').ok_or("invalid Git tree entry")?;
        if !relevant(Path::new(path), &inputs) {
            continue;
        }
        let mut fields = header.split(' ');
        match (fields.next(), fields.next(), fields.next()) {
            (Some("100644" | "100755"), Some("blob"), Some(oid)) => entries.push((path, oid)),
            _ => {
                return Err(format!(
                    "expected a regular file in the trusted tree at {path:?}"
                ));
            }
        }
    }
    from_blobs(git::blobs(Path::new("."), entries)?, &inputs)
}

pub(super) fn metadata(path: &Path) -> Result<Option<fs::Metadata>> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    #[cfg(windows)]
    if std::os::windows::fs::MetadataExt::file_attributes(&meta) & 0x400 != 0 {
        return Err(format!("{}: refusing a reparse point", path.display()));
    }
    if !meta.is_dir() && !meta.is_file() {
        return Err(format!(
            "{}: expected a regular file or directory",
            path.display()
        ));
    }
    Ok(Some(meta))
}

pub(super) fn current(inputs: &[PathBuf]) -> Result<Files> {
    let inputs = roots(inputs)?;
    let list = Command::new("git")
        .args([
            "ls-files",
            "--cached",
            "--others",
            "--exclude-standard",
            "-z",
        ])
        .output()
        .map_err(|e| e.to_string())?;
    if !list.status.success() {
        return Err(format!(
            "git ls-files: {}",
            String::from_utf8_lossy(&list.stderr).trim()
        ));
    }
    let mut files = Files::new();
    let mut directories = BTreeSet::new();
    let paths = std::str::from_utf8(&list.stdout).map_err(|_| "expected UTF-8 Git paths")?;
    'file: for name in paths.split_terminator('\0') {
        if !relevant(Path::new(name), &inputs) {
            continue;
        }
        let path = normalize(Path::new(name))?;
        let mut dir = PathBuf::new();
        for part in path.parent().unwrap().iter() {
            dir.push(part);
            if !directories.contains(&dir) {
                match metadata(&dir)? {
                    None => continue 'file,
                    Some(m) if m.is_dir() => {
                        directories.insert(dir.clone());
                    }
                    _ => return Err(format!("{}: expected a directory", dir.display())),
                }
            }
        }
        let Some(meta) = metadata(&path)? else {
            continue;
        };
        if !meta.is_file() || !path.ancestors().any(|p| inputs.contains(p)) {
            return Err(format!(
                "{}: expected a regular proof input",
                path.display()
            ));
        }
        let bytes = fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if files.insert(path, bytes).is_some() {
            return Err(format!("conflicting Git entries at {name:?}"));
        }
    }
    normalize_line_endings(&mut files)?;
    validate_paths(&files)?;
    Ok(files)
}

fn hash_objects(args: &[&str], paths: &[String]) -> Result<Vec<String>> {
    let mut input = tempfile::tempfile().map_err(|e| e.to_string())?;
    input
        .write_all((paths.join("\n") + "\n").as_bytes())
        .and_then(|_| input.rewind())
        .map_err(|e| e.to_string())?;
    let out = Command::new("git")
        .arg("hash-object")
        .args(args)
        .arg("--stdin-paths")
        .stdin(input)
        .output()
        .map_err(|e| e.to_string())?;
    let ids: Vec<_> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::to_owned)
        .collect();
    if !out.status.success() || ids.len() != paths.len() {
        return Err(format!(
            "git hash-object: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(ids)
}

// Base files come from Git blobs. When Git would store a CRLF checkout file
// with LF, compare that form, or an untouched file would look edited.
fn normalize_line_endings(files: &mut Files) -> Result<()> {
    let mut candidates: Vec<_> = files
        .iter()
        .filter(|(path, bytes)| {
            bytes.windows(2).any(|w| w == b"\r\n") && !path.to_string_lossy().contains('\n')
        })
        .map(|(path, _)| path.clone())
        .collect();
    if candidates.is_empty() {
        return Ok(());
    }
    let out = Command::new("git")
        .args(["ls-files", "--eol", "-z"])
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(format!(
            "git ls-files --eol: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    // Git leaves a file alone when its stored version already contains CRLF.
    let text = String::from_utf8_lossy(&out.stdout);
    let stored: BTreeSet<_> = text
        .split_terminator('\0')
        .filter_map(|row| row.split_once('\t'))
        .filter(|(info, _)| info.starts_with("i/crlf") || info.starts_with("i/mixed"))
        .map(|(_, path)| PathBuf::from(path))
        .collect();
    candidates.retain(|p| !stored.contains(p));
    if candidates.is_empty() {
        return Ok(());
    }
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut converted = Vec::new();
    let mut copies = Vec::new();
    for (i, path) in candidates.iter().enumerate() {
        let source = &files[path];
        let bytes: Vec<u8> = source
            .iter()
            .enumerate()
            .filter(|(i, b)| **b != b'\r' || source.get(i + 1) != Some(&b'\n'))
            .map(|(_, b)| *b)
            .collect();
        let copy = dir.path().join(i.to_string());
        fs::write(&copy, &bytes).map_err(|e| e.to_string())?;
        copies.push(copy.to_string_lossy().into_owned());
        converted.push(bytes);
    }
    let paths: Vec<_> = candidates
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    let stored = hash_objects(&[], &paths)?;
    let plain = hash_objects(&["--no-filters"], &copies)?;
    for (i, (path, bytes)) in candidates.into_iter().zip(converted).enumerate() {
        if stored[i] == plain[i] {
            files.insert(path, bytes);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_inputs_are_normalized_and_select_whole_path_components() {
        let roots = roots(&["./src".into(), "tests/one.js".into()]).unwrap();
        assert!(relevant(Path::new("src/file with spaces.js"), &roots));
        assert!(relevant(Path::new("tests"), &roots));
        assert!(!relevant(Path::new("src-old/file.js"), &roots));
        assert!(!relevant(Path::new("tests/two.js"), &roots));
        for p in [
            "",
            ".",
            "./",
            "../src",
            "/src",
            "src/../other",
            "C:/root",
            "docs/.GIT/config",
            "file:stream",
        ] {
            assert!(normalize(Path::new(p)).is_err(), "{p}");
        }
    }

    #[test]
    fn overlays_reject_file_directory_and_case_collisions() {
        for other in ["src", "Src/other.js", "src/PAGE.js"] {
            let files = Files::from([("src/page.js".into(), vec![]), (other.into(), vec![])]);
            assert!(validate_paths(&files).is_err(), "{other}");
        }
        let files = Files::from([
            ("src/page.js".into(), vec![]),
            ("src/other.js".into(), vec![]),
        ]);
        validate_paths(&files).unwrap();
    }

    #[test]
    fn capture_preserves_binary_inputs_and_rejects_a_file_above_a_root() {
        let inputs = roots(&["cases".into(), "src/lib.rs".into()]).unwrap();
        let blob = |path: &str| File {
            path: path.into(),
            bytes: vec![0, 10, 13, 255],
        };
        let path = "cases/one file.bin";
        let files = from_blobs(vec![blob(path)], &inputs).unwrap();
        assert_eq!(files[Path::new(path)], [0, 10, 13, 255]);
        assert!(from_blobs(vec![blob("src")], &inputs).is_err());
        assert!(from_blobs(vec![blob(path), blob(path)], &inputs).is_err());
    }
}

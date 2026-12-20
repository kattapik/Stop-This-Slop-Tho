use super::*;
use std::{io::Write, process::Command};
use walkdir::WalkDir;

pub(super) struct Snapshot {
    pub root: PathBuf,
    pub stats: Value,
    index: blake3::Hash,
    _lock: fs::File,
    _temporary: Option<tempfile::TempDir>,
}

fn git(args: &[&str]) -> Result<Vec<u8>> {
    let out = Command::new("git")
        .args(args)
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned());
    }
    Ok(out.stdout)
}
const LIST: &[&str] = &["ls-files", "--stage", "--full-name", "-z"];

impl Snapshot {
    pub fn validate(&self) -> Result<()> {
        if blake3::hash(&git(LIST)?) != self.index {
            return Err("Git index changed during type checking, rerun".into());
        }
        Ok(())
    }
}

fn entries(raw: &[u8]) -> Result<BTreeMap<&str, &str>> {
    let mut entries = BTreeMap::new();
    for line in std::str::from_utf8(raw)
        .map_err(|_| "expected UTF-8 index paths")?
        .split_terminator('\0')
    {
        let (header, path) = line.split_once('\t').ok_or("invalid index record")?;
        let mut parts = header.split(' ');
        let (Some("100644" | "100755"), Some(oid), Some("0")) =
            (parts.next(), parts.next(), parts.next())
        else {
            return Err(format!("expected a regular, merged index entry: {path}"));
        };
        if !valid(Path::new(path))
            || path.contains(['\\', ':'])
            || path
                .split('/')
                .any(|s| s.is_empty() || s == "." || s.eq_ignore_ascii_case(".git"))
        {
            return Err(format!("invalid index path {path}"));
        }
        entries.insert(path, oid);
    }
    Ok(entries)
}

fn directory(path: &Path) -> std::io::Result<()> {
    if let Err(e) = fs::create_dir(path)
        && e.kind() != std::io::ErrorKind::AlreadyExists
    {
        return Err(e);
    }
    if !path.symlink_metadata()?.is_dir() {
        return Err(std::io::Error::other("expected a real cache directory"));
    }
    Ok(())
}

type Manifest = BTreeMap<String, (String, String)>;

fn sync(base: &Path, root: &Path, entries: &BTreeMap<&str, &str>) -> std::io::Result<Value> {
    let file = base.join("manifest.json");
    let mut manifest: Manifest = fs::read(&file)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let previous_len = manifest.len();
    let mut present = vec![];
    // Only touch paths found under our private checkout, never paths supplied by the manifest.
    for item in WalkDir::new(root).min_depth(1).contents_first(true) {
        let item = item?;
        let path = item.path();
        if item.file_type().is_dir() {
            if fs::read_dir(path)?.next().is_none() {
                fs::remove_dir(path)?;
            }
        } else if item.file_type().is_file() {
            let name = path
                .strip_prefix(root)
                .unwrap()
                .to_str()
                .ok_or_else(|| std::io::Error::other("invalid cache path"))?
                .replace(std::path::MAIN_SEPARATOR, "/");
            if entries.contains_key(name.as_str()) {
                present.push(name)
            } else {
                fs::remove_file(path)?
            }
        } else {
            return Err(std::io::Error::other(
                "unexpected link or special file in staged cache",
            ));
        }
    }
    let verified = present
        .par_iter()
        .filter(|name| {
            manifest.get(name.as_str()).is_some_and(|(oid, hash)| {
                oid == entries[name.as_str()]
                    && fs::read(root.join(name))
                        .is_ok_and(|bytes| blake3::hash(&bytes).to_hex().as_str() == hash)
            })
        })
        .collect::<std::collections::BTreeSet<_>>();
    manifest.retain(|name, _| verified.contains(name));
    let dirty = entries
        .iter()
        .filter(|(name, _)| !manifest.contains_key(**name))
        .map(|(&name, &oid)| (name, oid))
        .collect::<Vec<_>>();
    for batch in dirty.chunks(256) {
        let files =
            crate::git::blobs(Path::new("."), batch.to_vec()).map_err(std::io::Error::other)?;
        let rows = files
            .into_par_iter()
            .map(|f| -> std::io::Result<_> {
                let path = root.join(&f.path);
                fs::create_dir_all(path.parent().unwrap())?;
                // Never truncate a pre-existing hard link. The manifest is published last.
                if path.try_exists()? {
                    fs::remove_file(&path)?;
                }
                fs::File::create_new(&path)?.write_all(&f.bytes)?;
                let oid = entries[f.path.as_str()].to_owned();
                Ok((f.path, (oid, blake3::hash(&f.bytes).to_hex().to_string())))
            })
            .collect::<std::io::Result<Vec<_>>>()?;
        manifest.extend(rows);
    }
    if !dirty.is_empty() || manifest.len() != previous_len {
        let mut tmp = tempfile::NamedTempFile::new_in(base)?;
        serde_json::to_writer(&mut tmp, &manifest)?;
        tmp.persist(file)?;
    }
    Ok(json!({"reused":verified.len(),"written":dirty.len()}))
}

pub(super) fn prepare() -> Result<Snapshot> {
    if !git(&["rev-parse", "--show-prefix"])?
        .iter()
        .all(u8::is_ascii_whitespace)
    {
        return Err("run staged type checks at the repository root".into());
    }
    let io = |e: std::io::Error| format!("staged cache: {e}");
    let temporary = if Path::new(".git").symlink_metadata().map_err(io)?.is_dir() {
        None
    } else {
        Some(tempfile::tempdir_in(".").map_err(io)?)
    };
    let base = temporary.as_ref().map_or_else(
        || PathBuf::from(".git/stst-index-v1"),
        |d| d.path().to_owned(),
    );

    directory(&base).map_err(io)?;
    let lock = fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(base.join("lock"))
        .map_err(io)?;
    lock.lock().map_err(io)?;
    let root = base.join("tree");
    directory(&root).map_err(io)?;
    let raw = git(LIST)?;
    let entries = entries(&raw)?;
    let mut stats = sync(&base, &root, &entries).map_err(io)?;
    stats["persistent"] = json!(temporary.is_none());
    Ok(Snapshot {
        root,
        stats,
        index: blake3::hash(&raw),
        _lock: lock,
        _temporary: temporary,
    })
}

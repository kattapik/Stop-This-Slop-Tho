use super::*;
use std::collections::BTreeSet;

pub(super) fn collect(p: &Path, files: &mut BTreeSet<PathBuf>) -> std::io::Result<()> {
    let meta = p.symlink_metadata()?;
    if meta.is_file() {
        files.insert(p.to_owned());
    } else if meta.is_dir() {
        for entry in fs::read_dir(p)? {
            collect(&entry?.path(), files)?
        }
    } else {
        return Err(std::io::Error::other("expected regular file or directory"));
    }
    Ok(())
}

pub(super) fn digest(path: &str, text: &str, id: &str, c: &Check) -> Result<String> {
    digest_with(path, text, id, c, |_, _| {})
}

pub(super) fn digest_with(
    path: &str,
    text: &str,
    id: &str,
    c: &Check,
    mut retain: impl FnMut(PathBuf, Vec<u8>),
) -> Result<String> {
    if fs::read_to_string(path).as_deref().ok() != Some(text) {
        return Err("plan changed, restart verification".into());
    }
    let mut h = blake3::Hasher::new();
    let mut add = |b: &[u8]| {
        h.update(&(b.len() as u64).to_le_bytes());
        h.update(b);
    };
    for s in [path, text, id, env!("CARGO_PKG_VERSION")] {
        add(s.as_bytes())
    }
    for p in [std::env::current_dir(), std::env::current_exe()] {
        add(p.map_err(|e| e.to_string())?.as_os_str().as_encoded_bytes())
    }
    let env: BTreeMap<_, _> = std::env::vars_os().collect();
    for (k, v) in env {
        add(k.as_encoded_bytes());
        add(v.as_encoded_bytes())
    }
    let mut files = BTreeSet::new();
    for p in &c.inputs {
        collect(p, &mut files).map_err(|e| format!("{}: {e}", p.display()))?
    }
    if files.is_empty() {
        return Err(format!("{id}: no input files"));
    }
    for f in files {
        add(f.as_os_str().as_encoded_bytes());
        let bytes = fs::read(&f).map_err(|e| format!("{}: {e}", f.display()))?;
        add(&bytes);
        retain(f, bytes);
    }
    Ok(h.finalize().to_hex().to_string())
}

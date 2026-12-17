//! Source files: download with checksum, cache, extraction.

use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Command,
};

/// `$MIAU_CACHE`, else `/var/cache/miau` when it can be created, else `~/.cache/miau`.
pub fn cache_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("MIAU_CACHE") {
        return d.into();
    }
    let system = PathBuf::from("/var/cache/miau");
    if fs::create_dir_all(&system).is_ok() {
        return system;
    }
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| "/tmp".into());
    home.join(".cache/miau")
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut f = File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            return Ok(hex(&h.finalize()));
        }
        h.update(&buf[..n]);
    }
}

/// File name a URL is stored under: its last path segment.
pub fn basename(url: &str) -> Result<String, String> {
    let path = url.split(['?', '#']).next().unwrap_or("");
    let name = path.rsplit('/').next().unwrap_or("");
    if name.is_empty() || name == "." || name == ".." {
        return Err(format!("cannot derive a file name from {url}"));
    }
    Ok(name.to_string())
}

/// Returns the cached file for `url`, downloading it first if needed. The sha256 must match.
pub fn fetch(url: &str, sha256: &str) -> Result<PathBuf, String> {
    let name = basename(url)?;
    let dir = cache_dir().join("sources").join(sha256);
    let file = dir.join(&name);
    if file.is_file() && sha256_file(&file).map_err(|e| e.to_string())? == sha256 {
        return Ok(file);
    }
    fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    eprintln!("==> downloading {url}");
    let part = dir.join(format!("{name}.part"));
    let result = download(url, &part, sha256);
    if result.is_err() {
        let _ = fs::remove_file(&part);
    }
    result?;
    fs::rename(&part, &file).map_err(|e| e.to_string())?;
    Ok(file)
}

fn download(url: &str, part: &Path, sha256: &str) -> Result<(), String> {
    let mut resp = ureq::get(url).call().map_err(|e| format!("{url}: {e}"))?;
    let mut reader = resp.body_mut().as_reader();
    let mut out = File::create(part).map_err(|e| e.to_string())?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = reader.read(&mut buf).map_err(|e| format!("{url}: {e}"))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        out.write_all(&buf[..n]).map_err(|e| e.to_string())?;
    }
    let got = hex(&h.finalize());
    if got != sha256 {
        return Err(format!("{url}: sha256 mismatch (expected {sha256}, got {got})"));
    }
    Ok(())
}

pub fn is_archive(name: &str) -> bool {
    [".tar", ".tar.gz", ".tgz", ".tar.xz", ".txz", ".tar.bz2", ".tbz2", ".tar.zst"]
        .iter()
        .any(|e| name.ends_with(e))
}

/// Extracts with the system `tar`, which detects the compression by itself.
pub fn extract(archive: &Path, dest: &Path) -> Result<(), String> {
    let st = Command::new("tar").arg("-xf").arg(archive).arg("-C").arg(dest).status().map_err(|e| format!("tar: {e}"))?;
    if st.success() { Ok(()) } else { Err(format!("tar failed on {}", archive.display())) }
}

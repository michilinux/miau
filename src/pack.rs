//! Packaging (design 5.7, 3.2): post-process `$pkgdir`, build the manifests, write the `.pur`.

use crate::{recipe::Recipe, source::hex};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeSet, HashMap},
    fs::{self, File},
    io::Read,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

const ZSTD_LEVEL: i32 = 19;

fn walk(dir: &Path, out: &mut Vec<(PathBuf, fs::Metadata)>) -> Result<(), String> {
    let mut kids: Vec<_> = fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?.flatten().map(|e| e.path()).collect();
    kids.sort();
    for p in kids {
        let md = fs::symlink_metadata(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        let is_dir = md.is_dir();
        out.push((p.clone(), md));
        if is_dir {
            walk(&p, out)?;
        }
    }
    Ok(())
}

fn head(path: &Path, n: usize) -> Vec<u8> {
    let mut b = vec![0u8; n];
    let got = File::open(path).and_then(|mut f| f.read(&mut b)).unwrap_or(0);
    b.truncate(got);
    b
}

fn is_elf(h: &[u8]) -> bool {
    h.starts_with(b"\x7fELF")
}

/// Executables and shared objects (ET_EXEC, ET_DYN), little endian.
fn is_strippable(h: &[u8]) -> bool {
    is_elf(h) && h.len() >= 18 && h[5] == 1 && matches!(h[16], 2 | 3)
}

/// Remove `.la` and `info/dir`, strip, and report build-directory leaks. Returns warnings.
pub fn postprocess(pkgdir: &Path, strip: bool, build_root: &str) -> Result<Vec<String>, String> {
    let mut warnings = vec![];
    let _ = fs::remove_file(pkgdir.join("usr/share/info/dir"));
    let mut all = vec![];
    walk(pkgdir, &mut all)?;
    let mut files = vec![];
    for (p, md) in all {
        if md.is_file() && p.extension().is_some_and(|e| e == "la") {
            fs::remove_file(&p).map_err(|e| e.to_string())?;
        } else if md.is_file() {
            files.push((p, md));
        }
    }
    let mut stripped: HashMap<(u64, u64), PathBuf> = HashMap::new();
    for (p, md) in &files {
        let rel = p.strip_prefix(pkgdir).unwrap_or(p).display().to_string();
        let h = head(p, 4096);
        if strip && is_strippable(&h) {
            let key = (md.dev(), md.ino());
            if let Some(first) = stripped.get(&key) {
                // Hard link of a file already stripped: stripping rewrites the inode, so relink.
                fs::remove_file(p).and_then(|_| fs::hard_link(first, p)).map_err(|e| format!("{rel}: {e}"))?;
                continue;
            }
            let mode = md.permissions().mode();
            let _ = fs::set_permissions(p, fs::Permissions::from_mode(mode | 0o200));
            match Command::new("strip").arg("--strip-unneeded").arg(p).status() {
                Ok(s) if s.success() => {}
                _ => warnings.push(format!("strip failed on {rel}")),
            }
            let _ = fs::set_permissions(p, fs::Permissions::from_mode(mode));
            stripped.insert(key, p.clone());
        } else if !is_elf(&h) && !h.contains(&0) && md.len() <= 4 << 20 {
            if let Ok(text) = fs::read_to_string(p) {
                if text.contains(build_root) {
                    warnings.push(format!("{rel} contains the build directory"));
                }
            }
        }
    }
    Ok(warnings)
}

#[derive(Debug)]
pub struct Entry {
    pub rel: String,
    pub kind: char,
    pub mode: u32,
    pub size: Option<u64>,
    pub sha: Option<String>,
    pub target: Option<String>,
}

impl Entry {
    fn line(&self) -> String {
        let mut s = format!(
            "{}\t{:04o}\t{}\t{}\t{}",
            self.kind,
            self.mode,
            self.size.map_or("-".into(), |v| v.to_string()),
            self.sha.as_deref().unwrap_or("-"),
            self.rel
        );
        if let Some(t) = &self.target {
            s.push('\t');
            s.push_str(t);
        }
        s
    }
}

fn hash_file(p: &Path) -> Result<(String, u64), String> {
    let mut f = File::open(p).map_err(|e| format!("{}: {e}", p.display()))?;
    let (mut h, mut total) = (Sha256::new(), 0u64);
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = f.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            return Ok((hex(&h.finalize()), total));
        }
        h.update(&buf[..n]);
        total += n as u64;
    }
}

/// The inventory of `.FILES`, in extraction order (parents before children).
pub fn scan(pkgdir: &Path, config: &[String]) -> Result<Vec<Entry>, String> {
    let mut all = vec![];
    walk(pkgdir, &mut all)?;
    let cfg: BTreeSet<&str> = config.iter().map(|c| c.trim_start_matches('/')).collect();
    let mut seen_cfg = BTreeSet::new();
    let mut inodes: HashMap<(u64, u64), usize> = HashMap::new();
    let mut out: Vec<Entry> = vec![];
    for (p, md) in all {
        let rel = p.strip_prefix(pkgdir).unwrap().to_str().ok_or_else(|| format!("non UTF-8 path {}", p.display()))?.to_string();
        if rel.chars().any(|c| c.is_control()) {
            return Err(format!("control character in path {rel:?}"));
        }
        let mode = md.permissions().mode() & 0o7777;
        let ft = md.file_type();
        let e = if ft.is_dir() {
            Entry { rel, kind: 'd', mode, size: None, sha: None, target: None }
        } else if ft.is_symlink() {
            let t = fs::read_link(&p).map_err(|e| e.to_string())?;
            let t = t.to_str().ok_or_else(|| format!("non UTF-8 link target in {rel}"))?.to_string();
            if t.chars().any(|c| c.is_control()) {
                return Err(format!("control character in link target of {rel}"));
            }
            Entry { rel, kind: 'l', mode: 0o777, size: None, sha: None, target: Some(t) }
        } else if ft.is_file() {
            let key = (md.dev(), md.ino());
            if md.nlink() > 1 {
                if let Some(&i) = inodes.get(&key) {
                    let first = &out[i];
                    let e = Entry { rel, kind: 'h', mode: first.mode, size: first.size, sha: first.sha.clone(), target: Some(first.rel.clone()) };
                    out.push(e);
                    continue;
                }
                inodes.insert(key, out.len());
            }
            let (sha, size) = hash_file(&p)?;
            let kind = if cfg.contains(rel.as_str()) { seen_cfg.insert(rel.clone()); 'c' } else { 'f' };
            Entry { rel, kind, mode, size: Some(size), sha: Some(sha), target: None }
        } else {
            return Err(format!("{rel}: only files, directories and symlinks are allowed in a package"));
        };
        out.push(e);
    }
    if let Some(missing) = cfg.iter().find(|c| !seen_cfg.contains(**c)) {
        return Err(format!("config /{missing} is not a regular file of the package"));
    }
    if out.is_empty() {
        return Err("install produced no files".into());
    }
    Ok(out)
}

fn kq(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '\\' => o.push_str("\\\\"),
            '"' => o.push_str("\\\""),
            '\n' => o.push_str("\\n"),
            '\t' => o.push_str("\\t"),
            c if c.is_control() => o.push_str(&format!("\\u{{{:x}}}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// RFC 3339 UTC, from seconds since the epoch.
pub fn rfc3339(secs: u64) -> String {
    let (days, rem) = ((secs / 86400) as i64, secs % 86400);
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + (m <= 2) as i64;
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

fn now() -> u64 {
    if let Some(s) = std::env::var("SOURCE_DATE_EPOCH").ok().and_then(|v| v.parse().ok()) {
        return s;
    }
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// `noarch` when the package holds no ELF object or static library.
fn arch_of(pkgdir: &Path, entries: &[Entry]) -> &'static str {
    let native = entries.iter().filter(|e| matches!(e.kind, 'f' | 'c')).any(|e| {
        let h = head(&pkgdir.join(&e.rel), 8);
        is_elf(&h) || h.starts_with(b"!<arch>\n")
    });
    if native { "x86_64" } else { "noarch" }
}

fn miau_manifest(r: &Recipe, arch: &str, installed: u64, built: u64) -> String {
    let mut s = format!("package {} version={} rev={} epoch={} arch={}\n", kq(&r.name), kq(&r.version), r.rev, r.epoch, kq(arch));
    s += &format!("description {}\nlicense {}\n", kq(&r.description), kq(&r.license));
    if let Some(u) = &r.url {
        s += &format!("url {}\n", kq(u));
    }
    for d in &r.depends {
        s += &format!("depends {}\n", kq(d));
    }
    for c in &r.config {
        s += &format!("config {}\n", kq(c));
    }
    s += &format!("installed-size {installed}\nbuilt {}\n", kq(&rfc3339(built)));
    s
}

pub fn write_pur(r: &Recipe, pkgdir: &Path, outdir: &Path, jobs: usize) -> Result<PathBuf, String> {
    let entries = scan(pkgdir, &r.config)?;
    let arch = arch_of(pkgdir, &entries);
    let installed: u64 = entries.iter().filter(|e| matches!(e.kind, 'f' | 'c')).filter_map(|e| e.size).sum();
    let built = now();
    let miau = miau_manifest(r, arch, installed, built);
    let files: String = entries.iter().map(|e| e.line() + "\n").collect();

    let out = outdir.join(format!("{}-{}-{}-{arch}.pur", r.name, r.version, r.rev));
    let part = out.with_extension("pur.part");
    let io = |e: std::io::Error| e.to_string();
    let mut enc = zstd::Encoder::new(File::create(&part).map_err(io)?, ZSTD_LEVEL).map_err(io)?;
    enc.multithread(jobs as u32).map_err(io)?;
    let mut tar = tar::Builder::new(enc);
    for (name, body) in [(".MIAU", &miau), (".FILES", &files)] {
        let mut h = tar::Header::new_gnu();
        h.set_size(body.len() as u64);
        h.set_mode(0o644);
        h.set_mtime(built);
        h.set_uid(0);
        h.set_gid(0);
        tar.append_data(&mut h, name, body.as_bytes()).map_err(io)?;
    }
    for e in &entries {
        let path = pkgdir.join(&e.rel);
        let md = fs::symlink_metadata(&path).map_err(io)?;
        let mut h = tar::Header::new_gnu();
        h.set_metadata_in_mode(&md, tar::HeaderMode::Complete);
        h.set_uid(0);
        h.set_gid(0);
        h.set_username("root").map_err(io)?;
        h.set_groupname("root").map_err(io)?;
        match e.kind {
            'd' => tar.append_data(&mut h, &e.rel, std::io::empty()),
            'l' | 'h' => {
                h.set_entry_type(if e.kind == 'l' { tar::EntryType::Symlink } else { tar::EntryType::Link });
                h.set_size(0);
                tar.append_link(&mut h, &e.rel, e.target.as_deref().unwrap())
            }
            _ => tar.append_data(&mut h, &e.rel, File::open(&path).map_err(io)?),
        }
        .map_err(io)?;
    }
    tar.into_inner().map_err(io)?.finish().map_err(io)?;
    fs::rename(&part, &out).map_err(io)?;
    Ok(out)
}

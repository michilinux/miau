//! Reading `.pur` packages: control files, inventory, and the check that the archive matches it.

use crate::{error::Result, pack::Entry, source::hex};
use kdl::{KdlDocument, KdlNode};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
};

const MAX_CONTROL: u64 = 16 << 20;

#[derive(Debug, Clone)]
pub struct Dep {
    pub name: String,
    /// Operator and version, from `version=">= 14.0"`.
    pub constraint: Option<(String, String)>,
}

#[derive(Debug, Clone)]
pub struct Meta {
    pub name: String,
    pub version: String,
    pub rev: u32,
    pub epoch: u32,
    pub arch: String,
    pub depends: Vec<Dep>,
    pub config: Vec<String>,
}

#[derive(Debug)]
pub struct Pur {
    pub path: PathBuf,
    pub meta: Meta,
    pub files: Vec<Entry>,
    pub miau_text: String,
    pub files_text: String,
}

type Dec = zstd::Decoder<'static, std::io::BufReader<File>>;

fn arg(n: &KdlNode) -> Option<&str> {
    n.entries().iter().find(|e| e.name().is_none()).and_then(|e| e.value().as_string())
}

fn prop<'a>(n: &'a KdlNode, k: &str) -> Option<&'a kdl::KdlValue> {
    n.entries().iter().find(|e| e.name().is_some_and(|x| x.value() == k)).map(|e| e.value())
}

pub fn parse_meta(text: &str) -> std::result::Result<Meta, String> {
    let doc: KdlDocument = text.parse().map_err(|e| format!(".MIAU: invalid KDL: {e}"))?;
    let (mut name, mut version, mut rev, mut epoch, mut arch) = (None, None, 1u32, 0u32, None);
    let (mut depends, mut config) = (vec![], vec![]);
    for n in doc.nodes() {
        match n.name().value() {
            "package" => {
                name = arg(n).map(String::from);
                version = prop(n, "version").and_then(|v| v.as_string()).map(String::from);
                rev = prop(n, "rev").and_then(|v| v.as_integer()).and_then(|v| u32::try_from(v).ok()).ok_or(".MIAU: bad rev")?;
                epoch = prop(n, "epoch").and_then(|v| v.as_integer()).and_then(|v| u32::try_from(v).ok()).ok_or(".MIAU: bad epoch")?;
                arch = prop(n, "arch").and_then(|v| v.as_string()).map(String::from);
            }
            "depends" => {
                let name = arg(n).ok_or(".MIAU: depends without a name")?.to_string();
                let constraint = match prop(n, "version").and_then(|v| v.as_string()) {
                    None => None,
                    Some(c) => {
                        let (op, v) = c.split_once(' ').ok_or_else(|| format!(".MIAU: bad constraint `{c}`"))?;
                        crate::version::satisfies("0", op, v)?;
                        Some((op.to_string(), v.trim().to_string()))
                    }
                };
                depends.push(Dep { name, constraint });
            }
            "config" => config.push(arg(n).ok_or(".MIAU: config without a path")?.to_string()),
            "description" | "license" | "url" | "installed-size" | "built" => {}
            other => return Err(format!(".MIAU: unsupported field `{other}`")),
        }
    }
    let arch = arch.ok_or(".MIAU: missing arch")?;
    if arch != "x86_64" && arch != "noarch" {
        return Err(format!(".MIAU: unsupported arch `{arch}`"));
    }
    Ok(Meta { name: name.ok_or(".MIAU: missing package")?, version: version.ok_or(".MIAU: missing version")?, rev, epoch, arch, depends, config })
}

fn valid_path(p: &str) -> bool {
    !p.is_empty() && !p.starts_with('/') && !p.chars().any(|c| c.is_control()) && p.split('/').all(|c| !c.is_empty() && c != "." && c != "..")
}

pub fn parse_files(text: &str) -> std::result::Result<Vec<Entry>, String> {
    let mut out: Vec<Entry> = vec![];
    let mut index: HashMap<String, usize> = HashMap::new();
    for (n, line) in text.lines().enumerate() {
        let at = |m: &str| format!(".FILES line {}: {m}", n + 1);
        let f: Vec<&str> = line.split('\t').collect();
        let kind = f.first().and_then(|k| k.chars().next()).ok_or_else(|| at("empty"))?;
        let want = if matches!(kind, 'l' | 'h') { 6 } else { 5 };
        if !"fdlhc".contains(kind) || f[0].len() != 1 {
            return Err(at(&format!("unknown type `{}`", f[0])));
        }
        if f.len() != want {
            return Err(at("wrong number of fields"));
        }
        let mode = u32::from_str_radix(f[1], 8).ok().filter(|m| f[1].len() == 4 && *m <= 0o7777).ok_or_else(|| at("bad mode"))?;
        let size = if f[2] == "-" { None } else { Some(f[2].parse::<u64>().map_err(|_| at("bad size"))?) };
        let sha = if f[3] == "-" { None } else { Some(f[3].to_string()) };
        let rel = f[4].to_string();
        if !valid_path(&rel) {
            return Err(at(&format!("invalid path {rel:?}")));
        }
        if matches!(kind, 'f' | 'c' | 'h') && (size.is_none() || sha.as_ref().is_none_or(|s| s.len() != 64)) {
            return Err(at("file without size or sha256"));
        }
        let target = (want == 6).then(|| f[5].to_string());
        if kind == 'l' && target.as_ref().is_none_or(|t| t.is_empty() || t.chars().any(|c| c.is_control())) {
            return Err(at("bad link target"));
        }
        if let Some((parent, _)) = rel.rsplit_once('/') {
            match index.get(parent) {
                Some(&i) if out[i].kind == 'd' => {}
                _ => return Err(at(&format!("parent directory of {rel} is not listed before it"))),
            }
        }
        if kind == 'h' {
            let t = target.as_deref().unwrap();
            match index.get(t) {
                Some(&i) if matches!(out[i].kind, 'f' | 'c') => {}
                _ => return Err(at(&format!("hard link target {t} is not a regular file listed before it"))),
            }
        }
        if index.insert(rel.clone(), out.len()).is_some() {
            return Err(at("duplicate path"));
        }
        out.push(Entry { rel, kind, mode, size, sha, target });
    }
    Ok(out)
}

fn read_control<R: Read>(e: &mut tar::Entry<R>, want: &str) -> Result<String> {
    let name = e.path()?.to_string_lossy().to_string();
    if name != want {
        return Err(format!("control file {want} must come first (found {name})").into());
    }
    let mut s = String::new();
    e.take(MAX_CONTROL + 1).read_to_string(&mut s).map_err(|e| format!("{want}: {e}"))?;
    if s.len() as u64 > MAX_CONTROL {
        return Err(format!("{want} is larger than {MAX_CONTROL} bytes").into());
    }
    Ok(s)
}

pub fn open(path: &Path) -> Result<Pur> {
    let ctx = |e: String| format!("{}: {e}", path.display());
    let dec = zstd::Decoder::new(File::open(path).map_err(|e| ctx(e.to_string()))?).map_err(|e| ctx(e.to_string()))?;
    let mut ar = tar::Archive::new(dec);
    let mut ents = ar.entries().map_err(|e| ctx(e.to_string()))?;
    let mut next = |want: &str| -> Result<String> {
        let mut e = ents.next().ok_or_else(|| ctx(format!("missing {want}")))?.map_err(|e| ctx(e.to_string()))?;
        read_control(&mut e, want).map_err(|e| ctx(e.msg).into())
    };
    let miau_text = next(".MIAU")?;
    let files_text = next(".FILES")?;
    let meta = parse_meta(&miau_text).map_err(&ctx)?;
    let files = parse_files(&files_text).map_err(&ctx)?;
    Ok(Pur { path: path.to_path_buf(), meta, files, miau_text, files_text })
}

/// Hash `r` into the optional sink. Returns (sha256, size).
pub fn drain(r: &mut impl Read, mut sink: Option<&mut File>) -> std::io::Result<(String, u64)> {
    let (mut h, mut total) = (Sha256::new(), 0u64);
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = r.read(&mut buf)?;
        if n == 0 {
            return Ok((hex(&h.finalize()), total));
        }
        h.update(&buf[..n]);
        total += n as u64;
        if let Some(s) = sink.as_mut() {
            s.write_all(&buf[..n])?;
        }
    }
}

fn check_entry(i: &Entry, e: &tar::Entry<Dec>) -> std::result::Result<(), String> {
    let path = e.path().map_err(|e| e.to_string())?.to_string_lossy().trim_end_matches('/').to_string();
    if path != i.rel {
        return Err(format!("archive entry {path} does not match .FILES entry {}", i.rel));
    }
    let ty = e.header().entry_type();
    let ok = match i.kind {
        'd' => ty.is_dir(),
        'l' => ty.is_symlink(),
        'h' => ty.is_hard_link(),
        _ => ty.is_file(),
    };
    if !ok {
        return Err(format!("{}: entry type does not match .FILES", i.rel));
    }
    if matches!(i.kind, 'l' | 'h') {
        let t = e.link_name().map_err(|e| e.to_string())?.map(|t| t.to_string_lossy().to_string());
        if t.as_deref() != i.target.as_deref() {
            return Err(format!("{}: link target does not match .FILES", i.rel));
        }
    }
    if i.kind != 'l' && e.header().mode().map_err(|e| e.to_string())? & 0o7777 != i.mode {
        return Err(format!("{}: mode does not match .FILES", i.rel));
    }
    Ok(())
}

/// Calls `f` for every payload entry, after checking it against the inventory.
pub fn each_payload(p: &Pur, mut f: impl FnMut(&Entry, &mut tar::Entry<'_, Dec>) -> Result<()>) -> Result<()> {
    let ctx = |e: String| format!("{}: {e}", p.path.display());
    let dec = zstd::Decoder::new(File::open(&p.path)?)?;
    let mut ar = tar::Archive::new(dec);
    let mut ents = ar.entries()?;
    ents.next();
    ents.next();
    let mut inv = p.files.iter();
    for e in ents {
        let mut e = e.map_err(|e| ctx(e.to_string()))?;
        let i = inv.next().ok_or_else(|| ctx("the archive has entries that .FILES does not list".into()))?;
        check_entry(i, &e).map_err(&ctx)?;
        f(i, &mut e)?;
    }
    if inv.next().is_some() {
        return Err(ctx("the archive lacks entries that .FILES lists".into()).into());
    }
    Ok(())
}

/// Reads the whole archive and compares it with the inventory, touching nothing.
pub fn verify(p: &Pur) -> Result<()> {
    each_payload(p, |i, e| {
        if matches!(i.kind, 'f' | 'c') {
            let (sha, size) = drain(e, None)?;
            if Some(size) != i.size || Some(&sha) != i.sha.as_ref() {
                return Err(format!("{}: {}: content does not match .FILES", p.path.display(), i.rel).into());
            }
        }
        Ok(())
    })
}

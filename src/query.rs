//! Read-only commands over the local database: `list`, `info`, `owns`, `verify` (design 8.7).

use crate::{
    db::Db,
    error::{Error, Result, DIFFERS, NOT_FOUND, USAGE},
    pack::Entry,
    pur,
    source::sha256_file,
};
use std::{
    collections::HashMap,
    fs,
    os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt},
    path::Path,
};

fn show_version(m: &pur::Meta) -> String {
    let epoch = if m.epoch > 0 { format!("{}:", m.epoch) } else { String::new() };
    format!("{epoch}{}-{}", m.version, m.rev)
}

pub fn list(root: &Path, explicit_only: bool) -> Result<()> {
    for i in Db::new(root).installed()? {
        if !explicit_only || i.reason == "explicit" {
            println!("{} {}", i.meta.name, show_version(&i.meta));
        }
    }
    Ok(())
}

/// Prints the `.MIAU` of an installed package, or of a local `.pur` when the argument looks like a path.
pub fn info(root: &Path, target: &str, files: bool) -> Result<()> {
    let (miau, inventory, extra) = if target.ends_with(".pur") || target.contains('/') {
        let p = pur::open(Path::new(target))?;
        (p.miau_text, p.files_text, String::new())
    } else {
        let d = Db::new(root).local().join(target);
        if !d.is_dir() {
            return Err(Error::new(NOT_FOUND, format!("{target} is not installed")));
        }
        let read = |f: &str| fs::read_to_string(d.join(f)).map_err(|e| format!("{}: {e}", d.join(f).display()));
        (read(".MIAU")?, read(".FILES")?, read("reason")?)
    };
    print!("{miau}{extra}");
    if files {
        println!("files {{");
        for l in inventory.lines() {
            println!("    {l}");
        }
        println!("}}");
    }
    Ok(())
}

/// Paths must be absolute; the registered form has no leading slash.
pub fn owns(root: &Path, paths: &[String]) -> Result<()> {
    if let Some(p) = paths.iter().find(|p| !p.starts_with('/')) {
        return Err(Error::new(USAGE, format!("{p}: owns needs an absolute path")));
    }
    let mut index: HashMap<String, String> = HashMap::new();
    for i in Db::new(root).installed()? {
        let v = format!("{} {}", i.meta.name, show_version(&i.meta));
        for e in i.files {
            index.insert(e.rel, v.clone());
        }
    }
    let mut missing = false;
    for p in paths {
        let key = p.trim_matches('/');
        match index.get(key) {
            Some(v) => println!("{p}: {v}"),
            None => {
                eprintln!("{p}: not owned by any package");
                missing = true;
            }
        }
    }
    if missing {
        return Err(Error::new(NOT_FOUND, "some paths have no owner"));
    }
    Ok(())
}

fn differences(root: &Path, e: &Entry) -> Option<String> {
    let path = root.join(&e.rel);
    let Ok(m) = fs::symlink_metadata(&path) else { return Some("missing".into()) };
    let mode = m.permissions().mode() & 0o7777;
    let wrong_mode = |m: &str| (mode != e.mode).then(|| format!("{m}: mode is {mode:04o}, expected {:04o}", e.mode));
    match e.kind {
        'c' => None,
        'd' if !m.is_dir() => Some("not a directory".into()),
        'd' => wrong_mode("directory"),
        'l' => {
            if !m.file_type().is_symlink() {
                return Some("not a symbolic link".into());
            }
            let want = e.target.as_deref().unwrap_or("");
            match fs::read_link(&path) {
                Ok(t) if t.to_string_lossy() == want => None,
                Ok(t) => Some(format!("link points to {}, expected {want}", t.display())),
                Err(x) => Some(x.to_string()),
            }
        }
        _ => {
            if !m.is_file() {
                let ft = m.file_type();
                let what = if m.is_dir() { "a directory" } else if ft.is_symlink() { "a symbolic link" } else if ft.is_fifo() || ft.is_socket() || ft.is_block_device() || ft.is_char_device() { "a special file" } else { "not a regular file" };
                return Some(format!("is {what}, expected a regular file"));
            }
            if e.kind == 'h' {
                let first = e.target.as_deref().and_then(|t| fs::symlink_metadata(root.join(t)).ok());
                if first.is_none_or(|f| f.ino() != m.ino() || f.dev() != m.dev()) {
                    return Some("no longer shares its inode with the first link".into());
                }
                return wrong_mode("file");
            }
            if Some(m.len()) != e.size {
                return Some(format!("size is {}, expected {}", m.len(), e.size.unwrap_or(0)));
            }
            if let Some(x) = wrong_mode("file") {
                return Some(x);
            }
            match sha256_file(&path) {
                Ok(s) if Some(&s) == e.sha.as_ref() => None,
                Ok(_) => Some("content does not match".into()),
                Err(x) => Some(x.to_string()),
            }
        }
    }
}

pub fn verify(root: &Path, names: &[String]) -> Result<()> {
    let db = Db::new(root);
    let installed = db.installed()?;
    for n in names {
        if !installed.iter().any(|i| i.meta.name == *n) {
            return Err(Error::new(NOT_FOUND, format!("{n} is not installed")));
        }
    }
    let (mut packages, mut files, mut bad) = (0, 0, 0);
    for i in installed.iter().filter(|i| names.is_empty() || names.contains(&i.meta.name)) {
        packages += 1;
        for e in &i.files {
            files += 1;
            if let Some(why) = differences(root, e) {
                bad += 1;
                println!("{}: /{}: {why}", i.meta.name, e.rel);
            }
        }
    }
    eprintln!("checked {files} entries in {packages} packages, {bad} differences");
    if bad > 0 {
        return Err(Error::new(DIFFERS, format!("{bad} differences found")));
    }
    Ok(())
}

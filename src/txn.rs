//! Transactions: `install` of local `.pur` files and `remove` (design 4, 5.5, 5.6, 7.1, 8).

use crate::{
    db::{Db, Installed},
    error::{Error, Result, BUSY, CONFLICT, NOT_FOUND, TRIGGER},
    fsutil::{fsync_dir, temp_sibling, write_atomic},
    pack::Entry,
    pur::{self, Pur},
    source::sha256_file,
    trigger, version,
};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{self, BufRead, Write},
    os::unix::fs::{chown, lchown, symlink, PermissionsExt},
    path::{Path, PathBuf},
};

pub struct Opts {
    pub root: PathBuf,
    pub yes: bool,
    pub dry_run: bool,
    /// Program that runs trigger commands inside the root.
    pub chroot: String,
}

/// Installed last, with their files renamed in a row (design 7.1).
const CRITICAL: [&str; 2] = ["glibc", "systemd"];

fn confirm(o: &Opts) -> Result<()> {
    if o.yes {
        return Ok(());
    }
    eprint!("Proceed? [y/N] ");
    io::stderr().flush()?;
    let mut line = String::new();
    io::stdin().lock().read_line(&mut line)?;
    if matches!(line.trim(), "y" | "Y" | "yes") { Ok(()) } else { Err("aborted".into()) }
}

struct Guard {
    _lock: File,
    journal: PathBuf,
    dir: PathBuf,
}

impl Guard {
    fn begin(root: &Path, op: &str, pkgs: &[(String, String)]) -> Result<Guard> {
        let dir = root.join("var/lib/miau");
        fs::create_dir_all(&dir)?;
        let lock = OpenOptions::new().create(true).write(true).truncate(false).open(dir.join("lock"))?;
        lock.try_lock().map_err(|_| Error::new(BUSY, "another instance of miau is running"))?;
        let journal = dir.join("journal");
        if journal.exists() {
            return Err(Error::new(BUSY, format!("{} exists: an earlier transaction did not finish", journal.display())));
        }
        let mut text = format!("transaction \"{op}\"\n");
        for (n, v) in pkgs {
            text += &format!("package \"{n}\" version=\"{v}\"\n");
        }
        write_atomic(&journal, text.as_bytes(), 0o600)?;
        Ok(Guard { _lock: lock, journal, dir })
    }

    fn finish(self) -> Result<()> {
        fs::remove_file(&self.journal)?;
        fsync_dir(&self.dir)?;
        Ok(())
    }
}

/// Fails if any ancestor of `rel` under `root` is not a real directory.
fn check_ancestors(root: &Path, rel: &str) -> Result<()> {
    let mut p = root.to_path_buf();
    let parts: Vec<&str> = rel.split('/').collect();
    for c in &parts[..parts.len() - 1] {
        p.push(c);
        match fs::symlink_metadata(&p) {
            Ok(m) if m.is_dir() => {}
            Ok(_) => return Err(format!("{}: a parent of {rel} is not a real directory", p.display()).into()),
            Err(e) => return Err(format!("{}: {e}", p.display()).into()),
        }
    }
    Ok(())
}

fn root_owner(p: &Path, symlink: bool) -> Result<()> {
    let r = if symlink { lchown(p, Some(0), Some(0)) } else { chown(p, Some(0), Some(0)) };
    match r {
        Err(e) if e.kind() != io::ErrorKind::PermissionDenied => Err(e.into()),
        _ => Ok(()),
    }
}

/// Moves `tmp` into place, replacing what is there.
fn put(tmp: &Path, dest: &Path) -> Result<()> {
    fs::rename(tmp, dest).map_err(|e| {
        let _ = fs::remove_file(tmp);
        format!("{}: {e}", dest.display()).into()
    })
}

fn extract(p: &Pur, root: &Path, dirs_owned: &mut HashSet<String>) -> Result<Vec<String>> {
    let cfg: HashSet<&str> = p.meta.config.iter().map(|c| c.trim_start_matches('/')).collect();
    let mut synced: HashSet<PathBuf> = HashSet::new();
    let mut changed = vec![];
    pur::each_payload(p, |i, e| {
        check_ancestors(root, &i.rel)?;
        let dest = root.join(&i.rel);
        let parent = dest.parent().unwrap().to_path_buf();
        match i.kind {
            'd' => {
                match fs::symlink_metadata(&dest) {
                    Ok(m) if m.is_dir() => {}
                    Ok(_) => return Err(format!("{}: exists and is not a directory", dest.display()).into()),
                    Err(_) => {
                        fs::create_dir(&dest)?;
                        root_owner(&dest, false)?;
                        dirs_owned.remove(&i.rel);
                    }
                }
                if dirs_owned.insert(i.rel.clone()) {
                    fs::set_permissions(&dest, fs::Permissions::from_mode(i.mode))?;
                }
                synced.insert(dest.clone());
            }
            'f' | 'c' => {
                let mut target = dest.clone();
                if (i.kind == 'c' || cfg.contains(i.rel.as_str())) && let Ok(m) = fs::symlink_metadata(&dest) {
                    if !m.is_file() || sha256_file(&dest)?.as_str() != i.sha.as_deref().unwrap() {
                        target = dest.with_file_name(format!("{}.pur-new", dest.file_name().unwrap().to_string_lossy()));
                    } else {
                        return Ok(());
                    }
                }
                let tmp = temp_sibling(&dest);
                let mut f = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
                let (sha, size) = pur::drain(e, Some(&mut f))?;
                if Some(&sha) != i.sha.as_ref() || Some(size) != i.size {
                    let _ = fs::remove_file(&tmp);
                    return Err(format!("{}: content does not match .FILES", i.rel).into());
                }
                f.sync_all()?;
                drop(f);
                root_owner(&tmp, false)?;
                fs::set_permissions(&tmp, fs::Permissions::from_mode(i.mode))?;
                put(&tmp, &target)?;
                synced.insert(parent);
            }
            'l' => {
                let tmp = temp_sibling(&dest);
                symlink(i.target.as_deref().unwrap(), &tmp)?;
                root_owner(&tmp, true)?;
                put(&tmp, &dest)?;
                synced.insert(parent);
            }
            _ => {
                let tmp = temp_sibling(&dest);
                fs::hard_link(root.join(i.target.as_deref().unwrap()), &tmp)?;
                put(&tmp, &dest)?;
                synced.insert(parent);
            }
        }
        if i.kind != 'd' {
            changed.push(i.rel.clone());
        }
        Ok(())
    })?;
    for d in synced {
        fsync_dir(&d)?;
    }
    Ok(changed)
}

/// Run triggers and turn failures into the exit code 8.
fn finish_triggers(o: &Opts, changed: &[String]) -> Result<()> {
    let (triggers, bad) = trigger::load(&o.root);
    for b in &bad {
        eprintln!("warning: {b}");
    }
    let failed = trigger::run_all(&o.root, &triggers, changed, &o.chroot);
    if failed.is_empty() {
        return Ok(());
    }
    let report: Vec<String> = failed.iter().map(|(n, r)| format!("trigger {n} failed: {r}")).collect();
    Err(Error::new(TRIGGER, format!("the transaction finished, but {} trigger(s) failed\n{}", failed.len(), report.join("\n"))))
}

fn owners(installed: &[Installed]) -> HashMap<String, (String, char)> {
    installed.iter().flat_map(|p| p.files.iter().map(|e| (e.rel.clone(), (p.meta.name.clone(), e.kind)))).collect()
}

pub fn install(files: &[PathBuf], o: &Opts) -> Result<()> {
    let mut purs = vec![];
    for f in files {
        purs.push(pur::open(f)?);
    }
    let mut seen = HashSet::new();
    if let Some(d) = purs.iter().find(|p| !seen.insert(p.meta.name.as_str())) {
        return Err(Error::new(crate::error::USAGE, format!("{} is listed twice", d.meta.name)));
    }
    let db = Db::new(&o.root);
    let installed = db.installed()?;
    let have: HashMap<&str, &Installed> = installed.iter().map(|i| (i.meta.name.as_str(), i)).collect();

    let (already, mut new): (Vec<Pur>, Vec<Pur>) = purs.into_iter().partition(|p| have.contains_key(p.meta.name.as_str()));
    for a in &already {
        eprintln!("{} is already installed ({}), nothing to do", a.meta.name, have[a.meta.name.as_str()].meta.version);
    }
    new.sort_by_key(|p| CRITICAL.contains(&p.meta.name.as_str()));

    // Dependencies must be installed or part of this transaction.
    let in_txn: HashMap<&str, &Pur> = new.iter().map(|p| (p.meta.name.as_str(), p)).collect();
    let mut missing = vec![];
    for p in &new {
        for d in &p.meta.depends {
            let ver = have.get(d.name.as_str()).map(|i| i.meta.version.as_str()).or_else(|| in_txn.get(d.name.as_str()).map(|t| t.meta.version.as_str()));
            let ok = match (ver, &d.constraint) {
                (None, _) => false,
                (Some(_), None) => true,
                (Some(v), Some((op, b))) => version::satisfies(v, op, b)?,
            };
            if !ok {
                let c = d.constraint.as_ref().map(|(o, b)| format!(" {o} {b}")).unwrap_or_default();
                missing.push(format!("{} needs {}{c}", p.meta.name, d.name));
            }
        }
    }
    if !missing.is_empty() {
        return Err(Error::new(CONFLICT, format!("unsatisfied dependencies:\n  {}", missing.join("\n  "))));
    }

    // File conflicts, against installed packages and within the transaction.
    let mut owner = owners(&installed);
    let mut conflicts = vec![];
    for p in &new {
        for e in &p.files {
            match owner.get(&e.rel) {
                Some((other, k)) if !(*k == 'd' && e.kind == 'd') => conflicts.push(format!("{}: {} also has it ({})", e.rel, other, p.meta.name)),
                _ => {
                    owner.insert(e.rel.clone(), (p.meta.name.clone(), e.kind));
                }
            }
        }
    }
    if !conflicts.is_empty() {
        conflicts.truncate(20);
        return Err(Error::new(CONFLICT, format!("file conflicts:\n  {}", conflicts.join("\n  "))));
    }

    for p in &new {
        pur::verify(p)?;
    }

    for p in &new {
        eprintln!("install {} {}-{} ({})", p.meta.name, p.meta.version, p.meta.rev, p.meta.arch);
    }
    if o.dry_run {
        return Ok(());
    }
    if !new.is_empty() {
        confirm(o)?;
    }
    // A dependency that is now requested explicitly changes its reason.
    for a in &already {
        if have[a.meta.name.as_str()].reason == "dependency" {
            db.set_reason(&a.meta.name, "explicit")?;
        }
    }
    if new.is_empty() {
        return Ok(());
    }
    eprintln!("warning: snapshots are not implemented yet; continuing without one");
    let guard = Guard::begin(&o.root, "install", &new.iter().map(|p| (p.meta.name.clone(), p.meta.version.clone())).collect::<Vec<_>>())?;
    let mut dirs_owned: HashSet<String> = installed.iter().flat_map(|p| p.files.iter().filter(|e| e.kind == 'd').map(|e| e.rel.clone())).collect();
    let mut changed = vec![];
    for p in &new {
        eprintln!("==> installing {}", p.meta.name);
        changed.extend(extract(p, &o.root, &mut dirs_owned)?);
        db.register(p, "explicit")?;
    }
    let result = finish_triggers(o, &changed);
    guard.finish()?;
    result
}

pub fn remove(names: &[String], o: &Opts) -> Result<()> {
    let db = Db::new(&o.root);
    let installed = db.installed()?;
    let want: HashSet<&str> = names.iter().map(String::as_str).collect();
    for n in &want {
        if !installed.iter().any(|i| i.meta.name == *n) {
            return Err(Error::new(NOT_FOUND, format!("{n} is not installed")));
        }
    }
    let blocked: Vec<String> = installed
        .iter()
        .filter(|i| !want.contains(i.meta.name.as_str()))
        .flat_map(|i| i.meta.depends.iter().filter(|d| want.contains(d.name.as_str())).map(move |d| format!("{} needs {}", i.meta.name, d.name)))
        .collect();
    if !blocked.is_empty() {
        return Err(Error::new(CONFLICT, format!("other packages still need what you remove:\n  {}", blocked.join("\n  "))));
    }
    let doomed: Vec<&Installed> = installed.iter().filter(|i| want.contains(i.meta.name.as_str())).collect();
    for p in &doomed {
        eprintln!("remove {} {}-{}", p.meta.name, p.meta.version, p.meta.rev);
    }
    if o.dry_run {
        return Ok(());
    }
    confirm(o)?;
    let guard = Guard::begin(&o.root, "remove", &doomed.iter().map(|p| (p.meta.name.clone(), p.meta.version.clone())).collect::<Vec<_>>())?;
    let kept_dirs: HashSet<&str> = installed.iter().filter(|i| !want.contains(i.meta.name.as_str())).flat_map(|i| i.files.iter().filter(|e| e.kind == 'd').map(|e| e.rel.as_str())).collect();
    let mut changed = vec![];
    for p in &doomed {
        eprintln!("==> removing {}", p.meta.name);
        for e in p.files.iter().rev() {
            remove_entry(&o.root, e, &kept_dirs)?;
            if e.kind != 'd' {
                changed.push(e.rel.clone());
            }
        }
        db.unregister(&p.meta.name)?;
    }
    let result = finish_triggers(o, &changed);
    guard.finish()?;
    result
}

fn remove_entry(root: &Path, e: &Entry, kept_dirs: &HashSet<&str>) -> Result<()> {
    check_ancestors(root, &e.rel)?;
    let path = root.join(&e.rel);
    let gone = |r: io::Result<()>| match r {
        Err(x) if x.kind() != io::ErrorKind::NotFound => Err(Error::from(format!("{}: {x}", path.display()))),
        _ => Ok(()),
    };
    match e.kind {
        'd' => {
            if !kept_dirs.contains(e.rel.as_str()) {
                // Shared directories stay while anything is left in them.
                let _ = fs::remove_dir(&path);
            }
            Ok(())
        }
        'c' => {
            let edited = fs::symlink_metadata(&path).map(|m| !m.is_file() || sha256_file(&path).ok() != e.sha).unwrap_or(false);
            if edited {
                gone(fs::rename(&path, path.with_file_name(format!("{}.pur-save", path.file_name().unwrap().to_string_lossy()))))
            } else {
                gone(fs::remove_file(&path))
            }
        }
        _ => gone(fs::remove_file(&path)),
    }
}

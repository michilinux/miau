//! Local package database: `<root>/var/lib/miau/local/<name>/{.MIAU,.FILES,reason}` (design 3.3).

use crate::{
    error::Result,
    fsutil::{fsync_dir, write_atomic},
    pack::{rfc3339, now, Entry},
    pur::{self, Meta, Pur},
};
use kdl::KdlDocument;
use std::{
    fs,
    path::{Path, PathBuf},
};

pub struct Db {
    pub root: PathBuf,
}

pub struct Installed {
    pub meta: Meta,
    pub files: Vec<Entry>,
    pub reason: String,
}

impl Db {
    pub fn new(root: &Path) -> Db {
        Db { root: root.to_path_buf() }
    }

    pub fn dir(&self) -> PathBuf {
        self.root.join("var/lib/miau")
    }

    pub fn local(&self) -> PathBuf {
        self.dir().join("local")
    }

    fn parse_reason(text: &str) -> Option<String> {
        let doc: KdlDocument = text.parse().ok()?;
        let n = doc.nodes().iter().find(|n| n.name().value() == "reason")?;
        let r = n.entries().first()?.value();
        let r = r.as_string().map(String::from).unwrap_or_else(|| r.to_string());
        matches!(r.as_str(), "explicit" | "dependency").then_some(r)
    }

    pub fn load(&self, name: &str) -> Result<Installed> {
        let d = self.local().join(name);
        let read = |f: &str| fs::read_to_string(d.join(f)).map_err(|e| format!("{}: {e}", d.join(f).display()));
        let meta = pur::parse_meta(&read(".MIAU")?).map_err(|e| format!("{}: {e}", d.display()))?;
        let files = pur::parse_files(&read(".FILES")?).map_err(|e| format!("{}: {e}", d.display()))?;
        let reason = Self::parse_reason(&read("reason")?).ok_or_else(|| format!("{}: bad reason file", d.display()))?;
        Ok(Installed { meta, files, reason })
    }

    /// Every installed package, by name.
    pub fn installed(&self) -> Result<Vec<Installed>> {
        let Ok(rd) = fs::read_dir(self.local()) else { return Ok(vec![]) };
        let mut names: Vec<String> = rd.flatten().filter(|e| e.path().is_dir()).filter_map(|e| e.file_name().into_string().ok()).filter(|n| !n.starts_with('.')).collect();
        names.sort();
        names.iter().map(|n| self.load(n)).collect()
    }

    /// Record a package whose files are already on disk.
    pub fn register(&self, p: &Pur, reason: &str) -> Result<()> {
        let local = self.local();
        fs::create_dir_all(&local)?;
        let tmp = local.join(format!(".new-{}", p.meta.name));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir(&tmp)?;
        write_atomic(&tmp.join(".MIAU"), p.miau_text.as_bytes(), 0o644)?;
        write_atomic(&tmp.join(".FILES"), p.files_text.as_bytes(), 0o644)?;
        write_atomic(&tmp.join("reason"), format!("reason \"{reason}\"\ninstalled \"{}\"\n", rfc3339(now())).as_bytes(), 0o644)?;
        let dest = local.join(&p.meta.name);
        let _ = fs::remove_dir_all(&dest);
        fs::rename(&tmp, &dest)?;
        fsync_dir(&local)?;
        Ok(())
    }

    pub fn set_reason(&self, name: &str, reason: &str) -> Result<()> {
        let f = self.local().join(name).join("reason");
        let old = fs::read_to_string(&f)?;
        let installed = old.lines().find(|l| l.starts_with("installed")).unwrap_or("installed \"unknown\"");
        write_atomic(&f, format!("reason \"{reason}\"\n{installed}\n").as_bytes(), 0o644)?;
        Ok(())
    }

    pub fn unregister(&self, name: &str) -> Result<()> {
        let local = self.local();
        let tmp = local.join(format!(".gone-{name}"));
        let _ = fs::remove_dir_all(&tmp);
        fs::rename(local.join(name), &tmp)?;
        fsync_dir(&local)?;
        fs::remove_dir_all(&tmp)?;
        Ok(())
    }
}

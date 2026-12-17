//! Atomic writes (design 7.1) and the glob used by triggers.

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

/// A temporary name in the same directory as `path`.
pub fn temp_sibling(path: &Path) -> std::path::PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    path.with_file_name(format!(".miau-tmp-{}-{n}", std::process::id()))
}

pub fn fsync_dir(dir: &Path) -> io::Result<()> {
    File::open(dir)?.sync_all()
}

/// Write to a temporary name, fsync, rename, fsync the directory.
pub fn write_atomic(path: &Path, data: &[u8], mode: u32) -> io::Result<()> {
    let tmp = temp_sibling(path);
    let mut f = OpenOptions::new().write(true).create_new(true).mode(mode).open(&tmp)?;
    f.write_all(data)?;
    f.sync_all()?;
    drop(f);
    fs::set_permissions(&tmp, fs::Permissions::from_mode(mode))?;
    fs::rename(&tmp, path)?;
    fsync_dir(path.parent().unwrap_or(Path::new(".")))
}

/// Shell-like glob over `/`-separated paths: `*` and `?` never match `/`.
pub fn glob(pattern: &str, text: &str) -> bool {
    fn m(p: &[u8], t: &[u8]) -> bool {
        match p.first() {
            None => t.is_empty(),
            Some(b'*') => {
                let limit = t.iter().position(|&c| c == b'/').unwrap_or(t.len());
                (0..=limit).any(|i| m(&p[1..], &t[i..]))
            }
            Some(b'?') => !t.is_empty() && t[0] != b'/' && m(&p[1..], &t[1..]),
            Some(c) => t.first() == Some(c) && m(&p[1..], &t[1..]),
        }
    }
    m(pattern.as_bytes(), text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::glob;

    #[test]
    fn globs() {
        assert!(glob("usr/lib/*.so*", "usr/lib/libc.so.6"));
        assert!(!glob("usr/lib/*.so*", "usr/lib/sub/libc.so.6"));
        assert!(glob("boot/vmlinuz-*", "boot/vmlinuz-7.3.9-michi"));
        assert!(glob("usr/lib/modules/*/modules.dep", "usr/lib/modules/7.3.9/modules.dep"));
        assert!(!glob("usr/bin/?", "usr/bin/ab"));
        assert!(glob("etc/x", "etc/x") && !glob("etc/x", "etc/xy"));
    }
}

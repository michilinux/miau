//! `miau build`: run a recipe's stages in an isolated directory and produce the `.pur`.

use crate::{pack, recipe, source};
use std::{
    fs,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    process::Command,
};

pub struct Opts {
    pub skip_check: bool,
    pub output: PathBuf,
    pub jobs: usize,
}

fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

pub fn build(recipe_path: &Path, o: &Opts) -> Result<PathBuf, String> {
    let file = if recipe_path.is_dir() { recipe_path.join("recipe.kdl") } else { recipe_path.to_path_buf() };
    let text = fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    let r = recipe::parse(&text).map_err(|e| format!("{}: {e}", file.display()))?;
    let rdir = file.parent().unwrap_or(Path::new(".")).canonicalize().map_err(|e| e.to_string())?;

    let tmp = tempfile::Builder::new().prefix(&format!("miau-{}-", r.name)).tempdir().map_err(|e| e.to_string())?;
    let root = tmp.path().canonicalize().map_err(|e| e.to_string())?;
    let (srcdir, workdir, pkgdir) = (root.join("src"), root.join("work"), root.join("pkg"));
    for d in [&srcdir, &workdir, &pkgdir] {
        fs::create_dir(d).map_err(|e| e.to_string())?;
    }

    // Sources: every file appears in $srcdir under its own name.
    let mut archive = None;
    for (i, s) in r.sources.iter().enumerate() {
        let (target, name) = match s {
            recipe::Source::Remote { url, sha256 } => (source::fetch(url, sha256)?, source::basename(url)?),
            recipe::Source::Local(n) => {
                if n.contains('/') {
                    return Err(format!("local source `{n}` must be a file name without directories"));
                }
                let p = rdir.join(n);
                if !p.is_file() {
                    return Err(format!("local source `{n}` not found next to the recipe"));
                }
                (p, n.clone())
            }
        };
        symlink(&target, srcdir.join(&name)).map_err(|e| format!("duplicate source name `{name}`: {e}"))?;
        if i == 0 && matches!(s, recipe::Source::Remote { .. }) && source::is_archive(&name) {
            archive = Some(target);
        }
    }

    // Work directory: the single top directory of the first archive, else the extraction directory.
    let mut cwd = workdir.clone();
    if let Some(a) = archive {
        source::extract(&a, &workdir)?;
        let mut top = fs::read_dir(&workdir).map_err(|e| e.to_string())?.flatten();
        if let (Some(only), None) = (top.next(), top.next()) {
            if only.path().is_dir() {
                cwd = only.path();
            }
        }
    }

    let stages = [
        ("prepare", &r.stages.prepare, false),
        ("build", &r.stages.build, false),
        ("check", &r.stages.check, o.skip_check),
        ("install", &r.stages.install, false),
    ];
    for (name, body, skip) in stages {
        let Some(body) = body else { continue };
        if skip {
            eprintln!("==> {name} (skipped)");
            continue;
        }
        eprintln!("==> {name}");
        let script = format!(
            "srcdir={}; pkgdir={}; pkgname={}; pkgver={}\n{body}",
            sh_quote(&srcdir.to_string_lossy()),
            sh_quote(&pkgdir.to_string_lossy()),
            sh_quote(&r.name),
            sh_quote(&r.version)
        );
        let st = Command::new("bash")
            .args(["-e", "-c", &script])
            .current_dir(&cwd)
            .env_remove("srcdir")
            .env_remove("pkgdir")
            .env("MAKEFLAGS", format!("-j{}", o.jobs))
            .env("TESTSUITEFLAGS", format!("-j{}", o.jobs))
            .status()
            .map_err(|e| format!("bash: {e}"))?;
        if !st.success() {
            return Err(format!("stage `{name}` of {} failed ({st})", r.name));
        }
    }

    eprintln!("==> packaging");
    for w in pack::postprocess(&pkgdir, r.strip, &root.to_string_lossy())? {
        eprintln!("warning: {w}");
    }
    fs::create_dir_all(&o.output).map_err(|e| format!("{}: {e}", o.output.display()))?;
    let out = pack::write_pur(&r, &pkgdir, &o.output, o.jobs)?;
    eprintln!("==> {}", out.display());
    Ok(out)
}

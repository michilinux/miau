//! Recipe parsing and validation (design section 5).

use kdl::{KdlDocument, KdlNode};

#[derive(Debug, PartialEq)]
pub enum Source {
    /// Remote archive: URL plus sha256 of the file.
    Remote { url: String, sha256: String },
    /// File that lives next to the recipe.
    Local(String),
}

#[derive(Debug, Default, PartialEq)]
pub struct Stages {
    pub prepare: Option<String>,
    pub build: Option<String>,
    pub check: Option<String>,
    pub install: Option<String>,
}

#[derive(Debug, PartialEq)]
pub struct Recipe {
    pub name: String,
    pub version: String,
    pub rev: u32,
    pub epoch: u32,
    pub description: String,
    pub license: String,
    pub url: Option<String>,
    pub depends: Vec<String>,
    pub makedepends: Vec<String>,
    pub checkdepends: Vec<String>,
    pub strip: bool,
    pub sources: Vec<Source>,
    pub config: Vec<String>,
    pub stages: Stages,
}

fn args(n: &KdlNode) -> Vec<String> {
    n.entries()
        .iter()
        .filter(|e| e.name().is_none())
        .filter_map(|e| e.value().as_string().map(String::from).or_else(|| Some(e.value().to_string())))
        .collect()
}

fn one(n: &KdlNode) -> Result<String, String> {
    match args(n).as_slice() {
        [v] => Ok(v.clone()),
        _ => Err(format!("`{}` takes exactly one value", n.name().value())),
    }
}

fn prop<'a>(n: &'a KdlNode, key: &str) -> Option<&'a kdl::KdlValue> {
    n.entries().iter().find(|e| e.name().is_some_and(|k| k.value() == key)).map(|e| e.value())
}

fn uint(n: &KdlNode, key: &str, default: u32) -> Result<u32, String> {
    match prop(n, key) {
        None => Ok(default),
        Some(v) => v
            .as_integer()
            .and_then(|i| u32::try_from(i).ok())
            .ok_or_else(|| format!("`{key}` must be a non-negative integer")),
    }
}

fn valid_name(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "+-._".contains(c)) && !s.starts_with(['-', '.'])
}

pub fn parse(text: &str) -> Result<Recipe, String> {
    let doc: KdlDocument = text.parse().map_err(|e| format!("invalid KDL: {e}"))?;
    let mut r = Recipe {
        name: String::new(),
        version: String::new(),
        rev: 1,
        epoch: 0,
        description: String::new(),
        license: String::new(),
        url: None,
        depends: vec![],
        makedepends: vec![],
        checkdepends: vec![],
        strip: true,
        sources: vec![],
        config: vec![],
        stages: Stages::default(),
    };
    let (mut has_pkg, mut has_desc, mut has_lic) = (false, false, false);
    for n in doc.nodes() {
        let key = n.name().value();
        let dup = |seen: bool| if seen { Err(format!("duplicate `{key}`")) } else { Ok(()) };
        match key {
            "package" => {
                dup(has_pkg)?;
                has_pkg = true;
                r.name = one(n)?;
                r.version = prop(n, "version").and_then(|v| v.as_string()).ok_or("`package` needs a string version=")?.into();
                r.rev = uint(n, "rev", 1)?;
                r.epoch = uint(n, "epoch", 0)?;
            }
            "description" => { dup(has_desc)?; has_desc = true; r.description = one(n)?; }
            "license" => { dup(has_lic)?; has_lic = true; r.license = one(n)?; }
            "url" => r.url = Some(one(n)?),
            "depends" => r.depends.extend(args(n)),
            "makedepends" => r.makedepends.extend(args(n)),
            "checkdepends" => r.checkdepends.extend(args(n)),
            "strip" => {
                r.strip = n.entries().first().and_then(|e| e.value().as_bool()).ok_or("`strip` takes #true or #false")?;
            }
            "config" => {
                let p = one(n)?;
                if !p.starts_with("/etc/") {
                    return Err(format!("config path must be under /etc/: {p}"));
                }
                r.config.push(p);
            }
            "source" => {
                let loc = one(n)?;
                match prop(n, "sha256").and_then(|v| v.as_string()) {
                    Some(h) if h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()) => {
                        r.sources.push(Source::Remote { url: loc, sha256: h.to_ascii_lowercase() })
                    }
                    Some(h) => return Err(format!("bad sha256 for {loc}: {h}")),
                    None if loc.contains("://") => return Err(format!("remote source without sha256: {loc}")),
                    None => r.sources.push(Source::Local(loc)),
                }
            }
            "prepare" | "build" | "check" | "install" => {
                let body = one(n)?;
                let slot = match key {
                    "prepare" => &mut r.stages.prepare,
                    "build" => &mut r.stages.build,
                    "check" => &mut r.stages.check,
                    _ => &mut r.stages.install,
                };
                dup(slot.is_some())?;
                *slot = Some(body);
            }
            other => return Err(format!("unknown field `{other}`")),
        }
    }
    if !has_pkg { return Err("missing `package`".into()); }
    if !valid_name(&r.name) { return Err(format!("invalid package name `{}`", r.name)); }
    if r.version.is_empty() || r.version.contains(['-', ' ', '/']) {
        return Err(format!("invalid version `{}`", r.version));
    }
    if r.rev == 0 { return Err("rev starts at 1".into()); }
    if !has_desc { return Err("missing `description`".into()); }
    if !has_lic { return Err("missing `license`".into()); }
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ZLIB: &str = r##"
package zlib version="1.3.2" rev=1
description "Biblioteca de compresión zlib"
license "Zlib"
url "https://zlib.net/"
depends glibc
makedepends gcc binutils make
source "https://zlib.net/fossils/zlib-1.3.2.tar.gz" sha256="bb329a0a2cd0274d05519d61c667c062e06990d72e125ee2dfa8de64f0119d16"
source "local.conf"
config "/etc/zlib.conf"
strip #false

build #"""
    ./configure --prefix=/usr
    make
    """#

install #"""
    make DESTDIR="$pkgdir" install
    """#
"##;

    #[test]
    fn parses_full_recipe() {
        let r = parse(ZLIB).unwrap();
        assert_eq!((r.name.as_str(), r.version.as_str(), r.rev, r.epoch), ("zlib", "1.3.2", 1, 0));
        assert_eq!(r.depends, ["glibc"]);
        assert_eq!(r.makedepends, ["gcc", "binutils", "make"]);
        assert_eq!(r.sources.len(), 2);
        assert_eq!(r.sources[1], Source::Local("local.conf".into()));
        assert!(!r.strip);
        assert!(r.stages.check.is_none());
        assert_eq!(r.stages.build.unwrap(), "./configure --prefix=/usr\nmake");
    }

    #[test]
    fn rejects_bad_recipes() {
        let ok = "package a version=\"1\"\ndescription \"d\"\nlicense \"MIT\"\n";
        assert!(parse(ok).is_ok());
        for bad in [
            "description \"d\"\nlicense \"MIT\"\n",
            "package a version=\"1\"\nlicense \"MIT\"\n",
            "package a version=\"1-2\"\ndescription \"d\"\nlicense \"MIT\"\n",
            "package a version=\"1\" rev=0\ndescription \"d\"\nlicense \"MIT\"\n",
            &format!("{ok}source \"https://x/y.tar.gz\"\n"),
            &format!("{ok}source \"https://x/y.tar.gz\" sha256=\"abc\"\n"),
            &format!("{ok}config \"/usr/x\"\n"),
            &format!("{ok}bogus 1\n"),
            &format!("{ok}build \"a\"\nbuild \"b\"\n"),
            "package a version=\"1\" {",
        ] {
            assert!(parse(bad).is_err(), "should fail: {bad}");
        }
    }
}

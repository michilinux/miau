//! Global triggers (design 5.6): `<root>/usr/share/miau/triggers/*.kdl`.

use crate::fsutil::glob;
use kdl::KdlDocument;
use std::{fs, path::Path, process::Command};

#[derive(Debug, PartialEq)]
pub struct Trigger {
    pub name: String,
    pub watch: Vec<String>,
    pub run: String,
    pub targets: bool,
}

pub fn parse(text: &str) -> Result<Vec<Trigger>, String> {
    let doc: KdlDocument = text.parse().map_err(|e| format!("invalid KDL: {e}"))?;
    let mut out = vec![];
    for n in doc.nodes() {
        if n.name().value() != "trigger" {
            return Err(format!("unknown node `{}`", n.name().value()));
        }
        let name = n.entries().first().and_then(|e| e.value().as_string()).ok_or("trigger without a name")?.to_string();
        let (mut watch, mut run, mut targets) = (vec![], None, false);
        for c in n.children().ok_or("trigger without a body")?.nodes() {
            let vals = || c.entries().iter().filter(|e| e.name().is_none()).filter_map(|e| e.value().as_string().map(String::from));
            match c.name().value() {
                "watch" => watch.extend(vals()),
                "run" => {
                    run = vals().next();
                    targets = c.entries().iter().any(|e| e.name().is_some_and(|k| k.value() == "targets") && e.value().as_bool() == Some(true));
                }
                other => return Err(format!("trigger {name}: unknown field `{other}`")),
            }
        }
        if watch.is_empty() {
            return Err(format!("trigger {name}: nothing to watch"));
        }
        let run = run.ok_or_else(|| format!("trigger {name}: missing run"))?;
        out.push(Trigger { name, watch, run, targets });
    }
    Ok(out)
}

/// Triggers of the target system, in the alphabetical order of their file names.
pub fn load(root: &Path) -> (Vec<Trigger>, Vec<String>) {
    let dir = root.join("usr/share/miau/triggers");
    let mut files: Vec<_> = fs::read_dir(&dir).map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "kdl")).collect()).unwrap_or_default();
    files.sort();
    let (mut ok, mut bad) = (vec![], vec![]);
    for f in files {
        match fs::read_to_string(&f).map_err(|e| e.to_string()).and_then(|t| parse(&t)) {
            Ok(t) => ok.extend(t),
            Err(e) => bad.push(format!("{}: {e}", f.display())),
        }
    }
    (ok, bad)
}

/// Runs every trigger that watches one of `changed` (paths relative to the root), once each.
/// Returns the failures as (trigger name, report).
pub fn run_all(root: &Path, triggers: &[Trigger], changed: &[String], chroot: &str) -> Vec<(String, String)> {
    let mut failed = vec![];
    for t in triggers {
        let hits: Vec<&String> = changed.iter().filter(|p| t.watch.iter().any(|g| glob(g, p))).collect();
        if hits.is_empty() {
            continue;
        }
        eprintln!("==> trigger {}", t.name);
        let script = format!("exec {} \"$@\"", t.run);
        let mut cmd;
        if root == Path::new("/") {
            cmd = Command::new("/bin/sh");
        } else {
            cmd = Command::new(chroot);
            cmd.arg(root).arg("/bin/sh");
        }
        cmd.env("PATH", "/usr/sbin:/usr/bin").args(["-c", &script, "sh"]);
        if t.targets {
            cmd.args(&hits);
        }
        match cmd.output() {
            Ok(o) if o.status.success() => {}
            Ok(o) => failed.push((t.name.clone(), format!("{}\n{}{}", o.status, String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))),
            Err(e) => failed.push((t.name.clone(), e.to_string())),
        }
    }
    failed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_design_examples() {
        let t = parse("trigger \"ldconfig\" {\n    watch \"usr/lib/*.so*\" \"usr/lib64/*.so*\"\n    run \"ldconfig\"\n}\ntrigger \"p\" {\n    watch \"a\"\n    run \"x\" targets=#true\n}\n").unwrap();
        assert_eq!(t[0], Trigger { name: "ldconfig".into(), watch: vec!["usr/lib/*.so*".into(), "usr/lib64/*.so*".into()], run: "ldconfig".into(), targets: false });
        assert!(t[1].targets);
        assert!(parse("trigger \"x\" {\n run \"y\"\n}\n").is_err());
        assert!(parse("trigger \"x\" {\n watch \"a\"\n}\n").is_err());
        assert!(parse("bogus 1\n").is_err());
    }
}

use miau::{
    build::{build, Opts as BuildOpts},
    db::Db,
    error::{BUSY, CONFLICT, DIFFERS, NOT_FOUND, TRIGGER, USAGE},
    query,
    txn::{install, remove, Opts},
};
use std::{
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};

struct Env {
    root: tempfile::TempDir,
    out: tempfile::TempDir,
    chroot: PathBuf,
}

fn env() -> Env {
    let out = tempfile::tempdir().unwrap();
    // A chroot stand-in: runs the command with the root as the working directory.
    let chroot = out.path().join("fake-chroot");
    fs::write(&chroot, "#!/bin/sh\ncd \"$1\" && shift && exec \"$@\"\n").unwrap();
    fs::set_permissions(&chroot, fs::Permissions::from_mode(0o755)).unwrap();
    Env { root: tempfile::tempdir().unwrap(), out, chroot }
}

impl Env {
    fn opts(&self) -> Opts {
        Opts { root: self.root.path().to_path_buf(), yes: true, dry_run: false, chroot: self.chroot.to_string_lossy().into() }
    }

    fn pkg(&self, name: &str, version: &str, deps: &[&str], config: &[&str], script: &str) -> PathBuf {
        let d = tempfile::tempdir().unwrap();
        let deps: String = deps.iter().map(|d| format!("depends {d}\n")).collect();
        let config: String = config.iter().map(|c| format!("config \"{c}\"\n")).collect();
        let text = format!("package {name} version=\"{version}\"\ndescription \"d\"\nlicense \"MIT\"\n{deps}{config}install #\"\"\"\n{script}\n\"\"\"#\n");
        fs::write(d.path().join("recipe.kdl"), text).unwrap();
        build(d.path(), &BuildOpts { skip_check: true, output: self.out.path().to_path_buf(), jobs: 1 }).unwrap()
    }

    fn at(&self, rel: &str) -> PathBuf {
        self.root.path().join(rel)
    }
}

const BASIC: &str = r#"
mkdir -p "$pkgdir/usr/bin" "$pkgdir/etc" "$pkgdir/usr/share/a"
echo hi > "$pkgdir/usr/bin/a"
chmod 4755 "$pkgdir/usr/bin/a"
ln "$pkgdir/usr/bin/a" "$pkgdir/usr/bin/a2"
ln -s a "$pkgdir/usr/bin/alink"
echo v1 > "$pkgdir/etc/a.conf"
echo data > "$pkgdir/usr/share/a/data"
"#;

#[test]
fn install_and_remove_roundtrip() {
    let e = env();
    let a = e.pkg("a", "1.0", &[], &["/etc/a.conf"], BASIC);
    install(&[a], &e.opts()).unwrap();

    assert_eq!(fs::read_to_string(e.at("usr/bin/a")).unwrap(), "hi\n");
    assert_eq!(fs::metadata(e.at("usr/bin/a")).unwrap().permissions().mode() & 0o7777, 0o4755);
    assert_eq!(fs::metadata(e.at("usr/bin/a")).unwrap().ino(), fs::metadata(e.at("usr/bin/a2")).unwrap().ino());
    assert_eq!(fs::read_link(e.at("usr/bin/alink")).unwrap(), Path::new("a"));
    assert!(!e.at("var/lib/miau/journal").exists());
    let db = Db::new(e.root.path());
    let inst = db.installed().unwrap();
    assert_eq!((inst.len(), inst[0].meta.name.as_str(), inst[0].reason.as_str()), (1, "a", "explicit"));
    assert!(inst[0].files.iter().any(|f| f.rel == "etc/a.conf" && f.kind == 'c'));

    // Installing again does nothing.
    install(&[e.out.path().join("a-1.0-1-noarch.pur")], &e.opts()).unwrap();

    remove(&["a".into()], &e.opts()).unwrap();
    for gone in ["usr/bin/a", "usr/bin/a2", "usr/bin/alink", "etc/a.conf", "usr/share/a", "usr/bin", "var/lib/miau/local/a"] {
        assert!(fs::symlink_metadata(e.at(gone)).is_err(), "{gone} should be gone");
    }
    assert!(!e.at("var/lib/miau/journal").exists());
    assert_eq!(remove(&["a".into()], &e.opts()).unwrap_err().code, NOT_FOUND);
}

#[test]
fn dependencies() {
    let e = env();
    let a = e.pkg("a", "1.0", &[], &[], "mkdir -p \"$pkgdir/usr/lib\"; echo a > \"$pkgdir/usr/lib/a\"");
    let b = e.pkg("b", "1.0", &["a"], &[], "mkdir -p \"$pkgdir/usr/lib\"; echo b > \"$pkgdir/usr/lib/b\"");
    assert_eq!(install(std::slice::from_ref(&b), &e.opts()).unwrap_err().code, CONFLICT);
    assert!(!e.at("usr/lib/b").exists());
    // Order on the command line does not matter.
    install(&[b, a], &e.opts()).unwrap();
    assert_eq!(remove(&["a".into()], &e.opts()).unwrap_err().code, CONFLICT);
    assert!(e.at("usr/lib/a").exists());
    remove(&["a".into(), "b".into()], &e.opts()).unwrap();
    assert!(!e.at("usr").exists());
}

#[test]
fn version_constraints() {
    let e = env();
    let lib = e.pkg("lib", "1.9", &[], &[], "mkdir -p \"$pkgdir/usr/lib\"; echo x > \"$pkgdir/usr/lib/lib\"");
    // Recipes name dependencies only, so the constraint is checked on a hand-written .MIAU.
    install(&[lib], &e.opts()).unwrap();
    let meta = miau::pur::parse_meta("package \"x\" version=\"1\" rev=1 epoch=0 arch=\"noarch\"\ndepends \"lib\" version=\">= 1.10\"\n").unwrap();
    let c = meta.depends[0].constraint.clone().unwrap();
    assert!(!miau::version::satisfies("1.9", &c.0, &c.1).unwrap());
    assert!(miau::pur::parse_meta("package \"x\" version=\"1\" rev=1 epoch=0 arch=\"noarch\"\ndepends \"lib\" version=\"~ 1\"\n").is_err());
}

#[test]
fn file_conflicts_and_shared_directories() {
    let e = env();
    let one = "mkdir -p \"$pkgdir/usr/bin\"; echo 1 > \"$pkgdir/usr/bin/tool\"";
    let two = "mkdir -p \"$pkgdir/usr/bin\"; echo 2 > \"$pkgdir/usr/bin/tool\"";
    let other = "mkdir -p \"$pkgdir/usr/bin\"; echo 3 > \"$pkgdir/usr/bin/other\"";
    let (p1, p2, p3) = (e.pkg("p1", "1", &[], &[], one), e.pkg("p2", "1", &[], &[], two), e.pkg("p3", "1", &[], &[], other));
    assert_eq!(install(&[p1.clone(), p2.clone()], &e.opts()).unwrap_err().code, CONFLICT);
    assert!(!e.at("usr").exists());
    install(&[p1], &e.opts()).unwrap();
    assert_eq!(install(&[p2], &e.opts()).unwrap_err().code, CONFLICT);
    // usr/bin is shared: p3 may install into it, and removing p1 keeps it.
    install(&[p3], &e.opts()).unwrap();
    remove(&["p1".into()], &e.opts()).unwrap();
    assert!(e.at("usr/bin/other").exists() && !e.at("usr/bin/tool").exists());
    remove(&["p3".into()], &e.opts()).unwrap();
    assert!(!e.at("usr").exists());
}

#[test]
fn configuration_files() {
    let e = env();
    let a = e.pkg("a", "1.0", &[], &["/etc/a.conf"], BASIC);
    // An existing, different file is kept; the package's version lands beside it.
    fs::create_dir_all(e.at("etc")).unwrap();
    fs::write(e.at("etc/a.conf"), "mine\n").unwrap();
    install(&[a], &e.opts()).unwrap();
    assert_eq!(fs::read_to_string(e.at("etc/a.conf")).unwrap(), "mine\n");
    assert_eq!(fs::read_to_string(e.at("etc/a.conf.pur-new")).unwrap(), "v1\n");
    // An edited file survives removal under another name.
    remove(&["a".into()], &e.opts()).unwrap();
    assert!(!e.at("etc/a.conf").exists());
    assert_eq!(fs::read_to_string(e.at("etc/a.conf.pur-save")).unwrap(), "mine\n");

    // An unedited file is simply removed.
    let e2 = env();
    install(&[e2.pkg("a", "1.0", &[], &["/etc/a.conf"], BASIC)], &e2.opts()).unwrap();
    remove(&["a".into()], &e2.opts()).unwrap();
    assert!(!e2.at("etc/a.conf").exists() && !e2.at("etc/a.conf.pur-save").exists());
}

const TRIGGER_PKG: &str = r##"
mkdir -p "$pkgdir/usr/share/miau/triggers" "$pkgdir/usr/bin"
cat > "$pkgdir/usr/share/miau/triggers/10-t.kdl" <<'EOT'
trigger "log" {
    watch "usr/bin/*"
    run #"sh -c 'echo "$@" >> trig.out' sh"# targets=#true
}
trigger "never" {
    watch "usr/sbin/*"
    run "false"
}
EOT
echo 1 > "$pkgdir/usr/bin/t1"
echo 2 > "$pkgdir/usr/bin/t2"
"##;

#[test]
fn triggers_run_once_with_targets() {
    let e = env();
    install(&[e.pkg("t", "1", &[], &[], TRIGGER_PKG)], &e.opts()).unwrap();
    assert_eq!(fs::read_to_string(e.at("trig.out")).unwrap(), "usr/bin/t1 usr/bin/t2\n");
    remove(&["t".into()], &e.opts()).unwrap();
    // The trigger file is gone with the package, so removal does not run it.
    assert_eq!(fs::read_to_string(e.at("trig.out")).unwrap().lines().count(), 1);
}

#[test]
fn failing_trigger_finishes_the_transaction() {
    let e = env();
    let bad = r##"
mkdir -p "$pkgdir/usr/share/miau/triggers" "$pkgdir/usr/bin"
printf 'trigger "bad" {\n    watch "usr/bin/*"\n    run "sh -c '"'"'echo boom >&2; exit 3'"'"' sh"\n}\n' > "$pkgdir/usr/share/miau/triggers/10-bad.kdl"
printf 'trigger "good" {\n    watch "usr/bin/*"\n    run "touch ran-good"\n}\n' > "$pkgdir/usr/share/miau/triggers/20-good.kdl"
echo 1 > "$pkgdir/usr/bin/t"
"##;
    let err = install(&[e.pkg("t", "1", &[], &[], bad)], &e.opts()).unwrap_err();
    assert_eq!(err.code, TRIGGER);
    assert!(err.msg.contains("trigger bad failed") && err.msg.contains("boom"), "{}", err.msg);
    // Files and database are in place, the later trigger still ran, and the journal is closed.
    assert!(e.at("usr/bin/t").exists() && e.at("ran-good").exists());
    assert_eq!(Db::new(e.root.path()).installed().unwrap().len(), 1);
    assert!(!e.at("var/lib/miau/journal").exists());
}

#[test]
fn pending_journal_blocks_and_dry_run_touches_nothing() {
    let e = env();
    let a = e.pkg("a", "1.0", &[], &[], "mkdir -p \"$pkgdir/usr/bin\"; echo 1 > \"$pkgdir/usr/bin/a\"");
    let mut o = e.opts();
    o.dry_run = true;
    install(std::slice::from_ref(&a), &o).unwrap();
    assert!(!e.at("usr").exists() && !e.at("var").exists());

    fs::create_dir_all(e.at("var/lib/miau")).unwrap();
    fs::write(e.at("var/lib/miau/journal"), "transaction \"install\"\n").unwrap();
    assert_eq!(install(&[a], &e.opts()).unwrap_err().code, BUSY);
    assert!(!e.at("usr").exists());
}

#[test]
fn rejects_malformed_packages() {
    use std::io::Write;
    let e = env();
    let sha = |b: &[u8]| {
        let p = e.out.path().join("h");
        fs::write(&p, b).unwrap();
        miau::source::sha256_file(&p).unwrap()
    };
    let miau = "package \"m\" version=\"1\" rev=1 epoch=0 arch=\"noarch\"\n";
    let make = |name: &str, entries: Vec<(&str, Vec<u8>)>| -> PathBuf {
        let p = e.out.path().join(name);
        let mut t = tar::Builder::new(zstd::Encoder::new(fs::File::create(&p).unwrap(), 3).unwrap());
        for (n, body) in entries {
            let mut h = tar::Header::new_gnu();
            h.set_size(body.len() as u64);
            if n.ends_with('/') {
                h.set_entry_type(tar::EntryType::Directory);
                h.set_mode(0o755);
            } else {
                h.set_mode(0o644);
            }
            t.append_data(&mut h, n, &body[..]).unwrap();
        }
        t.into_inner().unwrap().finish().unwrap().flush().unwrap();
        p
    };
    let good_files = format!("d\t0755\t-\t-\tusr\nf\t0644\t2\t{}\tusr/x\n", sha(b"a\n"));

    // The same package with the right content installs, so the failures below come from the defects.
    let good = make("g.pur", vec![(".MIAU", miau.into()), (".FILES", good_files.clone().into()), ("usr/", vec![]), ("usr/x", b"a\n".to_vec())]);
    install(&[good], &e.opts()).unwrap();
    assert_eq!(fs::read_to_string(e.at("usr/x")).unwrap(), "a\n");
    remove(&["m".into()], &e.opts()).unwrap();

    // Content that differs from the inventory.
    let tampered = make("t.pur", vec![(".MIAU", miau.into()), (".FILES", good_files.clone().into()), ("usr/", vec![]), ("usr/x", b"b\n".to_vec())]);
    let err = install(&[tampered], &e.opts()).unwrap_err();
    assert!(err.msg.contains("usr/x: content does not match"), "{}", err.msg);
    assert!(!e.at("usr").exists());

    // Control files out of order.
    let order = make("o.pur", vec![(".FILES", good_files.clone().into()), (".MIAU", miau.into())]);
    assert!(install(&[order], &e.opts()).unwrap_err().msg.contains(".MIAU must come first"));

    // Inventory paths that escape the root, repeat, or skip their parent.
    for bad in ["f\t0644\t0\t-\t../x\n", "d\t0755\t-\t-\t/abs\n", "f\t0644\t2\tabc\tx\n", "f\t0644\t2\t0000000000000000000000000000000000000000000000000000000000000000\tusr/x\n", "z\t0644\t-\t-\tx\n", "d\t0755\t-\t-\ta\nd\t0755\t-\t-\ta\n"] {
        assert!(miau::pur::parse_files(bad).is_err(), "should reject {bad:?}");
    }
    assert!(miau::pur::parse_files(&good_files).is_ok());
}

#[test]
fn verify_finds_each_kind_of_difference() {
    let e = env();
    let a = e.pkg("a", "1.0", &[], &["/etc/a.conf"], BASIC);
    install(&[a], &e.opts()).unwrap();
    let root = e.root.path();
    query::verify(root, &[]).unwrap();
    assert_eq!(query::verify(root, &["nope".into()]).unwrap_err().code, NOT_FOUND);

    // Edited configuration files are not differences.
    fs::write(e.at("etc/a.conf"), "mine\n").unwrap();
    query::verify(root, &["a".into()]).unwrap();

    let broken = |what: &str| {
        let err = query::verify(root, &["a".into()]).unwrap_err();
        assert_eq!(err.code, DIFFERS, "{what}");
    };
    fs::write(e.at("usr/share/a/data"), "datb\n").unwrap();
    broken("same size, other content");
    fs::write(e.at("usr/share/a/data"), "data\n").unwrap();
    query::verify(root, &["a".into()]).unwrap();

    fs::set_permissions(e.at("usr/share/a/data"), fs::Permissions::from_mode(0o600)).unwrap();
    broken("mode");
    fs::set_permissions(e.at("usr/share/a/data"), fs::Permissions::from_mode(0o644)).unwrap();

    fs::remove_file(e.at("usr/bin/alink")).unwrap();
    std::os::unix::fs::symlink("elsewhere", e.at("usr/bin/alink")).unwrap();
    broken("link target");
    fs::remove_file(e.at("usr/bin/alink")).unwrap();
    std::os::unix::fs::symlink("a", e.at("usr/bin/alink")).unwrap();

    let copy = fs::read(e.at("usr/bin/a")).unwrap();
    fs::remove_file(e.at("usr/bin/a2")).unwrap();
    fs::write(e.at("usr/bin/a2"), copy).unwrap();
    fs::set_permissions(e.at("usr/bin/a2"), fs::Permissions::from_mode(0o4755)).unwrap();
    broken("hard link broken");
    fs::remove_file(e.at("usr/bin/a2")).unwrap();
    fs::hard_link(e.at("usr/bin/a"), e.at("usr/bin/a2")).unwrap();
    query::verify(root, &[]).unwrap();

    fs::remove_file(e.at("usr/share/a/data")).unwrap();
    broken("missing");
}

#[test]
fn owns_list_and_info() {
    let e = env();
    let a = e.pkg("a", "1.0", &[], &["/etc/a.conf"], BASIC);
    install(std::slice::from_ref(&a), &e.opts()).unwrap();
    let root = e.root.path();
    query::owns(root, &["/usr/bin/alink".into(), "/usr/share/a/".into()]).unwrap();
    assert_eq!(query::owns(root, &["/usr/bin/zzz".into()]).unwrap_err().code, NOT_FOUND);
    assert_eq!(query::owns(root, &["usr/bin/a".into()]).unwrap_err().code, USAGE);
    query::list(root, false).unwrap();
    query::info(root, "a", true).unwrap();
    query::info(root, a.to_str().unwrap(), false).unwrap();
    assert_eq!(query::info(root, "zzz", false).unwrap_err().code, NOT_FOUND);

    let run = |args: &[&str]| {
        let o = std::process::Command::new(env!("CARGO_BIN_EXE_miau")).args(["--root", root.to_str().unwrap()]).args(args).output().unwrap();
        (o.status.code().unwrap(), String::from_utf8(o.stdout).unwrap())
    };
    assert_eq!(run(&["list"]), (0, "a 1.0-1\n".into()));
    assert_eq!(run(&["list", "--explicit"]), (0, "a 1.0-1\n".into()));
    assert_eq!(run(&["owns", "/usr/bin/a2"]), (0, "/usr/bin/a2: a 1.0-1\n".into()));
    assert_eq!(run(&["owns", "/nope"]).0, 3);
    assert_eq!(run(&["verify"]).0, 0);
    let (code, out) = run(&["info", "a", "--files"]);
    assert_eq!(code, 0);
    assert!(out.starts_with("package \"a\" version=\"1.0\"") && out.contains("reason \"explicit\"") && out.contains("files {") && out.contains("usr/bin/a2"));
}

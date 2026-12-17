use miau::build::{build, Opts};
use std::{collections::HashMap, fs, io::Read, path::Path};

const RECIPE: &str = r##"
package toy version="1.0" rev=2
description "Toy package"
license "MIT"
depends glibc
source "hello.sh"
config "/etc/toy.conf"

build #"""
    test "$pkgname" = toy && test "$pkgver" = 1.0
    test -z "${srcdir+x}" || test -n "$srcdir"
    """#

check #"""
    echo check-ran > "$srcdir/../check-marker"
    """#

install #"""
    install -Dm755 "$srcdir/hello.sh" "$pkgdir/usr/bin/hello"
    ln "$pkgdir/usr/bin/hello" "$pkgdir/usr/bin/hello2"
    ln -s hello "$pkgdir/usr/bin/hi"
    install -Dm644 /dev/null "$pkgdir/usr/lib/libx.la"
    install -Dm644 /dev/null "$pkgdir/usr/share/info/dir"
    echo "root=$srcdir" | install -Dm644 /dev/stdin "$pkgdir/usr/share/doc/toy/leak"
    echo "key=1" | install -Dm644 /dev/stdin "$pkgdir/etc/toy.conf"
    """#
"##;

fn recipe_dir(name: &str, body: &str) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("recipe.kdl"), body.replace("toy", name)).unwrap();
    fs::write(d.path().join("hello.sh"), "#!/bin/sh\necho hello\n").unwrap();
    d
}

fn opts(out: &Path, skip_check: bool) -> Opts {
    Opts { skip_check, output: out.to_path_buf(), jobs: 2 }
}

/// Entry names in archive order, and the text of the two control files.
fn read_pur(p: &Path) -> (Vec<String>, HashMap<String, String>) {
    let dec = zstd::Decoder::new(fs::File::open(p).unwrap()).unwrap();
    let (mut names, mut texts) = (vec![], HashMap::new());
    for e in tar::Archive::new(dec).entries().unwrap() {
        let mut e = e.unwrap();
        let name = e.path().unwrap().to_string_lossy().trim_end_matches('/').to_string();
        if name.starts_with('.') {
            let mut s = String::new();
            e.read_to_string(&mut s).unwrap();
            texts.insert(name.clone(), s);
        }
        names.push(name);
    }
    (names, texts)
}

#[test]
fn builds_a_package() {
    let rd = recipe_dir("toy", RECIPE);
    let out = tempfile::tempdir().unwrap();
    let pur = build(rd.path(), &opts(out.path(), false)).unwrap();
    assert_eq!(pur.file_name().unwrap(), "toy-1.0-2-noarch.pur");

    let (names, texts) = read_pur(&pur);
    assert_eq!(&names[..2], [".MIAU", ".FILES"]);
    assert!(!names.iter().any(|n| n.ends_with(".la") || n.ends_with("info/dir")));

    let miau: kdl::KdlDocument = texts[".MIAU"].parse().unwrap();
    let pkg = miau.get("package").unwrap();
    assert_eq!(pkg.get("arch").and_then(|v| v.as_string()), Some("noarch"));
    assert_eq!(pkg.get("rev").and_then(|v| v.as_integer()), Some(2));
    assert_eq!(miau.get("depends").unwrap().get(0).and_then(|v| v.as_string()), Some("glibc"));
    assert!(texts[".MIAU"].contains("installed-size "));

    let rows: HashMap<&str, Vec<&str>> = texts[".FILES"].lines().map(|l| { let f: Vec<_> = l.split('\t').collect(); (f[4], f) }).collect();
    assert_eq!(rows["usr/bin/hello"][0], "f");
    assert_eq!(rows["usr/bin/hello"][1], "0755");
    assert_eq!(rows["usr/bin/hello2"][0], "h");
    assert_eq!(rows["usr/bin/hello2"][5], "usr/bin/hello");
    assert_eq!(rows["usr/bin/hello2"][3], rows["usr/bin/hello"][3]);
    assert_eq!(rows["usr/bin/hi"][0], "l");
    assert_eq!(rows["usr/bin/hi"][5], "hello");
    assert_eq!(rows["etc/toy.conf"][0], "c");
    assert_eq!(rows["usr"][0], "d");
    assert_eq!(rows["etc/toy.conf"][2], "6");
}

#[test]
fn skip_check_and_failures() {
    let out = tempfile::tempdir().unwrap();
    // A failing check stops the build unless skipped.
    let failing = RECIPE.replace("echo check-ran > \"$srcdir/../check-marker\"", "false");
    let rd = recipe_dir("toy2", &failing);
    let err = build(rd.path(), &opts(out.path(), false)).unwrap_err();
    assert!(err.contains("stage `check`"), "{err}");
    assert!(build(rd.path(), &opts(out.path(), true)).is_ok());

    // An install that leaves nothing, a missing config and a missing local source are errors.
    let empty = "package e version=\"1\"\ndescription \"d\"\nlicense \"MIT\"\ninstall \"true\"\n";
    assert!(build(recipe_dir("e", empty).path(), &opts(out.path(), false)).unwrap_err().contains("no files"));
    let noconf = RECIPE.replace("config \"/etc/toy.conf\"", "config \"/etc/other.conf\"");
    assert!(build(recipe_dir("toy3", &noconf).path(), &opts(out.path(), false)).unwrap_err().contains("config"));
    let nosrc = RECIPE.replace("hello.sh\"\nconfig", "absent.sh\"\nconfig");
    assert!(build(recipe_dir("toy4", &nosrc).path(), &opts(out.path(), false)).unwrap_err().contains("absent.sh"));
}

#[test]
fn rfc3339_known_dates() {
    assert_eq!(miau::pack::rfc3339(0), "1970-01-01T00:00:00Z");
    assert_eq!(miau::pack::rfc3339(1_781_000_000), "2026-06-09T10:13:20Z");
    assert_eq!(miau::pack::rfc3339(951_782_400), "2000-02-29T00:00:00Z");
}

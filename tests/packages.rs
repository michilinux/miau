//! Parses every recipe of a michilinux-packages checkout.
//! Run with: MIAU_PACKAGES=/path/to/michilinux-packages cargo test -- --nocapture

#[test]
fn all_packages_parse() {
    let Ok(dir) = std::env::var("MIAU_PACKAGES") else {
        eprintln!("MIAU_PACKAGES not set, skipping");
        return;
    };
    let (mut ok, mut bad) = (0, vec![]);
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path().join("recipe.kdl");
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        match miau::recipe::parse(&text) {
            Ok(r) if path.parent().unwrap().file_name().unwrap() == r.name.as_str() => ok += 1,
            Ok(r) => bad.push(format!("{}: package name `{}` differs from directory", path.display(), r.name)),
            Err(e) => bad.push(format!("{}: {e}", path.display())),
        }
    }
    println!("{ok} recipes ok, {} failed", bad.len());
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

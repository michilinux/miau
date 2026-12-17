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
    // Trigger files shipped next to the recipes: NN-name.kdl.
    let mut triggers = 0;
    for entry in std::fs::read_dir(&dir).unwrap().flatten() {
        let Ok(files) = std::fs::read_dir(entry.path()) else { continue };
        for f in files.flatten().map(|f| f.path()) {
            let name = f.file_name().unwrap().to_string_lossy().to_string();
            let numbered = name.len() > 3 && name.as_bytes()[..2].iter().all(u8::is_ascii_digit) && name.as_bytes()[2] == b'-';
            if numbered && name.ends_with(".kdl") {
                match miau::trigger::parse(&std::fs::read_to_string(&f).unwrap()) {
                    Ok(_) => triggers += 1,
                    Err(e) => bad.push(format!("{}: {e}", f.display())),
                }
            }
        }
    }
    println!("{triggers} trigger files ok");
    println!("{ok} recipes ok, {} failed", bad.len());
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

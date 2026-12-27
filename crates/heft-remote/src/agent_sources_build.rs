use std::{env, fs, path::Path};

fn collect(root: &Path, path: &Path, files: &mut Vec<String>) {
    println!("cargo:rerun-if-changed={}", path.display());
    if path.is_symlink() {
        return;
    }
    if path.is_dir() {
        for entry in fs::read_dir(path).unwrap() {
            collect(root, &entry.unwrap().path(), files);
        }
    } else if path.extension().is_some_and(|ext| ext == "rs")
        || path.ends_with("Cargo.toml")
        || path.ends_with("Cargo.lock")
    {
        let relative = path.strip_prefix(root).unwrap();
        files.push(format!("({relative:?}, include_bytes!({path:?})),"));
    }
}

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap();
    let mut files = Vec::new();
    collect(root, &root.join("Cargo.lock"), &mut files);
    for name in [
        "heft-config",
        "heft-core",
        "heft-lenses",
        "heft-scanner",
        "heft-agent",
    ] {
        let dir = root.join("crates").join(name);
        collect(root, &dir.join("Cargo.toml"), &mut files);
        collect(root, &dir.join("src"), &mut files);
    }
    collect(root, &root.join("crates/heft-lenses/benches"), &mut files);
    files.sort();
    fs::write(
        Path::new(&env::var_os("OUT_DIR").unwrap()).join("agent_sources.rs"),
        format!("&[{}]", files.join("\n")),
    )
    .unwrap();
}

use std::{env, fs, path::PathBuf};

fn main() {
    const MANIFEST: &str = "FILESMATE_SETUP_PACKAGE_MANIFEST";
    println!("cargo:rerun-if-env-changed={MANIFEST}");
    let destination = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("PackageManifest.json");
    let bytes = match env::var_os(MANIFEST) {
        Some(path) => {
            println!("cargo:rerun-if-changed={}", PathBuf::from(&path).display());
            fs::read(path).expect("read the verified package manifest")
        }
        None => Vec::new(),
    };
    fs::write(destination, bytes).expect("embed the verified package manifest");
}

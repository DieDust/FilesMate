use std::{env, fs, path::PathBuf, process::Command};
fn main() {
    println!("cargo:rerun-if-changed=assets/filesmate.ico");
    println!("cargo:rerun-if-changed=assets/filesmate.rc");
    println!("cargo:rerun-if-env-changed=FILESMATE_RELEASE_VERSION");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo OUT_DIR"));
    let version = env::var("FILESMATE_RELEASE_VERSION").unwrap_or_else(|_| env!("CARGO_PKG_VERSION").into());
    assert!(version.bytes().all(|c| c.is_ascii_alphanumeric() || b".+-".contains(&c)), "invalid release version");
    let notes_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../release-notes").join(format!("{version}.md"));
    println!("cargo:rerun-if-changed={}", notes_path.display());
    let notes = match fs::read_to_string(&notes_path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => panic!("Cannot read release notes at {}: {error}", notes_path.display()),
    };
    fs::write(out.join("release-notes.md"), notes).expect("Cannot embed release notes");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") { return; }
    assert_eq!(env::var("CARGO_CFG_TARGET_ENV").as_deref(), Ok("msvc"), "FilesMate Windows resources require the supported MSVC toolchain");
    // Use the already required Windows SDK resource compiler. No dependency
    // versions or Cargo lock graph need to change to embed our existing logo.
    let output = out.join("filesmate-icon.res");
    let status=Command::new("rc.exe").arg("/nologo").arg("/d").arg(format!("FILESMATE_VERSION_STRING=\"{version}\""))
        .arg("/fo").arg(&output)
        .arg("assets/filesmate.rc").status().expect("Windows SDK rc.exe is required (run from the configured MSVC environment)");
    assert!(status.success(), "FilesMate icon resource compilation failed");
    println!("cargo:rustc-link-arg-bin=filesmate-rust={}",output.display());
}

use std::{env, fs, path::PathBuf, process::Command};
fn main() {
    println!("cargo:rerun-if-changed=assets/filesmate.ico");
    println!("cargo:rerun-if-changed=assets/filesmate.rc");
    println!("cargo:rerun-if-env-changed=FILESMATE_RELEASE_VERSION");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo OUT_DIR"));
    let explicit_version = env::var("FILESMATE_RELEASE_VERSION").ok();
    let version = explicit_version.clone().unwrap_or_else(|| env!("CARGO_PKG_VERSION").into());
    assert!(version.bytes().all(|c| c.is_ascii_alphanumeric() || b".+-".contains(&c)), "invalid release version");
    let notes_dir = PathBuf::from("../../release-notes");
    let exact_path = notes_dir.join(format!("{version}.md"));
    let notes_path = if exact_path.exists() || explicit_version.is_some() {
        exact_path
    } else {
        println!("cargo:rerun-if-changed={}", notes_dir.display());
        fs::read_dir(&notes_dir)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("md"))
            .max()
            .unwrap_or(exact_path)
    };
    println!("cargo:rerun-if-changed={}", notes_path.display());
    let notes = match fs::read_to_string(&notes_path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => panic!("Cannot read release notes at {}: {error}", notes_path.display()),
    };
    fs::write(out.join("release-notes.md"), notes).expect("Cannot embed release notes");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") { return; }
    assert_eq!(env::var("CARGO_CFG_TARGET_ENV").as_deref(), Ok("msvc"), "FilesMate Windows resources require the supported MSVC toolchain");
    // Split-pane drag completion may nest GPUI layout, operation notifications
    // and painting on the main thread. The 1 MiB MSVC default exhausted the
    // stack in an unoptimized x64 build. Leave the initial commit unchanged.
    if env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("x86_64") {
        println!("cargo:rustc-link-arg-bin=filesmate-rust=/STACK:4194304");
    }
    // Use the already required Windows SDK resource compiler. No dependency
    // versions or Cargo lock graph need to change to embed our existing logo.
    let output = out.join("filesmate-icon.res");
    let status=Command::new("rc.exe").arg("/nologo").arg("/d").arg(format!("FILESMATE_VERSION_STRING=\"{version}\""))
        .arg("/fo").arg(&output)
        .arg("assets/filesmate.rc").status().expect("Windows SDK rc.exe is required (run from the configured MSVC environment)");
    assert!(status.success(), "FilesMate icon resource compilation failed");
    println!("cargo:rustc-link-arg-bin=filesmate-rust={}",output.display());
}

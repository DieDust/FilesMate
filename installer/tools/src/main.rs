mod dev;
mod files;
mod nsis;
mod preview;
mod release;
mod signing;
#[cfg(windows)]
mod windows;

use std::{
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(about = "Build, verify, and sign FilesMate Windows releases")]
struct Cli {
    #[command(subcommand)]
    command: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Stage, verify, and package a Windows release and portable ZIP.
    Release(release::Args),
    /// Package a verified application stage with NSIS.
    Nsis(nsis::Args),
    /// Package the native launcher preview with NSIS.
    NativePreview(preview::Args),
    /// Sign the Windows x64 update record.
    SignUpdate(signing::Args),
    /// Prepare or verify the current account's DPAPI-protected publisher key.
    InitPublisherKey,
    /// Generate or verify the tag icon pack.
    TagIcons(dev::IconArgs),
    /// Bind and emit the cloud settings regression harness.
    CloudBoundary(dev::CloudArgs),
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Action::Release(args) => release::run(args),
        Action::Nsis(args) => nsis::run(args),
        Action::NativePreview(args) => preview::run(args),
        Action::SignUpdate(args) => signing::run(args),
        Action::InitPublisherKey => signing::init_local(),
        Action::TagIcons(args) => dev::icons(args),
        Action::CloudBoundary(args) => dev::cloud_boundary(args),
    }
}

fn repo() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
}

fn execute(command: &mut Command) -> Result<()> {
    let program = command.get_program().to_owned();
    let status = command
        .status()
        .with_context(|| format!("Starting {}", program.to_string_lossy()))?;
    ensure!(
        status.success(),
        "{} exited with {status}",
        program.to_string_lossy()
    );
    Ok(())
}

fn makensis(path: Option<PathBuf>) -> Result<PathBuf> {
    let path = path
        .or_else(|| {
            let name = if cfg!(windows) {
                "makensis.exe"
            } else {
                "makensis"
            };
            std::env::var_os("PATH").and_then(|path| {
                std::env::split_paths(&path)
                    .map(|directory| directory.join(name))
                    .find(|file| file.is_file())
            })
        })
        .context("Install NSIS and add it to PATH, or specify --makensis")?;
    files::existing(&path)
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Version<'a> {
    components: [u32; 5],
    polish: &'a str,
}

impl<'a> Version<'a> {
    fn parse(text: &'a str) -> Result<Self> {
        let invalid = || format!("Unsupported FilesMate release version {text}");
        let (base, build) = text.split_once("-test-beta.").with_context(invalid)?;
        let (date, polish) = build.split_once(".polish").with_context(invalid)?;
        let pieces: Vec<_> = base.split('.').collect();
        ensure!(pieces.len() == 3 && date.len() == 8, "{}", invalid());
        let mut components = [0; 5];
        for (slot, value) in components
            .iter_mut()
            .zip(pieces.into_iter().chain([date, polish]))
        {
            ensure!(
                !value.is_empty() && value.len() <= 9 && value.bytes().all(|b| b.is_ascii_digit()),
                "{}",
                invalid()
            );
            *slot = value.parse().with_context(invalid)?;
        }
        Ok(Self { components, polish })
    }

    fn file_version(self) -> String {
        let [major, minor, patch, _, polish] = self.components;
        format!("{major}.{minor}.{patch}.{polish}")
    }
}

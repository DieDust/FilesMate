use std::{
    fs::{self, File, OpenOptions},
    io::{BufReader, Read, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::{Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};

pub fn existing(path: &Path) -> Result<PathBuf> {
    dunce::canonicalize(path).with_context(|| format!("Resolving {}", path.display()))
}

pub fn output(path: &Path) -> Result<PathBuf> {
    let path = std::path::absolute(path)?;
    if path.exists() {
        return existing(&path);
    }
    let parent = path.parent().context("Output needs a parent directory")?;
    let name = path.file_name().context("Output needs a file name")?;
    fs::create_dir_all(parent)?;
    Ok(existing(parent)?.join(name))
}

pub fn relative_name(name: &str) -> Result<PathBuf> {
    let mut path = PathBuf::new();
    for part in name.split('/') {
        ensure!(
            !part.is_empty()
                && part != "."
                && part != ".."
                && !part.ends_with(['.', ' '])
                && !part
                    .chars()
                    .any(|c| c.is_control() || "<>:\"\\|?*".contains(c)),
            "Invalid package path {name:?}"
        );
        path.push(part);
    }
    Ok(path)
}

pub fn read(path: &Path) -> Result<Vec<u8>> {
    fs::read(path).with_context(|| format!("Reading {}", path.display()))
}

pub fn json<T: DeserializeOwned>(path: &Path) -> Result<T> {
    serde_json::from_slice(&read(path)?)
        .with_context(|| format!("Reading JSON from {}", path.display()))
}

pub fn write_json(path: &Path, data: &impl Serialize) -> Result<()> {
    let mut file = File::create(path).with_context(|| format!("Writing {}", path.display()))?;
    serde_json::to_writer_pretty(&mut file, data)?;
    file.write_all(b"\n")?;
    Ok(())
}

pub fn sha_bytes(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub fn sha(path: &Path) -> Result<String> {
    let input =
        File::open(path).with_context(|| format!("Opening {} for SHA-256", path.display()))?;
    sha_reader(BufReader::new(input))
}

pub fn sha_reader(mut input: impl Read) -> Result<String> {
    let mut hash = Sha256::new();
    let mut buffer = [0; 64 * 1024];
    loop {
        let size = input.read(&mut buffer)?;
        if size == 0 {
            return Ok(format!("{:x}", hash.finalize()));
        }
        hash.update(&buffer[..size]);
    }
}

pub fn copy_new(mut source: impl Read, destination: &Path) -> Result<u64> {
    fs::create_dir_all(destination.parent().context("Missing output directory")?)?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)
        .with_context(|| format!("Creating {}", destination.display()))?;
    Ok(std::io::copy(&mut source, &mut file)?)
}

use std::{
    env,
    fs::{self, File},
    io::{BufReader, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, anyhow, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use clap::Args as ParseArgs;
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::{Version, files, repo};

const MAX_NOTES: usize = 16 * 1024;

#[derive(ParseArgs)]
pub(crate) struct Args {
    tag: String,
    installer: PathBuf,
    output: PathBuf,
    #[arg(long)]
    notes: Option<PathBuf>,
    #[arg(long)]
    previous: Option<PathBuf>,
}

#[derive(Serialize)]
struct Record<'a> {
    schema: u8,
    repository: &'static str,
    platform: &'static str,
    tag: &'a str,
    installer: &'a str,
    bytes: u64,
    sha256: String,
    notes: String,
}

#[derive(Deserialize)]
struct Envelope {
    payload: String,
    signature: String,
}

#[derive(Deserialize)]
struct PreviousRelease {
    tag: String,
}

pub(crate) fn run(args: Args) -> Result<()> {
    let version = version(&args.tag)?;
    let name = args
        .installer
        .file_name()
        .and_then(|name| name.to_str())
        .context("The update installer needs a valid file name")?;
    ensure!(
        installer_matches(name, version.components[4]),
        "The Windows x64 installer name does not match its release tag"
    );
    let installer = File::open(&args.installer)?;
    let bytes = installer.metadata()?.len();
    ensure!(
        (1024..=256 * 1024 * 1024).contains(&bytes),
        "Installer size is outside the update channel limit"
    );

    let seed = signing_seed()?;
    let key = key_from_seed(&seed)?;
    ensure!(
        key.public_key().as_ref() == read_public_key()?,
        "The signing key does not match the FilesMate public key"
    );
    if let Some(previous) = args.previous {
        let envelope: Envelope = files::json(&previous)?;
        let payload = STANDARD.decode(envelope.payload)?;
        let signature = STANDARD.decode(envelope.signature)?;
        UnparsedPublicKey::new(&ED25519, key.public_key())
            .verify(&payload, &signature)
            .map_err(|_| anyhow!("The previous update record has an invalid signature"))?;
        let old: PreviousRelease = serde_json::from_slice(&payload)?;
        if version.components < self::version(&old.tag)?.components {
            return Ok(());
        }
    }
    let record = Record {
        schema: 1,
        repository: "DieDust/FilesMate",
        platform: "windows-x64",
        tag: &args.tag,
        installer: name,
        bytes,
        sha256: files::sha_reader(BufReader::new(installer))?,
        notes: args
            .notes
            .as_deref()
            .map(read_notes)
            .transpose()?
            .unwrap_or_default(),
    };
    let payload = serde_json::to_vec(&record)?;
    let encoded = format!(
        "{{\"payload\": \"{}\", \"signature\": \"{}\"}}\n",
        STANDARD.encode(&payload),
        STANDARD.encode(key.sign(&payload)),
    );
    ensure!(
        encoded.len() <= 64 * 1024,
        "The signed update record is too large"
    );
    File::create_new(args.output)?.write_all(encoded.as_bytes())?;
    Ok(())
}

fn installer_matches(name: &str, polish: u32) -> bool {
    name == format!("FilesMate-Polish{polish}-Setup-x64.exe")
        || name == format!("FilesMate-Rust-Polish{polish}-Upgrade-x64.exe")
        || name
            .strip_prefix(&format!("FilesMate-TestBeta-Polish{polish}-SetupR"))
            .and_then(|name| name.strip_suffix("-x64-Setup.exe"))
            .is_some_and(|number| {
                (1..=6).contains(&number.len()) && number.bytes().all(|b| b.is_ascii_digit())
            })
}

fn read_notes(path: &Path) -> Result<String> {
    let notes = fs::read_to_string(path)?;
    let notes = notes
        .strip_prefix('\u{feff}')
        .unwrap_or(&notes)
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    Ok(notes[..notes.floor_char_boundary(MAX_NOTES.min(notes.len()))].to_owned())
}

fn version(tag: &str) -> Result<Version<'_>> {
    Version::parse(
        tag.strip_prefix('v')
            .context("Only Windows test-channel release tags are supported")?,
    )
}

fn public_key_path() -> PathBuf {
    repo().join("crates/desktop/src/updates/publisher-ed25519.pub")
}

fn read_public_key() -> Result<Vec<u8>> {
    Ok(STANDARD.decode(fs::read_to_string(public_key_path())?.trim())?)
}

fn key_from_seed(seed: &[u8]) -> Result<Ed25519KeyPair> {
    Ed25519KeyPair::from_seed_unchecked(seed).map_err(|_| anyhow!("Invalid Ed25519 signing seed"))
}

fn signing_seed() -> Result<Zeroizing<Vec<u8>>> {
    if let Some(seed) = env::var_os("FILESMATE_UPDATE_SIGNING_SEED").filter(|seed| !seed.is_empty())
    {
        let seed = Zeroizing::new(
            seed.into_string()
                .map_err(|_| anyhow!("The signing seed must use base64"))?,
        );
        let mut decoded = Zeroizing::new(Vec::new());
        STANDARD
            .decode_vec(seed.as_bytes(), &mut decoded)
            .context("The signing seed must use valid base64")?;
        return Ok(decoded);
    }
    local_seed()
}

#[cfg(windows)]
fn local_key_path() -> Result<PathBuf> {
    Ok(PathBuf::from(
        env::var_os("LOCALAPPDATA").context("LOCALAPPDATA is required for DPAPI signing")?,
    )
    .join("FilesMate-Release-Publisher/update-ed25519-v1.dpapi"))
}

#[cfg(windows)]
fn local_seed() -> Result<Zeroizing<Vec<u8>>> {
    let protected = files::read(&local_key_path()?)?;
    dpapi(&protected, true)
}

#[cfg(not(windows))]
fn local_seed() -> Result<Zeroizing<Vec<u8>>> {
    anyhow::bail!("Supply the release key through FILESMATE_UPDATE_SIGNING_SEED")
}

#[cfg(windows)]
pub(crate) fn init_local() -> Result<()> {
    use ring::rand::{SecureRandom, SystemRandom};

    let path = local_key_path()?;
    let public = public_key_path();
    let seed = if path.exists() {
        local_seed()?
    } else {
        ensure!(
            !public.exists(),
            "Publisher public key exists. Use the matching private key"
        );
        let mut seed = Zeroizing::new(vec![0; 32]);
        SystemRandom::new()
            .fill(seed.as_mut_slice())
            .map_err(|_| anyhow!("Could not generate a publisher key"))?;
        let protected = dpapi(&seed, false)?;
        fs::create_dir_all(path.parent().unwrap())?;
        File::create_new(&path)?.write_all(&protected)?;
        seed
    };
    let key = key_from_seed(&seed)?;
    if public.exists() {
        ensure!(
            read_public_key()? == key.public_key().as_ref(),
            "The local publisher key and repository public key differ"
        );
    } else {
        writeln!(
            File::create_new(&public)?,
            "{}",
            STANDARD.encode(key.public_key())
        )?;
    }
    Ok(())
}

#[cfg(not(windows))]
pub(crate) fn init_local() -> Result<()> {
    anyhow::bail!("Initializing a local DPAPI publisher key requires Windows")
}

#[cfg(windows)]
fn dpapi(input: &[u8], decrypt: bool) -> Result<Zeroizing<Vec<u8>>> {
    use ::windows::{
        Win32::{
            Foundation::{HLOCAL, LocalFree},
            Security::Cryptography::{
                CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
            },
        },
        core::PCWSTR,
    };
    use zeroize::Zeroize;

    let source = CRYPT_INTEGER_BLOB {
        cbData: input.len().try_into()?,
        pbData: input.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // DPAPI borrows the source buffer and returns a LocalAlloc-owned output buffer.
    unsafe {
        if decrypt {
            CryptUnprotectData(
                &source,
                None,
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )?;
        } else {
            CryptProtectData(
                &source,
                PCWSTR::null(),
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )?;
        }
        ensure!(!output.pbData.is_null(), "DPAPI returned no data");
        let bytes = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let result = Zeroizing::new(bytes.to_vec());
        if decrypt {
            bytes.zeroize();
        }
        let _ = LocalFree(Some(HLOCAL(output.pbData.cast())));
        Ok(result)
    }
}

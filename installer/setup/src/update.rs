use std::{
    fs::{self, File},
    io::BufReader,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use serde::Deserialize;

use crate::{
    installation::{Setup, update_receipt},
    ownership::{MAIN, full_path, no_reparse, read_limited, same_path, sha_stream},
    package::require_version,
    process::{Identity, request_exit},
};

#[derive(Deserialize)]
struct Request {
    schema: u8,
    product: String,
    from_version: String,
    to_version: String,
    target: PathBuf,
    setup_sha256: String,
    notes: String,
    client_pid: u32,
}

pub(crate) fn apply(setup: &Setup<'_>, executable: &Path, request: &Path) -> Result<u32> {
    let request_path = full_path(request)?;
    let setup_path = full_path(executable)?;
    let stage = request_path
        .parent()
        .context("The update request has no staging folder")?;
    let profile = setup.package.channel.profile(&setup.env.local);
    let updates = profile.join("data").join("updates-v1");
    let stage_name = stage
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_prefix("stage-"));
    ensure!(
        stage
            .parent()
            .is_some_and(|parent| same_path(parent, &updates))
            && stage_name.is_some_and(|name| name.len() == 32 && lower_hex(name))
            && request_path
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("request.json"))
            && same_path(&setup_path, &stage.join("setup.exe")),
        "The update request is outside FilesMate's expected staging folder"
    );
    no_reparse(&setup_path)?;
    let request: Request = serde_json::from_slice(&read_limited(&request_path, 65_536)?)?;
    ensure!(
        request.schema == 1
            && request.product == setup.package.channel.id
            && request.to_version == setup.package.manifest.version
            && request.notes.len() <= 16 * 1024
            && request.setup_sha256.len() == 64
            && lower_hex(&request.setup_sha256)
            && request.setup_sha256 == sha_stream(BufReader::new(File::open(&setup_path)?))?,
        "The update request does not match this installer"
    );
    require_version(&request.from_version, &request.to_version, true)?;
    let selected = setup.inspect(&request.target)?;
    let target = &selected.install.target;
    let old = selected
        .previous
        .as_ref()
        .context("In-app updates require a verified installation")?;
    ensure!(
        same_path(target, &request.target) && old.owner.version == request.from_version,
        "The source installation changed before updating"
    );
    let source = target.join(MAIN);
    let client =
        Identity::get(request.client_pid).context("The FilesMate update initiator has exited")?;
    ensure!(
        same_path(&client.path, &source) && client.same_user()?,
        "The update initiator is not the selected FilesMate installation"
    );
    setup.package.verify_payload(&selected.install)?;

    if !approved(stage, &client)? {
        return Ok(2);
    }
    let current = setup.inspect(target)?;
    ensure!(
        current
            .previous
            .as_ref()
            .is_some_and(|entry| entry.marker_bytes == old.marker_bytes),
        "The installation changed while waiting for FilesMate to close"
    );
    request_exit(target, old)?;
    if let Err(error) = setup.install(&selected) {
        if let Ok(previous) = setup.package.previous(&selected.install, false) {
            if previous.owner.version == request.from_version && setup.env.fixture.is_none() {
                let _ = std::process::Command::new(source)
                    .current_dir(target)
                    .spawn();
            }
        }
        return Err(error);
    }
    let receipt = update_receipt(
        &selected.install,
        &request.from_version,
        &request.to_version,
        &request.notes,
    );
    setup.launch(target)?;
    receipt?;
    Ok(0)
}

fn approved(stage: &Path, client: &Identity) -> Result<bool> {
    let ready = stage.join("ready");
    let proceed = stage.join("proceed");
    let cancel = stage.join("cancel");
    no_reparse(&ready)?;
    File::create_new(ready)?;
    let timeout = Instant::now() + Duration::from_secs(15 * 60);
    let mut next_owner_check = Instant::now();
    while Instant::now() < timeout {
        if signal(&cancel)? {
            return Ok(false);
        }
        if signal(&proceed)? {
            return Ok(true);
        }
        if Instant::now() >= next_owner_check {
            next_owner_check = Instant::now() + Duration::from_secs(1);
            if !Identity::get(client.pid).is_some_and(|now| {
                now.started == client.started && same_path(&now.path, &client.path)
            }) {
                return Ok(false);
            }
        }
        thread::sleep(Duration::from_millis(100));
    }
    anyhow::bail!("Timed out waiting for FilesMate to approve the update")
}

fn signal(path: &Path) -> Result<bool> {
    no_reparse(path)?;
    match fs::metadata(path) {
        Ok(info) => {
            ensure!(info.is_file(), "Invalid FilesMate update signal");
            Ok(true)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

fn lower_hex(s: &str) -> bool {
    s.bytes()
        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

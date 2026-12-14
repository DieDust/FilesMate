use super::release::{self, Available};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use ring::signature::{ED25519, UnparsedPublicKey};
use serde::Deserialize;

pub(super) const PREFIXES: &[&str] = &["https://gh-proxy.org/", "https://ghfast.top/"];
pub(super) const MANIFEST: &str =
    "https://github.com/DieDust/FilesMate/releases/download/update-channel/FilesMate-Update-x64.json";
pub(super) const LIMIT: u64 = 64 * 1024;
const PUBLISHER_KEY: &str = include_str!("publisher-ed25519.pub");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    payload: String,
    signature: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema: u32,
    repository: String,
    platform: String,
    tag: String,
    installer: String,
    bytes: u64,
    sha256: String,
    notes: String,
}

pub(super) fn select(bytes: &[u8], current: &str, mirror: Option<&'static str>)
    -> Result<Option<Available>, &'static str>
{
    let key = STANDARD.decode(PUBLISHER_KEY.trim()).map_err(|_| fm_settings::localization::tr("FilesMate 发布公钥无效"))?;
    select_with_key(bytes, current, mirror, &key)
}

fn select_with_key(bytes: &[u8], current: &str, mirror: Option<&'static str>, key: &[u8])
    -> Result<Option<Available>, &'static str>
{
    let invalid = fm_settings::localization::tr("镜像的版本信息未通过 FilesMate 发布签名校验");
    if bytes.len() as u64 > LIMIT { return Err(invalid); }
    let envelope: Envelope = serde_json::from_slice(bytes).map_err(|_| invalid)?;
    let payload = STANDARD.decode(envelope.payload).map_err(|_| invalid)?;
    let signature = STANDARD.decode(envelope.signature).map_err(|_| invalid)?;
    UnparsedPublicKey::new(&ED25519, key).verify(&payload, &signature).map_err(|_| invalid)?;

    let manifest: Manifest = serde_json::from_slice(&payload).map_err(|_| invalid)?;
    let version = release::version(&manifest.tag).ok_or(invalid)?;
    if manifest.schema != 1 || manifest.repository != release::REPOSITORY
        || manifest.platform != "windows-x64" || !manifest.tag.starts_with('v')
        || !release::installer(&manifest.installer, version)
        || !(1024..=release::MAX_PACKAGE).contains(&manifest.bytes)
        || manifest.sha256.len() != 64 || !manifest.sha256.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(invalid);
    }
    let current = release::version(current).ok_or(fm_settings::localization::tr("此版本未加入 Rust 测试版更新通道"))?;
    if version <= current { return Ok(None); }
    Ok(Some(Available {
        version: manifest.tag[1..].to_owned(),
        notes: release::update_notes(&manifest.notes),
        asset_url: release::asset_url(&manifest.tag, &manifest.installer),
        bytes: manifest.bytes,
        sha: manifest.sha256.to_ascii_lowercase(),
        mirror,
    }))
}

pub(super) fn downloads(available: &Available) -> impl Iterator<Item = String> + '_ {
    available.mirror.into_iter()
        .chain(std::iter::once(""))
        .chain(PREFIXES.iter().copied().filter(|prefix| Some(*prefix) != available.mirror))
        .map(|prefix| format!("{prefix}{}", available.asset_url))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::{rand::SystemRandom, signature::{Ed25519KeyPair, KeyPair}};
    use serde_json::json;
    use std::prelude::v1::test;

    #[test]
    fn mirror_requires_the_publishers_signature_before_selecting_an_installer() {
        let seed = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
        let publisher = Ed25519KeyPair::from_pkcs8(seed.as_ref()).unwrap();
        let document = json!({
            "schema": 1, "repository": "DieDust/FilesMate", "platform": "windows-x64",
            "tag": "v0.1.0-test-beta.20261205.polish312",
            "installer": "FilesMate-Polish312-Setup-x64.exe", "bytes": 4096,
            "sha256": "ab".repeat(32), "notes": "Update",
        });
        let payload = serde_json::to_vec(&document).unwrap();
        let signed = publisher.sign(&payload);
        let envelope = |value: &[u8]| json!({
            "payload": STANDARD.encode(value), "signature": STANDARD.encode(signed.as_ref()),
        }).to_string().into_bytes();
        let version = "0.1.0-test-beta.20261205.polish311";
        let key = publisher.public_key().as_ref();
        let source = Some(PREFIXES[0]);
        let candidate = select_with_key(&envelope(&payload), version, source, key).unwrap().unwrap();
        assert_eq!(candidate.version, "0.1.0-test-beta.20261205.polish312");
        assert_eq!(downloads(&candidate).next().unwrap(), format!("{}{}", PREFIXES[0], candidate.asset_url));
        assert!(select_with_key(&envelope(&payload), &candidate.version, source, key).unwrap().is_none());
        assert!(select(&envelope(&payload), version, source).is_err());
        let mut forged = payload;
        forged.push(b' ');
        assert!(select_with_key(&envelope(&forged), version, source, key).is_err());
    }
}

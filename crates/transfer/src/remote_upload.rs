//! WebDAV and SFTP must consume exactly the relative paths from the manifest.
//! The UI supplies the selected directory relative to the configured server root.
use super::*;
use crate::{localsend::OutboundFileItem, sanitize::validate_single_name};
use fm_settings::localization::{format as message, tr};
use std::collections::HashSet;

enum Target {
    Dav(WebDavEndpoint),
    Sftp(SftpEndpoint),
}

fn relative(raw: &str) -> Result<&str, String> {
    let rel = raw.trim_matches('/');
    if !rel.is_empty() {
        for segment in rel.split('/') {
            if validate_single_name(segment).as_deref() != Ok(segment) {
                return Err(message("无效的上传路径 {path}", &[("path", raw.into())]));
            }
        }
    }
    Ok(rel)
}

pub(super) async fn run(
    inner: Arc<ServiceInner>,
    source: RemoteSource,
    dest: String,
    sources: Vec<PathBuf>,
) -> Result<(), String> {
    let target = {
        let config = inner.config.read().await;
        match source {
            RemoteSource::WebDav { server_id } => Target::Dav(
                config
                    .webdav_servers
                    .iter()
                    .find(|s| s.id == server_id)
                    .cloned()
                    .ok_or_else(|| tr("未找到 WebDAV 服务器").to_owned())?,
            ),
            RemoteSource::Sftp { server_id } => Target::Sftp(
                config
                    .sftp_servers
                    .iter()
                    .find(|s| s.id == server_id)
                    .cloned()
                    .ok_or_else(|| tr("未找到 SFTP 服务器").to_owned())?,
            ),
            _ => unreachable!(),
        }
    };
    let dest = relative(&dest)?;
    let items = tokio::task::spawn_blocking(move || {
        let items = collect_outbound_files(&sources)?;
        for item in &items {
            relative(&item.rel_name)?;
        }
        Ok::<_, String>(items)
    })
    .await
    .map_err(|_| tr("准备上传文件失败").to_owned())??;
    let (protocol, peer_alias, target_label) = match &target {
        Target::Dav(ep) => (ProtocolKind::WebDav, ep.label.clone(), dest.to_owned()),
        Target::Sftp(ep) => (
            ProtocolKind::Sftp,
            ep.label.clone(),
            sftp::join_sftp_path(ep, dest),
        ),
    };
    let id = format!("ul-{}", Uuid::new_v4().simple());
    let task = TransferTaskSnapshot {
        id: id.clone(),
        direction: TransferDirection::Send,
        protocol,
        peer_alias,
        remote_destination: match &target {
            Target::Dav(ep) => webdav::display_url(ep, dest),
            Target::Sftp(_) => Some(target_label.clone()),
        },
        target_label,
        destination_dir: None,
        total_files: items.len(),
        completed_files: 0,
        current_file: items[0].rel_name.clone(),
        total_bytes: items.iter().map(|x| x.size).sum(),
        transferred_bytes: 0,
        speed_bps: 0,
        status: TransferStatus::Running,
        error: None,
        started_ms: now_ms(),
        finished_ms: None,
        can_cancel: false,
        can_pause: false,
        can_retry: false,
    };
    if let Ok(mut g) = inner.state.write() {
        g.snapshot.tasks.insert(0, task);
    }
    let _ = inner.events_tx.try_send(TransferEvent::SnapshotChanged);
    let result = send(&inner, &id, &target, dest, &items).await;
    finish_task(
        &inner.state,
        &inner.events_tx,
        &id,
        result.is_ok(),
        result.as_ref().err().cloned(),
    );
    result
}

async fn send(
    inner: &ServiceInner,
    id: &str,
    target: &Target,
    dest: &str,
    items: &[OutboundFileItem],
) -> Result<(), String> {
    let mut ssh = match target {
        Target::Sftp(ep) => Some(sftp::UploadSession::connect(ep).await?),
        _ => None,
    };
    let mut made = HashSet::new();
    for (index, item) in items.iter().enumerate() {
        let mut parent = dest.to_owned();
        let mut segments = item.rel_name.split('/').peekable();
        let leaf = loop {
            let segment = segments.next().unwrap();
            if segments.peek().is_none() {
                break segment;
            }
            if !parent.is_empty() {
                parent.push('/');
            }
            parent.push_str(segment);
            if made.insert(parent.clone()) {
                match target {
                    Target::Dav(ep) => {
                        webdav::ensure_upload_dir(ep, &parent, &inner.identity).await?
                    }
                    Target::Sftp(ep) => {
                        ssh.as_mut()
                            .unwrap()
                            .ensure_dir(&sftp::join_sftp_path(ep, &parent))
                            .await?
                    }
                }
            }
        };
        update_task_progress(&inner.state, &inner.events_tx, id, &item.rel_name, 0, index);
        let name = match target {
            Target::Dav(ep) => {
                webdav::upload_file(
                    ep,
                    &parent,
                    leaf,
                    &item.local_path,
                    item.size,
                    &inner.identity,
                )
                .await?
            }
            Target::Sftp(ep) => {
                ssh.as_mut()
                    .unwrap()
                    .upload(
                        &sftp::join_sftp_path(ep, &parent),
                        leaf,
                        &item.local_path,
                        item.size,
                    )
                    .await?
            }
        };
        let actual = match item.rel_name.rsplit_once('/') {
            Some((dir, _)) => format!("{dir}/{name}"),
            None => name,
        };
        update_task_progress(
            &inner.state,
            &inner.events_tx,
            id,
            &actual,
            item.size,
            index + 1,
        );
    }
    if let Some(s) = ssh {
        s.finish().await?;
    }
    Ok(())
}

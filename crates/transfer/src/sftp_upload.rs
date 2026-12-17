//! Uploads use the SFTP v3 subsystem of the same system OpenSSH installation.
//! The batch CLI's "put" truncates the destination and has no exclusive-create
//! option. OPEN(EXCL) and the standard, non-overwriting RENAME avoid that race.
use super::*;
use crate::outbound::{candidate, read_error, upload_error};
use bytes::BufMut;
use fm_settings::localization::tr;
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, ChildStdin, ChildStdout},
    time::timeout,
};
use uuid::Uuid;

const INIT: u8 = 1;
const VERSION: u8 = 2;
const OPEN: u8 = 3;
const CLOSE: u8 = 4;
const WRITE: u8 = 6;
const LSTAT: u8 = 7;
const REMOVE: u8 = 13;
const MKDIR: u8 = 14;
const RENAME: u8 = 18;
const STATUS: u8 = 101;
const HANDLE: u8 = 102;
const ATTRS: u8 = 105;

pub(crate) struct UploadSession {
    process: Child,
    input: ChildStdin,
    output: ChildStdout,
    id: u32,
}

fn invalid() -> String {
    tr("SFTP 服务器响应异常").into()
}
fn field(packet: &mut Vec<u8>, data: &[u8]) {
    packet.put_u32(data.len() as u32);
    packet.extend_from_slice(data);
}
fn number(bytes: &[u8], start: usize) -> Result<u32, String> {
    Ok(u32::from_be_bytes(
        bytes
            .get(start..start + 4)
            .ok_or_else(invalid)?
            .try_into()
            .unwrap(),
    ))
}
fn success(status: &[u8], path: &str) -> Result<(), String> {
    if status.first() != Some(&STATUS) {
        return Err(invalid());
    }
    match number(status, 5)? {
        0 => Ok(()),
        code => Err(upload_error(path, format!("SFTP {code}"))),
    }
}

impl UploadSession {
    pub(crate) async fn connect(ep: &SftpEndpoint) -> Result<Self, String> {
        let mut cmd = Command::new(sftp_binary().with_file_name("ssh.exe"));
        cmd.args([
            "-T",
            "-s",
            "-o",
            "BatchMode=yes",
            "-o",
            "ConnectTimeout=10",
            "-o",
            "StrictHostKeyChecking=accept-new",
            "-p",
            &ep.port.to_string(),
        ]);
        #[cfg(test)]
        if ep.host == "127.0.0.1"
            && let Some(cfg) = std::env::var_os("FM_TEST_LOOPBACK_SSH_CONFIG")
        {
            cmd.arg("-F").arg(cfg);
        }
        if let Some(key) = &ep.identity_file
            && key.is_file()
        {
            cmd.arg("-i").arg(key);
        }
        if !ep.username.is_empty() {
            cmd.arg("-l").arg(&ep.username);
        }
        cmd.arg("--")
            .arg(&ep.host)
            .arg("sftp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000);
        let mut process = cmd.spawn().map_err(|e| upload_error(&ep.label, e))?;
        let mut s = Self {
            input: process.stdin.take().unwrap(),
            output: process.stdout.take().unwrap(),
            process,
            id: 0,
        };
        let response = s.request(INIT, vec![]).await?;
        if response[0] != VERSION || number(&response, 1)? != 3 {
            return Err(invalid());
        }
        Ok(s)
    }

    // Bound all lengths before allocation and correlate each server response.
    async fn request(&mut self, kind: u8, body: Vec<u8>) -> Result<Vec<u8>, String> {
        self.id = self.id.wrapping_add(1);
        let id = if kind == INIT { 3 } else { self.id };
        let io = async {
            let mut packet = Vec::with_capacity(9 + body.len());
            packet.put_u32(5 + body.len() as u32);
            packet.put_u8(kind);
            packet.put_u32(id);
            packet.extend_from_slice(&body);
            self.input.write_all(&packet).await.map_err(|_| invalid())?;
            let len = self.output.read_u32().await.map_err(|_| invalid())? as usize;
            if !(5..=256 * 1024).contains(&len) {
                return Err(invalid());
            }
            let mut reply = vec![0; len];
            self.output
                .read_exact(&mut reply)
                .await
                .map_err(|_| invalid())?;
            if number(&reply, 1)? != id {
                return Err(invalid());
            }
            Ok(reply)
        };
        timeout(Duration::from_secs(30), io)
            .await
            .map_err(|_| invalid())?
    }

    async fn stat(&mut self, path: &str) -> Result<Option<u32>, String> {
        let mut data = Vec::new();
        field(&mut data, path.as_bytes());
        let response = self.request(LSTAT, data).await?;
        match response[0] {
            STATUS if number(&response, 5)? == 2 => Ok(None),
            STATUS => {
                success(&response, path)?;
                Err(invalid())
            }
            ATTRS => {
                let flags = number(&response, 5)?;
                if flags & 4 == 0 {
                    return Ok(Some(0));
                }
                let pos = 9 + 8 * usize::from(flags & 1 != 0) + 8 * usize::from(flags & 2 != 0);
                Ok(Some(number(&response, pos)? & 0o170000))
            }
            _ => Err(invalid()),
        }
    }

    pub(crate) async fn ensure_dir(&mut self, path: &str) -> Result<(), String> {
        let mut data = Vec::new();
        field(&mut data, path.as_bytes());
        data.put_u32(0);
        let response = self.request(MKDIR, data).await?;
        if let Err(error) = success(&response, path)
            && self.stat(path).await? != Some(0o040000)
        {
            return Err(error);
        }
        Ok(())
    }

    async fn write(
        &mut self,
        handle: &[u8],
        local: &Path,
        file: &mut tokio::fs::File,
        size: u64,
    ) -> Result<(), String> {
        let mut buf = vec![0; 32768];
        let mut offset = 0;
        loop {
            let len = file
                .read(&mut buf)
                .await
                .map_err(|e| read_error(local, e))?;
            if len == 0 || offset + len as u64 > size {
                if len == 0 && offset == size {
                    return Ok(());
                }
                return Err(read_error(local, tr("文件大小已改变")));
            }
            let mut data = handle.to_vec();
            data.put_u64(offset);
            field(&mut data, &buf[..len]);
            let response = self.request(WRITE, data).await?;
            success(&response, &local.to_string_lossy())?;
            offset += len as u64;
        }
    }

    pub(crate) async fn upload(
        &mut self,
        parent: &str,
        leaf: &str,
        local: &Path,
        size: u64,
    ) -> Result<String, String> {
        let mut file = tokio::fs::File::open(local)
            .await
            .map_err(|e| read_error(local, e))?;
        let dir = parent.trim_end_matches('/');
        let temp = format!("{dir}/.filesmate-{}.part", Uuid::new_v4().simple());
        let mut data = Vec::new();
        field(&mut data, temp.as_bytes());
        data.put_u32(2 | 8 | 32); // SSH_FXF_WRITE | SSH_FXF_CREAT | SSH_FXF_EXCL
        data.put_u32(0);
        let response = self.request(OPEN, data).await?;
        if response[0] == STATUS {
            success(&response, leaf)?;
        }
        if response[0] != HANDLE
            || number(&response, 5)? as usize != response.len() - 9
            || response.len() > 265
        {
            return Err(invalid());
        }
        let handle = &response[5..];
        let result = async {
            let write = self.write(handle, local, &mut file, size).await;
            let close = self.request(CLOSE, handle.to_vec()).await?;
            write?;
            success(&close, leaf)?;
            for index in 1..=10000 {
                let name = candidate(leaf, index);
                let target = format!("{dir}/{name}");
                if self.stat(&target).await?.is_some() {
                    continue;
                }
                let mut data = Vec::new();
                field(&mut data, temp.as_bytes());
                field(&mut data, target.as_bytes());
                let response = self.request(RENAME, data).await?;
                match success(&response, &target) {
                    Ok(()) => return Ok(name),
                    Err(error) => {
                        if self.stat(&target).await?.is_none() {
                            return Err(error);
                        }
                    }
                }
            }
            Err(upload_error(leaf, tr("同名文件过多，请更换目标文件夹")))
        }
        .await;
        if result.is_err() {
            let mut data = Vec::new();
            field(&mut data, temp.as_bytes());
            let _ = self.request(REMOVE, data).await;
        }
        result
    }

    pub(crate) async fn finish(mut self) -> Result<(), String> {
        drop(self.input);
        let status = timeout(Duration::from_secs(10), self.process.wait())
            .await
            .map_err(|_| invalid())?
            .map_err(|_| invalid())?;
        // Some SFTP subsystems close on EOF without an SSH exit-status (255 or -1 on Windows).
        // Every file incl. CLOSE and RENAME has already been acknowledged.
        if !status.success() && !matches!(status.code(), Some(255 | -1)) {
            return Err(invalid());
        }
        Ok(())
    }
}

use super::*;
use crate::outbound::{candidate, read_error, upload_error};
use fm_settings::localization::tr;
use http_body::{Body, Frame, SizeHint};
use std::{
    pin::Pin,
    task::{Context, Poll},
};
use tokio::io::{AsyncRead, ReadBuf};

// Never buffer a whole upload. Send the exact size admitted by the manifest.
struct UploadBody {
    file: File,
    left: u64,
    buf: Vec<u8>,
}
impl Body for UploadBody {
    type Data = Bytes;
    type Error = std::io::Error;
    fn size_hint(&self) -> SizeHint {
        SizeHint::with_exact(self.left)
    }
    fn is_end_stream(&self) -> bool {
        self.left == 0
    }
    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
        let this = self.get_mut();
        if this.left == 0 {
            return Poll::Ready(None);
        }
        let n = this.left.min(this.buf.len() as u64) as usize;
        let mut buf = ReadBuf::new(&mut this.buf[..n]);
        std::task::ready!(Pin::new(&mut this.file).poll_read(cx, &mut buf))?;
        let chunk = buf.filled();
        if chunk.is_empty() {
            return Poll::Ready(Some(Err(std::io::ErrorKind::UnexpectedEof.into())));
        }
        this.left -= chunk.len() as u64;
        Poll::Ready(Some(Ok(Frame::data(Bytes::copy_from_slice(chunk)))))
    }
}

pub(crate) async fn ensure_upload_dir(
    ep: &WebDavEndpoint,
    path: &str,
    id: &DeviceIdentity,
) -> Result<(), String> {
    let url = endpoint_url(ep, path)?;
    let method = Method::from_bytes(b"MKCOL").unwrap();
    let (status, _) = webdav_request(ep, method, &url, &[], Bytes::new(), id).await?;
    if status == StatusCode::CREATED {
        return Ok(());
    }
    // MKCOL on an existing resource returns 405. Only reuse real collections.
    if matches!(
        status,
        StatusCode::METHOD_NOT_ALLOWED | StatusCode::CONFLICT
    ) {
        let method = Method::from_bytes(b"PROPFIND").unwrap();
        let url = endpoint_url(ep, &format!("{path}/"))?;
        let (status, xml) =
            webdav_request(ep, method, &url, &[("Depth", "0")], Bytes::new(), id).await?;
        if status.is_success()
            && find_open_tag(
                &String::from_utf8_lossy(&xml).to_ascii_lowercase(),
                0,
                "collection",
            )
            .is_some()
        {
            return Ok(());
        }
    }
    Err(upload_error(path, format!("WebDAV MKCOL {status}")))
}

pub(crate) async fn upload_file(
    ep: &WebDavEndpoint,
    parent: &str,
    leaf: &str,
    local: &Path,
    size: u64,
    id: &DeviceIdentity,
) -> Result<String, String> {
    for index in 1..=10000 {
        let name = candidate(leaf, index);
        let rel = if parent.is_empty() {
            name.clone()
        } else {
            format!("{parent}/{name}")
        };
        let url = endpoint_url(ep, &rel)?;
        let (check, _) = webdav_request(ep, Method::HEAD, &url, &[], Bytes::new(), id).await?;
        if check.is_success() {
            continue;
        }
        if !matches!(
            check,
            StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED | StatusCode::NOT_IMPLEMENTED
        ) {
            return Err(upload_error(&rel, format!("WebDAV HEAD {check}")));
        }
        let file = File::open(local)
            .await
            .map_err(|err| read_error(local, err))?;
        if file
            .metadata()
            .await
            .map_err(|e| read_error(local, e))?
            .len()
            != size
        {
            return Err(read_error(local, tr("文件大小已改变")));
        }
        let body = UploadBody {
            file,
            left: size,
            buf: vec![0; 128 * 1024],
        };
        let (status, _) = send_request(
            ep,
            Method::PUT,
            &url,
            &[
                ("Content-Type", "application/octet-stream"),
                ("If-None-Match", "*"),
            ],
            body,
            id,
        )
        .await?;
        if status == StatusCode::PRECONDITION_FAILED {
            continue;
        }
        if matches!(
            status,
            StatusCode::CREATED | StatusCode::OK | StatusCode::NO_CONTENT
        ) {
            return Ok(name);
        }
        return Err(upload_error(&rel, format!("WebDAV PUT {status}")));
    }
    Err(upload_error(leaf, tr("同名文件过多，请更换目标文件夹")))
}

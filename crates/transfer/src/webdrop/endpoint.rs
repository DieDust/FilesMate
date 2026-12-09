use std::{fs, io::{self, Write}, path::Path};
use uuid::Uuid;

/// Stored alongside the transfer identity. Share contents and the receive
/// directory are selected separately when the listener starts.
#[derive(serde::Deserialize, serde::Serialize)]
pub(crate) struct WebDropEndpoint {
    pub(crate) port: u16,
    pub(crate) token: String,
}

impl WebDropEndpoint {
    pub(crate) fn new(port: u16) -> Self {
        Self { port, token: Uuid::new_v4().simple().to_string() }
    }

    pub(crate) fn load(path: &Path) -> Result<Option<Self>, String> {
        let data = match fs::read(path) {
            Ok(data) => data,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(format!("读取扫码链接设置失败：{error}")),
        };
        let endpoint: Self = serde_json::from_slice(&data).map_err(|_| "扫码链接设置无法读取")?;
        if endpoint.port < 1024 || endpoint.token.len() != 32
            || !endpoint.token.bytes().all(|character| character.is_ascii_hexdigit())
        {
            return Err("扫码链接设置无效".into());
        }
        Ok(Some(endpoint))
    }

    pub(crate) fn save(&self, path: &Path) -> Result<(), String> {
        let parent = path.parent().ok_or("扫码链接设置目录缺失")?;
        let temp = parent.join(format!(".qr-link-{}.tmp", Uuid::new_v4().simple()));
        let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&temp)
            .map_err(|error| format!("保存扫码链接失败：{error}"))?;
        let result = (|| -> io::Result<()> {
            serde_json::to_writer(&mut file, self)?;
            file.flush()?;
            file.sync_all()?;
            drop(file);
            fm_platform_windows::replace_owned_file(&temp, path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temp);
        }
        result.map_err(|error| format!("保存扫码链接失败：{error}"))
    }
}

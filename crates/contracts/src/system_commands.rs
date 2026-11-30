use crate::{CommandOrigin, LocatedFile};
use serde::{Deserialize, Serialize};
pub const SYSTEM_COMMAND_SCHEMA: u16 = 1;
pub const SYSTEM_COMMAND_MAX_BYTES: usize = 1024 * 1024;
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SystemCommand {
    Open,
    OpenWith,
    Reveal,
    Explorer,
    Terminal,
    Properties,
    CopyPath,
}
impl SystemCommand {
    pub fn label(self) -> &'static str {
        match self {
            Self::Open => "打开",
            Self::OpenWith => "打开方式",
            Self::Reveal => "在系统文件管理器定位",
            Self::Explorer => "在 Windows Explorer 打开",
            Self::Terminal => "在此处打开终端",
            Self::Properties => "属性",
            Self::CopyPath => "复制路径",
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SystemRequest {
    pub schema: u16,
    pub id: u64,
    pub origin: CommandOrigin,
    pub session: u64,
    pub command: SystemCommand,
    pub files: Vec<LocatedFile>,
}
impl SystemRequest {
    pub fn validate(&self) -> Result<(), String> {
        if self.schema != SYSTEM_COMMAND_SCHEMA {
            return Err("系统命令版本不支持".into());
        }
        if self.files.is_empty() || self.files.len() > 1024 {
            return Err("系统命令需要1–1024项".into());
        }
        if self.command != SystemCommand::CopyPath && self.files.len() != 1 {
            return Err("此系统命令需要选择一项".into());
        }
        if serde_json::to_vec(self).map_err(|e| e.to_string())?.len() > SYSTEM_COMMAND_MAX_BYTES {
            return Err("系统命令超过1MiB预算".into());
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum SystemOutcome {
    Submitted,
    ClipboardWritten { sequence: u32 },
    Navigate(LocatedFile),
    Cancelled,
    Failed(String),
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SystemReport {
    pub request: SystemRequest,
    pub outcome: SystemOutcome,
}

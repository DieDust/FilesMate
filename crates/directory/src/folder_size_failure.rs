//! Errors local to explicit folder measurements; never infer OS denial from text.
use std::{fmt, io, path::{Path, PathBuf}};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureKind { NativeIo, Product }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Request, Session, Queue, Worker, DirectoryLease, Identity, Inspect,
    Enumerate, EntryBudget, TimeBudget, DepthBudget, ByteOverflow, Response,
}
impl Stage {
    pub fn label(self) -> &'static str {
        match self {
            Self::Request => "统计请求", Self::Session => "目录会话",
            Self::Queue => "统计队列", Self::Worker => "统计工作线程",
            Self::DirectoryLease => "打开目录", Self::Identity => "核对目录身份",
            Self::Inspect => "读取项目信息", Self::Enumerate => "枚举目录",
            Self::EntryBudget => "条目数量限制", Self::TimeBudget => "统计时间限制",
            Self::DepthBudget => "目录深度限制", Self::ByteOverflow => "大小累计上限",
            Self::Response => "统计结果绑定",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub kind: FailureKind,
    pub stage: Stage,
    pub path: Option<PathBuf>,
    pub os_code: Option<i32>,
    pub message: String,
}
impl Failure {
    pub fn native(stage: Stage, path: Option<&Path>, error: io::Error) -> Self {
        Self { kind: FailureKind::NativeIo, stage, path: path.map(Path::to_path_buf),
            os_code: error.raw_os_error(), message: error.to_string() }
    }
    pub fn product(stage: Stage, path: Option<&Path>, message: impl Into<String>) -> Self {
        Self { kind: FailureKind::Product, stage, path: path.map(Path::to_path_buf),
            os_code: None, message: message.into() }
    }
}
impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.kind, self.os_code) {
            (FailureKind::NativeIo, Some(5)) => write!(f, "Windows 拒绝访问（错误 5）")?,
            (FailureKind::NativeIo, Some(32)) => write!(f, "Windows 共享冲突（错误 32）")?,
            (FailureKind::NativeIo, Some(code)) => write!(f, "Windows 读取失败（错误 {code}）")?,
            (FailureKind::NativeIo, None) => write!(f, "原生读取失败")?,
            (FailureKind::Product, _) => write!(f, "应用统计状态")?,
        }
        write!(f, " · {}", self.stage.label())?;
        if let Some(path) = &self.path { write!(f, " · {}", path.display())?; }
        write!(f, " · {}", self.message)
    }
}
impl std::error::Error for Failure {}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_access_and_sharing_errors_keep_code_stage_and_path() {
        for code in [5, 32] {
            let failure = Failure::native(Stage::Enumerate, Some(Path::new(r"C:\owned\folder")), io::Error::from_raw_os_error(code));
            assert_eq!(failure.kind, FailureKind::NativeIo);
            assert_eq!(failure.os_code, Some(code));
            assert_eq!(failure.stage, Stage::Enumerate);
            assert_eq!(failure.path, Some(PathBuf::from(r"C:\owned\folder")));
            let text = failure.to_string();
            assert!(text.contains(&format!("错误 {code}")));
            assert!(text.contains(r"C:\owned\folder"));
        }
    }
    #[test]
    fn product_failures_never_claim_windows_denial_even_if_text_mentions_it() {
        for stage in [Stage::Identity, Stage::EntryBudget, Stage::Queue, Stage::Response] {
            let failure = Failure::product(stage, None, "access denied is not an OS observation");
            assert_eq!(failure.kind, FailureKind::Product);
            assert_eq!(failure.os_code, None);
            assert!(!failure.to_string().contains("Windows"));
        }
    }
}

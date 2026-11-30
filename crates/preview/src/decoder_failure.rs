//! Process outcome precedes wire parsing; no inferred OOM/document diagnosis.
use std::io::{self, Read};

#[derive(Clone, Copy)]
pub(crate) struct Outcome {
    pub pid: u32,
    pub exit: Option<i32>,
    pub success: bool,
    pub cancelled: bool,
    pub timed_out: bool,
}

impl Outcome {
    pub fn failure_class(self, read: &io::Result<Vec<u8>>) -> Option<&'static str> {
        if self.cancelled { Some("cancelled") }
        else if self.timed_out { Some("budget_timeout") }
        else if !self.success { Some("process_exit_unknown") }
        else if read.is_err() { Some("response_transport") }
        else if read.as_ref().is_ok_and(|bytes| bytes.len() < 12) { Some("response_incomplete") }
        else { None }
    }
    pub fn resolve(self, read: io::Result<Vec<u8>>) -> io::Result<Vec<u8>> {
        if self.cancelled { return Err(io::Error::new(io::ErrorKind::Interrupted, "preview cancelled")); }
        if self.timed_out { return Err(io::Error::new(io::ErrorKind::TimedOut, "原生解码超过 3 秒期限")); }
        if !self.success { return Err(process_exit(Some(self.pid), self.exit)); }
        let bytes = read.map_err(|error| io::Error::new(error.kind(), format!(
            "读取预览处理进程响应失败：{error} [io_kind={:?}; raw_os_error={:?}]", error.kind(), error.raw_os_error())))?;
        if bytes.len() < 12 { return Err(incomplete("消息头")); }
        Ok(bytes)
    }
}

pub(crate) fn process_exit(pid: Option<u32>, exit: Option<i32>) -> io::Error {
    let status = match exit {
        Some(code) => format!("退出码 {code} / 0x{:08X}", code as u32),
        None => "退出状态未报告".to_owned(),
    };
    let process = pid.map_or_else(String::new, |id| format!("，PID {id}"));
    io::Error::other(format!("预览处理进程异常退出（{status}{process}）；原因尚未确定"))
}
fn incomplete(stage: &str) -> io::Error {
    io::Error::new(io::ErrorKind::UnexpectedEof, format!("预览处理进程响应不完整（{stage}）"))
}
pub(crate) fn read_exact(input: &mut impl Read, bytes: &mut [u8], stage: &str) -> io::Result<()> {
    input.read_exact(bytes).map_err(|error| {
        if error.kind() == io::ErrorKind::UnexpectedEof { incomplete(stage) } else { error }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn outcome() -> Outcome { Outcome {pid:39064,exit:Some(0),success:true,cancelled:false,timed_out:false} }
    #[test] fn actual_nonzero_exit_empty_pipe_keeps_raw_code_not_eof() {
        let o=Outcome {success:false,exit:Some(-536870904),..outcome()};
        assert_eq!(o.failure_class(&Ok(vec![])),Some("process_exit_unknown"));
        let e=o.resolve(Ok(vec![])).unwrap_err();let text=e.to_string();
        assert!(text.contains("-536870904 / 0xE0000008")&&text.contains("PID 39064")&&text.contains("原因尚未确定"));
        assert!(!text.contains("内存")&&!text.contains("损坏")&&!text.contains("fill whole buffer"));
    }
    #[test] fn process_exit_is_primary_even_when_pipe_read_failed() {
        let o=Outcome {success:false,exit:Some(7),..outcome()};
        assert!(o.resolve(Err(io::Error::new(io::ErrorKind::BrokenPipe,"pipe"))).unwrap_err().to_string().contains("0x00000007"));
    }
    #[test] fn cancellation_wins_over_nonzero_exit_and_empty_wire() {
        let o=Outcome {cancelled:true,success:false,exit:Some(1),..outcome()};
        assert_eq!(o.failure_class(&Ok(vec![])),Some("cancelled"));
        assert_eq!(o.resolve(Ok(vec![])).unwrap_err().kind(),io::ErrorKind::Interrupted);
    }
    #[test] fn timeout_wins_over_killed_exit_and_empty_wire() {
        let o=Outcome {timed_out:true,success:false,exit:Some(1),..outcome()};
        assert_eq!(o.failure_class(&Ok(vec![])),Some("budget_timeout"));
        assert_eq!(o.resolve(Ok(vec![])).unwrap_err().kind(),io::ErrorKind::TimedOut);
    }
    #[test] fn successful_exit_empty_response_is_incomplete_not_crash_or_bad_pdf() {
        assert_eq!(outcome().failure_class(&Ok(vec![])),Some("response_incomplete"));
        let e=outcome().resolve(Ok(vec![])).unwrap_err();assert_eq!(e.kind(),io::ErrorKind::UnexpectedEof);
        assert!(e.to_string().contains("响应不完整"));
    }
    #[test] fn every_short_wire_stage_has_specific_eof() {
        for stage in ["消息标识","消息头长度","消息头","图像内容"] {
            let e=read_exact(&mut io::Cursor::new([1]),&mut[0;2],stage).unwrap_err();
            assert_eq!(e.kind(),io::ErrorKind::UnexpectedEof);assert!(e.to_string().contains(stage));
        }
    }
    #[test] fn pipe_os_error_is_retained_without_inventing_permission_or_document_cause() {
        let e=outcome().resolve(Err(io::Error::from_raw_os_error(109))).unwrap_err();
        assert!(e.to_string().contains("raw_os_error=Some(109)"));
        assert!(!e.to_string().contains("损坏"));
    }
    #[test] fn normal_payload_is_unchanged_for_original_protocol_validation() {
        let bytes=vec![1;16];assert_eq!(outcome().failure_class(&Ok(bytes.clone())),None);
        assert_eq!(outcome().resolve(Ok(bytes.clone())).unwrap(),bytes);
    }
    #[test] fn unknown_exit_does_not_fake_a_code_or_cause() {
        let text=process_exit(None,None).to_string();assert!(text.contains("退出状态未报告"));
        assert!(!text.contains("0x")&&!text.contains("内存")&&!text.contains("损坏"));
    }
}

//! Read-only interpretation. Aggregate Shell receipts never authorize deletion.
use super::{Completion, Outcome, async_state};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferStatus {
    ConfirmedCopy,
    ConfirmedTargetMove,
    ConfirmedLink,
    CancelledUnchanged,
    CompletionTimedOut,
    WaitStopped,
    InvalidFeedback,
    TargetCancelled,
    TargetFailed,
    NonFinalSuccessCode,
    HandoffFailed,
    HandoffUnconfirmed,
    SourceCleanupUnsupported,
    MoveIncomplete,
    SourcesUnverified,
    Unverified,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct SourceCounts {
    pub total: usize,
    /// Same identity at the captured path; this is not a content hash check.
    pub same_identity: usize,
    pub missing: usize,
    pub replaced: usize,
    pub unreadable: usize,
}
impl SourceCounts {
    fn all_present(self) -> bool { self.total > 0 && self.same_identity == self.total }
}

#[derive(Clone, Copy, Debug, serde::Serialize)]
pub struct TransferAssessment {
    pub status: TransferStatus,
    pub confirmed_effect: Option<u32>,
    pub sources: SourceCounts,
    pub source_cleanup_rejected: bool,
    pub source_cleanup_supported: bool,
    pub target_end_received: bool,
    pub local_wait_abandoned: bool,
}

impl Outcome {
    pub fn assessment(&self) -> TransferAssessment {
        let mut sources=SourceCounts {total:self.sources.len(),..Default::default()};
        for (_,state) in &self.sources {
            match state.as_str() {
                "Unchanged" => sources.same_identity+=1,
                "Missing" => sources.missing+=1,
                "Replaced" => sources.replaced+=1,
                _ => sources.unreadable+=1,
            }
        }
        let cleanup=self.source_cleanup_rejected || self.performed==Some(2)
            || self.paste_succeeded==Some(2)
            || matches!(self.completion,Completion::Ended {result:0,effect:2});
        let move_reported=self.effect==2 || self.logical==Some(2) || self.performed==Some(0)
            || matches!(self.completion,Completion::Ended {result:0,effect:0});
        let confirmed=self.confirmed_effect();
        use TransferStatus::*;
        let status=match self.completion {
            Completion::TimedOut => CompletionTimedOut,
            Completion::WaitingCancelled => WaitStopped,
            Completion::ProtocolError => InvalidFeedback,
            // Keep target failure/cancellation visible even if cleanup was also
            // refused. A positive HRESULT such as S_FALSE is not a failure code.
            Completion::Ended {result,..} if async_state::cancelled(result) => TargetCancelled,
            Completion::Ended {result,..} if result<0 => TargetFailed,
            Completion::Ended {result,..} if result!=0 => NonFinalSuccessCode,
            _ if self.feedback_conflict => InvalidFeedback,
            _ if (self.returned == 0x40101 || (self.returned == 0x40100 && self.effect == 0))
                && sources.all_present() && self.completion == Completion::Synchronous && !cleanup
                && self.performed.is_none() && self.logical.is_none() && self.paste_succeeded.is_none() =>
                CancelledUnchanged,
            _ if self.returned != 0x40100 => {
                if self.returned < 0 { HandoffFailed } else { HandoffUnconfirmed }
            },
            _ if cleanup => SourceCleanupUnsupported,
            _ if self.paste_succeeded==Some(0) => TargetFailed,
            _ if confirmed==Some(1) => ConfirmedCopy,
            _ if confirmed==Some(2) => ConfirmedTargetMove,
            _ if confirmed==Some(4) => ConfirmedLink,
            _ if sources.total==0 || sources.replaced>0 || sources.unreadable>0 => SourcesUnverified,
            _ if move_reported => MoveIncomplete,
            _ => Unverified,
        };
        TransferAssessment {status,confirmed_effect:match status {
            ConfirmedCopy|ConfirmedTargetMove|ConfirmedLink => confirmed,_ => None},
            sources,source_cleanup_rejected:cleanup,source_cleanup_supported:false,
            target_end_received:matches!(self.completion,Completion::Ended {..}),
            local_wait_abandoned:matches!(self.completion,Completion::TimedOut|Completion::WaitingCancelled)}
    }

    /// Compatibility adapter; callers can consume the structured assessment.
    pub fn pending_reason(&self) -> Option<&'static str> { self.assessment().message() }
}

impl TransferAssessment {
    pub fn message(self) -> Option<&'static str> {
        use TransferStatus::*;
        Some(match self.status {
            ConfirmedCopy|ConfirmedTargetMove|ConfirmedLink|CancelledUnchanged => return None,
            CompletionTimedOut if self.sources.all_present() => "Windows 未回传拖放完成结果，源文件仍在原位置",
            CompletionTimedOut => "Windows 未回传拖放完成结果，请核对目标位置",
            WaitStopped => "已停止等待外部目标；目标可能仍在处理，请核验结果",
            InvalidFeedback => "外部目标完成回执无效；请检查来源和目标，勿自动重试",
            TargetFailed if self.source_cleanup_rejected && self.sources.all_present() =>
                "外部目标报告失败；此目标的移动方式暂不支持；来源已保留，目标可能已有副本",
            TargetCancelled if self.source_cleanup_rejected && self.sources.all_present() =>
                "外部目标报告取消；此目标的移动方式暂不支持；来源已保留，目标可能已有副本",
            TargetFailed if self.source_cleanup_rejected =>
                "外部目标报告失败；来源清理已拒绝，来源已有变化，请核验两端，勿自动重试",
            TargetCancelled if self.source_cleanup_rejected =>
                "外部目标报告取消；来源清理已拒绝，来源已有变化，请核验两端，勿自动重试",
            TargetFailed => "外部目标报告失败；请检查是否已有部分更改，勿自动重试",
            TargetCancelled => "外部目标报告取消；请检查是否已有部分更改，勿自动重试",
            NonFinalSuccessCode => "外部目标未返回明确的完成结果；请核验两端，勿自动重试",
            HandoffFailed if self.source_cleanup_rejected && self.sources.all_present() =>
                "系统拖出返回失败；此目标的移动方式暂不支持；来源已保留，目标可能已有副本",
            HandoffFailed => "系统拖出返回失败；外部结果待核验，请检查两端，勿自动重试",
            HandoffUnconfirmed if self.source_cleanup_rejected && self.sources.all_present() =>
                "系统未确认投放完成；此目标的移动方式暂不支持；来源已保留，目标可能已有副本",
            HandoffUnconfirmed => "系统未确认投放完成；请检查两端，勿自动重试",
            SourceCleanupUnsupported if self.sources.all_present() =>
                "此目标的移动方式暂不支持；来源已保留，目标可能已有副本",
            SourceCleanupUnsupported => "目标要求的来源清理已拒绝；请核验两端，勿自动重试",
            MoveIncomplete => "外部移动未完成；请核验两端及可能已传输的部分，勿自动重试",
            SourcesUnverified => "来源身份或读取状态无法核验；外部传输结果待核验，勿自动重试",
            Unverified => "外部拖放结果待核验；请检查来源和目标，勿自动重试",
        })
    }
}

#[cfg(test)]
#[path="terminal_tests.rs"]
mod tests;

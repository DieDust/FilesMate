//! One-byte, fail-closed activation replies. Old peers accept only byte 1.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
#[repr(u8)]
pub enum Reply { Unknown=0, Accepted=1, ProfileMismatch=2, InvalidRequest=3, QueueFull=4, Expired=5, UiDisconnected=6, Exiting=7, DirectoryRejected=8, WindowUnavailable=9, TabLimit=10, TabActivation=11, WindowRestore=12, PeerRejected=13, Transport=14 }
impl Reply {
 pub fn encode(self)->u8{self as u8}
 pub fn decode(v:u8)->Self{match v{1=>Self::Accepted,2=>Self::ProfileMismatch,3=>Self::InvalidRequest,4=>Self::QueueFull,5=>Self::Expired,6=>Self::UiDisconnected,7=>Self::Exiting,8=>Self::DirectoryRejected,9=>Self::WindowUnavailable,10=>Self::TabLimit,11=>Self::TabActivation,12=>Self::WindowRestore,13=>Self::PeerRejected,14=>Self::Transport,_=>Self::Unknown}}
 pub fn message(self)-> &'static str {match self {
 Self::Accepted=>"激活已接受。",Self::ProfileMismatch=>"已有实例使用不同的配置目录组合，已拒绝跨配置打开。请从目标实例打开目录。",
 Self::InvalidRequest=>"已有实例拒绝了不兼容或无效的打开请求，请确认使用相同版本。",Self::QueueFull=>"已有实例正在处理其他打开请求，请稍后重试。",
 Self::Expired=>"打开请求已过期，是否已打开尚不能确认。请先查看已有窗口，避免重复打开。",Self::UiDisconnected=>"已有实例的界面请求通道已关闭，请检查其退出状态。",
 Self::Exiting=>"已有实例正在退出，请等待其退出完成后重新打开。",Self::DirectoryRejected=>"已有实例无法授权或识别此普通目录，请检查目录是否仍存在及访问权限。",
 Self::WindowUnavailable=>"已有实例的目标窗口已不可用，请在仍打开的窗口中重试。",Self::TabLimit=>"已有实例的标签数已达到上限，请关闭不需要的标签后重试。",
 Self::TabActivation=>"已有实例未能激活目标标签，请检查已有窗口中的标签状态。",Self::WindowRestore=>"已有实例未能恢复窗口；目录请求可能已接收，请先查看已有窗口。",
 Self::PeerRejected=>"已有实例拒绝了进程身份验证，未跨进程身份打开目录。",Self::Transport=>"已有实例无法读取打开请求，未确认打开。",
 Self::Unknown=>"已有实例拒绝激活，但未提供具体原因（可能是旧版实例）。请检查已有窗口与版本；不要删除配置。"}}
}
#[cfg(test)] mod tests {use super::*;
 #[test] fn all_defined_codes_round_trip(){for n in 0..=14{assert_eq!(Reply::decode(n).encode(),n);}}
 #[test] fn legacy_zero_and_unknown_are_refusal(){for n in [0,15,128,255]{assert_eq!(Reply::decode(n),Reply::Unknown);}}
 #[test] fn old_client_accepts_only_success(){for n in 0..=255u8{assert_eq!(Reply::decode(n)==Reply::Accepted,n==1);}}
 #[test] fn refusal_prompts_are_distinct(){let mut messages=std::collections::HashSet::new();for n in 0..=14{assert!(messages.insert(Reply::decode(n).message()));}}
}

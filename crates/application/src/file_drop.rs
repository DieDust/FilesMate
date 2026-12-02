//! Shared file-drop admission. Execution, conflicts, history and cancellation stay in the coordinator.
use crate::Runtime;
use fm_contracts::*;
use std::path::Path;

/// Preserve the application's explicit-copy default on both same and different volumes.
/// Shift requests a move; the coordinator chooses rename or verified copy/remove.
/// A link gesture must never silently turn into a copy or move.
pub fn internal_kind(control: bool, shift: bool, alt: bool) -> Result<OperationKind, &'static str> {
    if alt || (control && shift) {
        return Err("暂不支持拖放创建链接；未执行文件操作");
    }
    Ok(if shift { OperationKind::Move } else { OperationKind::Copy })
}

/// Bind a destination object before asynchronously capturing the source selection.
/// The coordinator verifies this binding again immediately before mutation.
pub fn capture(
    id: u64,
    origin: CommandOrigin,
    kind: OperationKind,
    sources: Vec<LocatedFile>,
    target: &Path,
    expected: Option<FileId>,
) -> Result<OperationIntent, String> {
    let intent = Runtime::capture(id, origin, kind, sources, target)?;
    if expected.is_some_and(|id| id != intent.target.id) {
        return Err("投放目标身份已变化；未操作替换对象".into());
    }
    let current = fm_platform_windows::inspect(target).map_err(|e| e.to_string())?;
    if !current.is_dir || current.file != intent.target {
        return Err("投放目标不是原目录或已变化；未执行文件操作".into());
    }
    Ok(intent)
}

/// One identity-bound recycle request for any internal drag source.
pub fn capture_recycle(id: u64, origin: CommandOrigin, files: Vec<LocatedFile>) -> Result<FileRequest, String> {
    let parent = files.first().and_then(|file| file.path.parent())
        .ok_or("没有可移入回收站的项目")?.to_path_buf();
    let captured = Runtime::capture(id, origin, OperationKind::Copy, files, &parent)?;
    Ok(FileRequest { schema: OPERATION_SCHEMA, captured, command: FileCommand::Recycle })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn file_drop_modifier_contract() {
        assert_eq!(internal_kind(false, false, false), Ok(OperationKind::Copy));
        assert_eq!(internal_kind(true, false, false), Ok(OperationKind::Copy));
        assert_eq!(internal_kind(false, true, false), Ok(OperationKind::Move));
        for (control, shift, alt) in [(true,true,false),(false,false,true),(true,false,true),(false,true,true),(true,true,true)] {
            assert!(internal_kind(control, shift, alt).is_err());
        }
    }
}

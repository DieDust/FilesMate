//! Translate the structured stage/kind of a failed root read, never a filename.
pub(super) fn root_failure(error:&str)->Option<&'static str> {
    let detail=error.strip_prefix("root.inspect:")?.rsplit_once("[io_kind=").map(|(_,s)|s);
    Some(match detail.and_then(|s|s.split_once(';')).map(|(kind,_)|kind) {
        Some("NotFound")=>"搜索位置已不存在，请检查搜索范围。",
        Some("PermissionDenied")=>"没有权限读取此位置，请检查搜索范围。",
        _=>"搜索位置暂不可用，请检查搜索范围。",
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn obsolete_directory_message_is_short_and_not_a_zero_count(){
        let error=r"root.inspect: E:\FilesMate-Diagnostic\samples: 系统找不到指定的文件。 (os error 2) [io_kind=NotFound; raw_os_error=Some(2)]";
        assert_eq!(root_failure(error),Some("搜索位置已不存在，请检查搜索范围。"));
    }
    #[test] fn other_stages_and_permissions_are_not_hidden_or_reclassified_as_missing(){
        assert_eq!(root_failure("query: root.inspect: fake"),None);
        assert_eq!(root_failure("root.inspect: private [io_kind=PermissionDenied; raw_os_error=Some(5)]"),Some("没有权限读取此位置，请检查搜索范围。"));
        assert_eq!(root_failure("root.inspect: file called [io_kind=NotFound; [io_kind=Other; raw_os_error=None]"),Some("搜索位置暂不可用，请检查搜索范围。"));
    }
}

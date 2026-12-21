//! Startup failures must remain visible when launched without a console.
use std::path::Path;

fn message(stage: &str, detail: &str, executable: &Path) -> String {
    format!(
        "FilesMate 无法启动。请保留现有配置，不要删除数据。\n\n阶段：{stage}\n原因：{detail}\n\n程序：{}\n\n可按 Ctrl+C 复制此错误，反馈给开发者。",
        executable.display()
    )
}

/// Preserve the exact selected generation path and unmodified refusal reason.
pub(super) fn directory_runtime_detail(index_directory: &Path, detail: &str) -> String {
    fm_settings::localization::format("索引目录：{}\n{detail}", &[("0", (index_directory.display()).to_string()), ("detail", detail.to_string())])
}

pub fn exit(stage: &str, detail: &str, executable: &Path) -> ! {
    report("FilesMate 启动失败", &message(stage, detail, executable));
    std::process::exit(2)
}

pub(super) fn report(title: &str, text: &str) {
    crate::diagnostics::append(crate::diagnostics::Log::Startup, text);
    eprintln!("{text}");
    #[cfg(windows)]
    {
        #[link(name = "user32")]
        unsafe extern "system" {
            fn MessageBoxW(owner: *mut core::ffi::c_void, text: *const u16, title: *const u16, flags: u32) -> i32;
        }
        let wide: Vec<u16> = text.replace('\0', "�").encode_utf16().chain(Some(0)).collect();
        let title: Vec<u16> = title.encode_utf16().chain(Some(0)).collect();
        // A native dialog works before GPUI or the profile store initializes.
        unsafe { MessageBoxW(std::ptr::null_mut(), wide.as_ptr(), title.as_ptr(), 0x10 | 0x10000); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_error_keeps_reason_path_and_preservation_guidance() {
        let text = message("配置检查", "Legacy profile detected", Path::new("C:/测试/FilesMate.exe"));
        for expected in ["配置检查", "Legacy profile detected", "C:/测试/FilesMate.exe", "不要删除数据", "Ctrl+C"] {
            assert!(text.contains(expected));
        }
    }

    #[test]
    fn initial_index_refusal_keeps_unicode_cache_path_and_original_reason() {
        let selected = Path::new("C:/隔离/索引/search-v4-fresh-r08");
        let reason = "Fresh index ownership identity/size mismatch; directory left unchanged";
        let detail = directory_runtime_detail(selected, reason);
        assert!(detail.contains(&selected.display().to_string()));
        assert!(detail.ends_with(reason));
        let text = message("目录与索引初始化", &detail, Path::new("C:/FilesMate.exe"));
        for expected in [selected.to_str().unwrap(), reason, "不要删除数据", "Ctrl+C"] {
            assert!(text.contains(expected));
        }
    }

    #[test]
    fn first_runtime_admission_precedes_gpui_and_is_passed_once() {
        let source = include_str!("main.rs");
        let main = source.split_once("fn main() {").unwrap().1;
        let admission = main.find(".spawn(DirectoryRuntime::new)").unwrap();
        let graphics = main.find("Application::new().with_assets(ui_icons::Assets)").unwrap();
        let joined = main.find("thread.join()").unwrap();
        let gpui = main.find("application.run(move |cx|").unwrap();
        assert!(main[..admission].contains("lifecycle::start(data_dir.clone())"));
        assert!(admission < graphics && graphics < joined && joined < gpui);
        assert_eq!(main.matches("DirectoryRuntime::new").count(), 1);
        assert_eq!(main.matches("Some(initial_directories)").count(), 1);
        assert!(main[admission..gpui].contains("startup_error::exit("));
        assert!(main[admission..gpui].contains("directory_runtime_detail(&index_output, &error)"));
        let open = source.split_once("fn open_browser(").unwrap().1.split_once("fn main() {").unwrap().0;
        assert!(open.contains("directories: Option<DirectoryRuntime>"));
        assert!(open.contains("!search, None, directories, None, cx)"));
        assert!(!open.contains("DirectoryRuntime::new()"));
        assert!(include_str!("quick_hotkey.rs").contains("launch.display,None,cx)"));
        // Preserve existing later-window fallback; do not install a global exit.
        assert!(source.contains("directories.unwrap_or_else(|| DirectoryRuntime::new().expect(\"private directory catalog\"))"));
    }
}

pub mod alphabet_jump;
pub mod pinyin;
mod name_order;
use fm_contracts::*;
pub mod catalog;
pub mod entry_predicate;
pub mod local_filter;
pub mod comparison;
pub mod folder_size;
pub mod folder_size_order;
mod io_pool;
mod read_failure;
pub mod diagnostic_failure;
pub mod service;
pub mod page_priority235;
pub mod view_projection;
pub mod watch;
use std::io::{self, Read};
pub fn preview(file: &LocatedFile, cancel: &Cancel) -> io::Result<String> {
    let mut source = fm_platform_windows::source_lease(&file.path, false)?;
    if fm_platform_windows::identity(&source)? != file.id {
        return Err(io::Error::other("preview identity changed"));
    }
    if source.metadata()?.is_dir() {
        return Ok("文件夹 · 双击打开".into());
    }
    let mut bytes = Vec::new();
    source.by_ref().take(65537).read_to_end(&mut bytes)?;
    if cancel.is_cancelled() {
        return Err(io::Error::other("preview cancelled"));
    }
    if bytes.iter().take(4096).any(|b| *b == 0) {
        return Ok("二进制文件 · 此节点提供文本预览".into());
    }
    let limited = bytes.len() > 65536;
    bytes.truncate(65536);
    let text = String::from_utf8_lossy(&bytes);
    Ok(if limited {
        format!("{text}\n…预览限制为 64 KiB")
    } else {
        text.into_owned()
    })
}

#[cfg(test)]
mod session_acceptance;

mod publication_budget;

#[cfg(test)]mod commit_test_gate;
#[cfg(all(test,windows))]mod commit_cancel_tests;

#[cfg(all(test,windows))]#[path="navigation_cache_service_tests.rs"]mod navigation_cache_service_tests;

#[cfg(all(test,windows))]mod nav182_actor_tests;

mod stage_pool;

#[cfg(all(test,windows))]mod watch196_tests;

mod bound_open;

mod bound_toggle;

pub mod first_batch;
mod date_first_page;

mod frontier_snapshot;

mod sqlite_paths;

// Set by the normal desktop before it creates directory/index services.
// Explicit diagnostic environment overrides remain authoritative; no environment mutation.
static FOREGROUND_RETIRE_PRODUCT_DEFAULT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub fn enable_product_foreground_retirement() {
    FOREGROUND_RETIRE_PRODUCT_DEFAULT.store(true, std::sync::atomic::Ordering::Release);
}

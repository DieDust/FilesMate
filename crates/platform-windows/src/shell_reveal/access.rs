//! A normal user may receive Shell selections as usual. For a desktop running
//! without split tokens, allow only the same elevated, unsplit logon as the
//! actual desktop Shell. Never lower the COM or window message security level.
use super::{AsRawHandle, FromRawHandle, HANDLE, OwnedHandle};
use windows::Win32::{
    Security::{
        GetTokenInformation, TOKEN_ELEVATION, TOKEN_ELEVATION_TYPE, TOKEN_QUERY, TOKEN_STATISTICS,
        TokenElevation, TokenElevationType, TokenElevationTypeDefault, TokenSessionId,
        TokenStatistics,
    },
    System::Threading::{
        GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
    },
    UI::WindowsAndMessaging::{GetShellWindow, GetWindowThreadProcessId},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Context {
    Ordinary,
    Unsplit { logon: (i32, u32), session: u32 },
}

fn permitted(current: Option<Context>, desktop: impl FnOnce() -> Option<Context>) -> bool {
    match current {
        None => false,
        Some(Context::Ordinary) => true,
        Some(Context::Unsplit { .. }) => desktop() == current,
    }
}

// Every query below uses the fixed-size, integer-only result type documented
// for its information class. A failed or short read grants no additional access.
fn context(process: HANDLE) -> Option<Context> {
    let mut raw = HANDLE::default();
    unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut raw) }.ok()?;
    let token = unsafe { OwnedHandle::from_raw_handle(raw.0) };
    macro_rules! read {
        ($class:ident, $ty:ty) => {{
            let mut value = <$ty>::default();
            let size = std::mem::size_of::<$ty>() as u32;
            let mut written = 0;
            unsafe {
                GetTokenInformation(
                    HANDLE(token.as_raw_handle()),
                    $class,
                    Some(std::ptr::from_mut(&mut value).cast()),
                    size,
                    &mut written,
                )
            }
            .ok()?;
            if written != size {
                return None;
            }
            value
        }};
    }
    if read!(TokenElevation, TOKEN_ELEVATION).TokenIsElevated == 0 {
        return Some(Context::Ordinary);
    }
    // A one-off "Run as administrator" on an ordinary desktop still opts out.
    if read!(TokenElevationType, TOKEN_ELEVATION_TYPE) != TokenElevationTypeDefault {
        return None;
    }
    let id = read!(TokenStatistics, TOKEN_STATISTICS).AuthenticationId;
    Some(Context::Unsplit {
        logon: (id.HighPart, id.LowPart),
        session: read!(TokenSessionId, u32),
    })
}

fn desktop() -> Option<Context> {
    // Re-read on each elevated request so a restarted Shell is not cached.
    let window = unsafe { GetShellWindow() };
    let mut pid = 0;
    if window.is_invalid()
        || unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) } == 0
        || pid == 0
    {
        return None;
    }
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let process = unsafe { OwnedHandle::from_raw_handle(process.0) };
    let peer = context(HANDLE(process.as_raw_handle()))?;
    let mut current = 0;
    if unsafe { GetShellWindow() } != window
        || unsafe { GetWindowThreadProcessId(window, Some(&mut current)) } == 0
        || current != pid
    {
        return None;
    }
    Some(peer)
}

pub(super) fn available() -> bool {
    permitted(context(unsafe { GetCurrentProcess() }), desktop)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn admin(logon: u32, session: u32) -> Option<Context> {
        Some(Context::Unsplit {
            logon: (0, logon),
            session,
        })
    }

    #[test]
    fn normal_process_never_waits_for_a_desktop_probe() {
        assert!(permitted(Some(Context::Ordinary), || panic!(
            "unexpected desktop query"
        )));
    }

    #[test]
    fn unsplit_administrator_requires_the_same_desktop_logon() {
        let here = admin(13, 1);
        assert!(permitted(here, || admin(13, 1)));
        for different in [None, Some(Context::Ordinary), admin(14, 1), admin(13, 2)] {
            assert!(!permitted(here, || different));
        }
        assert!(!permitted(None, || here));
    }
}

//! Desktop-only timestamp presentation. Entry timestamps and sort keys stay UTC milliseconds.
pub(crate) fn format(ms: u64) -> String {
    local_parts(ms).map(|p| format!("{:04}/{:02}/{:02} {:02}:{:02}",p.year,p.month,p.day,p.hour,p.minute))
        .unwrap_or_else(|| fm_settings::localization::tr("未提供").into())
}

/// The Details table can show seconds when its modification-date column is wide enough.
pub(crate) fn format_seconds(ms: u64) -> String {
    local_parts(ms).map(|p| format!("{:04}/{:02}/{:02} {:02}:{:02}:{:02}",
        p.year, p.month, p.day, p.hour, p.minute, p.second))
        .unwrap_or_else(|| "\u{2014}".into())
}

/// Inspector timestamps and other date displays keep their existing precision.
pub(crate) fn format_date(ms: u64) -> String {
    local_parts(ms).map(|parts| format!("{:04}/{:02}/{:02}", parts.year, parts.month, parts.day))
        .unwrap_or_else(|| "—".into())
}

pub(crate) fn format_clock(ms: u64) -> String {
    local_parts(ms).map(|parts| format!("{:02}:{:02}", parts.hour, parts.minute)).unwrap_or_else(|| "—".into())
}

pub(crate) fn calendar_hour(ms: u64) -> Option<u16> {
    local_parts(ms).map(|parts| parts.hour)
}

pub(crate) fn calendar_day(ms: u64) -> Option<u32> {
    let date = local_parts(ms)?;
    let year = u32::from(date.year) - 1;
    let elapsed_years = 365 * year + year / 4 - year / 100 + year / 400;
    let preceding_months = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
    let month = usize::from(date.month.checked_sub(1)?);
    let leap = date.year.is_multiple_of(4) && (!date.year.is_multiple_of(100) || date.year.is_multiple_of(400));
    Some(elapsed_years + preceding_months.get(month)? + u32::from(leap && month >= 2) + u32::from(date.day))
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct SystemTime {
    year:u16, month:u16, day_of_week:u16, day:u16,
    hour:u16, minute:u16, second:u16, milliseconds:u16,
}

fn filetime_ticks(ms: u64) -> Option<u64> {
    // Limit the public display to the four-digit calendar, including checked epoch arithmetic.
    if ms > 253_402_300_799_999 { return None; }
    ms.checked_add(11_644_473_600_000)?.checked_mul(10_000)
}

#[cfg(windows)]
fn local_parts(ms:u64) -> Option<SystemTime> {
    let ticks=filetime_ticks(ms)?;
    let file_time=[ticks as u32,(ticks>>32) as u32];
    let mut utc=SystemTime::default();
    let mut local=SystemTime::default();
    // NULL requests the current Windows time zone; Ex applies dynamic DST rules
    // to the timestamp's date. This neither reads a user file nor changes the zone.
    if unsafe { FileTimeToSystemTime(file_time.as_ptr(),&mut utc) } == 0
        || unsafe { SystemTimeToTzSpecificLocalTimeEx(std::ptr::null(),&utc,&mut local) } == 0
        || !(1..=9999).contains(&local.year) { return None; }
    Some(local)
}

#[cfg(windows)]
#[link(name="kernel32")]
unsafe extern "system" {
    fn FileTimeToSystemTime(filetime:*const u32,systemtime:*mut SystemTime)->i32;
    fn SystemTimeToTzSpecificLocalTimeEx(zone:*const std::ffi::c_void,utc:*const SystemTime,local:*mut SystemTime)->i32;
}

#[cfg(not(windows))]
fn local_parts(_:u64)->Option<SystemTime> { None }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn epoch_and_out_of_range_are_checked_without_wrapping() {
        assert_eq!(filetime_ticks(0),Some(116_444_736_000_000_000));
        assert!(filetime_ticks(u64::MAX).is_none());
        assert!(filetime_ticks(253_402_300_800_000).is_none());
        assert_eq!(format(u64::MAX),"未提供");
    }
    #[cfg(windows)]
    #[test]
    fn windows_local_display_has_calendar_separators_and_no_utc_suffix() {
        let value=format(1_760_000_000_000);
        assert_eq!(value.len(),16);
        assert_eq!(&value[4..5],"/"); assert_eq!(&value[7..8],"/");
        assert_eq!(&value[10..11]," "); assert!(!value.ends_with('Z'));
        assert!(local_parts(0).is_some());
    }
}

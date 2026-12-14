//! Pure editors for the existing Conditions strings. No timers, I/O or query execution.
//!
//! The host owns IME state, debounce, cancellation and PreparedQuery validation. Import
//! committed expressions with `from_expression`; unsupported imports remain unchanged
//! with a notice until an explicit edit/clear. Never replace an Err with an empty string.

use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Expression {
    pub value: String,
    pub notice: Option<String>,
}
impl Expression {
    pub fn as_str(&self) -> &str { &self.value }
    fn plain(value: impl Into<String>) -> Self { Self { value: value.into(), notice: None } }
    fn preserved(value: &str, message: &str) -> Self {
        Self { value: value.into(), notice: Some(message.into()) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field { SizeMinimum, SizeMaximum, SizeRange, DateStart, DateEnd, DateRange }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidationError {
    pub field: Field,
    pub message: String,
}
impl ValidationError {
    fn new(field: Field, message: impl Into<String>) -> Self { Self { field, message: message.into() } }
}
impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str(&self.message) }
}
impl std::error::Error for ValidationError {}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SizeUnit { B, KiB, #[default] MiB, GiB }
impl SizeUnit {
    pub const ALL: [Self; 4] = [Self::B, Self::KiB, Self::MiB, Self::GiB];
    pub fn label(self) -> &'static str {
        match self { Self::B => "B", Self::KiB => "KiB", Self::MiB => "MiB", Self::GiB => "GiB" }
    }
    /// The Conditions grammar uses legacy names, with the same binary multipliers.
    pub fn legacy_suffix(self) -> &'static str {
        match self { Self::B => "B", Self::KiB => "KB", Self::MiB => "MB", Self::GiB => "GB" }
    }
    pub fn bytes(self) -> u128 {
        match self { Self::B => 1, Self::KiB => 1024, Self::MiB => 1024 * 1024, Self::GiB => 1024 * 1024 * 1024 }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SizeInput { pub text: String, pub unit: SizeUnit }
impl SizeInput {
    pub fn new(text: impl Into<String>, unit: SizeUnit) -> Self { Self { text: text.into(), unit } }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SizeEditor {
    minimum: SizeInput,
    maximum: SizeInput,
    original: Option<Expression>,
}
impl SizeEditor {
    pub fn new(minimum: SizeInput, maximum: SizeInput) -> Self {
        Self { minimum, maximum, original: None }
    }
    pub fn minimum(&self) -> &SizeInput { &self.minimum }
    pub fn maximum(&self) -> &SizeInput { &self.maximum }
    pub fn original(&self) -> Option<&Expression> { self.original.as_ref() }
    pub fn set_minimum(&mut self, text: impl Into<String>, unit: SizeUnit) {
        let input = SizeInput::new(text, unit);
        if self.minimum != input { self.minimum = input; self.original = None; }
    }
    pub fn set_maximum(&mut self, text: impl Into<String>, unit: SizeUnit) {
        let input = SizeInput::new(text, unit);
        if self.maximum != input { self.maximum = input; self.original = None; }
    }
    pub fn set_min(&mut self, text: impl Into<String>, unit: SizeUnit) { self.set_minimum(text, unit); }
    pub fn set_max(&mut self, text: impl Into<String>, unit: SizeUnit) { self.set_maximum(text, unit); }
    pub fn clear(&mut self) { *self = Self::default(); }

    /// Imports existing, host-validated conditions. Strict legacy >/< presets become
    /// their exact inclusive byte bounds, so the new >=/<= labels remain truthful.
    pub fn from_expression(value: &str) -> Self {
        if value.trim().is_empty() { return Self::default(); }
        match import_size(value.trim()) {
            Some((minimum, maximum)) => Self {
                minimum, maximum, original: Some(Expression::plain(value)),
            },
            None => Self {
                original: Some(Expression::preserved(value,
                    fm_settings::localization::tr("暂不支持在大小双框中编辑此表达式，原条件已保留；修改任一大小框会替换原条件。"))),
                ..Self::default()
            },
        }
    }

    pub fn value(&self) -> Result<Expression, ValidationError> {
        if let Some(original) = &self.original { return Ok(original.clone()); }
        let minimum = bound(&self.minimum, true, Field::SizeMinimum)?;
        let maximum = bound(&self.maximum, false, Field::SizeMaximum)?;
        if minimum.zip(maximum).is_some_and(|(a, b)| a > b) {
            return Err(ValidationError::new(Field::SizeRange,
                fm_settings::localization::tr("最小大小不能大于最大大小，且该范围内必须至少包含一个整数字节值。")));
        }
        // Integer bytes avoid both legacy MiB rejection and fractional-byte rounding
        // differences. Display units and raw user input stay in the editor.
        Ok(Expression::plain(match (minimum, maximum) {
            (None, None) => String::new(),
            (Some(a), None) => format!(">={a}B"),
            (None, Some(b)) => format!("<={b}B"),
            (Some(a), Some(b)) => format!("{a}B..{b}B"),
        }))
    }
}

// Returns an exact rational number of bytes. Decimal precision and arithmetic are
// bounded, matching the existing parser's 18 decimal digits and signed i64 bytes.
fn rational(text: &str, unit: SizeUnit, field: Field) -> Result<(u128, u128), ValidationError> {
    let text = text.trim();
    let invalid = || ValidationError::new(field, fm_settings::localization::tr("大小请输入完整的非负数字，可使用小数；单位请在下方选择。"));
    if text.len() > 80 { return Err(ValidationError::new(field, fm_settings::localization::tr("大小数字过长。"))); }
    let mut parts = text.split('.');
    let integer = parts.next().unwrap_or_default();
    let fraction = parts.next();
    if integer.is_empty() || !integer.bytes().all(|b| b.is_ascii_digit())
        || parts.next().is_some()
        || fraction.is_some_and(|f| f.is_empty() || !f.bytes().all(|b| b.is_ascii_digit())) {
        return Err(invalid());
    }
    let fraction = fraction.unwrap_or_default();
    if fraction.len() > 18 {
        return Err(ValidationError::new(field, fm_settings::localization::tr("大小最多支持 18 位小数。")));
    }
    let denominator = 10u128.pow(fraction.len() as u32);
    let overflow = || ValidationError::new(field, fm_settings::localization::tr("大小超出支持范围。最多支持 9223372036854775807 字节。"));
    let numerator = format!("{integer}{fraction}").parse::<u128>().map_err(|_| overflow())?;
    let numerator = numerator.checked_mul(unit.bytes()).ok_or_else(overflow)?;
    // Reject a bound above the supported domain even if flooring would hide it.
    if numerator > (i64::MAX as u128) * denominator { return Err(overflow()); }
    Ok((numerator, denominator))
}
fn bound(input: &SizeInput, minimum: bool, field: Field) -> Result<Option<u64>, ValidationError> {
    if input.text.trim().is_empty() { return Ok(None); }
    let (n, d) = rational(&input.text, input.unit, field)?;
    Ok(Some((n / d + u128::from(minimum && n % d != 0)) as u64))
}
fn byte_input(bytes: u64) -> SizeInput { SizeInput::new(bytes.to_string(), SizeUnit::B) }
fn import_amount(text: &str, minimum: bool) -> Option<(SizeInput, u64)> {
    let text = text.trim();
    let split = text.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(text.len());
    let (number, suffix) = text.split_at(split);
    let unit = match suffix.trim().to_ascii_uppercase().as_str() {
        "" | "B" => SizeUnit::B,
        "KB" | "KIB" => SizeUnit::KiB,
        "MB" | "MIB" => SizeUnit::MiB,
        "GB" | "GIB" => SizeUnit::GiB,
        _ => return None,
    };
    let (n, d) = rational(number, unit, Field::SizeMinimum).ok()?;
    let bytes = (n / d) as u64; // Existing serialized expressions truncate decimals.
    let input = if minimum && n % d != 0 { byte_input(bytes) } else { SizeInput::new(number, unit) };
    Some((input, bytes))
}
fn import_size(value: &str) -> Option<(SizeInput, SizeInput)> {
    if let Some((a, b)) = value.split_once("..") {
        let (a, min) = import_amount(a, true)?;
        let (b, max) = import_amount(b, false)?;
        return (min <= max).then_some((a, b));
    }
    let empty = SizeInput::default();
    if let Some(value) = value.strip_prefix(">=") {
        return Some((import_amount(value, true)?.0, empty));
    }
    if let Some(value) = value.strip_prefix("<=") {
        return Some((empty, import_amount(value, false)?.0));
    }
    if let Some(value) = value.strip_prefix('>') {
        let bytes = import_amount(value, true)?.1.checked_add(1)?;
        return (bytes <= i64::MAX as u64).then(|| (byte_input(bytes), empty));
    }
    if let Some(value) = value.strip_prefix('<') {
        let bytes = import_amount(value, false)?.1.checked_sub(1)?;
        return Some((empty, byte_input(bytes)));
    }
    let (input, bytes) = import_amount(value.strip_prefix('=').unwrap_or(value), true)?;
    // Equality can use fractional legacy literals; the backend compares floor(bytes).
    let upper = if bound(&input, false, Field::SizeMaximum).ok().flatten()? == bytes {
        input.clone()
    } else { byte_input(bytes) };
    Some((input, upper))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DateMode { #[default] Single, Range }

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DateEditor {
    mode: DateMode,
    start: String,
    end: String,
    original: Option<Expression>,
}
impl DateEditor {
    pub fn new(mode: DateMode, start: impl Into<String>, end: impl Into<String>) -> Self {
        Self { mode, start: start.into(), end: end.into(), original: None }
    }
    pub fn mode(&self) -> DateMode { self.mode }
    pub fn start(&self) -> &str { &self.start }
    pub fn end(&self) -> &str { &self.end }
    pub fn original(&self) -> Option<&Expression> { self.original.as_ref() }
    pub fn set_mode(&mut self, mode: DateMode) {
        if self.mode != mode { self.mode = mode; self.original = None; }
    }
    pub fn set_start(&mut self, value: impl Into<String>) {
        let value = value.into();
        if self.start != value { self.start = value; self.original = None; }
    }
    pub fn set_end(&mut self, value: impl Into<String>) {
        let value = value.into();
        if self.end != value { self.end = value; self.original = None; }
    }
    pub fn clear(&mut self) { *self = Self::default(); }

    /// With no local-today context, relative presets stay executable, never blanked.
    pub fn from_expression(value: &str) -> Self {
        if value.trim().is_empty() { return Self::default(); }
        if let Some((a, b)) = value.trim().split_once("..") {
            if valid_date(a, Field::DateStart).is_ok() && valid_date(b, Field::DateEnd).is_ok() && a <= b {
                return Self { mode: DateMode::Range, start: a.into(), end: b.into(), original: Some(Expression::plain(value)) };
            }
        } else if valid_date(value.trim(), Field::DateStart).is_ok() {
            return Self { mode: DateMode::Single, start: value.trim().into(), end: value.trim().into(), original: Some(Expression::plain(value)) };
        }
        let message = if relative_days(value.trim()).is_some() {
            fm_settings::localization::tr("相对日期预置已保留；修改日期框或切换单日／区间会替换该预置。")
        } else {
            fm_settings::localization::tr("暂不支持在日期双框中编辑此表达式，原条件已保留；修改日期框会替换原条件。")
        };
        Self { original: Some(Expression::preserved(value, message)), ..Self::default() }
    }

    /// `today` must be the caller's local YYYY-MM-DD, e.g. ui_calendar::today().
    /// Resolved fields are a display projection: an untouched relative preset keeps
    /// its original relative expression rather than freezing today's date into it.
    pub fn from_expression_at(value: &str, today: &str) -> Self {
        let mut editor = Self::from_expression(value);
        let Some((back, end_back)) = relative_days(value.trim()) else { return editor; };
        let Ok((y, m, d)) = valid_date(today, Field::DateStart) else { return editor; };
        let today = days_from_civil(y, m, d);
        let a = civil_from_days(today - back);
        let b = civil_from_days(today - end_back);
        if valid_date(&a, Field::DateStart).is_err() || valid_date(&b, Field::DateEnd).is_err() { return editor; }
        editor.mode = if a == b { DateMode::Single } else { DateMode::Range };
        editor.start = a;
        editor.end = b;
        editor.original = Some(Expression::plain(value));
        editor
    }

    pub fn value(&self) -> Result<Expression, ValidationError> {
        if let Some(original) = &self.original { return Ok(original.clone()); }
        let (a, b) = (self.start.trim(), self.end.trim());
        if self.mode == DateMode::Single {
            if a.is_empty() { return Ok(Expression::plain("")); }
            valid_date(a, Field::DateStart)?;
            return Ok(Expression::plain(a));
        }
        if a.is_empty() && b.is_empty() { return Ok(Expression::plain("")); }
        let a = if a.is_empty() { "1970-01-01" } else { a };
        let b = if b.is_empty() { "9999-12-30" } else { b };
        valid_date(a, Field::DateStart)?;
        valid_date(b, Field::DateEnd)?;
        if a > b { return Err(ValidationError::new(Field::DateRange, fm_settings::localization::tr("开始日期不能晚于结束日期。"))); }
        Ok(Expression::plain(format!("{a}..{b}")))
    }
}
fn valid_date(value: &str, field: Field) -> Result<(i32, u32, u32), ValidationError> {
    let invalid = || ValidationError::new(field, fm_settings::localization::tr("日期请输入完整有效的 YYYY-MM-DD，例如 2026-10-21。"));
    if value.len() != 10 || value.as_bytes()[4] != b'-' || value.as_bytes()[7] != b'-'
        || !value.bytes().enumerate().all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit()) {
        return Err(invalid());
    }
    let year = value[..4].parse::<i32>().map_err(|_| invalid())?;
    let month = value[5..7].parse::<u32>().map_err(|_| invalid())?;
    let day = value[8..].parse::<u32>().map_err(|_| invalid())?;
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month { 1 | 3 | 5 | 7 | 8 | 10 | 12 => 31, 4 | 6 | 9 | 11 => 30, 2 => if leap { 29 } else { 28 }, _ => 0 };
    if !(1970..=9999).contains(&year) || day == 0 || day > days { return Err(invalid()); }
    if value == "9999-12-31" {
        return Err(ValidationError::new(field, fm_settings::localization::tr("日期必须介于 1970-01-01 与 9999-12-30 之间。")));
    }
    Ok((year, month, day))
}
fn relative_days(value: &str) -> Option<(i64, i64)> {
    match value.to_ascii_lowercase().as_str() {
        "today" => Some((0, 0)), "yesterday" => Some((1, 1)),
        other => {
            let days = other.strip_suffix("days")?.parse::<i64>().ok()?;
            (1..=36500).contains(&days).then_some((days - 1, 0))
        }
    }
}
fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let year = i64::from(year) - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let yo = year - era * 400;
    let mp = i64::from(month) + if month > 2 { -3 } else { 9 };
    era * 146097 + yo * 365 + yo / 4 - yo / 100 + (153 * mp + 2) / 5 + i64::from(day) - 1 - 719468
}
fn civil_from_days(days: i64) -> String {
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yo = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let mut year = yo + era * 400;
    let doy = doe - (365 * yo + yo / 4 - yo / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    year += i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DraftToken { revision: u64 }
impl DraftToken { pub fn revision(self) -> u64 { self.revision } }

/// A latest-draft gate, not a timer or request owner. T should include every raw
/// input/condition, scope and flag. Observe invalid drafts too: they must invalidate
/// older timers. The host cancels old work when revision changes, then schedules
/// only a validated expression and calls should_submit again when its timer fires.
#[derive(Clone, Debug)]
pub struct DraftGate<T> {
    revision: u64,
    draft: Option<T>,
    composing: bool,
    submitted: Option<u64>,
}
impl<T> Default for DraftGate<T> {
    fn default() -> Self { Self { revision: 0, draft: None, composing: false, submitted: None } }
}
impl<T: PartialEq + Clone> DraftGate<T> {
    pub fn revision(&self) -> u64 { self.revision }
    pub fn observe(&mut self, draft: T, composing: bool) -> Option<DraftToken> {
        if self.draft.as_ref() == Some(&draft) && self.composing == composing { return None; }
        self.invalidate();
        self.draft = Some(draft);
        self.composing = composing;
        (!composing && self.revision != u64::MAX).then_some(DraftToken { revision: self.revision })
    }
    pub fn is_current(&self, token: DraftToken) -> bool {
        !self.composing && self.revision != u64::MAX && self.revision == token.revision
    }
    pub fn should_submit(&self, token: DraftToken) -> bool {
        self.is_current(token) && self.submitted != Some(token.revision)
    }
    pub fn mark_submitted(&mut self, token: DraftToken) -> bool {
        if !self.should_submit(token) { return false; }
        self.submitted = Some(token.revision);
        true
    }
    /// Explicit cancel/deactivation invalidates queued work. A later unchanged
    /// observer notification stays inert; a deliberate retry can call reschedule.
    pub fn invalidate(&mut self) {
        self.revision = self.revision.saturating_add(1);
        self.submitted = None;
    }
    pub fn reschedule(&mut self) -> Option<DraftToken> {
        self.invalidate();
        (self.draft.is_some() && !self.composing && self.revision != u64::MAX)
            .then_some(DraftToken { revision: self.revision })
    }
    pub fn reset(&mut self, draft: T) {
        self.invalidate(); self.draft = Some(draft); self.composing = false;
        self.submitted = Some(self.revision);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn size(a: &str, au: SizeUnit, b: &str, bu: SizeUnit) -> SizeEditor {
        SizeEditor::new(SizeInput::new(a, au), SizeInput::new(b, bu))
    }
    #[test]
    fn inclusive_one_sided_ranges_and_binary_units() {
        assert_eq!(size("1", SizeUnit::MiB, "", SizeUnit::B).value().unwrap().as_str(), ">=1048576B");
        assert_eq!(size("", SizeUnit::B, "2", SizeUnit::GiB).value().unwrap().as_str(), "<=2147483648B");
        assert_eq!(size("1", SizeUnit::KiB, "1", SizeUnit::MiB).value().unwrap().as_str(), "1024B..1048576B");
        assert_eq!(SizeEditor::default().value().unwrap().as_str(), "");
        assert_eq!(SizeUnit::MiB.legacy_suffix(), "MB");
        assert_eq!(SizeUnit::GiB.legacy_suffix(), "GB");
    }
    #[test]
    fn fractional_bounds_round_inward_without_floating_point() {
        assert_eq!(size("0.1", SizeUnit::B, "1.9", SizeUnit::B).value().unwrap().as_str(), "1B..1B");
        assert_eq!(size("0.1", SizeUnit::MiB, "0.1", SizeUnit::MiB).value().unwrap_err().field, Field::SizeRange);
        assert_eq!(size("0.1", SizeUnit::MiB, "", SizeUnit::B).value().unwrap().as_str(), ">=104858B");
        assert_eq!(size("", SizeUnit::B, "0.1", SizeUnit::MiB).value().unwrap().as_str(), "<=104857B");
        assert_eq!(size("9007199254740993", SizeUnit::B, "", SizeUnit::B).value().unwrap().as_str(), ">=9007199254740993B");
    }
    #[test]
    fn invalid_and_partial_size_input_is_retained_and_not_serialized() {
        for value in ["1.", ".5", "-1", "1e3", "1,2", "abc", "1 MiB", "NaN", "1.0000000000000000001"] {
            let editor = size(value, SizeUnit::B, "", SizeUnit::B);
            assert!(editor.value().is_err(), "{value}");
            assert_eq!(editor.minimum().text, value);
        }
        assert!(size("2", SizeUnit::B, "1", SizeUnit::B).value().is_err());
        assert!(size("9223372036854775808", SizeUnit::B, "", SizeUnit::B).value().is_err());
        assert!(size("9223372036854775807.1", SizeUnit::B, "", SizeUnit::B).value().is_err());
        assert!(size("9".repeat(81).as_str(), SizeUnit::GiB, "", SizeUnit::B).value().is_err());
        assert_eq!(size(" 001.50 ", SizeUnit::KiB, "", SizeUnit::B).value().unwrap().as_str(), ">=1536B");
    }
    #[test]
    fn legacy_size_presets_restore_exact_inclusive_meaning() {
        let mut below = SizeEditor::from_expression("<1mb");
        assert_eq!(below.maximum(), &SizeInput::new("1048575", SizeUnit::B));
        assert_eq!(below.value().unwrap().as_str(), "<1mb");
        below.set_minimum("0", SizeUnit::B);
        assert_eq!(below.value().unwrap().as_str(), "0B..1048575B");
        let above = SizeEditor::from_expression(">1gb");
        assert_eq!(above.minimum(), &SizeInput::new("1073741825", SizeUnit::B));
        let mut range = SizeEditor::from_expression("1mb..100mb");
        assert_eq!(range.minimum().unit, SizeUnit::MiB);
        range.set_maximum("200", SizeUnit::MiB);
        assert_eq!(range.value().unwrap().as_str(), "1048576B..209715200B");
        let equality = SizeEditor::from_expression("=0.1B");
        assert_eq!(equality.minimum().text, "0");
        assert_eq!(equality.maximum().text, "0");
    }
    #[test]
    fn unsupported_size_imports_preserve_original_with_notice_until_explicit_edit() {
        let raw = "legacy(size)";
        let mut editor = SizeEditor::from_expression(raw);
        assert_eq!(editor.value().unwrap().as_str(), raw);
        assert!(editor.value().unwrap().notice.unwrap().contains("暂不支持"));
        editor.set_maximum("2", SizeUnit::MiB);
        assert_eq!(editor.value().unwrap().as_str(), "<=2097152B");
        editor.clear(); assert_eq!(editor.value().unwrap().as_str(), "");
    }
    #[test]
    fn dates_support_single_inclusive_range_and_open_endpoints() {
        assert_eq!(DateEditor::new(DateMode::Single, "2024-02-29", "").value().unwrap().as_str(), "2024-02-29");
        assert_eq!(DateEditor::new(DateMode::Range, "2026-10-01", "2026-10-21").value().unwrap().as_str(), "2026-10-01..2026-10-21");
        assert_eq!(DateEditor::new(DateMode::Range, "2026-10-21", "2026-10-21").value().unwrap().as_str(), "2026-10-21..2026-10-21");
        assert_eq!(DateEditor::new(DateMode::Range, "", "2026-10-21").value().unwrap().as_str(), "1970-01-01..2026-10-21");
        assert_eq!(DateEditor::new(DateMode::Range, "2026-10-21", "").value().unwrap().as_str(), "2026-10-21..9999-12-30");
        assert_eq!(DateEditor::new(DateMode::Range, "", "").value().unwrap().as_str(), "");
    }
    #[test]
    fn dates_reject_incomplete_invalid_reversed_and_unsupported_boundary() {
        for value in ["2026-1", "2026-02-29", "2026-02-30", "2026-13-01", "1969-12-31", "9999-12-31", "２０２６-10-21"] {
            let editor = DateEditor::new(DateMode::Single, value, "");
            assert!(editor.value().is_err(), "{value}"); assert_eq!(editor.start(), value);
        }
        assert_eq!(DateEditor::new(DateMode::Range, "2026-10-22", "2026-10-21").value().unwrap_err().field, Field::DateRange);
        assert!(DateEditor::new(DateMode::Single, "2000-02-29", "").value().is_ok());
        assert!(DateEditor::new(DateMode::Single, "2100-02-29", "").value().is_err());
    }
    #[test]
    fn relative_presets_remain_relative_until_edited() {
        let mut editor = DateEditor::from_expression_at("7days", "2026-10-21");
        assert_eq!(editor.mode(), DateMode::Range);
        assert_eq!((editor.start(), editor.end()), ("2026-10-15", "2026-10-21"));
        assert_eq!(editor.value().unwrap().as_str(), "7days");
        editor.set_start("2026-10-16");
        assert_eq!(editor.value().unwrap().as_str(), "2026-10-16..2026-10-21");
        assert_eq!(DateEditor::from_expression_at("yesterday", "2024-03-01").start(), "2024-02-29");
        assert_eq!(DateEditor::from_expression_at("today", "2026-10-21").mode(), DateMode::Single);
        assert_eq!(DateEditor::from_expression("30days").value().unwrap().as_str(), "30days");
        assert_eq!(DateEditor::from_expression_at("7days", "1970-01-01").value().unwrap().as_str(), "7days");
    }
    #[test]
    fn unknown_date_import_and_explicit_mode_switch_do_not_silently_clear() {
        let mut editor = DateEditor::from_expression("legacy(date)");
        assert_eq!(editor.value().unwrap().as_str(), "legacy(date)");
        assert!(editor.value().unwrap().notice.unwrap().contains("暂不支持"));
        editor.set_start("2026-10-21");
        assert_eq!(editor.value().unwrap().as_str(), "2026-10-21");
        editor.set_mode(DateMode::Range);
        assert_eq!(editor.value().unwrap().as_str(), "2026-10-21..9999-12-30");
        editor.set_end("2026-10-22");
        assert_eq!(editor.value().unwrap().as_str(), "2026-10-21..2026-10-22");
        editor.clear(); assert_eq!(editor.value().unwrap().as_str(), "");
    }
    #[test]
    fn importing_existing_date_bounds_restores_both_raw_fields() {
        let editor = DateEditor::from_expression("2026-10-01..2026-10-21");
        assert_eq!(editor.mode(), DateMode::Range);
        assert_eq!((editor.start(), editor.end()), ("2026-10-01", "2026-10-21"));
        assert_eq!(editor.value().unwrap().as_str(), "2026-10-01..2026-10-21");
    }
    #[test]
    fn gate_rejects_old_invalidated_and_ime_drafts_and_deduplicates_current() {
        let mut gate = DraftGate::default();
        let a = gate.observe("a".to_owned(), false).unwrap();
        assert!(gate.should_submit(a)); assert!(gate.mark_submitted(a));
        assert!(!gate.mark_submitted(a)); assert!(gate.observe("a".into(), false).is_none());
        // An invalid edit still supersedes a, even though its timer is never run.
        let invalid = gate.observe("invalid partial".into(), false).unwrap();
        assert!(!gate.is_current(a));
        assert!(gate.observe("中文".into(), true).is_none()); assert!(!gate.is_current(invalid));
        let complete = gate.observe("中文".into(), false).unwrap();
        assert!(gate.should_submit(complete));
        gate.invalidate(); assert!(!gate.is_current(complete));
    }
    #[test]
    fn returning_to_previously_cancelled_value_submits_again_and_reset_stays_idle() {
        let mut gate = DraftGate::default();
        let a = gate.observe("accepted".to_owned(), false).unwrap(); gate.mark_submitted(a);
        gate.observe("partial".into(), false);
        let a2 = gate.observe("accepted".into(), false).unwrap();
        assert!(gate.should_submit(a2));
        gate.reset("restored".into()); assert!(gate.observe("restored".into(), false).is_none());
        let retry = gate.reschedule().unwrap();
        assert!(gate.should_submit(retry));
    }
    #[test]
    fn gate_exhaustion_never_reuses_a_token() {
        let mut gate = DraftGate { revision: u64::MAX - 1, ..DraftGate::<String>::default() };
        assert!(gate.observe("x".into(), false).is_none());
        assert!(gate.reschedule().is_none());
        assert!(!gate.is_current(DraftToken { revision: u64::MAX }));
    }
    #[test]
    fn equal_setters_preserve_imported_presets_and_explicit_clear_removes_them() {
        let mut size = SizeEditor::from_expression("<1mb");
        let (a, b) = (size.minimum().clone(), size.maximum().clone());
        size.set_min(a.text, a.unit); size.set_max(b.text, b.unit);
        assert_eq!(size.value().unwrap().as_str(), "<1mb");
        size.clear(); assert_eq!(size.value().unwrap().as_str(), "");
        let mut date = DateEditor::from_expression_at("today", "2026-10-21");
        let (a, b, mode) = (date.start().to_owned(), date.end().to_owned(), date.mode());
        date.set_start(a); date.set_end(b); date.set_mode(mode);
        assert_eq!(date.value().unwrap().as_str(), "today");
        date.clear(); assert_eq!(date.value().unwrap().as_str(), "");
        let mut unknown = DateEditor::from_expression("legacy(date)");
        unknown.set_start(""); unknown.set_end(""); unknown.set_mode(DateMode::Single);
        assert_eq!(unknown.value().unwrap().as_str(), "legacy(date)");
    }
}

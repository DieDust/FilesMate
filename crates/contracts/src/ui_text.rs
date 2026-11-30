//! Presentation text retains message identity across language changes.
//! File content, paths and diagnostics are verbatim unless explicitly marked as messages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UiText {
    Verbatim(String),
    Message { key: &'static str, args: Vec<(&'static str, UiText)> },
    Sequence(Vec<UiText>),
}
impl Default for UiText { fn default() -> Self { Self::Verbatim(String::new()) } }
impl From<String> for UiText { fn from(value: String) -> Self { Self::Verbatim(value) } }
impl From<&str> for UiText { fn from(value: &str) -> Self { Self::Verbatim(value.to_owned()) } }
impl UiText {
    pub fn message(key: &'static str) -> Self { Self::with(key, &[]) }
    pub fn format(key: &'static str, args: &[(&'static str, String)]) -> Self {
        Self::with(key, &args.iter().map(|(k,v)| (*k,Self::Verbatim(v.clone()))).collect::<Vec<_>>())
    }
    pub fn with(key: &'static str, args: &[(&'static str, UiText)]) -> Self {
        Self::Message { key, args: args.to_vec() }
    }
    pub fn append(self, tail: UiText) -> Self { Self::Sequence(vec![self,tail]) }
    pub fn clear(&mut self) { *self = Self::default(); }
}

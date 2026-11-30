//! Restricted, canonical combinations supported by the global Quick entry.
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Binding { modifiers: u32, key: u32 }
impl Default for Binding {
    fn default() -> Self { Self { modifiers: 1, key: 0x20 } }
}
impl Binding {
    pub fn parse(value: &str) -> Result<Self, &'static str> {
        if value.len() > 64 { return Err("Invalid hotkey combination"); }
        let mut modifiers = 0;
        let mut key = None;
        for part in value.split('+').map(str::trim) {
            let part = part.to_ascii_lowercase();
            let modifier = match part.as_str() { "ctrl" | "control" => 2, "alt" => 1, "shift" => 4, _ => 0 };
            if modifier != 0 {
                if key.is_some() || modifiers & modifier != 0 { return Err("Duplicate or misplaced hotkey modifier"); }
                modifiers |= modifier;
            } else {
                if key.is_some() { return Err("Hotkey requires exactly one key"); }
                key = Some(match part.as_str() {
                    "space" => 0x20,
                    p if p.len()==1 && p.as_bytes()[0].is_ascii_alphanumeric() => p.as_bytes()[0].to_ascii_uppercase() as u32,
                    p if p.starts_with('f') => {
                        let number=p[1..].parse::<u32>().map_err(|_|"Invalid hotkey key")?;
                        if !(1..=24).contains(&number) || number==12 { return Err("Unsupported or reserved hotkey key"); }
                        0x6f+number
                    }
                    _ => return Err("Unsupported or reserved hotkey key"),
                });
            }
        }
        let key=key.ok_or("Hotkey requires exactly one key")?;
        if modifiers & 3 == 0 { return Err("Hotkey requires Ctrl or Alt"); }
        if modifiers==1 && key==0x73 { return Err("Alt+F4 is reserved"); }
        Ok(Self { modifiers, key })
    }
    pub(super) fn native_modifiers(self) -> u32 { self.modifiers | 0x4000 }
    pub(super) fn key(self) -> u32 { self.key }
    pub(super) fn matches(self, keys: isize) -> bool {
        keys as u32 & 0xffff == self.modifiers && (keys as u32 >> 16) == self.key
    }
    pub fn label(self) -> String {
        let mut parts=Vec::new();
        for (bit,label) in [(2,"Ctrl"),(1,"Alt"),(4,"Shift")] {
            if self.modifiers & bit != 0 { parts.push(label.to_owned()); }
        }
        parts.push(match self.key { 0x20=>"Space".into(),0x70..=0x87=>format!("F{}",self.key-0x6f),key=>(key as u8 as char).to_string() });
        parts.join("+")
    }
}

#[cfg(test)] mod tests {
    use super::*;
    #[test] fn canonical_identity_and_validation() {
        assert_eq!(Binding::default().label(),"Alt+Space");
        assert_eq!(Binding::parse(" alt + CTRL + shift + f10 ").unwrap().label(),"Ctrl+Alt+Shift+F10");
        for invalid in ["", "A", "Shift+A", "Ctrl+Ctrl+A", "Ctrl+A+B", "Ctrl+A+Alt", "Win+Space", "Alt+F4", "Ctrl+F12", "Ctrl+F0", "Ctrl+F25", "Ctrl+", "Ctrl+Delete"] {
            assert!(Binding::parse(invalid).is_err(),"{invalid}");
        }
    }
    #[test] fn accepts_only_matching_combination() {
        let binding=Binding::parse("Ctrl+Alt+Shift+F10").unwrap();
        assert!(binding.matches(((0x79<<16)|7) as isize));
        assert!(!binding.matches(((0x79<<16)|3) as isize));
        assert!(!binding.matches(((0x78<<16)|7) as isize));
    }
}

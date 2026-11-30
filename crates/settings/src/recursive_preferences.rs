//! Modifier-click expansion is separate from the ordinary per-tab depth.
use serde::{Deserialize,Serialize};

#[derive(Clone,Copy,Debug,Default,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum Modifier {#[default] Alt,ControlAlt,ShiftAlt,ControlShiftAlt}
impl Modifier {
    pub const ALL:[Self;4]=[Self::Alt,Self::ControlAlt,Self::ShiftAlt,Self::ControlShiftAlt];
    pub fn label(self)->&'static str {match self{Self::Alt=>"Alt",Self::ControlAlt=>"Ctrl + Alt",Self::ShiftAlt=>"Shift + Alt",Self::ControlShiftAlt=>"Ctrl + Shift + Alt"}}
    pub fn matches(self,control:bool,shift:bool,alt:bool,platform:bool)->bool {
        !platform && alt && (control,shift)==match self{Self::Alt=>(false,false),Self::ControlAlt=>(true,false),Self::ShiftAlt=>(false,true),Self::ControlShiftAlt=>(true,true)}
    }
    /// Bare clicks and Ctrl/Shift selection gestures are reserved, as is the OS modifier.
    pub fn from_keys(control:bool,shift:bool,alt:bool,platform:bool)->Result<Self,String> {
        Self::ALL.into_iter().find(|m|m.matches(control,shift,alt,platform))
            .ok_or_else(||crate::localization::tr("展开快捷键需包含 Alt，且不能使用 Windows 键；普通点击、Ctrl 和 Shift 组合保留给文件选择。").into())
    }
}
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq,Serialize,Deserialize)]
#[serde(default)]
pub struct RecursiveClick {
    pub modifier:Modifier,
    /// Zero is all levels; positive values are bounded by u16, like ordinary depth.
    pub depth:u16,
}
impl RecursiveClick {
    /// The selected combination takes precedence; plain Alt remains the legacy All alias.
    pub fn depth_for(self,control:bool,shift:bool,alt:bool,platform:bool)->Option<u16> {
        if self.modifier.matches(control,shift,alt,platform){Some(self.depth)}
        else if Modifier::Alt.matches(control,shift,alt,platform){Some(0)}else{None}
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_profile_keeps_alt_all_and_new_choice_roundtrips() {
        let legacy:crate::Preferences=serde_json::from_str("{}").unwrap();
        assert_eq!(legacy.recursive_click.depth_for(false,false,true,false),Some(0));
        let p=RecursiveClick{modifier:Modifier::ControlAlt,depth:3};
        assert_eq!(p.depth_for(true,false,true,false),Some(3));
        assert_eq!(p.depth_for(false,false,true,false),Some(0));
        assert_eq!(p.depth_for(true,true,true,false),None);
        assert_eq!(p.depth_for(false,false,false,false),None);
        assert_eq!(serde_json::from_str::<RecursiveClick>(&serde_json::to_string(&p).unwrap()).unwrap(),p);
        assert!(serde_json::from_str::<RecursiveClick>(r#"{"depth":65536}"#).is_err());
        assert!(serde_json::from_str::<RecursiveClick>(r#"{"modifier":"control"}"#).is_err());
    }
    #[test]
    fn selection_and_system_modifier_conflicts_are_rejected() {
        for control in [false,true] {for shift in [false,true] {
            assert!(Modifier::from_keys(control,shift,false,false).is_err());
            assert!(Modifier::from_keys(control,shift,true,true).is_err());
            assert!(Modifier::from_keys(control,shift,true,false).is_ok());
        }}
    }
}

//! Command keys activate once; native navigation keys may repeat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeyAction { Ignore, Consume, Activate }

pub(crate) fn control(key: &str, modified: bool, held: bool) -> KeyAction {
    if modified || !matches!(key, "enter" | "space") { KeyAction::Ignore }
    else if held { KeyAction::Consume }
    else { KeyAction::Activate }
}

pub(crate) fn menu(key: &str, modified: bool, held: bool) -> KeyAction {
    match key {
        "enter" | "space" => control(key, modified, held),
        "escape" if held => KeyAction::Consume,
        "escape" | "up" | "down" | "left" | "right" | "home" | "end" | "tab" => KeyAction::Activate,
        _ => KeyAction::Ignore,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn held_activation_runs_once_and_consumes_repeats_without_opening_the_list() {
        for key in ["enter", "space"] {
            let actions=[false,true,true,true].map(|held|control(key,false,held));
            assert_eq!(actions,[KeyAction::Activate,KeyAction::Consume,KeyAction::Consume,KeyAction::Consume]);
            assert_eq!(control(key,true,false),KeyAction::Ignore);
            assert_eq!(control(key,true,true),KeyAction::Ignore);
        }
        for key in ["a","tab","escape","left"] {assert_eq!(control(key,false,false),KeyAction::Ignore);}
    }
    #[test]
    fn menu_navigation_repeats_but_one_escape_cannot_close_every_submenu() {
        for key in ["up","down","left","right","home","end","tab"] {
            assert_eq!(menu(key,false,true),KeyAction::Activate);
        }
        assert_eq!(menu("escape",false,false),KeyAction::Activate);
        assert_eq!(menu("escape",false,true),KeyAction::Consume);
        assert_eq!(menu("enter",false,true),KeyAction::Consume);
        assert_eq!(menu("space",true,false),KeyAction::Ignore);
        assert_eq!(menu("a",false,false),KeyAction::Ignore);
    }
}

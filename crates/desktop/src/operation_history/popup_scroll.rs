pub fn should_reset_on_open(was_open: bool, will_open: bool) -> bool {
    !was_open && will_open
}

#[cfg(test)]
mod tests {
    use super::should_reset_on_open;

    #[test]
    fn only_a_closed_to_open_transition_resets_the_history_viewport() {
        assert!(should_reset_on_open(false, true));
        assert!(!should_reset_on_open(false, false));
        assert!(!should_reset_on_open(true, true));
        assert!(!should_reset_on_open(true, false));
    }
}

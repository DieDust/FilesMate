#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Toggle {
    Open { request: bool },
    Close,
}

pub fn toggle(open: bool, has_binding: bool) -> Toggle {
    if open {
        Toggle::Close
    } else {
        Toggle::Open { request: has_binding }
    }
}

#[cfg(test)]
mod tests {
    use super::{toggle, Toggle};

    #[test]
    fn click_opens_and_closes_the_read_details_disclosure() {
        assert_eq!(toggle(false, true), Toggle::Open { request: true });
        assert_eq!(toggle(true, true), Toggle::Close);
    }

    #[test]
    fn disclosure_still_opens_with_an_explanation_when_scope_has_no_binding() {
        assert_eq!(toggle(false, false), Toggle::Open { request: false });
    }
}

//! Display-only placeholder. Source bytes and all source ranges remain untouched.
use gpui::{StyledText,TextRun,Hsla};

pub(crate) fn styled_line(source:&str,runs:Vec<TextRun>,color:Hsla)->StyledText {
    if source.is_empty() {
        // GPUI requires runs to cover the DISPLAY string, including its one-byte
        // empty-line placeholder. Never append this space to the actual source.
        StyledText::new(" ").with_runs(vec![TextRun {
            len:1,font:gpui::font("Consolas"),color,
            background_color:None,underline:None,strikethrough:None,
        }])
    }else {
        StyledText::new(source.to_owned()).with_runs(runs)
    }
}

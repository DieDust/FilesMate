//! Initial text-card size follows bounded content, then leaves manual resizing
//! alone. These are logical pixels; the window owns DPI conversion.
#[derive(Clone, Copy, Debug)]
pub(crate) struct TextSize { pub width: f32, pub height: f32 }
pub(crate) fn text_size(text: &str, font: f32, control: f32, gap: f32,
    work_width: f32, work_height: f32, choices: bool) -> TextSize {
    let max_width = (work_width * 0.8).min(900.).max(360.);
    let max_height = (work_height * 0.8).min(760.).max(180.);
    let rows = text.lines().count().max(1);
    let columns = text.lines().map(|line| line.chars().map(|c| if c == '\t' {4} else if c.is_ascii() {1} else {2}).sum::<usize>()).max().unwrap_or(1);
    let width = (columns as f32 * font * 0.64 + gap * 8.).clamp(480f32.min(max_width), max_width);
    let wrapped_rows = text.lines().map(|line| {
        let approximate = line.chars().count() as f32 * font * 0.64;
        (approximate / (width - gap * 6.).max(font)).ceil().max(1.) as usize
    }).sum::<usize>().max(rows);
    // Common title + actual type toolbar + document/code padding and border.
    // Use the renderer's 1.6 line height so eight lines do not become 6.5.
    let chrome = control + gap * 1.5 + if choices {control + gap} else {0.} + gap * 6. + 8.;
    let height = (wrapped_rows as f32 * (font * 1.6).max(20.) + chrome).clamp(180., max_height);
    TextSize { width, height }
}
#[cfg(test)] mod tests {
    use super::*;
    #[test] fn short_code_uses_a_short_window_and_long_code_is_bounded() {
        let short = text_size(&"let x = 1;\n".repeat(8),13.,32.,8.,1920.,1080.,true);
        assert!(short.height < 340. && short.height >= 180.);
        let long = text_size(&"long code\n".repeat(10000),13.,32.,8.,800.,600.,true);
        assert!(long.width <= 640. && long.height <= 480.);
        assert!(text_size("",13.,32.,8.,800.,600.,false).height.is_finite());
    }
}

/// Lists and diagnostic cards need room for their actual rows and actions;
/// their terse metadata string is not a measure of the rendered body.
pub(crate) fn card_size(work_width:f32,work_height:f32,width:f32,height:f32)->TextSize {
    TextSize {width:width.min((work_width*0.8).max(360.)),height:height.min((work_height*0.8).max(180.))}
}

/// Standalone code has one title, one type toolbar, one footer, and the
/// renderer's actual 1.6 line height. It has no language bar inside the code box.
pub(crate) fn code_size(text:&str,font:f32,gap:f32,chrome:f32,
    work_width:f32,work_height:f32,wrap:bool)->TextSize {
    let mut plan=text_size(text,font,0.,gap,work_width,work_height,false);
    let text=text.trim_end_matches(['\r','\n']);
    let rows=if wrap {
        text.lines().map(|line| {
            let columns=line.chars().map(|c|if c=='\t'{4}else if c.is_ascii(){1}else{2}).sum::<usize>();
            (columns as f32*font*0.64/(plan.width-gap*6.).max(font)).ceil().max(1.) as usize
        }).sum::<usize>().max(1)
    } else {text.lines().count().max(1)};
    // Markdown outer padding (3 gaps), code inner padding (2 gaps), and
    // the code/window borders (4 logical pixels).
    plan.height=(rows as f32*font*1.6+gap*5.+4.+chrome)
        .clamp(180.,(work_height*0.8).min(760.).max(180.));
    plan
}

/// ZIP: column header and rows, followed by the owner's fixed status bar.
/// Row and footer minimum heights share the same public preview metric.
pub(crate) fn archive_height(font:f32,gap:f32,title:f32,row:f32,rows:usize,footer_lines:usize)->f32 {
    let footer=row.max(font*1.35*footer_lines.max(1) as f32+gap*0.5+1.);
    // Workspace and panel insets, spacing under the column labels, and
    // borders for the window, panel and column divider.
    title+row*rows.min(12) as f32+font*1.35+gap*4.9+5.+footer
}

pub(crate) fn information_height(card: f32, chrome: f32, work: f32) -> f32 {
    (card + chrome).ceil().clamp(180., (work * 0.8).max(180.))
}

/// Match the recovery card's actual title/icon, wrapped detail and action rows.
/// A binary sample stays complete in the host scroll; four initial hex rows are
/// enough to expose its body without reserving a large blank diagnostic frame.
pub(crate) fn recovery_height(detail:&str,font:f32,details:f32,gap:f32,title:f32,
    action:f32,width:f32,hex_rows:usize)->f32 {
    let inner=(width-gap*3.).max(font);
    let detail_rows=detail.lines().map(|line| {
        let columns=line.chars().map(|c|if c=='\t'{4}else if c.is_ascii(){1}else{2}).sum::<usize>();
        (columns as f32*font*0.64/inner).ceil().max(1.)
    }).sum::<f32>();
    let icon=details*4.25;
    let action_rows=if details*21.+gap>inner-icon-gap*2. {2.}else{1.};
    let hex=if hex_rows>0 {details*1.6*hex_rows.min(4) as f32+gap*2.+2.}else{0.};
    let sections=2+usize::from(detail_rows>0.)+usize::from(hex_rows>0);
    // The fixed client size includes both outer window borders as well as
    // the code box borders already included in `hex` above.
    title+2.+gap*3.+icon.max(font*1.2*1.35)+detail_rows*font*1.35
        +action*action_rows+gap*(action_rows-1.)+gap*2.*sections.saturating_sub(1) as f32+hex
}

#[cfg(test)] mod compact_tests {
    use super::*;
    #[test] fn eight_code_lines_fit_without_the_old_extra_toolbar_allowance() {
        let code="echo value\n".repeat(8);
        let plan=code_size(&code,12.,8.,42.+30.+24.,1920.,1080.,false);
        assert!(plan.height>=293. && plan.height<=295.);
        assert!(code_size(&code.repeat(1000),12.,8.,96.,800.,600.,false).height<=480.);
    }
    #[test] fn zip_statistics_use_the_footer_without_a_duplicate_top_summary() {
        let compact=archive_height(12.,8.,42.,24.,5,1);
        assert!(compact>=246. && compact<250.);
        assert!(archive_height(12.,8.,42.,24.,5,2)>archive_height(12.,8.,42.,24.,5,1));
        assert_eq!(archive_height(12.,8.,42.,24.,128,1),archive_height(12.,8.,42.,24.,12,1));
        assert!(archive_height(18.,10.,54.,36.,5,1)>compact);
    }
    #[test] fn information_fits_measured_card_then_caps_long_content() {
        assert_eq!(information_height(182.2, 44., 900.), 227.);
        assert_eq!(information_height(1900., 44., 900.), 720.);
        assert_eq!(information_height(40., 44., 900.), 180.);
    }
}
#[cfg(test)] mod card_tests {
    use super::*;
    #[test] fn catalog_and_recovery_cards_keep_body_space_within_work_area() {
        let catalog=card_size(1920.,1080.,600.,500.);assert_eq!(catalog.width,600.);assert_eq!(catalog.height,500.);
        let recovery=card_size(800.,600.,600.,340.);assert_eq!(recovery.width,600.);assert_eq!(recovery.height,340.);
        let compact=card_size(800.,500.,600.,500.);assert_eq!(compact.height,400.);
    }
}

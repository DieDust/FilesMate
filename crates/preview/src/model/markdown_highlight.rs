//! Embedded syntect grammars run exclusively on the preview worker. Work is
//! bounded per document; unknown/oversized code remains fully readable plain text.
use super::*;
use std::{sync::OnceLock, time::{Duration, Instant}};
use syntect::{easy::HighlightLines, highlighting::{FontStyle, ThemeSet}, parsing::SyntaxSet};
pub(super) const MAX_HIGHLIGHT_BYTES: usize = 16 * 1024;
pub(super) const MAX_HIGHLIGHT_LINE: usize = 2048;
pub(super) const MAX_HIGHLIGHT_TOKENS: usize = 4096;
const MAX_HIGHLIGHT_LINES: usize = 256;
struct Assets { syntaxes: SyntaxSet, themes: ThemeSet }
static ASSETS: OnceLock<Assets> = OnceLock::new();
fn intersect(light: &[(syntect::highlighting::Style, &str)], dark: &[(syntect::highlighting::Style, &str)],
    offset: usize, tokens: &mut Vec<CodeToken>, remaining: usize) -> usize {
    let (mut light_index, mut dark_index, mut cursor) = (0, 0, 0);
    let (mut light_end, mut dark_end) = (light.first().map_or(0, |part| part.1.len()), dark.first().map_or(0, |part| part.1.len()));
    let mut added = 0;
    while light_index < light.len() && dark_index < dark.len() && added < remaining {
        let end = light_end.min(dark_end);
        let light_style = light[light_index].0; let dark_style = dark[dark_index].0;
        let rgb = |color: syntect::highlighting::Color| (u32::from(color.r) << 16) | (u32::from(color.g) << 8) | u32::from(color.b);
        if end > cursor {
            tokens.push(CodeToken { range: offset + cursor..offset + end, light: rgb(light_style.foreground), dark: rgb(dark_style.foreground),
                bold: light_style.font_style.contains(FontStyle::BOLD), italic: light_style.font_style.contains(FontStyle::ITALIC),
                dark_bold: dark_style.font_style.contains(FontStyle::BOLD), dark_italic: dark_style.font_style.contains(FontStyle::ITALIC) });
            added += 1; cursor = end;
        }
        if end == light_end { light_index += 1; light_end += light.get(light_index).map_or(0, |part| part.1.len()); }
        if end == dark_end { dark_index += 1; dark_end += dark.get(dark_index).map_or(0, |part| part.1.len()); }
    }
    added
}
pub(super) fn apply(document: &mut Document, cancelled: &impl Fn() -> bool) -> io::Result<()> {
    if !document.blocks.iter().any(|block| matches!(&block.kind, BlockKind::Code { language, .. } if !language.is_empty())) { return Ok(()); }
    if cancelled() { return Err(io::ErrorKind::Interrupted.into()); }
    let assets = ASSETS.get_or_init(|| Assets { syntaxes: SyntaxSet::load_defaults_newlines(), themes: ThemeSet::load_defaults() });
    let Some(light) = assets.themes.themes.get("InspiredGitHub").or_else(|| assets.themes.themes.values().next()) else { return Ok(()); };
    let Some(dark) = assets.themes.themes.get("base16-ocean.dark").or_else(|| assets.themes.themes.values().next()) else { return Ok(()); };
    let started = Instant::now(); let mut bytes = 0; let mut lines = 0; let mut token_count = 0;
    for block in &mut document.blocks {
        if cancelled() { return Err(io::ErrorKind::Interrupted.into()); }
        let BlockKind::Code { language, text, tokens } = &mut block.kind else { continue; };
        // Presentation expands tabs; the immutable document.source stays byte-for-byte unchanged.
        if text.contains('\t') { *text = Arc::from(text.replace('\t', "    ")); }
        let Some(syntax) = assets.syntaxes.find_syntax_by_token(language) else { continue; };
        let mut light_lines = HighlightLines::new(syntax, light); let mut dark_lines = HighlightLines::new(syntax, dark);
        let mut offset = 0;
        for line in text.split_inclusive('\n') {
            if cancelled() { return Err(io::ErrorKind::Interrupted.into()); }
            if line.len() > MAX_HIGHLIGHT_LINE || bytes + line.len() > MAX_HIGHLIGHT_BYTES
                || lines >= MAX_HIGHLIGHT_LINES || token_count >= MAX_HIGHLIGHT_TOKENS
                || started.elapsed() > Duration::from_millis(200) { break; }
            bytes += line.len(); lines += 1;
            let Ok(light_spans) = light_lines.highlight_line(line, &assets.syntaxes) else { break; };
            let Ok(dark_spans) = dark_lines.highlight_line(line, &assets.syntaxes) else { break; };
            token_count += intersect(&light_spans, &dark_spans, offset, tokens, MAX_HIGHLIGHT_TOKENS - token_count);
            offset += line.len();
        }
    }
    if cancelled() { return Err(io::ErrorKind::Interrupted.into()); }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use syntect::highlighting::{Color, Style};
    #[test]
    fn distinct_theme_segmentation_keeps_full_coverage_and_colors() {
        let style = |red, bold| Style { foreground: Color { r: red, g: 2, b: 3, a: 255 }, background: Color { r: 0, g: 0, b: 0, a: 255 },
            font_style: if bold { FontStyle::BOLD } else { FontStyle::empty() } };
        let light = [(style(10, false), "abc"), (style(20, false), "defgh")];
        let dark = [(style(30, true), "abcde"), (style(40, false), "fgh")];
        let mut tokens = Vec::new(); assert_eq!(intersect(&light, &dark, 100, &mut tokens, 10), 3);
        assert_eq!(tokens.iter().map(|token| token.range.clone()).collect::<Vec<_>>(), vec![100..103, 103..105, 105..108]);
        assert_eq!(tokens[1].light, 0x140203); assert_eq!(tokens[1].dark, 0x1e0203);
        assert!(!tokens[1].bold && tokens[1].dark_bold);
        let mut bounded = Vec::new(); assert_eq!(intersect(&light, &dark, 0, &mut bounded, 1), 1); assert_eq!(bounded.len(), 1);
    }
}

use crate::theme as T;
use ratatui::{
    style::{Color, Modifier, Style},
    text::Span,
};

fn unset_modifier(style: Style, modifier: Modifier) -> Style {
    Style {
        add_modifier: style.add_modifier.difference(modifier),
        ..style
    }
}

fn parse_ext_color(items: &[&[u16]], idx: usize) -> (Option<Color>, usize) {
    match items[idx] {
        [_, 5, n, ..] => return (Some(Color::Indexed(*n as u8)), 0),
        [_, 2, _, r, g, b, ..] => return (Some(Color::Rgb(*r as u8, *g as u8, *b as u8)), 0),
        [_, 2, r, g, b] => return (Some(Color::Rgb(*r as u8, *g as u8, *b as u8)), 0),
        sub if sub.len() >= 2 => return (None, 0),
        _ => {}
    }
    let arg = |k: usize| items.get(idx + k).and_then(|s| s.first()).copied();
    match arg(1) {
        Some(5) => arg(2).map_or((None, 1), |n| (Some(Color::Indexed(n as u8)), 2)),
        Some(2) => match (arg(2), arg(3), arg(4)) {
            (Some(r), Some(g), Some(b)) => (Some(Color::Rgb(r as u8, g as u8, b as u8)), 4),
            _ => (None, 1),
        },
        _ => (None, 0),
    }
}

fn apply_sgr(mut style: Style, params: &vte::Params) -> Style {
    if params.is_empty() {
        return Style::new();
    }
    let items: Vec<&[u16]> = params.iter().collect();
    let mut i = 0;
    while i < items.len() {
        let sub = items[i];
        match sub.first().copied().unwrap_or(0) {
            0 => style = Style::new(),
            1 => style = style.add_modifier(Modifier::BOLD),
            2 => style = style.add_modifier(Modifier::DIM),
            3 => style = style.add_modifier(Modifier::ITALIC),
            4 if sub.get(1).copied().unwrap_or(1) != 0 => {
                style = style.add_modifier(Modifier::UNDERLINED);
            }
            4 | 24 => style = unset_modifier(style, Modifier::UNDERLINED),
            7 => style = style.add_modifier(Modifier::REVERSED),
            8 => style = style.add_modifier(Modifier::HIDDEN),
            9 => style = style.add_modifier(Modifier::CROSSED_OUT),
            22 => style = unset_modifier(style, Modifier::BOLD | Modifier::DIM),
            23 => style = unset_modifier(style, Modifier::ITALIC),
            27 => style = unset_modifier(style, Modifier::REVERSED),
            28 => style = unset_modifier(style, Modifier::HIDDEN),
            29 => style = unset_modifier(style, Modifier::CROSSED_OUT),
            c @ 30..=37 => style.fg = Some(Color::Indexed((c - 30) as u8)),
            39 => style.fg = None,
            c @ 40..=47 => style.bg = Some(Color::Indexed((c - 40) as u8)),
            49 => style.bg = None,
            c @ 90..=97 => style.fg = Some(Color::Indexed((c - 90 + 8) as u8)),
            c @ 100..=107 => style.bg = Some(Color::Indexed((c - 100 + 8) as u8)),
            c @ (38 | 48) => {
                let (col, skip) = parse_ext_color(&items, i);
                if let Some(col) = col {
                    if c == 38 {
                        style.fg = Some(col);
                    } else {
                        style.bg = Some(col);
                    }
                }
                i += skip;
            }
            _ => {}
        }
        i += 1;
    }
    style
}

fn resolve_style(style: Style, default_bg: Color) -> Style {
    let fg = style.fg.unwrap_or(T::TEXT);
    let bg = style.bg.unwrap_or(default_bg);
    let reversed = style.add_modifier.contains(Modifier::REVERSED);
    let mods = style.add_modifier.difference(Modifier::REVERSED);
    let (fg, bg) = if reversed { (bg, fg) } else { (fg, bg) };
    Style::new().fg(fg).bg(bg).add_modifier(mods)
}

struct AnsiLineBuilder {
    style: Style,
    default_bg: Color,
    max_width: usize,
    col: usize,
    spans: Vec<Span<'static>>,
}

impl AnsiLineBuilder {
    fn push_char(&mut self, ch: char, w: usize) {
        if self.col + w > self.max_width {
            self.col = self.max_width;
            return;
        }
        let style = resolve_style(self.style, self.default_bg);
        if let Some(last) = self.spans.last_mut()
            && last.style == style
        {
            last.content.to_mut().push(ch);
        } else {
            self.spans.push(Span::styled(ch.to_string(), style));
        }
        self.col += w;
    }
}

impl vte::Perform for AnsiLineBuilder {
    fn print(&mut self, c: char) {
        if self.col >= self.max_width {
            return;
        }
        let w = T::char_width(c);
        if w > 0 {
            self.push_char(c, w);
        }
    }

    fn execute(&mut self, byte: u8) {
        if byte == b'\t' && self.col < self.max_width {
            for _ in 0..(4 - (self.col % 4)).min(self.max_width - self.col) {
                self.push_char(' ', 1);
            }
        }
    }

    fn csi_dispatch(
        &mut self,
        params: &vte::Params,
        intermediates: &[u8],
        ignore: bool,
        action: char,
    ) {
        if !ignore && intermediates.is_empty() && action == 'm' {
            self.style = apply_sgr(self.style, params);
        }
    }
}

/// Parse a single ANSI-styled terminal line into width-clipped Ratatui spans.
pub fn parse_ansi_line(raw: &str, max_width: usize, default_bg: Color) -> Vec<Span<'static>> {
    if max_width == 0 || raw.is_empty() {
        return Vec::new();
    }
    let mut builder = AnsiLineBuilder {
        style: Style::new(),
        default_bg,
        max_width,
        col: 0,
        spans: Vec::new(),
    };
    vte::Parser::new().advance(&mut builder, raw.as_bytes());
    builder.spans
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sgr_16_256_and_rgb_semicolon_and_kitty_colon_forms() {
        let line = "\x1b[1;31merr\x1b[0m \x1b[38;5;208m256\x1b[38:2::10:20:30miso\x1b[38:2:40:50:60mkitty\x1b[48;2;1;2;3mbg";
        let spans = parse_ansi_line(line, 60, T::TILE_BG);
        let text: String = spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(text, "err 256isokittybg");
        assert_eq!(spans[0].style.fg, Some(Color::Indexed(1)));
        assert!(spans[0].style.add_modifier.contains(Modifier::BOLD));
        assert_eq!(spans[0].style.bg, Some(T::TILE_BG));

        let s256 = spans.iter().find(|s| s.content == "256").unwrap();
        assert_eq!(s256.style.fg, Some(Color::Indexed(208)));

        let s_iso = spans.iter().find(|s| s.content == "iso").unwrap();
        assert_eq!(s_iso.style.fg, Some(Color::Rgb(10, 20, 30)));

        let s_kitty = spans.iter().find(|s| s.content == "kitty").unwrap();
        assert_eq!(s_kitty.style.fg, Some(Color::Rgb(40, 50, 60)));

        let s_bg = spans.iter().find(|s| s.content == "bg").unwrap();
        assert_eq!(s_bg.style.bg, Some(Color::Rgb(1, 2, 3)));
    }

    #[test]
    fn handles_reverse_osc_hyperlinks_tabs_and_width_clipping() {
        let line = "\x1b]8;;https://example.com\x07\x1b[7mhi\x1b[27m\tworld123456\x1b]8;;\x07";
        let spans = parse_ansi_line(line, 8, T::TILE_BG);
        let text: String = spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(text, "hi  worl");
        assert_eq!(spans[0].style.fg, Some(T::TILE_BG));
        assert_eq!(spans[0].style.bg, Some(T::TEXT));
    }

    #[test]
    fn preserves_adjacent_powerline_and_pua_cells_without_injecting_spaces() {
        let line = "\x1b[38;2;250;179;135m\x1b[48;2;249;226;175m\u{e0b0}\x1b[38;2;249;226;175m\x1b[48;2;166;227;161m\u{e0b0}\x1b[0m\u{e0c6}\u{e0c7}";
        let spans = parse_ansi_line(line, 40, T::TILE_BG);
        let text: String = spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(text, "\u{e0b0}\u{e0b0}\u{e0c6}\u{e0c7}");
        assert_eq!(spans.len(), 3);
        assert_eq!(spans[0].content, "\u{e0b0}");
        assert_eq!(spans[0].style.fg, Some(Color::Rgb(250, 179, 135)));
        assert_eq!(spans[0].style.bg, Some(Color::Rgb(249, 226, 175)));
        assert_eq!(spans[1].content, "\u{e0b0}");
        assert_eq!(spans[1].style.fg, Some(Color::Rgb(249, 226, 175)));
        assert_eq!(spans[1].style.bg, Some(Color::Rgb(166, 227, 161)));
        assert_eq!(spans[2].content, "\u{e0c6}\u{e0c7}");
    }
}

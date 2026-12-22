use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

pub const RESET: &str = "\x1b[0m";
pub const BLUE: &str = "\x1b[34m";
pub const GREEN: &str = "\x1b[32m";
pub const YELLOW: &str = "\x1b[33m";
pub const CYAN: &str = "\x1b[36m";
pub const MAGENTA: &str = "\x1b[35m";
pub const RED: &str = "\x1b[31m";
pub const ORANGE: &str = "\x1b[38;5;208m";
pub const MUTED: &str = "\x1b[90m";
pub const TITLE_HIGHLIGHT: &str = "\x1b[1;97m";

pub fn colorize(input: &str, color_code: &str, enabled: bool) -> String {
    if !enabled || input.is_empty() {
        return input.to_string();
    }
    format!("{color_code}{input}{RESET}")
}

/// Strips ANSI CSI and OSC escape sequences from `input`.
pub fn strip_ansi(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1b && i + 1 < bytes.len() {
            match bytes[i + 1] {
                b'[' => {
                    i += 2;
                    while i < bytes.len() {
                        let b = bytes[i];
                        i += 1;
                        if (0x40..=0x7e).contains(&b) {
                            break;
                        }
                    }
                    continue;
                }
                b']' => {
                    i += 2;
                    while i < bytes.len() {
                        if bytes[i] == 0x07 {
                            i += 1;
                            break;
                        }
                        if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
                            i += 2;
                            break;
                        }
                        i += 1;
                    }
                    continue;
                }
                _ => {
                    i += 2;
                    continue;
                }
            }
        }
        let start = i;
        i += 1;
        while i < bytes.len() && (bytes[i] & 0xC0) == 0x80 {
            i += 1;
        }
        if let Ok(s) = std::str::from_utf8(&bytes[start..i]) {
            out.push_str(s);
        }
    }
    out
}

/// Returns the terminal display column width of a single grapheme cluster.
fn grapheme_width(g: &str) -> usize {
    if g.is_empty() {
        return 0;
    }
    // Check common emoji presentation / ZWJ sequences / regional indicator pairs.
    let mut has_emoji_vs = false;
    let mut has_zwj = false;
    let mut ri_count = 0usize;
    for ch in g.chars() {
        if ch == '\u{FE0F}' {
            has_emoji_vs = true;
        } else if ch == '\u{200D}' {
            has_zwj = true;
        } else if ('\u{1F1E6}'..='\u{1F1FF}').contains(&ch) {
            ri_count += 1;
        }
    }
    if has_zwj || has_emoji_vs || ri_count >= 2 {
        return 2;
    }
    // Nerd Font Private Use Area glyphs occupy 1 column.
    if g.chars().count() == 1 {
        let ch = g.chars().next().unwrap();
        let cp = ch as u32;
        if (0xE000..=0xF8FF).contains(&cp) || (0xF0000..=0xFFFFD).contains(&cp) {
            return 1;
        }
    }
    UnicodeWidthStr::width(g)
}

/// Computes the visible terminal column width after stripping ANSI escape codes.
pub fn visible_len(input: &str) -> usize {
    let stripped = strip_ansi(input);
    stripped.graphemes(true).map(grapheme_width).sum()
}

/// Truncates `input` (after stripping ANSI codes) to at most `width` terminal columns
/// without splitting Unicode grapheme clusters.
pub fn truncate_columns(input: &str, width: usize) -> String {
    let stripped = strip_ansi(input);
    let mut out = String::new();
    let mut cols = 0usize;
    for g in stripped.graphemes(true) {
        let w = grapheme_width(g);
        if cols + w > width {
            break;
        }
        out.push_str(g);
        cols += w;
    }
    out
}

pub fn percentage_color(pct: i32) -> &'static str {
    if pct >= 90 {
        RED
    } else if pct >= 75 {
        ORANGE
    } else if pct >= 50 {
        YELLOW
    } else {
        GREEN
    }
}

pub fn progress_bar(pct: i32, width: usize, color: bool) -> String {
    progress_bar_with_color(pct, pct, width, color)
}

pub fn progress_bar_with_color(fill_pct: i32, color_pct: i32, width: usize, color: bool) -> String {
    let fill = fill_pct.clamp(0, 100) as f64;
    let color_pct = color_pct.clamp(0, 100);
    let filled = ((fill / 100.0) * (width as f64) + 0.5).trunc() as usize;
    let filled = filled.min(width);
    let mut bar = String::with_capacity(width * 3);
    for _ in 0..filled {
        bar.push('█');
    }
    for _ in filled..width {
        bar.push('░');
    }
    if color {
        colorize(&bar, percentage_color(color_pct), true)
    } else {
        bar
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_strip_ansi_and_width() {
        let colored = format!("{BLUE}你好{RESET} {GREEN}ok{RESET}");
        assert_eq!(strip_ansi(&colored), "你好 ok");
        assert_eq!(visible_len(&colored), 7);
    }

    #[test]
    fn test_truncate_columns_cjk_and_emoji() {
        assert_eq!(truncate_columns("你好世界", 5), "你好");
        assert_eq!(truncate_columns("hi 🚀 end", 5), "hi 🚀");
        assert_eq!(visible_len(" model"), 7);
    }

    #[test]
    fn test_progress_bar_no_color() {
        assert_eq!(progress_bar(50, 10, false), "█████░░░░░");
        assert_eq!(progress_bar(0, 10, false), "░░░░░░░░░░");
        assert_eq!(progress_bar(100, 10, false), "██████████");
    }
}

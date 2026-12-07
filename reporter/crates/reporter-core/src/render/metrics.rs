//! Text width without fonts (plan 57 §4.2): a bundled advance table for a
//! system-ui-like sans, so the CLI, snapshots and iOS lay out labels the same
//! way and none of them loads a font.
//!
//! The table is Helvetica's printable-ASCII advances (per 1000 em), widened
//! by [`SAFETY`] because SF Pro, Segoe UI and Roboto all set a little wider.
//! Anything else counts as a wide sans letter, and East Asian wide characters
//! as a full em. Over-estimating is the safe side: a label measured too wide
//! is truncated or skipped a little early, never drawn over its neighbour.

/// Helvetica advances for `' '..='~'`, per 1000 em.
const ASCII: [u16; 95] = [
    278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278,
    278, // ' '..'/'
    556, 556, 556, 556, 556, 556, 556, 556, 556, 556, // '0'..'9'
    278, 278, 584, 584, 584, 556, 1015, // ':'..'@'
    667, 667, 722, 722, 667, 611, 778, 722, 278, 500, 667, 556, 833, // 'A'..'M'
    722, 778, 667, 778, 722, 667, 611, 722, 667, 944, 667, 667, 611, // 'N'..'Z'
    278, 278, 278, 469, 556, 333, // '['..'`'
    556, 556, 500, 556, 556, 278, 556, 556, 222, 222, 500, 222, 833, // 'a'..'m'
    556, 556, 556, 556, 333, 500, 278, 556, 500, 722, 500, 500, 500, // 'n'..'z'
    334, 260, 334, 584, // '{'..'~'
];

/// How much wider than Helvetica the system UI fonts set.
const SAFETY: f64 = 1.06;

/// Semibold and bold set wider still.
const BOLD: f64 = 1.07;

/// The advance of one character, per 1000 em.
fn advance(c: char) -> u16 {
    match c {
        ' '..='~' => ASCII[(c as usize) - 32],
        // No-break and thin spaces.
        '\u{a0}' => 278,
        '\u{2009}' | '\u{202f}' => 167,
        // The ellipsis, dashes and the minus sign we draw.
        '…' => 1000,
        '–' => 556,
        '—' | '−' => 1000,
        // East Asian wide and full-width forms.
        '\u{1100}'..='\u{115f}'
        | '\u{2e80}'..='\u{a4cf}'
        | '\u{ac00}'..='\u{d7a3}'
        | '\u{f900}'..='\u{faff}'
        | '\u{fe30}'..='\u{fe4f}'
        | '\u{ff00}'..='\u{ff60}'
        | '\u{ffe0}'..='\u{ffe6}'
        | '\u{1f300}'..='\u{1faff}' => 1000,
        // Combining marks take no room.
        '\u{300}'..='\u{36f}' => 0,
        _ => 600,
    }
}

/// The width of `text` set at `size` px.
#[must_use]
pub fn width(text: &str, size: f64) -> f64 {
    let units: u32 = text.chars().map(|c| u32::from(advance(c))).sum();
    f64::from(units) / 1000.0 * size * SAFETY
}

/// The width of `text` set bold at `size` px.
#[must_use]
pub fn width_bold(text: &str, size: f64) -> f64 {
    width(text, size) * BOLD
}

/// `text` cut with an ellipsis to fit `max` px at `size` px (unchanged when
/// it fits). Always keeps at least one character.
#[must_use]
pub fn truncate(text: &str, size: f64, max: f64) -> String {
    if width(text, size) <= max {
        return text.to_string();
    }
    let budget = max - width("…", size);
    let mut used = 0.0;
    let mut out = String::new();
    for c in text.chars() {
        let w = f64::from(advance(c)) / 1000.0 * size * SAFETY;
        if used + w > budget && !out.is_empty() {
            break;
        }
        used += w;
        out.push(c);
    }
    let trimmed = out.trim_end().len();
    out.truncate(trimmed);
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widths_grow_with_text_and_size() {
        assert!(width("mmmm", 12.0) > width("iiii", 12.0));
        assert!((width("0", 10.0) * 2.0 - width("0", 20.0)).abs() < 1e-9);
        assert_eq!(width("", 12.0), 0.0);
        assert!(width("日本", 12.0) > width("ab", 12.0));
    }

    #[test]
    fn truncation_fits_and_marks_the_cut() {
        let long = "expenses:household:kitchen:appliances";
        let cut = truncate(long, 12.0, 80.0);
        assert!(cut.ends_with('…'));
        assert!(width(&cut, 12.0) <= 80.0 + 1e-9);
        assert_eq!(truncate("food", 12.0, 80.0), "food");
        assert_eq!(truncate("wide", 12.0, 1.0).chars().count(), 2);
    }
}

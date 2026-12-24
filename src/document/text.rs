//! Turns the placed characters of a page into lines, and lines into Markdown.
//!
//! A PDF knows no words: it places characters, and a gap may or may not stand for a space. Gaps are
//! measured from the character's width, never from its ink: the ink of a "1" ends long before
//! that, and "1.250,00" became "1 .250,00".

use std::collections::HashMap;
use unicode_normalization::UnicodeNormalization;

/// A gap this wide is a space. In units of the font size, as all gaps here.
const SPACE: f64 = 0.17;
/// A gap this wide separates cells or columns.
const CELL: f64 = 1.2;
/// The same on a page whose program writes real blanks: there a gap without one is on purpose.
const CELL_WITHOUT_BLANK: f64 = 0.45;

/// One character as the page places it. Usually `text` is one letter; a ligature has more.
#[derive(Debug, Clone)]
pub(super) struct Glyph {
    pub text: String,
    /// Position along the writing direction, and where the character's width ends.
    pub start: f64,
    pub end: f64,
    /// Position across it; grows down the page.
    pub baseline: f64,
    pub size: f64,
    /// The writing direction in degrees.
    pub angle: i32,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Line {
    pub text: String,
    pub size: f64,
    baseline: f64,
    angle: i32,
    /// Wide gaps, which usually separate the cells of a table.
    pub cells: usize,
}

/// In the order in which the page draws them, which for most programs is the reading order.
pub(super) fn lines(glyphs: &[Glyph]) -> Vec<Line> {
    let blanks = glyphs.iter().filter(|g| is_blank(g)).count() * 20 > glyphs.len();
    let mut lines = Vec::new();
    let mut line: Vec<&Glyph> = Vec::new();
    let mut rtl = false;
    for glyph in glyphs {
        if let Some(last) = line.last() {
            let size = last.size.max(glyph.size);
            let back = glyph.start < last.end - 0.6 * size;
            // Right-to-left text is drawn in either direction.
            let rtl_now = rtl || is_rtl(&glyph.text);
            if glyph.angle != last.angle
                || (glyph.baseline - last.baseline).abs() > 0.5 * size
                || (back && !rtl_now)
            {
                lines.extend(join(&mut line, blanks, rtl));
                rtl = false;
            }
        }
        rtl |= is_rtl(&glyph.text);
        line.push(glyph);
    }
    lines.extend(join(&mut line, blanks, rtl));
    lines
}

fn is_blank(glyph: &Glyph) -> bool {
    glyph.text.trim().is_empty()
}

/// `blanks` says whether the page contains real ones.
fn join(line: &mut Vec<&Glyph>, blanks: bool, rtl: bool) -> Option<Line> {
    let mut glyphs = std::mem::take(line);
    if rtl {
        glyphs.sort_by(|a, b| a.start.total_cmp(&b.start));
    }
    let first = *glyphs.first()?;
    let mut parts: Vec<String> = Vec::with_capacity(glyphs.len());
    let mut cells = 0;
    let mut last: Option<&Glyph> = None;
    for glyph in &glyphs {
        if let Some(last) = last {
            let gap = (glyph.start - last.end) / last.size;
            let blank = parts.last().is_some_and(|p| p.trim().is_empty());
            let on_purpose = blanks && !blank && !is_blank(glyph) && gap > CELL_WITHOUT_BLANK;
            if gap > CELL || on_purpose {
                if blank {
                    parts.pop();
                }
                parts.push("\t".into());
                cells += 1;
            } else if gap > SPACE && !blank && !is_blank(glyph) {
                parts.push(" ".into());
            }
        }
        match is_blank(glyph) {
            true if parts.last().is_some_and(|p| p.trim().is_empty()) => {}
            true => parts.push(" ".into()),
            false => parts.push(plain(&glyph.text)),
        }
        last = Some(glyph);
    }
    if rtl {
        parts = reading_order(parts);
    }
    let text = parts.concat().trim().to_owned();
    // The most common size, so that a footnote mark or an initial does not count.
    let mut sizes: Vec<f64> = glyphs.iter().map(|g| g.size).collect();
    sizes.sort_by(f64::total_cmp);
    (!text.is_empty()).then(|| Line {
        text,
        size: sizes[sizes.len() / 2],
        baseline: first.baseline,
        angle: first.angle,
        cells,
    })
}

/// Splits ligatures and undoes the printed forms of Arabic letters. Nothing else is changed:
/// "m²" must not become "m2".
fn plain(text: &str) -> String {
    let printed = |c| matches!(c, '\u{fb00}'..='\u{fdff}' | '\u{fe70}'..='\u{fefe}');
    text.chars()
        .filter(|c| !c.is_control())
        .flat_map(|c| match printed(c) {
            true => c.nfkc().collect::<Vec<_>>(),
            false => vec![c],
        })
        .collect()
}

fn is_rtl(text: &str) -> bool {
    text.chars().any(|c| {
        matches!(c, '\u{0590}'..='\u{08ff}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{fefe}')
            // Digits run left to right in Arabic too.
            && !matches!(c, '\u{0660}'..='\u{0669}' | '\u{06f0}'..='\u{06f9}')
    })
}

/// From left to right as seen on the page, to the order in which it is read. Covers what
/// ordinary text needs, not every rule of Unicode's bidirectional algorithm.
fn reading_order(parts: Vec<String>) -> Vec<String> {
    #[derive(Clone, Copy, PartialEq)]
    enum Way {
        Left,
        Right,
        Open,
    }
    let mut ways: Vec<Way> = parts
        .iter()
        .map(|p| match p.chars().any(char::is_alphanumeric) {
            _ if is_rtl(p) => Way::Left,
            true => Way::Right,
            false => Way::Open,
        })
        .collect();
    let count = |way| ways.iter().filter(|w| **w == way).count();
    let base = match count(Way::Left) * 2 >= count(Way::Right) {
        true => Way::Left,
        false => Way::Right,
    };
    // Spaces and signs belong to their neighbours if both agree, otherwise to the line.
    let mut i = 0;
    while i < ways.len() {
        let end = (i..ways.len())
            .find(|n| ways[*n] != Way::Open)
            .unwrap_or(ways.len());
        if end > i {
            let before = i.checked_sub(1).map(|n| ways[n]);
            let after = ways.get(end).copied();
            let way = before.filter(|_| before == after).unwrap_or(base);
            ways[i..end].fill(way);
        }
        i = end + 1;
    }
    let mut runs: Vec<Vec<String>> = Vec::new();
    let mut way = None;
    for (part, this) in parts.into_iter().zip(ways) {
        if way != Some(this) {
            runs.push(Vec::new());
            way = Some(this);
        }
        let run = runs.last_mut().expect("pushed above");
        match this {
            Way::Left => run.insert(0, mirrored(part)),
            _ => run.push(part),
        }
    }
    if base == Way::Left {
        runs.reverse();
    }
    runs.concat()
}

fn mirrored(text: String) -> String {
    match text.as_str() {
        "(" => ")".into(),
        ")" => "(".into(),
        "[" => "]".into(),
        "]" => "[".into(),
        "«" => "»".into(),
        "»" => "«".into(),
        _ => text,
    }
}

/// The size of the running text: the one most characters have.
pub(super) fn body_size<'a>(lines: impl Iterator<Item = &'a Line>) -> f64 {
    let mut sizes: HashMap<i64, usize> = HashMap::new();
    for line in lines {
        *sizes.entry((line.size * 2.0).round() as i64).or_default() += line.text.len();
    }
    let most = sizes
        .into_iter()
        .max_by_key(|(size, count)| (*count, *size));
    most.map_or(0.0, |(size, _)| size as f64 / 2.0)
}

/// Larger lines become headings, larger gaps paragraphs.
pub(super) fn markdown(lines: &[Line], body: f64) -> String {
    let mut text = String::new();
    let mut last: Option<&Line> = None;
    for line in lines {
        let ratio = line.size / body.max(0.1);
        let short = line.text.chars().count() <= 150;
        let heading = match line.text.chars().any(char::is_alphabetic) && short {
            true if ratio >= 1.8 => "# ",
            true if ratio >= 1.35 => "## ",
            true if ratio >= 1.12 => "### ",
            _ => "",
        };
        if let Some(last) = last {
            let step = line.baseline - last.baseline;
            let rows = last.cells > 0 && line.cells > 0;
            let limit = if rows { 4.0 } else { 1.6 };
            let near = step > 0.0 && step < limit * last.size.max(line.size);
            let same = line.angle == last.angle && (line.size - last.size).abs() < 0.1 * body;
            text.push_str(match near && same && heading.is_empty() {
                true => "\n",
                false => "\n\n",
            });
        }
        text.push_str(heading);
        text.push_str(&line.text);
        last = Some(line);
    }
    text
}

/// Several lines in a row with several wide gaps each.
pub(super) fn looks_like_table(lines: &[Line]) -> bool {
    lines.windows(3).any(|w| w.iter().all(|l| l.cells >= 2))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Characters set one after the other; `|` stands for a word gap without a blank.
    fn set(text: &str, baseline: f64, size: f64) -> Vec<Glyph> {
        let mut x = 0.0;
        let mut glyphs = Vec::new();
        for c in text.chars() {
            if c == '|' {
                x += 0.25 * size;
                continue;
            }
            glyphs.push(Glyph {
                text: c.into(),
                start: x,
                end: x + 0.55 * size,
                baseline,
                size,
                angle: 0,
            });
            x += 0.55 * size;
        }
        glyphs
    }

    fn only(glyphs: &[Glyph]) -> String {
        let lines = lines(glyphs);
        assert_eq!(lines.len(), 1, "{lines:?}");
        lines[0].text.clone()
    }

    #[test]
    fn a_row_keeps_its_cells_apart() {
        let shift = |mut glyphs: Vec<Glyph>, by: f64| {
            for glyph in &mut glyphs {
                glyph.start += by;
                glyph.end += by;
            }
            glyphs
        };
        let mut row = set("a sum in total", 0.0, 10.0);
        let end = row.last().unwrap().end;
        row.extend(shift(set("1.250,00", 0.0, 10.0), end + 6.0));
        assert_eq!(only(&row), "a sum in total\t1.250,00");
    }

    #[test]
    fn gaps_without_a_character_become_spaces() {
        assert_eq!(
            only(&set("over|sh|for|1|and|11", 0.0, 10.0)),
            "over sh for 1 and 11"
        );
    }

    #[test]
    fn columns_drawn_one_after_the_other_stay_apart() {
        let mut page = set("left", 0.0, 10.0);
        page.extend(set("below", 12.0, 10.0));
        let mut right = set("right", 0.0, 10.0);
        right.iter_mut().for_each(|g| {
            g.start += 200.0;
            g.end += 200.0;
        });
        page.extend(right);
        let found: Vec<_> = lines(&page).into_iter().map(|l| l.text).collect();
        assert_eq!(found, ["left", "below", "right"]);
    }

    #[test]
    fn right_to_left_text_is_put_into_reading_order() {
        // As seen from the left: (12) olleh macOS, with Hebrew letters for the word.
        let seen = ["(", "1", "2", ")", " ", "ם", "ו", "ל", "ש", " ", "O", "S"];
        let read = reading_order(seen.map(String::from).into());
        assert_eq!(read.concat(), "OS שלום (12)");
    }

    #[test]
    fn ligatures_are_split_and_signs_kept() {
        assert_eq!(plain("ﬁ"), "fi");
        assert_eq!(plain("²½"), "²½");
    }

    #[test]
    fn larger_lines_become_headings() {
        let mut page = set("Title", 0.0, 22.0);
        page.extend(set("some running text", 40.0, 11.0));
        page.extend(set("that goes on", 53.0, 11.0));
        page.extend(set("another paragraph", 80.0, 11.0));
        let lines = lines(&page);
        let text = markdown(&lines, body_size(lines.iter()));
        let wanted = "# Title\n\nsome running text\nthat goes on\n\nanother paragraph";
        assert_eq!(text, wanted);
    }
}

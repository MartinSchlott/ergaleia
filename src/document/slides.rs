//! PowerPoint files. The shapes of a slide are read in the order in which the file lists them,
//! which is also the order in which screen readers present them.

use super::office::{
    attr, below, child, damaged, is, is_fallback, number, one_line, reference, table, Links,
    Package,
};
use super::{draw, word, worker, Drawing, PageAnswer, Refusal, MOST_PICTURES};
use roxmltree::{Document, Node};
use std::collections::HashMap;
use std::path::Path;

pub(super) fn read(
    package: &mut Package,
    main: &str,
    file: &str,
    pictures: &str,
    target: &Path,
) -> Result<(String, Vec<PageAnswer>, Option<Drawing>), Refusal> {
    let text = package.required(main, file)?;
    let doc = Document::parse(&text).map_err(|_| damaged(file))?;
    let links = package.links(main);
    let list = child(doc.root_element(), "sldIdLst");
    let slides = list.into_iter().flat_map(|l| l.children());
    let slides: Vec<String> = slides
        .filter_map(|s| links.get(reference(s, "id")?))
        .map(|l| l.target.clone())
        .collect();
    if slides.is_empty() {
        return Err(Refusal {
            message: format!("{file:?} has no slides"),
            ..Refusal::default()
        });
    }
    let wanted = match pictures {
        "auto" => {
            if slides.len() > MOST_PICTURES {
                package.warn(format!(
                    "only the first {MOST_PICTURES} slides were drawn; name others to see them"
                ));
            }
            (1..=slides.len().min(MOST_PICTURES)).collect()
        }
        _ => worker::wanted(pictures, slides.len())?,
    };
    let drawing = drawings(package, &doc, &links, &slides, &wanted, target);
    let mut document = Vec::new();
    let mut pages = Vec::new();
    for (index, part) in slides.iter().enumerate() {
        let number = index + 1;
        let (hidden, text) = slide(package, part).unwrap_or_else(|| {
            package.warn(format!("slide {number} could not be read"));
            (false, String::new())
        });
        pages.push(PageAnswer {
            characters: text.chars().filter(|c| !c.is_whitespace()).count(),
            ..PageAnswer::default()
        });
        let hidden = if hidden { ", hidden" } else { "" };
        document.push(format!("<!-- slide {number}{hidden} -->"));
        if !text.is_empty() {
            document.push(text);
        }
    }
    Ok((document.join("\n\n"), pages, drawing))
}

/// Writes the wanted slides as web pages for the browser. A defect in one must not cost the
/// others.
fn drawings(
    package: &mut Package,
    doc: &Document,
    links: &Links,
    slides: &[String],
    wanted: &[usize],
    target: &Path,
) -> Option<Drawing> {
    if wanted.is_empty() {
        return None;
    }
    let dir = target.join(super::DRAWINGS);
    std::fs::create_dir_all(&dir).ok()?;
    let styles = links.values().find(|l| l.kind == "tableStyles");
    let styles = styles.and_then(|l| package.text(&l.target));
    let styles = styles.as_deref().and_then(|s| Document::parse(s).ok());
    let deck = draw::Deck {
        presentation: doc.root_element(),
        table_styles: styles.as_ref().map(|s| s.root_element()),
        size: draw::slide_size(doc.root_element()),
    };
    let mut drawing = Drawing {
        width: deck.size.0 as u32,
        height: deck.size.1 as u32,
        pages: Vec::new(),
    };
    let mut pictures = HashMap::new();
    for number in wanted {
        let name = super::drawing_name(*number);
        let part = &slides[number - 1];
        let done =
            worker::protected(|| draw::draw(package, &deck, part, &dir, &name, &mut pictures));
        match done.flatten() {
            Some(()) => drawing.pages.push(*number),
            None => package.warn(format!("slide {number} could not be drawn")),
        }
    }
    Some(drawing)
}

/// Counts the numbered paragraphs of a text, each level for itself.
#[derive(Default)]
pub(super) struct Counter([Option<u32>; 9]);

impl Counter {
    pub fn next(&mut self, level: usize, start: u32) -> u32 {
        let level = level.min(8);
        self.0[level + 1..].fill(None);
        let number = self.0[level].map_or(start, |n| n.saturating_add(1));
        self.0[level] = Some(number);
        number
    }

    /// Any other paragraph ends the numbers of its level and of those below.
    pub fn interrupt(&mut self, level: usize) {
        self.0[level.min(8)..].fill(None);
    }
}

/// A number in one of PowerPoint's ways, for example `alphaLcParenR`.
pub(super) fn written(number: u32, kind: &str) -> String {
    let format = if kind.starts_with("alphaLc") {
        "lowerLetter"
    } else if kind.starts_with("alphaUc") {
        "upperLetter"
    } else if kind.starts_with("romanLc") {
        "lowerRoman"
    } else if kind.starts_with("romanUc") {
        "upperRoman"
    } else {
        "decimal"
    };
    let number = word::written(number, format);
    if kind.ends_with("ParenBoth") {
        format!("({number})")
    } else if kind.ends_with("ParenR") {
        format!("{number})")
    } else if kind.ends_with("Plain") {
        number
    } else {
        format!("{number}.")
    }
}

/// Whether the slide is hidden, and its text.
fn slide(package: &mut Package, part: &str) -> Option<(bool, String)> {
    let text = package.text(part)?;
    let doc = Document::parse(&text).ok()?;
    let root = doc.root_element();
    let links = package.links(part);
    let mut blocks = Vec::new();
    shapes(
        package,
        below(root, &["cSld", "spTree"])?,
        &links,
        &mut blocks,
    );
    if links.values().any(|l| l.kind.starts_with("comment")) {
        package.warn("comments on slides were left out");
    }
    if let Some(notes) = links.values().find(|l| l.kind == "notesSlide") {
        let notes = package.text(&notes.target);
        let notes = notes.as_deref().and_then(speaker_notes);
        blocks.extend(notes.map(|notes| format!("Notes: {notes}")));
    }
    let hidden = matches!(attr(root, "show"), Some("0" | "false"));
    blocks.retain(|b| !b.trim().is_empty());
    Some((hidden, blocks.join("\n\n")))
}

fn placeholder<'a>(shape: Node<'a, '_>) -> Option<&'a str> {
    let node = below(shape, &["nvSpPr", "nvPr", "ph"])?;
    // Without a type it is the place for content.
    Some(attr(node, "type").unwrap_or("obj"))
}

fn shapes(package: &mut Package, parent: Node, links: &Links, blocks: &mut Vec<String>) {
    for node in parent.children().filter(|n| n.is_element()) {
        match node.tag_name().name() {
            "sp" => {
                let place = placeholder(node);
                // Repeated on every slide.
                if matches!(place, Some("sldNum" | "dt" | "ftr" | "hdr")) {
                    continue;
                }
                let text = child(node, "txBody").map(|body| paragraphs(body, links, place));
                let text = text.unwrap_or_default();
                match place {
                    Some("title" | "ctrTitle") if !text.is_empty() => {
                        blocks.push(format!("## {}", one_line(&text)));
                    }
                    _ => blocks.push(text),
                }
                // A shape may be filled with a picture.
                if let Some(fill) = below(node, &["spPr", "blipFill"]) {
                    blocks.extend(package.graphics(fill, links));
                }
            }
            "graphicFrame" => match node.descendants().find(|n| is(*n, "tbl")) {
                Some(table) => blocks.push(rows(table, links)),
                None => blocks.extend(package.graphics(node, links)),
            },
            "pic" => {
                let film = node.descendants().any(|n| {
                    let name = n.tag_name().name();
                    matches!(name, "videoFile" | "audioFile" | "wavAudioFile")
                });
                if film {
                    package.warn("films and sounds are not delivered, only their picture");
                }
                blocks.extend(package.graphics(node, links));
            }
            _ if is_fallback(node) => {}
            // Groups and alternatives.
            "grpSp" | "AlternateContent" | "Choice" | "Fallback" => {
                shapes(package, node, links, blocks);
            }
            _ => {}
        }
    }
}

fn paragraphs(body: Node, links: &Links, place: Option<&str>) -> String {
    // In the place for content, points are the rule and everything else the exception.
    let usual = matches!(place, Some("body" | "obj"));
    let mut text = String::new();
    let mut in_list = false;
    let mut counter = Counter::default();
    for node in body.children().filter(|n| is(*n, "p")) {
        let line = runs(node, links);
        let line = line.trim_matches([' ', '\n']);
        if line.is_empty() {
            continue;
        }
        let properties = child(node, "pPr");
        let has = |name| properties.is_some_and(|p| child(p, name).is_some());
        let level = properties.and_then(|p| attr(p, "lvl"));
        let level: usize = level.and_then(|l| l.parse().ok()).unwrap_or(0);
        let numbered = properties.and_then(|p| child(p, "buAutoNum"));
        let point =
            numbered.is_some() || has("buChar") || has("buBlip") || (usual && !has("buNone"));
        if !text.is_empty() {
            text.push_str(if point && in_list { "\n" } else { "\n\n" });
        }
        if numbered.is_none() {
            counter.interrupt(level);
        }
        if point {
            let indent = "  ".repeat(level.min(8));
            let label = match numbered {
                Some(mark) => {
                    let start = number(mark, "startAt").unwrap_or(1.0) as u32;
                    written(
                        counter.next(level, start),
                        attr(mark, "type").unwrap_or_default(),
                    )
                }
                None => "-".into(),
            };
            let line = line.replace('\n', &format!("\n{indent}  "));
            text.push_str(&format!("{indent}{label} {line}"));
        } else {
            text.push_str(line);
        }
        in_list = point;
    }
    text
}

fn runs(paragraph: Node, links: &Links) -> String {
    let mut text = String::new();
    for node in paragraph.children().filter(|n| n.is_element()) {
        match node.tag_name().name() {
            "br" => text.push('\n'),
            "r" | "fld" => {
                let words = child(node, "t").and_then(|t| t.text()).unwrap_or_default();
                let struck = child(node, "rPr").and_then(|p| attr(p, "strike"));
                let struck = struck.is_some_and(|s| s != "noStrike");
                let link = below(node, &["rPr", "hlinkClick"]).and_then(|h| reference(h, "id"));
                let link = link.and_then(|id| links.get(id));
                let link = link.filter(|l| l.external && l.target != words);
                match link {
                    _ if words.trim().is_empty() => text.push_str(words),
                    Some(link) => text.push_str(&format!("[{words}]({})", link.target)),
                    None if struck => text.push_str(&format!("~~{words}~~")),
                    None => text.push_str(words),
                }
            }
            // A formula in its newer form; the texts are better than nothing.
            _ if is_fallback(node) => {}
            "AlternateContent" | "Choice" | "Fallback" | "m" => {
                let words = node.descendants().filter(|n| is(*n, "t"));
                text.extend(words.filter_map(|n| n.text()));
            }
            _ => {}
        }
    }
    text
}

fn rows(node: Node, links: &Links) -> String {
    let rows = node.children().filter(|n| is(*n, "tr")).map(|row| {
        let cells = row.children().filter(|n| is(*n, "tc")).map(|cell| {
            let body = child(cell, "txBody");
            body.map(|b| paragraphs(b, links, None)).unwrap_or_default()
        });
        cells.collect::<Vec<_>>()
    });
    table(&rows.collect::<Vec<_>>())
}

fn speaker_notes(xml: &str) -> Option<String> {
    let doc = Document::parse(xml).ok()?;
    let shapes = doc.descendants().filter(|n| is(*n, "sp"));
    let mut bodies = shapes.filter(|s| placeholder(*s) == Some("body"));
    let body = child(bodies.next()?, "txBody")?;
    let text = paragraphs(body, &Links::new(), None);
    (!text.is_empty()).then_some(text)
}

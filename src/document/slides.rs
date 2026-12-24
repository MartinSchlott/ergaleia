//! PowerPoint files. The shapes of a slide are read in the order in which the file lists them,
//! which is also the order in which screen readers present them.

use super::office::{
    attr, below, child, damaged, is, is_fallback, one_line, reference, table, Links, Package,
};
use super::{PageAnswer, Refusal};
use roxmltree::{Document, Node};

pub(super) fn read(
    package: &mut Package,
    main: &str,
    file: &str,
) -> Result<(String, Vec<PageAnswer>), Refusal> {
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
    Ok((document.join("\n\n"), pages))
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
    let mut count = 0;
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
        let numbered = has("buAutoNum");
        let point = numbered || has("buChar") || has("buBlip") || (usual && !has("buNone"));
        if !text.is_empty() {
            text.push_str(if point && in_list { "\n" } else { "\n\n" });
        }
        count = if numbered { count + 1 } else { 0 };
        if point {
            let indent = "  ".repeat(level.min(8));
            let label = match numbered {
                true => format!("{count}."),
                false => "-".into(),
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

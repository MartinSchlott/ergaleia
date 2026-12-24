//! Word files. They have no pages: where a page ends is decided by the program that shows them.

use super::office::{
    attr, below, child, is, is_fallback, one_line, reference, switched_on, table, Links, Package,
};
use super::Refusal;
use roxmltree::{Document, Node};
use std::collections::HashMap;

pub(super) fn read(package: &mut Package, main: &str, file: &str) -> Result<String, Refusal> {
    let text = package.required(main, file)?;
    let doc = Document::parse(&text).map_err(|_| super::office::damaged(file))?;
    let body = child(doc.root_element(), "body").ok_or_else(|| super::office::damaged(file))?;
    let links = package.links(main);
    let part = |package: &mut Package, kind: &str| {
        let part = links.values().find(|l| l.kind == kind)?.target.clone();
        Some((package.text(&part)?, part))
    };
    let styles = part(package, "styles").map(|(text, _)| Styles::read(&text));
    let lists = part(package, "numbering").map(|(text, _)| Lists::read(&text));
    let mut reader = Reader {
        package,
        links: links.clone(),
        styles: styles.unwrap_or_default(),
        lists: lists.unwrap_or_default(),
    };

    if body.descendants().any(|n| {
        let name = n.tag_name().name();
        matches!(name, "ins" | "del" | "moveFrom" | "moveTo")
    }) {
        reader
            .package
            .warn("the document contains tracked changes; the text shows them as accepted");
    }
    let mut blocks = Vec::new();
    let edges = |kind: &str, reader: &mut Reader| {
        let mut parts: Vec<_> = links.values().filter(|l| l.kind == kind).collect();
        parts.sort_by(|a, b| a.target.cmp(&b.target));
        let mut seen: Vec<String> = Vec::new();
        for link in parts {
            let text = reader.other_part(&link.target, |root| Some(root));
            if !text.is_empty() && !seen.contains(&text) {
                seen.push(text);
            }
        }
        let marked = seen.iter().map(|t| format!("<!-- {kind} -->\n\n{t}"));
        marked.collect::<Vec<_>>()
    };
    blocks.extend(edges("header", &mut reader));
    let content = reader.blocks(body);
    if blocks.is_empty() {
        blocks.push(content);
    } else {
        blocks.push(format!("<!-- body -->\n\n{content}"));
    }
    blocks.extend(edges("footer", &mut reader));
    for (kind, name, mark) in [
        ("footnotes", "footnote", ""),
        ("endnotes", "endnote", "e"),
        ("comments", "comment", "c"),
    ] {
        blocks.extend(reader.notes(kind, name, mark));
    }
    blocks.retain(|b| !b.trim().is_empty());
    Ok(blocks.join("\n\n"))
}

#[derive(Default)]
struct Style {
    based_on: Option<String>,
    /// 1 for the highest heading.
    heading: Option<usize>,
    list: Option<String>,
    level: Option<usize>,
}

#[derive(Default)]
struct Styles {
    styles: HashMap<String, Style>,
    /// For paragraphs that name none.
    usual: Option<String>,
}

impl Styles {
    fn read(xml: &str) -> Self {
        let mut all = Styles::default();
        let Ok(doc) = Document::parse(xml) else {
            return all;
        };
        for node in doc.root_element().children().filter(|n| is(*n, "style")) {
            let Some(id) = attr(node, "styleId") else {
                continue;
            };
            if attr(node, "type") != Some("paragraph") {
                continue;
            }
            if matches!(attr(node, "default"), Some("1" | "true")) {
                all.usual = Some(id.into());
            }
            // Built-in styles have English names in every language, unlike their ids.
            let name = child(node, "name").and_then(|n| attr(n, "val"));
            let name = name.unwrap_or_default().to_ascii_lowercase();
            let by_name = match name.strip_prefix("heading ") {
                Some(level) => level.parse().ok(),
                None => (name == "title").then_some(1),
            };
            let properties = child(node, "pPr");
            let (list, level) = properties.map(numbering).unwrap_or_default();
            let style = Style {
                based_on: value(node, "basedOn"),
                heading: by_name.or_else(|| properties.and_then(outline)),
                list,
                level,
            };
            all.styles.insert(id.into(), style);
        }
        all
    }

    /// Looks the style and those it is based on up for something.
    fn find<T>(&self, id: Option<&str>, what: impl Fn(&Style) -> Option<T>) -> Option<T> {
        let mut id = id.or(self.usual.as_deref());
        // A style may be based on itself in a broken file.
        for _ in 0..20 {
            let style = self.styles.get(id?)?;
            if let Some(found) = what(style) {
                return Some(found);
            }
            id = style.based_on.as_deref();
        }
        None
    }
}

fn value(node: Node, name: &str) -> Option<String> {
    child(node, name)
        .and_then(|n| attr(n, "val"))
        .map(Into::into)
}

/// 9 stands for running text.
fn outline(properties: Node) -> Option<usize> {
    let level: usize = value(properties, "outlineLvl")?.parse().ok()?;
    (level < 9).then_some(level + 1)
}

/// The list of a paragraph and the level in it.
fn numbering(properties: Node) -> (Option<String>, Option<usize>) {
    let Some(node) = child(properties, "numPr") else {
        return (None, None);
    };
    let level = value(node, "ilvl").and_then(|l| l.parse().ok());
    (value(node, "numId"), level)
}

#[derive(Clone, Default)]
struct Level {
    format: String,
    /// For example `%1.%2`.
    text: String,
    start: u32,
}

/// Numbers are not written in the file. They are counted here as Word counts them, because
/// other places refer to them: "see 3.2".
#[derive(Default)]
struct Lists {
    levels: HashMap<String, Vec<Level>>,
    /// List to its definition; several lists may continue one.
    lists: HashMap<String, (String, HashMap<usize, u32>)>,
    counts: HashMap<String, Vec<Option<u32>>>,
    begun: Vec<String>,
}

impl Lists {
    fn read(xml: &str) -> Self {
        let mut all = Lists::default();
        let Ok(doc) = Document::parse(xml) else {
            return all;
        };
        for node in doc.root_element().children() {
            if is(node, "abstractNum") {
                let mut levels = vec![Level::default(); 9];
                for level in node.children().filter(|n| is(*n, "lvl")) {
                    let index = attr(level, "ilvl").and_then(|l| l.parse::<usize>().ok());
                    if let Some(entry) = index.and_then(|i| levels.get_mut(i)) {
                        *entry = Level {
                            format: value(level, "numFmt").unwrap_or_else(|| "decimal".into()),
                            text: value(level, "lvlText").unwrap_or_default(),
                            start: value(level, "start")
                                .and_then(|s| s.parse().ok())
                                .unwrap_or(1),
                        };
                    }
                }
                if let Some(id) = attr(node, "abstractNumId") {
                    all.levels.insert(id.into(), levels);
                }
            } else if is(node, "num") {
                let starts = node.children().filter(|n| is(*n, "lvlOverride"));
                let starts = starts.filter_map(|n| {
                    let start = value(n, "startOverride")?.parse().ok()?;
                    Some((attr(n, "ilvl")?.parse().ok()?, start))
                });
                let starts = starts.collect();
                if let (Some(id), Some(of)) = (attr(node, "numId"), value(node, "abstractNumId")) {
                    all.lists.insert(id.into(), (of, starts));
                }
            }
        }
        all
    }

    /// What stands before the next paragraph of this list. Empty if it only looks like one.
    fn next(&mut self, list: &str, level: usize) -> String {
        let Some((definition, starts)) = self.lists.get(list) else {
            return String::new();
        };
        let Some(levels) = self.levels.get(definition) else {
            return "-".into();
        };
        let level = level.min(8);
        let counts = self.counts.entry(definition.clone()).or_default();
        counts.resize(9, None);
        if !starts.is_empty() && !self.begun.iter().any(|l| l == list) {
            self.begun.push(list.into());
            for (level, start) in starts {
                if let Some(count) = counts.get_mut(*level) {
                    *count = Some(start.saturating_sub(1));
                }
            }
        }
        let next = counts[level].map_or(levels[level].start, |n| n.saturating_add(1));
        counts[level] = Some(next);
        counts[level + 1..].fill(None);
        let own = &levels[level];
        match own.format.as_str() {
            "bullet" => return "-".into(),
            "none" => return String::new(),
            _ => {}
        }
        let mut text = own.text.clone();
        for (index, of) in levels.iter().enumerate().take(level + 1) {
            let mark = format!("%{}", index + 1);
            if text.contains(&mark) {
                let number = counts[index].unwrap_or(of.start);
                text = text.replace(&mark, &written(number, &of.format));
            }
        }
        text.trim().to_owned()
    }
}

pub(super) fn written(number: u32, format: &str) -> String {
    let letters = |first: u8| {
        // After z come aa, bb and so on.
        let index = number.max(1) - 1;
        let letter = char::from(first + (index % 26) as u8);
        letter.to_string().repeat((index / 26 + 1).min(9) as usize)
    };
    match format {
        "lowerLetter" => letters(b'a'),
        "upperLetter" => letters(b'A'),
        "upperRoman" => roman(number),
        "lowerRoman" => roman(number).to_ascii_lowercase(),
        "decimalZero" => format!("{number:02}"),
        _ => number.to_string(),
    }
}

fn roman(mut number: u32) -> String {
    if number == 0 || number > 3999 {
        return number.to_string();
    }
    let mut text = String::new();
    for (value, letters) in [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ] {
        while number >= value {
            text.push_str(letters);
            number -= value;
        }
    }
    text
}

struct Reader<'p> {
    package: &'p mut Package,
    /// Of the part that is being read.
    links: Links,
    styles: Styles,
    lists: Lists,
}

impl Reader<'_> {
    /// Reads a part with references of its own. `find` selects the element to read.
    fn other_part(
        &mut self,
        part: &str,
        find: impl for<'a, 'i> Fn(Node<'a, 'i>) -> Option<Node<'a, 'i>>,
    ) -> String {
        let Some(text) = self.package.text(part) else {
            return String::new();
        };
        let Ok(doc) = Document::parse(&text) else {
            self.package.warn(format!("{part} could not be read"));
            return String::new();
        };
        let links = self.package.links(part);
        let outer = std::mem::replace(&mut self.links, links);
        let text = find(doc.root_element()).map(|node| self.blocks(node));
        self.links = outer;
        text.unwrap_or_default()
    }

    /// Footnotes, endnotes or comments, as Markdown writes them: `[^1]: text`.
    fn notes(&mut self, kind: &str, name: &str, mark: &str) -> Option<String> {
        let part = self.links.values().find(|l| l.kind == kind)?.target.clone();
        let text = self.package.text(&part)?;
        let doc = Document::parse(&text).ok()?;
        let links = self.package.links(&part);
        let outer = std::mem::replace(&mut self.links, links);
        let mut notes = Vec::new();
        for note in doc.root_element().children().filter(|n| is(*n, name)) {
            // Separator lines are kept as notes too.
            if attr(note, "type").is_some_and(|t| t != "normal") {
                continue;
            }
            let id = attr(note, "id").unwrap_or_default();
            let author = attr(note, "author").map(one_line).unwrap_or_default();
            let author = match author.is_empty() {
                true => String::new(),
                false => format!("({author}) "),
            };
            let text = self.blocks(note).replace("\n\n", "\n    ");
            notes.push(format!("[^{mark}{id}]: {author}{}", text.trim()));
        }
        self.links = outer;
        (!notes.is_empty()).then(|| notes.join("\n"))
    }

    fn blocks(&mut self, parent: Node) -> String {
        let mut text = String::new();
        let mut in_list = false;
        self.each_block(parent, &mut |block, list| {
            if block.trim().is_empty() {
                return;
            }
            if !text.is_empty() {
                text.push_str(if in_list && list { "\n" } else { "\n\n" });
            }
            text.push_str(&block);
            in_list = list;
        });
        text
    }

    fn each_block(&mut self, parent: Node, put: &mut dyn FnMut(String, bool)) {
        for node in parent.children().filter(|n| n.is_element()) {
            match node.tag_name().name() {
                "p" => self.paragraph(node, put),
                "tbl" => self.table(node, put),
                "del" | "moveFrom" | "sectPr" | "pPr" | "sdtPr" | "sdtEndPr" => {}
                _ if is_fallback(node) => {}
                // Containers: content controls, insertions, custom XML.
                _ => self.each_block(node, put),
            }
        }
    }

    fn paragraph(&mut self, node: Node, put: &mut dyn FnMut(String, bool)) {
        let mut line = Inline::default();
        self.inline(node, &mut line);
        let properties = child(node, "pPr");
        let style = properties.and_then(|p| value(p, "pStyle"));
        let style = style.as_deref();
        let heading = properties
            .and_then(outline)
            .or_else(|| self.styles.find(style, |s| s.heading));
        let (list, level) = properties.map(numbering).unwrap_or_default();
        let list = list.or_else(|| self.styles.find(style, |s| s.list.clone()));
        let level = level.or_else(|| self.styles.find(style, |s| s.level));
        let level = level.unwrap_or(0).min(8);

        let text = line.text.trim_matches([' ', '\n', '\t']).to_owned();
        // Word gives an empty paragraph of a list its number too.
        let label = match list.as_deref() {
            None | Some("0") => String::new(),
            Some(list) => self.lists.next(list, level),
        };
        if !text.is_empty() {
            match (heading, label.is_empty()) {
                (Some(heading), _) => {
                    let label = if label == "-" { "" } else { &label };
                    let text = one_line(&format!("{label} {text}"));
                    put(format!("{} {text}", "#".repeat(heading.min(6))), false);
                }
                (None, true) => put(text, false),
                (None, false) => {
                    let indent = "  ".repeat(level);
                    let text = text.replace('\n', &format!("\n{indent}  "));
                    put(format!("{indent}{label} {text}"), true);
                }
            }
        }
        for block in line.blocks {
            put(block, false);
        }
    }

    fn inline(&mut self, parent: Node, line: &mut Inline) {
        for node in parent.children().filter(|n| n.is_element()) {
            match node.tag_name().name() {
                "t" => line.text.push_str(node.text().unwrap_or_default()),
                "tab" | "ptab" => line.text.push('\t'),
                "br" | "cr" => line.text.push('\n'),
                "noBreakHyphen" => line.text.push('-'),
                "sym" => line.text.push(symbol(node)),
                "r" => {
                    let properties = child(node, "rPr");
                    let on = |name| switched_on(properties.and_then(|p| child(p, name)));
                    if on("vanish") {
                        self.package.warn("hidden text was left out");
                        continue;
                    }
                    let before = line.text.len();
                    self.inline(node, line);
                    let struck = on("strike") || on("dstrike");
                    if struck && !line.text[before..].trim().is_empty() {
                        line.text.insert_str(before, "~~");
                        line.text.push_str("~~");
                    }
                }
                "hyperlink" => {
                    let before = line.text.len();
                    self.inline(node, line);
                    let link = reference(node, "id").and_then(|id| self.links.get(id));
                    let words = one_line(&line.text[before..]);
                    if let Some(link) = link.filter(|l| l.external && l.target != words) {
                        if !words.is_empty() {
                            line.text.truncate(before);
                            line.text.push_str(&format!("[{words}]({})", link.target));
                        }
                    }
                }
                "footnoteReference" => line.note("", node),
                "endnoteReference" => line.note("e", node),
                "commentReference" => line.note("c", node),
                "drawing" | "pict" | "object" => {
                    line.blocks.extend(self.package.graphics(node, &self.links));
                    let shapes = node.descendants().filter(|n| is(*n, "txbxContent"));
                    // A shape inside a shape is read with the outer one.
                    let outer = shapes.filter(|n| {
                        let above = n.ancestors().skip(1).take_while(|a| *a != node);
                        above
                            .into_iter()
                            .all(|a| !is(a, "txbxContent") && !is_fallback(a))
                    });
                    for shape in outer.collect::<Vec<_>>() {
                        let text = self.blocks(shape);
                        line.blocks.push(text);
                    }
                }
                "oMath" => {
                    let formula = formula(node);
                    line.text.push_str(&formula);
                    self.package
                        .warn("formulas are given in a simple form in one line");
                }
                "del" | "moveFrom" | "pPr" | "rPr" | "instrText" | "delText" => {}
                _ if is_fallback(node) => {}
                _ => self.inline(node, line),
            }
        }
    }

    fn table(&mut self, node: Node, put: &mut dyn FnMut(String, bool)) {
        let mut rows = Vec::new();
        for row in elements(node, "tr") {
            let number = |name| {
                let count = below(row, &["trPr", name]).and_then(|n| attr(n, "val"));
                count.and_then(|n| n.parse::<usize>().ok()).unwrap_or(0)
            };
            let mut cells = vec![String::new(); number("gridBefore").min(100)];
            for cell in elements(row, "tc") {
                let properties = child(cell, "tcPr");
                let merged = properties.and_then(|p| child(p, "vMerge"));
                // Only the first cell of a vertical group carries text.
                let goes_on = merged.is_some_and(|m| attr(m, "val") != Some("restart"));
                cells.push(match goes_on {
                    true => String::new(),
                    false => self.blocks(cell),
                });
                let span = properties.and_then(|p| value(p, "gridSpan"));
                let span = span.and_then(|s| s.parse::<usize>().ok()).unwrap_or(1);
                cells.extend((1..span.min(100)).map(|_| String::new()));
            }
            rows.push(cells);
        }
        match &mut rows[..] {
            // A frame around text, not a table.
            [row] if row.len() == 1 => put(std::mem::take(&mut row[0]), false),
            _ => put(table(&rows), false),
        }
    }
}

/// Rows and cells may be wrapped in content controls and insertions.
fn elements<'a, 'i>(node: Node<'a, 'i>, name: &str) -> Vec<Node<'a, 'i>> {
    let mut found = Vec::new();
    for n in node.children().filter(|n| n.is_element()) {
        match n.tag_name().name() {
            this if this == name => {
                let gone = below(n, &["trPr", "del"]).or(below(n, &["tcPr", "cellDel"]));
                if gone.is_none() {
                    found.push(n);
                }
            }
            "sdt" | "sdtContent" | "ins" | "customXml" => found.extend(elements(n, name)),
            _ => {}
        }
    }
    found
}

#[derive(Default)]
struct Inline {
    text: String,
    /// Pictures and shapes, which follow their paragraph.
    blocks: Vec<String>,
}

impl Inline {
    fn note(&mut self, mark: &str, node: Node) {
        let id = attr(node, "id").unwrap_or_default();
        self.text.push_str(&format!("[^{mark}{id}]"));
    }
}

/// Characters of the Wingdings font that carry meaning.
fn symbol(node: Node) -> char {
    let code = attr(node, "char").and_then(|c| u32::from_str_radix(c, 16).ok());
    let code = code.unwrap_or(0) & 0xff;
    let wingdings = attr(node, "font").is_some_and(|f| f.starts_with("Wingdings"));
    match code {
        0xfc if wingdings => '✓',
        0xfb if wingdings => '✗',
        0xfe if wingdings => '☑',
        0xfd if wingdings => '☒',
        0xa8 | 0x6f if wingdings => '☐',
        0xe0 | 0xf0 if wingdings => '→',
        _ if wingdings => '•',
        _ => '\u{fffd}',
    }
}

/// Keeps what the plain characters of a formula would lose: 1 over 2 is not 12.
fn formula(node: Node) -> String {
    let part = |name| child(node, name).map(formula).unwrap_or_default();
    let group = |text: String| match text.chars().count() {
        0 | 1 => text,
        _ => format!("({text})"),
    };
    match node.tag_name().name() {
        "t" => node.text().unwrap_or_default().into(),
        "f" => format!("{}/{}", group(part("num")), group(part("den"))),
        "sSup" => format!("{}^{}", part("e"), group(part("sup"))),
        "sSub" => format!("{}_{}", part("e"), group(part("sub"))),
        "sSubSup" => {
            let (sub, sup) = (group(part("sub")), group(part("sup")));
            format!("{}_{sub}^{sup}", part("e"))
        }
        "rad" => match part("deg") {
            degree if degree.is_empty() => format!("√({})", part("e")),
            degree => format!("root {degree} of ({})", part("e")),
        },
        "nary" => {
            let sign = below(node, &["naryPr", "chr"]).and_then(|n| attr(n, "val"));
            let (sub, sup) = (group(part("sub")), group(part("sup")));
            format!("{}_{sub}^{sup} {}", sign.unwrap_or("∫"), part("e"))
        }
        "d" => {
            let sign = |name, usual: &'static str| {
                let sign = below(node, &["dPr", name]).and_then(|n| attr(n, "val"));
                sign.unwrap_or(usual).to_owned()
            };
            let inner = node.children().filter(|n| is(*n, "e")).map(formula);
            let inner = inner.collect::<Vec<_>>().join(", ");
            format!("{}{inner}{}", sign("begChr", "("), sign("endChr", ")"))
        }
        "m" => {
            let rows = node.children().filter(|n| is(*n, "mr")).map(|row| {
                let cells = row.children().filter(|n| is(*n, "e")).map(formula);
                cells.collect::<Vec<_>>().join(", ")
            });
            format!("[{}]", rows.collect::<Vec<_>>().join("; "))
        }
        _ => node
            .children()
            .filter(|n| n.is_element())
            .map(formula)
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_written_as_word_does() {
        assert_eq!(written(28, "lowerLetter"), "bb");
        assert_eq!(written(1994, "upperRoman"), "MCMXCIV");
        assert_eq!(written(7, "decimalZero"), "07");
    }

    #[test]
    fn formulas_keep_their_meaning() {
        let xml = "<oMath><f><num><r><t>1</t></r></num><den><r><t>2x</t></r></den></f>\
                   <sSup><e><r><t>y</t></r></e><sup><r><t>2</t></r></sup></sSup></oMath>";
        let doc = Document::parse(xml).unwrap();
        assert_eq!(formula(doc.root_element()), "1/(2x)y^2");
    }
}

//! What Word, PowerPoint and Excel files have in common: a ZIP archive of XML parts that refer to
//! each other, with pictures, tables, charts and diagrams.
//!
//! Elements are found by their local names. The namespaces differ between the two variants of the
//! standard ("transitional" and "strict") and add nothing here.

use super::Refusal;
use roxmltree::{Document, Node};
use std::collections::{BTreeMap, HashMap};
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use zip::ZipArchive;

/// More pictures than this are not worth anybody's time.
const MOST_MEDIA: usize = 1000;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Kind {
    Word,
    Slides,
    Sheets,
}

#[derive(Debug, Clone)]
pub(super) struct Link {
    /// A part of the archive or, if `external`, an address.
    pub target: String,
    pub external: bool,
    /// The last word of the relationship's type, for example `notesSlide`.
    pub kind: String,
}

pub(super) type Links = HashMap<String, Link>;

pub(super) struct Package {
    archive: ZipArchive<Cursor<Vec<u8>>>,
    /// Where embedded pictures go. `None` if they are not wanted.
    media_dir: Option<PathBuf>,
    /// Which part became which file.
    media: HashMap<String, String>,
    pub media_files: Vec<String>,
    pub warnings: Vec<String>,
}

impl Package {
    pub fn open(data: Vec<u8>, media_dir: Option<PathBuf>) -> Option<Self> {
        Some(Self {
            archive: ZipArchive::new(Cursor::new(data)).ok()?,
            media_dir,
            media: HashMap::new(),
            media_files: Vec::new(),
            warnings: Vec::new(),
        })
    }

    pub fn warn(&mut self, text: impl Into<String>) {
        let text = text.into();
        if !self.warnings.contains(&text) {
            self.warnings.push(text);
        }
    }

    /// The main part and what kind of document it makes this.
    pub fn main_part(&mut self) -> Option<(String, Kind)> {
        let links = self.links("");
        let part = links.into_values().find(|l| l.kind == "officeDocument")?;
        let types = self.text("[Content_Types].xml")?;
        let types = Document::parse(&types).ok()?;
        let name = format!("/{}", part.target);
        let kind = types.root_element().children().find_map(|t| {
            let same = attr(t, "PartName")?.eq_ignore_ascii_case(&name);
            same.then(|| attr(t, "ContentType")).flatten()
        });
        // A part without an entry of its own is described by its place.
        let kind = kind.unwrap_or(&part.target).to_ascii_lowercase();
        let kind = if kind.contains("word") {
            Kind::Word
        } else if kind.contains("presentation")
            || kind.contains("powerpoint")
            || kind.contains("ppt/")
        {
            Kind::Slides
        } else if kind.contains("binary") {
            return None;
        } else if kind.contains("sheet") || kind.contains("excel") || kind.contains("xl/") {
            Kind::Sheets
        } else {
            return None;
        };
        Some((part.target, kind))
    }

    fn bytes(&mut self, part: &str) -> Option<Vec<u8>> {
        let mut data = Vec::new();
        let mut file = self.archive.by_name(part).ok()?;
        // Its length is not trusted; the limit on memory ends an endless one.
        file.read_to_end(&mut data).ok()?;
        Some(data)
    }

    /// Writes a part to a file.
    pub fn export(&mut self, part: &str, to: &Path) -> Option<()> {
        let data = self.bytes(part).filter(|d| !d.is_empty())?;
        std::fs::write(to, data).ok()
    }

    pub fn text(&mut self, part: &str) -> Option<String> {
        let data = self.bytes(part)?;
        let wide = |from: fn([u8; 2]) -> u16| {
            let units: Vec<u16> = data[2..].as_chunks().0.iter().map(|c| from(*c)).collect();
            String::from_utf16_lossy(&units)
        };
        Some(match &data[..] {
            [0xff, 0xfe, ..] => wide(u16::from_le_bytes),
            [0xfe, 0xff, ..] => wide(u16::from_be_bytes),
            [0xef, 0xbb, 0xbf, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
            _ => String::from_utf8_lossy(&data).into_owned(),
        })
    }

    /// The main content must be readable; everything else is reported and left out.
    pub fn required(&mut self, part: &str, file: &str) -> Result<String, Refusal> {
        self.text(part).ok_or_else(|| damaged(file))
    }

    /// Whether a part with this beginning of its name exists.
    pub fn has(&self, beginning: &str) -> bool {
        let mut names = self.archive.file_names().flatten();
        names.any(|n| n.starts_with(beginning))
    }

    /// What `part` refers to, by id. The empty name stands for the whole package.
    pub fn links(&mut self, part: &str) -> Links {
        let (dir, name) = part.rsplit_once('/').unwrap_or(("", part));
        let list = match dir {
            "" => format!("_rels/{name}.rels"),
            _ => format!("{dir}/_rels/{name}.rels"),
        };
        let Some(text) = self.text(&list) else {
            return Links::new();
        };
        let Ok(list) = Document::parse(&text) else {
            return Links::new();
        };
        let link = |node: Node| {
            let target = attr(node, "Target")?;
            let external = attr(node, "TargetMode") == Some("External");
            Some((
                attr(node, "Id")?.to_owned(),
                Link {
                    target: match external {
                        true => target.to_owned(),
                        false => resolved(dir, target),
                    },
                    external,
                    kind: attr(node, "Type")?.rsplit('/').next()?.to_owned(),
                },
            ))
        };
        list.root_element().children().filter_map(link).collect()
    }

    /// Delivers the picture that `id` stands for and returns how to show it in Markdown.
    pub fn picture(&mut self, links: &Links, id: &str, description: &str) -> String {
        let description = one_line(description).replace(['[', ']'], "");
        let mention = match description.is_empty() {
            true => "[picture]".to_string(),
            false => format!("[picture: {description}]"),
        };
        let Some(link) = links.get(id) else {
            self.warn("a picture is mentioned but not part of the file");
            return mention;
        };
        if link.external {
            self.warn("a picture is only linked, not part of the file");
            return mention;
        }
        let Some(dir) = self.media_dir.clone() else {
            return mention;
        };
        if let Some(name) = self.media.get(&link.target) {
            return format!("![{description}]({name})");
        }
        if self.media.len() >= MOST_MEDIA {
            self.warn(format!(
                "only the first {MOST_MEDIA} pictures were delivered"
            ));
            return mention;
        }
        let ending: String = link
            .target
            .rsplit_once('.')
            .map(|(_, e)| e.to_ascii_lowercase())
            .filter(|e| (1..=4).contains(&e.len()) && e.bytes().all(|b| b.is_ascii_alphanumeric()))
            .unwrap_or_else(|| "bin".into());
        if matches!(&ending[..], "emf" | "wmf") {
            self.warn("some pictures have a Windows format (EMF, WMF) that few programs can show");
        }
        let name = format!("media/{:03}.{ending}", self.media.len() + 1);
        let data = self.bytes(&link.target).filter(|d| !d.is_empty());
        let file = dir.join(&name);
        let written = data.is_some_and(|data| {
            let parent = file.parent().expect("has a directory");
            std::fs::create_dir_all(parent).is_ok() && std::fs::write(&file, data).is_ok()
        });
        if !written {
            self.warn("an embedded picture could not be read");
            return mention;
        }
        self.media.insert(link.target.clone(), name.clone());
        self.media_files.push(name.clone());
        format!("![{description}]({name})")
    }

    /// Pictures, charts and diagrams below `node`, each as a block of its own.
    pub fn graphics(&mut self, node: Node, links: &Links) -> Vec<String> {
        let described = |name| {
            node.descendants()
                .find(|n| is(*n, name))
                .and_then(|n| attr(n, "descr"))
        };
        let description = described("docPr")
            .or(described("cNvPr"))
            .unwrap_or_default();
        let mut found = Vec::new();
        for n in node.descendants().filter(|n| visible(*n, node)) {
            match n.tag_name().name() {
                "blip" => {
                    if let Some(id) = reference(n, "embed").or(reference(n, "link")) {
                        found.push(self.picture(links, id, description));
                    }
                }
                "imagedata" => {
                    if let Some(id) = reference(n, "id") {
                        let title = attr(n, "title").unwrap_or(description);
                        found.push(self.picture(links, id, title));
                    }
                }
                "chart" | "relIds" => {
                    let id = reference(n, "id").or(reference(n, "dm"));
                    let part = id.and_then(|id| links.get(id)).map(|l| l.target.clone());
                    let text = part.and_then(|part| self.text(&part));
                    let read = match n.tag_name().name() {
                        "chart" => chart,
                        _ => diagram,
                    };
                    match text.as_deref().and_then(read) {
                        Some(block) => {
                            self.warn("charts and diagrams are given as data, not as pictures");
                            found.push(block);
                        }
                        None => self.warn("a chart or diagram could not be read"),
                    }
                }
                _ => {}
            }
        }
        found
    }
}

pub(super) fn damaged(file: &str) -> Refusal {
    Refusal {
        message: format!("{file:?} is damaged or incomplete"),
        ..Refusal::default()
    }
}

/// `../media/a.png` as seen from a directory of the archive.
fn resolved(dir: &str, target: &str) -> String {
    let from = if target.starts_with('/') { "" } else { dir };
    let mut parts: Vec<&str> = Vec::new();
    for part in from.split('/').chain(target.split('/')) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    parts.join("/")
}

pub(super) fn is(node: Node, name: &str) -> bool {
    node.is_element() && node.tag_name().name() == name
}

pub(super) fn child<'a, 'i>(node: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    node.children().find(|n| is(*n, name))
}

/// Follows a path of children.
pub(super) fn below<'a, 'i>(node: Node<'a, 'i>, path: &[&str]) -> Option<Node<'a, 'i>> {
    path.iter().try_fold(node, |node, name| child(node, name))
}

/// Numbers may be written as a percentage, which stands for hundred thousandths.
pub(super) fn number(node: Node, name: &str) -> Option<f64> {
    let text = attr(node, name)?.trim();
    let number: f64 = match text.strip_suffix('%') {
        Some(percent) => percent.parse::<f64>().ok()? * 1000.0,
        None => text.parse().ok()?,
    };
    number.is_finite().then_some(number)
}

pub(super) fn attr<'a>(node: Node<'a, '_>, name: &str) -> Option<&'a str> {
    let mut found = node.attributes().filter(|a| a.name() == name);
    // `id` may be there twice, once of its own and once as a reference.
    found
        .clone()
        .find(|a| !is_reference(a.namespace()))
        .or_else(|| found.next())
        .map(|a| a.value())
}

/// The id of a relationship, such as `r:id` or `r:embed`.
pub(super) fn reference<'a>(node: Node<'a, '_>, name: &str) -> Option<&'a str> {
    node.attributes()
        .find(|a| a.name() == name && is_reference(a.namespace()))
        .map(|a| a.value())
}

fn is_reference(namespace: Option<&str>) -> bool {
    namespace.is_some_and(|n| n.ends_with("/relationships"))
}

/// `<w:b/>` and `<w:b w:val="1"/>` mean yes, `<w:b w:val="0"/>` means no.
pub(super) fn switched_on(node: Option<Node>) -> bool {
    node.is_some_and(|n| !matches!(attr(n, "val"), Some("0" | "false" | "off" | "none")))
}

/// Newer drawings come twice, the second time for older programs.
pub(super) fn is_fallback(node: Node) -> bool {
    is(node, "Fallback")
        && node.parent().is_some_and(|p| {
            let choice = p.children().find(|n| is(*n, "Choice"));
            choice.is_some_and(|c| c.descendants().any(|n| n.is_element() && n != c))
        })
}

fn visible(node: Node, root: Node) -> bool {
    node.is_element()
        && node
            .ancestors()
            .take_while(|n| *n != root)
            // Text in shapes is read by itself, with the pictures it contains.
            .all(|n| !is_fallback(n) && !is(n, "txbxContent"))
}

pub(super) fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A Markdown table. The first row serves as its head, because Markdown demands one.
pub(super) fn table(rows: &[Vec<String>]) -> String {
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    if width == 0 {
        return String::new();
    }
    let mut text = String::new();
    for (index, row) in rows.iter().enumerate() {
        text.push('|');
        for column in 0..width {
            let cell = row.get(column).map_or("", String::as_str);
            let cell = cell.trim().replace('|', "\\|").replace("\n\n", "<br>");
            text.push(' ');
            text.push_str(&cell.replace('\n', "<br>").replace('\t', " "));
            text.push_str(" |");
        }
        text.push('\n');
        if index == 0 {
            text.push('|');
            text.push_str(&" --- |".repeat(width));
            text.push('\n');
        }
    }
    text.pop();
    text
}

fn chart(xml: &str) -> Option<String> {
    let (title, rows) = chart_data(xml)?;
    let title = match title.is_empty() {
        true => "[chart]".into(),
        false => format!("[chart: {title}]"),
    };
    Some(format!("{title}\n\n{}", table(&rows)))
}

/// Title and data of a chart: one row per category, one column per series.
pub(super) fn chart_data(xml: &str) -> Option<(String, Vec<Vec<String>>)> {
    let doc = Document::parse(xml).ok()?;
    let chart = doc.descendants().find(|n| is(*n, "chart"))?;
    let words = |node: Node| {
        let texts = node.descendants().filter(|n| is(*n, "t") || is(*n, "v"));
        one_line(&texts.filter_map(|n| n.text()).collect::<Vec<_>>().join(" "))
    };
    let title = child(chart, "title").map(words).unwrap_or_default();
    let points = |node: Option<Node>| -> BTreeMap<usize, String> {
        let Some(node) = node else {
            return BTreeMap::new();
        };
        let points = node.descendants().filter(|n| is(*n, "pt"));
        points
            .filter_map(|p| {
                let value = child(p, "v")?.text()?;
                Some((attr(p, "idx")?.parse().ok()?, one_line(value)))
            })
            .collect()
    };
    let mut head = vec![String::new()];
    let mut names: BTreeMap<usize, String> = BTreeMap::new();
    let mut columns = Vec::new();
    for (index, series) in doc.descendants().filter(|n| is(*n, "ser")).enumerate() {
        let name = child(series, "tx").map(words).filter(|n| !n.is_empty());
        let name = name.unwrap_or_else(|| format!("series {}", index + 1));
        let values = points(child(series, "val").or(child(series, "yVal")));
        match child(series, "xVal") {
            // Points of a scatter chart have places of their own in every series.
            Some(x) => {
                head.push(format!("{name}, x"));
                columns.push(points(Some(x)));
                head.push(format!("{name}, y"));
            }
            None => {
                for (index, name) in points(child(series, "cat")) {
                    names.entry(index).or_insert(name);
                }
                head.push(name);
            }
        }
        columns.push(values);
    }
    let count = columns
        .iter()
        .chain([&names])
        .filter_map(|c| c.keys().next_back())
        .max()?;
    let mut rows = vec![head];
    // Numbers of points are written in the file and may be absurd.
    for index in 0..=(*count).min(10_000) {
        let cell = |c: &BTreeMap<usize, String>| c.get(&index).cloned().unwrap_or_default();
        let row: Vec<String> = [&names].into_iter().chain(&columns).map(cell).collect();
        if row.iter().any(|c| !c.is_empty()) {
            rows.push(row);
        }
    }
    Some((title, rows))
}

/// The texts of a SmartArt diagram. How they are connected is lost.
fn diagram(xml: &str) -> Option<String> {
    let doc = Document::parse(xml).ok()?;
    let mut text = "[diagram]\n".to_string();
    for point in doc.descendants().filter(|n| is(*n, "pt")) {
        let words = point.descendants().filter(|n| is(*n, "t"));
        let words: String = words.filter_map(|n| n.text()).collect();
        if !words.trim().is_empty() {
            text.push_str(&format!("\n- {}", one_line(&words)));
        }
    }
    Some(text)
}

//! Redraws slides as web pages, which the browser then photographs.
//!
//! It is a likeness, not a copy: PowerPoint keeps most positions, sizes and colours in the file, but
//! breaks lines itself, with fonts that this machine may not have. What cannot be drawn appears as
//! a labelled box and is reported.
//!
//! Everything taken from the file reaches the page as a number, as an escaped text or as a name
//! made of harmless characters. The page may run no scripts either way.

use super::colour::{Colour, Palette};
use super::office::{
    attr, below, chart_data, child, is, is_fallback, number, one_line, reference, Links, Package,
};
use super::shape::{self, tidy};
use super::slides::{written, Counter};
use roxmltree::{Document, Node};
use std::collections::HashMap;
use std::fmt::Write;
use std::path::Path;

type N<'a> = Node<'a, 'a>;

/// English Metric Units in a pixel, of which 96 make an inch.
const EMU: f64 = 9525.0;
/// Pixels in a point.
const POINT: f64 = 96.0 / 72.0;
/// Height of a line of ordinary fonts, relative to their size.
const LINE: f64 = 1.2;

/// Rectangles and texts that PowerPoint inherits: slide, layout, master.
#[derive(Clone, Copy)]
struct Layer<'a> {
    root: N<'a>,
    links: &'a Links,
}

/// What stays the same for the whole presentation.
pub(super) struct Deck<'a> {
    pub presentation: N<'a>,
    pub table_styles: Option<N<'a>>,
    /// In pixels.
    pub size: (f64, f64),
}

pub(super) fn slide_size(presentation: Node) -> (f64, f64) {
    let side = |name, usual: f64| {
        let size = child(presentation, "sldSz").and_then(|s| number(s, name));
        size.map_or(usual, |s| s / EMU).clamp(16.0, 8192.0).round()
    };
    (side("cx", 960.0), side("cy", 720.0))
}

struct Painter<'a, 'p> {
    package: &'p mut Package,
    /// Where the pages and their pictures go.
    dir: &'p Path,
    /// Parts already written there.
    pictures: &'p mut HashMap<String, String>,
    deck: &'p Deck<'a>,
    slide: Layer<'a>,
    layout: Option<Layer<'a>>,
    master: Option<Layer<'a>>,
    theme: Option<N<'a>>,
    palette: Palette,
    html: String,
    ids: usize,
    /// Fills of the groups around the current shape.
    groups: Vec<Option<Paint>>,
}

/// Turns positions of the file into pixels of the surrounding box.
#[derive(Clone, Copy)]
struct Space {
    scale: (f64, f64),
    origin: (f64, f64),
}

#[derive(Default, Clone, Copy)]
struct Frame {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    /// Degrees.
    turn: f64,
    flip: (bool, bool),
}

#[derive(Clone)]
enum Paint {
    Nothing,
    Plain(Colour),
    /// Stops, and the angle in degrees or `None` for a round one.
    Gradient(Vec<(f64, Colour)>, Option<f64>),
    Picture {
        source: String,
        /// Shares cut off: left, top, right, bottom.
        cut: [f64; 4],
        alpha: f64,
    },
}

/// Draws a slide into `<dir>/<name>`.
pub(super) fn draw(
    package: &mut Package,
    deck: &Deck,
    part: &str,
    dir: &Path,
    name: &str,
    pictures: &mut HashMap<String, String>,
) -> Option<()> {
    let slide_text = package.text(part)?;
    let slide = Document::parse(&slide_text).ok()?;
    let slide_links = package.links(part);
    let mut upper = |links: &Links, kind: &str| {
        let part = links.values().find(|l| l.kind == kind)?.target.clone();
        Some((package.text(&part)?, package.links(&part)))
    };
    let layout_text = upper(&slide_links, "slideLayout").unwrap_or_default();
    let master_text = upper(&layout_text.1, "slideMaster").unwrap_or_default();
    let theme_text = upper(&master_text.1, "theme").unwrap_or_default();
    let layout = Document::parse(&layout_text.0).ok();
    let master = Document::parse(&master_text.0).ok();
    let theme = Document::parse(&theme_text.0).ok();
    let root = slide.root_element();

    let mut palette = Palette::default();
    if let Some(theme) = &theme {
        palette.read_scheme(theme.root_element());
    }
    let master_root = master.as_ref().map(|m| m.root_element());
    let layout_root = layout.as_ref().map(|l| l.root_element());
    if let Some(map) = master_root.and_then(|m| child(m, "clrMap")) {
        palette.read_names(map);
    }
    let own = |r| below(r, &["clrMapOvr", "overrideClrMapping"]);
    if let Some(map) = own(root).or(layout_root.and_then(own)) {
        palette.read_names(map);
    }

    // The deck lives longer than the slide; this lets both share one lifetime.
    let deck = Deck {
        presentation: deck.presentation,
        table_styles: deck.table_styles,
        size: deck.size,
    };
    let mut painter = Painter {
        package,
        dir,
        pictures,
        deck: &deck,
        slide: Layer {
            root,
            links: &slide_links,
        },
        layout: layout_root.map(|root| Layer {
            root,
            links: &layout_text.1,
        }),
        master: master_root.map(|root| Layer {
            root,
            links: &master_text.1,
        }),
        theme: theme.as_ref().map(|t| t.root_element()),
        palette,
        html: String::new(),
        ids: 0,
        groups: Vec::new(),
    };
    painter.slide();
    std::fs::write(dir.join(name), painter.html).ok()
}

impl<'a> Painter<'a, '_> {
    fn slide(&mut self) {
        let (w, h) = self.deck.size;
        let _ = write!(
            self.html,
            "<!doctype html><html><head><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-\
             Policy\" content=\"default-src 'none'; img-src 'self'; style-src 'unsafe-inline'\"><style>\
             {}*{{box-sizing:border-box}}html,body{{margin:0;background:#fff;overflow:hidden}}\
             body{{position:relative;width:{w}px;height:{h}px;color:#000;\
             font:24px/{LINE} sans-serif}}\
             div,svg{{position:absolute}}p{{margin:0}}i.b{{display:inline-block;font-style:normal;\
             text-indent:0;white-space:pre;padding-right:.2em}}\
             div.f{{position:static;flex:none}}table{{border-collapse:collapse;table-layout:fixed}}\
             td{{overflow:hidden}}.x{{border:1px dashed #888;color:#555;background:#f4f4f4;\
             font:14px/1.3 sans-serif;padding:6px;overflow:hidden}}.x td{{border:1px solid #bbb;\
             padding:1px 5px}}</style></head><body>",
            stand_ins()
        );
        self.background(w, h);
        let shown = |r: N| !matches!(attr(r, "showMasterSp"), Some("0" | "false"));
        let space = Space {
            scale: (1.0 / EMU, 1.0 / EMU),
            origin: (0.0, 0.0),
        };
        let layers = [
            self.master
                .filter(|_| shown(self.slide.root) && self.layout.is_none_or(|l| shown(l.root))),
            self.layout.filter(|_| shown(self.slide.root)),
            Some(self.slide),
        ];
        for (index, layer) in layers.into_iter().enumerate() {
            let tree = layer.and_then(|l| below(l.root, &["cSld", "spTree"]));
            if let (Some(layer), Some(tree)) = (layer, tree) {
                self.shapes(tree, layer.links, space, index < 2);
            }
        }
        self.html.push_str("</body></html>");
    }

    fn background(&mut self, w: f64, h: f64) {
        for layer in [Some(self.slide), self.layout, self.master] {
            let Some(layer) = layer else { continue };
            let Some(bg) = below(layer.root, &["cSld", "bg"]) else {
                continue;
            };
            let paint = if let Some(own) = child(bg, "bgPr") {
                self.paint(own, layer.links, None)
            } else {
                let by = child(bg, "bgRef");
                by.and_then(|r| self.theme_fill(r))
            };
            if let Some(paint) = paint {
                let outline = shape::Outline {
                    path: format!("M0 0H{w}V{h}H0Z"),
                    filled: true,
                    stroked: false,
                };
                self.outlines(&[outline], w, h, &[paint], "", (false, false));
            }
            return;
        }
    }

    /// `inherited`: the shapes belong to the layout or master, whose places for content are not
    /// drawn, only used.
    fn shapes(&mut self, parent: N<'a>, links: &'a Links, space: Space, inherited: bool) {
        for node in parent.children().filter(|n| n.is_element()) {
            let name = node.tag_name().name();
            if inherited && place(node).is_some() {
                continue;
            }
            let hidden = node.children().find_map(|n| child(n, "cNvPr"));
            if hidden.is_some_and(|n| matches!(attr(n, "hidden"), Some("1" | "true"))) {
                continue;
            }
            match name {
                "sp" | "pic" | "cxnSp" => self.shape(node, links, space),
                "grpSp" => self.group(node, links, space, inherited),
                "graphicFrame" => self.frame(node, links, space),
                _ if is_fallback(node) => {}
                "AlternateContent" | "Choice" | "Fallback" => {
                    self.shapes(node, links, space, inherited);
                }
                _ => {}
            }
        }
    }

    fn group(&mut self, node: N<'a>, links: &'a Links, space: Space, inherited: bool) {
        let properties = child(node, "grpSpPr");
        let paint = properties.and_then(|p| self.paint(p, links, None));
        self.groups.push(paint);
        let xfrm = properties.and_then(|p| child(p, "xfrm"));
        match xfrm.and_then(|x| Some((frame(x, space)?, x))) {
            Some((outer, xfrm)) => {
                let point = |name, a, b| {
                    let node = child(xfrm, name);
                    let part = |n| node.and_then(|p| number(p, n));
                    Some((part(a)?, part(b)?))
                };
                let origin = point("chOff", "x", "y").unwrap_or_default();
                let (w, h) = point("chExt", "cx", "cy").unwrap_or_default();
                let scale = |real: f64, own: f64, usual| if own > 0.0 { real / own } else { usual };
                let inner = Space {
                    scale: (
                        scale(outer.w, w, space.scale.0),
                        scale(outer.h, h, space.scale.1),
                    ),
                    origin,
                };
                // Mirrored groups are rare; their texts would have to be mirrored back.
                let mirror = match outer.flip {
                    (false, false) => String::new(),
                    (x, y) => format!(" scale({},{})", sign(x), sign(y)),
                };
                self.open(outer, &mirror, "");
                self.shapes(node, links, inner, inherited);
                self.html.push_str("</div>");
            }
            None => self.shapes(node, links, space, inherited),
        }
        self.groups.pop();
    }

    fn open(&mut self, f: Frame, more: &str, class: &str) {
        let _ = write!(
            self.html,
            "<div class=\"{class}\" style=\"left:{}px;top:{}px;width:{}px;height:{}px",
            tidy(f.x),
            tidy(f.y),
            tidy(f.w),
            tidy(f.h)
        );
        if f.turn != 0.0 || !more.is_empty() {
            let _ = write!(self.html, ";transform:rotate({}deg){more}", tidy(f.turn));
        }
        self.html.push_str("\">");
    }

    /// The places in layout and master that a shape fills, nearest first.
    fn models(&self, node: N<'a>) -> Vec<Layer<'a>> {
        let Some(own) = place(node) else {
            return Vec::new();
        };
        let kind = |n: N<'a>| attr(n, "type").unwrap_or("obj");
        let general = |kind: &'a str| match kind {
            "ctrTitle" => "title",
            "title" | "dt" | "ftr" | "sldNum" => kind,
            _ => "body",
        };
        let find = |layer: Option<Layer<'a>>, fits: &dyn Fn(N<'a>) -> bool| {
            let layer = layer?;
            let tree = below(layer.root, &["cSld", "spTree"])?;
            let mut shapes = tree.children().filter(|n| n.is_element());
            let root = shapes.find(|s| place(*s).is_some_and(fits))?;
            Some(Layer { root, ..layer })
        };
        let index = attr(own, "idx");
        let same_index = |p: N<'a>| index.is_some() && attr(p, "idx") == index;
        let same_kind = |p: N<'a>| general(kind(p)) == general(kind(own));
        let layout = find(self.layout, &same_index)
            .or_else(|| find(self.layout, &|p| kind(p) == kind(own)))
            .or_else(|| find(self.layout, &same_kind));
        let own = layout.and_then(|l| place(l.root)).unwrap_or(own);
        let same_kind = |p: N<'a>| general(kind(p)) == general(kind(own));
        let master = find(self.master, &same_kind);
        layout.into_iter().chain(master).collect()
    }

    fn shape(&mut self, node: N<'a>, links: &'a Links, space: Space) {
        let own = Layer { root: node, links };
        let mut layers = vec![own];
        layers.extend(self.models(node));
        let properties: Vec<Layer> = layers
            .iter()
            .filter_map(|l| {
                Some(Layer {
                    root: child(l.root, "spPr")?,
                    links: l.links,
                })
            })
            .collect();
        let xfrm = properties.iter().find_map(|l| child(l.root, "xfrm"));
        let Some(place) = xfrm.and_then(|x| frame(x, space)) else {
            return;
        };
        let (w, h) = (place.w, place.h);
        let style = child(node, "style");

        let geometry = |name| properties.iter().find_map(|l| child(l.root, name));
        let mut name = "rect";
        let outlines = match (geometry("custGeom"), geometry("prstGeom")) {
            (Some(custom), None) => shape::custom(custom, w, h),
            (_, preset) => match preset.map(|g| (g, shape::preset(g, w, h))) {
                Some((g, Some(outlines))) => {
                    name = attr(g, "prst").unwrap_or(name);
                    outlines
                }
                other => {
                    if other.is_some() {
                        self.package
                            .warn("some shapes were drawn as rectangles in the pictures");
                    }
                    vec![shape::Outline {
                        path: format!("M0 0H{}V{}H0Z", tidy(w), tidy(h)),
                        filled: true,
                        stroked: true,
                    }]
                }
            },
        };

        let mut paints = Vec::new();
        let mut fill = None;
        for layer in &properties {
            fill = fill.or_else(|| self.paint(layer.root, layer.links, None));
        }
        let by_style = |name| style.and_then(|s| child(s, name));
        fill = fill.or_else(|| by_style("fillRef").and_then(|r| self.theme_fill(r)));
        paints.extend(fill);
        if is(node, "pic") {
            match child(node, "blipFill").and_then(|b| self.picture(b, links)) {
                Some(paint) => paints.push(paint),
                None => {
                    self.missing(place, "picture");
                    return;
                }
            }
        }
        let stroke = self.stroke(&properties, by_style("lnRef"));
        self.open(place, "", "");
        self.outlines(&outlines, w, h, &paints, &stroke, place.flip);

        let body = layers.iter().filter_map(|l| child(l.root, "txBody"));
        let bodies: Vec<N> = body.collect();
        if let Some(own) = child(node, "txBody") {
            let kind = layers
                .iter()
                .find_map(|l| attr(self::place(l.root)?, "type"));
            let kind = self::place(node).map(|_| kind.unwrap_or("obj"));
            let mut inset = shape::text_inset(name, w, h);
            let mut turned = if place.flip.1 { 180.0 } else { 0.0 };
            // Diagrams say where the text goes.
            if let Some(f) = child(node, "txXfrm").and_then(|x| frame(x, space)) {
                let (left, top) = (f.x - place.x, f.y - place.y);
                inset = [left, top, w - left - f.w, h - top - f.h];
                turned = f.turn;
            }
            let base = Base {
                colour: by_style("fontRef").and_then(|r| self.palette.within(r, None)),
                bold: false,
            };
            self.text(own, &bodies, kind, &base, (w, h), inset, turned, links);
        }
        self.html.push_str("</div>");
    }

    fn outlines(
        &mut self,
        outlines: &[shape::Outline],
        w: f64,
        h: f64,
        paints: &[Paint],
        stroke: &str,
        flip: (bool, bool),
    ) {
        let mirror = match flip {
            (false, false) => String::new(),
            (x, y) => format!(";transform:scale({},{})", sign(x), sign(y)),
        };
        let mut defs = String::new();
        let mut body = String::new();
        for paint in paints {
            self.ids += 1;
            let id = self.ids;
            let filled = outlines.iter().filter(|o| o.filled);
            let path: String = filled.map(|o| o.path.as_str()).collect();
            if path.is_empty() {
                continue;
            }
            let colour = match paint {
                Paint::Nothing => continue,
                Paint::Plain(colour) => colour.css(),
                Paint::Gradient(stops, angle) => {
                    let kind = match angle {
                        Some(angle) => {
                            let (sin, cos) = angle.to_radians().sin_cos();
                            // Long enough to reach the corners.
                            let reach = (sin.abs() + cos.abs()) / 2.0;
                            let _ = write!(
                                defs,
                                "<linearGradient id=\"g{id}\" x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\">",
                                tidy(0.5 - cos * reach),
                                tidy(0.5 - sin * reach),
                                tidy(0.5 + cos * reach),
                                tidy(0.5 + sin * reach)
                            );
                            "linearGradient"
                        }
                        None => {
                            let _ = write!(defs, "<radialGradient id=\"g{id}\" r=\"0.7\">");
                            "radialGradient"
                        }
                    };
                    for (at, colour) in stops {
                        let (at, colour) = (tidy(*at), colour.css());
                        let _ = write!(defs, "<stop offset=\"{at}\" stop-color=\"{colour}\"/>");
                    }
                    let _ = write!(defs, "</{kind}>");
                    format!("url(#g{id})")
                }
                Paint::Picture { source, cut, alpha } => {
                    let whole = |size: f64, a: f64, b: f64| size / (1.0 - a - b).max(0.001);
                    let (pw, ph) = (whole(w, cut[0], cut[2]), whole(h, cut[1], cut[3]));
                    let _ = write!(
                        defs,
                        "<clipPath id=\"g{id}\"><path d=\"{path}\"/></clipPath>"
                    );
                    let _ = write!(
                        body,
                        "<g clip-path=\"url(#g{id})\"><image href=\"{source}\" x=\"{}\" y=\"{}\" \
                         width=\"{}\" height=\"{}\" opacity=\"{alpha:.3}\" \
                         preserveAspectRatio=\"none\"/></g>",
                        tidy(-cut[0] * pw),
                        tidy(-cut[1] * ph),
                        tidy(pw),
                        tidy(ph)
                    );
                    continue;
                }
            };
            let _ = write!(
                body,
                "<path d=\"{path}\" fill=\"{colour}\" fill-rule=\"evenodd\"/>"
            );
        }
        if !stroke.is_empty() {
            for outline in outlines.iter().filter(|o| o.stroked) {
                let _ = write!(
                    body,
                    "<path d=\"{}\" fill=\"none\" {stroke}/>",
                    outline.path
                );
            }
        }
        if !body.is_empty() {
            // An area of zero would not be shown at all, not even a line.
            let _ = write!(
                self.html,
                "<svg width=\"{}\" height=\"{}\" style=\"left:0;top:0;overflow:visible;\
                 transform-origin:{}px {}px{mirror}\"><defs>{defs}</defs>{body}</svg>",
                tidy(w.max(1.0)),
                tidy(h.max(1.0)),
                tidy(w / 2.0),
                tidy(h / 2.0)
            );
        }
    }

    /// The fill written in `parent`. `None` if it says nothing about one.
    fn paint(&mut self, parent: N, links: &Links, own: Option<Colour>) -> Option<Paint> {
        let node = parent.children().find(|n| {
            let name = n.tag_name().name();
            matches!(
                name,
                "noFill" | "solidFill" | "gradFill" | "blipFill" | "pattFill" | "grpFill"
            )
        })?;
        Some(match node.tag_name().name() {
            "solidFill" => match self.palette.within(node, own) {
                Some(colour) => Paint::Plain(colour),
                None => Paint::Nothing,
            },
            "gradFill" => {
                let stops = child(node, "gsLst").into_iter().flat_map(|l| l.children());
                let mut stops: Vec<(f64, Colour)> = stops
                    .filter_map(|s| {
                        let at = number(s, "pos")? / 100_000.0;
                        Some((at, self.palette.within(s, own)?))
                    })
                    .collect();
                stops.sort_by(|a, b| a.0.total_cmp(&b.0));
                let angle = child(node, "lin").map(|l| number(l, "ang").unwrap_or(0.0) / 60_000.0);
                if angle.is_none() && child(node, "path").is_none() {
                    Paint::Gradient(stops, Some(0.0))
                } else {
                    Paint::Gradient(stops, angle)
                }
            }
            // The colour in between is nearer to the pattern than either of both.
            "pattFill" => {
                let part = |name| child(node, name).and_then(|n| self.palette.within(n, own));
                match (part("fgClr"), part("bgClr")) {
                    (Some(Colour(a)), Some(Colour(b))) => {
                        let mix = std::array::from_fn(|i| a[i] * 0.35 + b[i] * 0.65);
                        Paint::Plain(Colour(mix))
                    }
                    _ => Paint::Nothing,
                }
            }
            "blipFill" => self.picture(node, links).unwrap_or(Paint::Nothing),
            "grpFill" => {
                let around = self.groups.iter().rev().flatten().next();
                around.cloned().unwrap_or(Paint::Nothing)
            }
            _ => Paint::Nothing,
        })
    }

    /// A fill of the theme: `<fillRef idx="1">` with the colour to use.
    fn theme_fill(&mut self, by: N) -> Option<Paint> {
        let index = number(by, "idx")? as usize;
        let colour = self.palette.within(by, None);
        let (list, index) = match index {
            0 | 1000 => return None,
            1..1000 => ("fillStyleLst", index),
            _ => ("bgFillStyleLst", index - 1000),
        };
        let theme = self.theme?;
        let list = theme.descendants().find(|n| is(*n, list));
        let fills = list.into_iter().flat_map(|l| l.children());
        let fill = fills.filter(|n| n.is_element()).nth(index - 1)?;
        match fill.tag_name().name() {
            // A single fill has no parent of its own to look into.
            "solidFill" => self.palette.within(fill, colour).map(Paint::Plain),
            "gradFill" => {
                let whole = fill.parent()?;
                let nth = whole.children().filter(|n| is(*n, "gradFill"));
                let before = nth.take_while(|n| *n != fill).count();
                self.gradient_at(whole, before, colour)
            }
            _ => colour.map(Paint::Plain),
        }
    }

    fn gradient_at(&self, list: N, index: usize, own: Option<Colour>) -> Option<Paint> {
        let node = list.children().filter(|n| is(*n, "gradFill")).nth(index)?;
        let stops = child(node, "gsLst")?.children();
        let stops = stops.filter_map(|s| {
            let at = number(s, "pos")? / 100_000.0;
            Some((at, self.palette.within(s, own)?))
        });
        let angle = child(node, "lin").map(|l| number(l, "ang").unwrap_or(0.0) / 60_000.0);
        Some(Paint::Gradient(stops.collect(), angle))
    }

    fn picture(&mut self, fill: N, links: &Links) -> Option<Paint> {
        let blip = child(fill, "blip")?;
        let link = links.get(reference(blip, "embed")?)?;
        if link.external {
            return None;
        }
        let source = match self.pictures.get(&link.target) {
            Some(source) => source.clone(),
            None => {
                let (_, ending) = link.target.rsplit_once('.')?;
                let ending = match ending.to_ascii_lowercase().as_str() {
                    "jpg" | "jpeg" | "jpe" | "jfif" => "jpg",
                    "png" => "png",
                    "gif" => "gif",
                    "svg" => "svg",
                    "webp" => "webp",
                    "bmp" | "dib" => "bmp",
                    _ => return None,
                };
                let name = format!("{:04}.{ending}", self.pictures.len() + 1);
                self.package.export(&link.target, &self.dir.join(&name))?;
                self.pictures.insert(link.target.clone(), name.clone());
                name
            }
        };
        let cut = child(fill, "srcRect");
        let cut = ["l", "t", "r", "b"].map(|side| {
            let share = cut.and_then(|c| number(c, side)).unwrap_or(0.0) / 100_000.0;
            share.clamp(-10.0, 0.99)
        });
        let alpha = child(blip, "alphaModFix").and_then(|a| number(a, "amt"));
        Some(Paint::Picture {
            source,
            cut,
            alpha: alpha.map_or(1.0, |a| (a / 100_000.0).clamp(0.0, 1.0)),
        })
    }

    /// Attributes of the SVG path. Empty if there is no line.
    fn stroke(&mut self, properties: &[Layer<'a>], by: Option<N<'a>>) -> String {
        let mut lines: Vec<N> = properties
            .iter()
            .filter_map(|l| child(l.root, "ln"))
            .collect();
        let own = by.and_then(|r| self.palette.within(r, None));
        if let (Some(theme), Some(index)) = (self.theme, by.and_then(|r| number(r, "idx"))) {
            let list = theme.descendants().find(|n| is(*n, "lnStyleLst"));
            let styles = list.into_iter().flat_map(|l| l.children());
            if index >= 1.0 {
                lines.extend(styles.filter(|n| is(*n, "ln")).nth(index as usize - 1));
            }
        }
        self.line(&lines, own).unwrap_or_default()
    }

    /// `lines` from the most particular to the most general.
    fn line(&mut self, lines: &[N], own: Option<Colour>) -> Option<String> {
        let colour = lines.iter().find_map(|l| {
            if child(*l, "noFill").is_some() {
                return Some(None);
            }
            self.palette.of_fill(*l, own).map(Some)
        })??;
        let width = lines.iter().find_map(|l| number(*l, "w")).unwrap_or(EMU) / EMU;
        // Thinner ones would be hard to see.
        let width = width.clamp(0.75, 200.0);
        let mut text = format!(
            "stroke=\"{}\" stroke-width=\"{}\" stroke-linejoin=\"round\"",
            colour.css(),
            tidy(width)
        );
        let dash = lines.iter().find_map(|l| child(*l, "prstDash"));
        let dash: &[f64] = match dash.and_then(|d| attr(d, "val")).unwrap_or("solid") {
            "dot" | "sysDot" => &[1.0, 1.5],
            "dash" | "sysDash" => &[4.0, 3.0],
            "lgDash" => &[8.0, 3.0],
            "dashDot" | "sysDashDot" => &[4.0, 3.0, 1.0, 3.0],
            "lgDashDot" | "lgDashDotDot" | "sysDashDotDot" => &[8.0, 3.0, 1.0, 3.0],
            _ => &[],
        };
        if !dash.is_empty() {
            let dash: Vec<_> = dash.iter().map(|d| tidy(d * width).to_string()).collect();
            let _ = write!(text, " stroke-dasharray=\"{}\"", dash.join(" "));
        }
        for (name, place) in [("headEnd", "start"), ("tailEnd", "end")] {
            let end = lines.iter().find_map(|l| child(*l, name));
            let kind = end.and_then(|e| attr(e, "type")).unwrap_or("none");
            let path = match kind {
                "none" => continue,
                "oval" => "M0 5A5 5 0 0 1 10 5A5 5 0 0 1 0 5Z",
                "diamond" => "M0 5L5 0L10 5L5 10Z",
                "arrow" => "M1 1L9 5L1 9L2 9L10 5L2 1Z",
                _ => "M0 0L10 5L0 10Z",
            };
            let middle = if matches!(kind, "oval" | "diamond") {
                5
            } else {
                9
            };
            self.ids += 1;
            let id = self.ids;
            let size = if width < 2.0 { 5.0 } else { 3.0 };
            let _ = write!(
                self.html,
                "<svg width=\"0\" height=\"0\"><defs><marker id=\"m{id}\" viewBox=\"0 0 10 10\" \
                 refX=\"{middle}\" refY=\"5\" markerWidth=\"{size}\" markerHeight=\"{size}\" \
                 orient=\"auto-start-reverse\"><path d=\"{path}\" fill=\"{}\"/></marker></defs></svg>",
                colour.css()
            );
            let _ = write!(text, " marker-{place}=\"url(#m{id})\"");
        }
        Some(text)
    }

    fn missing(&mut self, place: Frame, what: &str) {
        self.package.warn(format!(
            "a {what} could not be drawn in the picture of a slide"
        ));
        self.open(place, "", "x");
        let _ = write!(self.html, "[{what} not drawn]</div>");
    }

    /// Tables, charts, diagrams and embedded objects.
    fn frame(&mut self, node: N<'a>, links: &'a Links, space: Space) {
        let Some(place) = child(node, "xfrm").and_then(|x| frame(x, space)) else {
            return;
        };
        if let Some(table) = node.descendants().find(|n| is(*n, "tbl")) {
            self.open(place, "", "");
            self.table(table, links);
            self.html.push_str("</div>");
            return;
        }
        // Embedded objects bring a picture of themselves.
        if let Some(picture) = node.descendants().find(|n| is(*n, "pic")) {
            self.shape(picture, links, space);
            return;
        }
        let find = |name| node.descendants().find(|n| is(*n, name));
        if let Some(ids) = find("relIds") {
            if self.diagram(ids, links, place).is_some() {
                return;
            }
            return self.missing(place, "diagram");
        }
        let chart = find("chart").and_then(|c| links.get(reference(c, "id")?));
        let data = chart.and_then(|l| self.package.text(&l.target));
        let Some((title, rows)) = data.as_deref().and_then(chart_data) else {
            return self.missing(place, "chart or object");
        };
        self.open(place, "", "x");
        let title = if title.is_empty() { "Chart" } else { &title };
        let _ = write!(
            self.html,
            "<b>{}</b> (chart, shown as data)<table>",
            safe(title)
        );
        for row in rows.iter().take(40) {
            self.html.push_str("<tr>");
            for cell in row {
                let _ = write!(self.html, "<td>{}</td>", safe(cell));
            }
            self.html.push_str("</tr>");
        }
        self.html.push_str("</table></div>");
    }

    /// PowerPoint stores beside each diagram how it drew it the last time.
    fn diagram(&mut self, ids: N, links: &Links, place: Frame) -> Option<()> {
        // The data name the drawing, by an id of the slide.
        let data = self
            .package
            .text(&links.get(reference(ids, "dm")?)?.target)?;
        let data = Document::parse(&data).ok()?;
        let named = data.descendants().find(|n| is(*n, "dataModelExt"));
        let named = named.and_then(|n| links.get(attr(n, "relId")?));
        let mut only = links.values().filter(|l| l.kind == "diagramDrawing");
        let link = match named {
            Some(link) => link,
            None => only.next().filter(|_| only.next().is_none())?,
        };
        let text = self.package.text(&link.target)?;
        let doc = Document::parse(&text).ok()?;
        let links = self.package.links(&link.target);
        let tree = child(doc.root_element(), "spTree")?;
        // Its own document, hence its own painter; colours and theme stay the same.
        let mut inner = Painter {
            package: self.package,
            dir: self.dir,
            pictures: self.pictures,
            deck: &Deck {
                presentation: self.deck.presentation,
                table_styles: None,
                size: self.deck.size,
            },
            slide: Layer {
                root: doc.root_element(),
                links: &links,
            },
            layout: None,
            master: None,
            theme: self.theme,
            palette: std::mem::take(&mut self.palette),
            html: std::mem::take(&mut self.html),
            ids: self.ids,
            groups: Vec::new(),
        };
        inner.open(place, "", "");
        let space = Space {
            scale: (1.0 / EMU, 1.0 / EMU),
            origin: (0.0, 0.0),
        };
        inner.shapes(tree, &links, space, false);
        inner.html.push_str("</div>");
        let (palette, html, ids) = (inner.palette, inner.html, inner.ids);
        (self.palette, self.html, self.ids) = (palette, html, ids);
        Some(())
    }
}

/// What a text looks like where neither it nor its place says so.
struct Base {
    colour: Option<Colour>,
    bold: bool,
}

/// Where the looks of a text are written, nearest first.
struct Looks<'a> {
    levels: Vec<N<'a>>,
    /// Before this one, `Base` counts.
    base_at: usize,
}

impl<'a> Painter<'a, '_> {
    #[allow(clippy::too_many_arguments)]
    fn text(
        &mut self,
        own: N<'a>,
        bodies: &[N<'a>],
        kind: Option<&str>,
        base: &Base,
        (w, h): (f64, f64),
        inset: [f64; 4],
        turned: f64,
        links: &Links,
    ) {
        if !own.descendants().any(|n| is(n, "t") && n.text().is_some()) {
            return;
        }
        let settings: Vec<N> = bodies.iter().filter_map(|b| child(*b, "bodyPr")).collect();
        let setting = |name: &str| settings.iter().find_map(|s| attr(*s, name));
        let space = |name: &str, usual: f64| {
            let value = settings.iter().find_map(|s| number(*s, name));
            value.unwrap_or(usual) / EMU
        };
        let padding = [
            space("tIns", 45_720.0),
            space("rIns", 91_440.0),
            space("bIns", 45_720.0),
            space("lIns", 91_440.0),
        ];
        let anchor = match setting("anchor") {
            Some("ctr") => "center",
            Some("b") => "flex-end",
            _ => "flex-start",
        };
        let fitted = settings.iter().find_map(|s| {
            let names = ["normAutofit", "spAutoFit", "noAutofit"];
            names.iter().find_map(|name| child(*s, name))
        });
        let fitted = |name| fitted.and_then(|f| number(f, name)).map(|n| n / 100_000.0);
        let size = fitted("fontScale").unwrap_or(1.0).clamp(0.1, 1.0);
        let tighter = fitted("lnSpcReduction").unwrap_or(0.0).clamp(0.0, 0.8);

        let (mut left, mut top) = (inset[0], inset[1]);
        let mut wide = (w - inset[0] - inset[2]).max(0.0);
        let mut high = (h - inset[1] - inset[3]).max(0.0);
        let vertical = match setting("vert") {
            Some("vert" | "eaVert" | "wordArtVert" | "wordArtVertRtl") => 90.0,
            Some("vert270") => 270.0,
            _ => 0.0,
        };
        if vertical != 0.0 {
            // The same box, lying on its side.
            (left, top) = (left + (wide - high) / 2.0, top + (high - wide) / 2.0);
            (wide, high) = (high, wide);
        }
        let turn = vertical
            + turned
            + setting("rot").map_or(0.0, |r| r.parse::<f64>().unwrap_or(0.0) / 60_000.0);
        let single = setting("wrap") == Some("none");
        let _ = write!(
            self.html,
            "<div style=\"left:{}px;top:{}px;width:{}px;height:{}px;padding:{}px {}px {}px {}px;\
             display:flex;flex-direction:column;justify-content:{anchor};transform:rotate({}deg)",
            tidy(left),
            tidy(top),
            tidy(wide),
            tidy(high),
            tidy(padding[0]),
            tidy(padding[1]),
            tidy(padding[2]),
            tidy(padding[3]),
            tidy(turn)
        );
        let columns = setting("numCol").and_then(|c| c.parse::<u32>().ok());
        let columns = columns.unwrap_or(1).clamp(1, 16);
        let inner = if single {
            let first = child(own, "p").and_then(|p| child(p, "pPr"));
            let side = match first.and_then(|p| attr(p, "algn")) {
                Some("ctr") => "center",
                Some("r") => "flex-end",
                _ => "flex-start",
            };
            let _ = write!(self.html, ";align-items:{side}");
            "white-space:pre;width:max-content;min-width:100%".into()
        } else if columns > 1 {
            let gap = tidy(space("spcCol", 0.0));
            format!(
                "white-space:pre-wrap;overflow-wrap:break-word;columns:{columns};column-gap:{gap}px;\
                 column-fill:auto;height:100%"
            )
        } else {
            "white-space:pre-wrap;overflow-wrap:break-word".into()
        };
        let _ = write!(self.html, "\"><div class=\"f\" style=\"{inner}\">");
        self.paragraphs(own, bodies, kind, base, links, size, tighter);
        self.html.push_str("</div></div>");
    }

    fn looks(&self, paragraph: N<'a>, bodies: &[N<'a>], kind: Option<&str>) -> Looks<'a> {
        let properties = child(paragraph, "pPr");
        let level = properties.and_then(|p| number(p, "lvl")).unwrap_or(0.0);
        let name = format!("lvl{}pPr", level.clamp(0.0, 8.0) as u32 + 1);
        let of = |list: N<'a>| child(list, &name).or_else(|| child(list, "defPPr"));
        let mut levels: Vec<N> = bodies
            .iter()
            .filter_map(|b| of(child(*b, "lstStyle")?))
            .collect();
        let base_at = levels.len();
        let styles = self.master.and_then(|m| child(m.root, "txStyles"));
        let style = kind.and_then(|kind| {
            let name = match kind {
                "title" | "ctrTitle" => "titleStyle",
                "dt" | "ftr" | "sldNum" => "otherStyle",
                _ => "bodyStyle",
            };
            of(child(styles?, name)?)
        });
        levels.extend(style);
        let defaults = child(self.deck.presentation, "defaultTextStyle");
        levels.extend(defaults.and_then(of));
        Looks { levels, base_at }
    }

    #[allow(clippy::too_many_arguments)]
    fn paragraphs(
        &mut self,
        own: N<'a>,
        bodies: &[N<'a>],
        kind: Option<&str>,
        base: &Base,
        links: &Links,
        scale: f64,
        tighter: f64,
    ) {
        let mut counter = Counter::default();
        for (index, node) in own.children().filter(|n| is(*n, "p")).enumerate() {
            let looks = self.looks(node, bodies, kind);
            let properties = child(node, "pPr");
            let chain: Vec<N> = properties.into_iter().chain(looks.levels.clone()).collect();
            let value = |name: &str| chain.iter().find_map(|p| number(*p, name));
            let runs: Vec<N> = node
                .children()
                .filter(|n| matches!(n.tag_name().name(), "r" | "fld" | "br"))
                .collect();
            let first = runs.first().and_then(|r| child(*r, "rPr"));
            let first = first.or_else(|| child(node, "endParaRPr"));
            let size = self.size(first, &looks) * scale;

            let spacing = |name: &str, share: f64| -> Option<f64> {
                let node = chain.iter().find_map(|p| child(*p, name))?;
                if let Some(points) = child(node, "spcPts") {
                    return Some(number(points, "val")? / 100.0 * POINT);
                }
                let percent = number(child(node, "spcPct")?, "val")? / 100_000.0;
                Some((percent - if name == "lnSpc" { tighter } else { 0.0 }) * share)
            };
            let exact = chain.iter().find_map(|p| child(*p, "lnSpc"));
            let exact = exact.is_some_and(|l| child(l, "spcPts").is_some());
            let line = match spacing("lnSpc", LINE) {
                Some(points) if exact => format!("{}px", tidy(points)),
                share => tidy(share.unwrap_or((1.0 - tighter) * LINE)).to_string(),
            };
            let before = match index {
                0 => 0.0,
                _ => spacing("spcBef", size * LINE).unwrap_or(0.0),
            };
            let after = spacing("spcAft", size * LINE).unwrap_or(0.0);
            let (margin, indent) = (
                value("marL").unwrap_or(0.0) / EMU,
                value("indent").unwrap_or(0.0) / EMU,
            );
            let side = match chain.iter().find_map(|p| attr(*p, "algn")) {
                Some("ctr") => "center",
                Some("r") => "right",
                Some("just" | "dist") => "justify",
                _ => "left",
            };
            let backwards = chain.iter().find_map(|p| attr(*p, "rtl"));
            let direction = match backwards {
                Some("1" | "true") => ";direction:rtl",
                _ => "",
            };
            let _ = write!(
                self.html,
                "<p style=\"font-size:{}px;line-height:{line};margin:{}px 0 {}px {}px;\
                 text-indent:{}px;text-align:{side}{direction}\">",
                tidy(size),
                tidy(before),
                tidy(after),
                tidy(margin),
                tidy(indent)
            );
            let empty = !runs.iter().any(|r| {
                let text = child(*r, "t").and_then(|t| t.text());
                text.is_some_and(|t| !t.is_empty())
            });
            let level = properties.and_then(|p| number(p, "lvl")).unwrap_or(0.0);
            let label = self.bullet(&chain, &mut counter, level as usize, empty);
            if let Some((label, style)) = label {
                let look = self.look(first, &looks, base, 1.0, false);
                let wide = tidy((-indent).max(0.0));
                let _ = write!(
                    self.html,
                    "<i class=\"b\" style=\"{look};text-decoration:none;min-width:{wide}px{style}\">\
                     {}</i>",
                    safe(&label)
                );
            }
            if empty {
                self.html.push_str("&#8203;");
            }
            for run in runs {
                if is(run, "br") {
                    self.html.push_str("<br>");
                    continue;
                }
                let own = child(run, "rPr");
                let link = own.and_then(|p| child(p, "hlinkClick"));
                let link = link.and_then(|h| links.get(reference(h, "id")?));
                let style = self.look(own, &looks, base, scale, link.is_some());
                let words = child(run, "t").and_then(|t| t.text()).unwrap_or_default();
                let _ = write!(self.html, "<span style=\"{style}\">{}</span>", safe(words));
            }
            // Formulas are kept in a wrapping of their own.
            let formulas = node.children().filter(|n| {
                is(*n, "m")
                    || (is(*n, "AlternateContent") && n.descendants().any(|n| is(n, "oMath")))
            });
            for formula in formulas {
                let words = formula.descendants().filter(|n| is(*n, "t"));
                let words: String = words.filter_map(|n| n.text()).collect();
                self.html.push_str(&safe(&words));
            }
            self.html.push_str("</p>");
        }
    }

    /// Pixels.
    fn size(&self, run: Option<N>, looks: &Looks) -> f64 {
        let levels = looks.levels.iter().filter_map(|l| child(*l, "defRPr"));
        let own = run.and_then(|r| number(r, "sz"));
        let size = own.or_else(|| levels.into_iter().find_map(|r| number(r, "sz")));
        (size.unwrap_or(1800.0) / 100.0).clamp(1.0, 1000.0) * POINT
    }

    fn look(
        &self,
        run: Option<N<'a>>,
        looks: &Looks<'a>,
        base: &Base,
        scale: f64,
        link: bool,
    ) -> String {
        let of = |l: &N<'a>| child(*l, "defRPr");
        let (near, far) = looks.levels.split_at(looks.base_at);
        let near: Vec<N> = run.into_iter().chain(near.iter().filter_map(of)).collect();
        let far: Vec<N> = far.iter().filter_map(of).collect();
        let all = || near.iter().chain(&far);
        let value = |name: &str| all().find_map(|r| attr(*r, name));
        let colour = |list: &[N]| list.iter().find_map(|r| self.palette.of_fill(*r, None));
        let colour = colour(&near)
            .or(base.colour)
            .or_else(|| colour(&far))
            .or_else(|| self.palette.named("tx1"));
        let colour = match link {
            true => self.palette.named("hlink").or(colour),
            false => colour,
        };
        let raised = value("baseline").and_then(|b| b.trim_end_matches('%').parse::<f64>().ok());
        let raised = raised.unwrap_or(0.0);
        let smaller = if raised == 0.0 { 1.0 } else { 0.66 };
        let size = self.size(run, looks) * scale * smaller;
        let mut style = String::new();
        if scale != 1.0 || raised != 0.0 || run.is_some_and(|r| attr(r, "sz").is_some()) {
            let _ = write!(style, "font-size:{}px;", tidy(size));
        }
        if let Some(colour) = colour {
            let _ = write!(style, "color:{};", colour.css());
        }
        let yes = |text: Option<&str>| matches!(text, Some("1" | "true" | "on"));
        let bold = near.iter().find_map(|r| attr(*r, "b"));
        if yes(bold.or(base.bold.then_some("1")).or(value("b"))) {
            style.push_str("font-weight:bold;");
        }
        if yes(value("i")) {
            style.push_str("font-style:italic;");
        }
        let mut lines = Vec::new();
        if link || value("u").is_some_and(|u| u != "none") {
            lines.push("underline");
        }
        if value("strike").is_some_and(|s| s != "noStrike") {
            lines.push("line-through");
        }
        if !lines.is_empty() {
            let _ = write!(style, "text-decoration:{};", lines.join(" "));
        }
        match value("cap") {
            Some("all") => style.push_str("text-transform:uppercase;"),
            Some("small") => style.push_str("font-variant:small-caps;"),
            _ => {}
        }
        if raised != 0.0 {
            let up = tidy(raised / 100_000.0 * size / smaller);
            let _ = write!(style, "line-height:0;position:relative;top:{}px;", -up);
        }
        if let Some(space) = all().find_map(|r| number(*r, "spc")).filter(|s| *s != 0.0) {
            let _ = write!(style, "letter-spacing:{}px;", tidy(space / 100.0 * POINT));
        }
        let font = all().find_map(|r| attr(child(*r, "latin")?, "typeface"));
        if let Some(font) = self.font(font.unwrap_or("+mn-lt")) {
            let serif = matches!(
                font.as_str(),
                "Times New Roman" | "Cambria" | "Georgia" | "Garamond"
            );
            let other = if serif { "serif" } else { "sans-serif" };
            let _ = write!(style, "font-family:'{font}','{font} stand-in',{other}");
        }
        style
    }

    /// Resolves the fonts of the theme.
    fn font(&self, name: &str) -> Option<String> {
        let of_theme = |list| {
            let list = self.theme?.descendants().find(|n| is(*n, list))?;
            attr(child(list, "latin")?, "typeface")
        };
        let name = match name.get(..4) {
            Some("+mj-") => of_theme("majorFont")?,
            Some("+mn-") => of_theme("minorFont")?,
            _ => name,
        };
        let allowed = |c: &char| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_');
        let name: String = name.chars().filter(allowed).take(80).collect();
        (!name.trim().is_empty()).then_some(name)
    }

    /// The mark before a paragraph, and its looks where they differ from the text.
    fn bullet(
        &self,
        chain: &[N<'a>],
        counter: &mut Counter,
        level: usize,
        empty: bool,
    ) -> Option<(String, String)> {
        let mark = chain.iter().find_map(|p| {
            p.children().find(|n| {
                let name = n.tag_name().name();
                matches!(name, "buNone" | "buChar" | "buAutoNum" | "buBlip")
            })
        });
        let kind = mark.map_or("buNone", |m| m.tag_name().name());
        // An empty line neither counts nor ends a list.
        if empty {
            return None;
        }
        if kind != "buAutoNum" {
            counter.interrupt(level);
        }
        let font = chain
            .iter()
            .find_map(|p| attr(child(*p, "buFont")?, "typeface"));
        let label = match kind {
            "buAutoNum" => {
                let mark = mark?;
                let start = number(mark, "startAt").unwrap_or(1.0) as u32;
                written(
                    counter.next(level, start),
                    attr(mark, "type").unwrap_or_default(),
                )
            }
            "buChar" => {
                let text = attr(mark?, "char").unwrap_or("•");
                symbol(text, font.unwrap_or_default())
            }
            "buBlip" => "•".into(),
            _ => return None,
        };
        let mut style = String::new();
        let colour = chain.iter().find_map(|p| child(*p, "buClr"));
        if let Some(colour) = colour.and_then(|c| self.palette.within(c, None)) {
            let _ = write!(style, ";color:{}", colour.css());
        }
        let size = chain.iter().find_map(|p| child(*p, "buSzPct"));
        if let Some(size) = size.and_then(|s| number(s, "val")) {
            let _ = write!(style, ";font-size:{}em", tidy(size / 100_000.0));
        }
        Some((label, style))
    }

    fn table(&mut self, table: N<'a>, links: &'a Links) {
        let options = child(table, "tblPr");
        let option = |name| {
            let value = options.and_then(|o| attr(o, name));
            matches!(value, Some("1" | "true"))
        };
        let id = options
            .and_then(|o| child(o, "tableStyleId"))
            .and_then(|i| i.text());
        let id = id.unwrap_or_default().trim();
        let styles = self.deck.table_styles.into_iter();
        let mut styles = styles.flat_map(|s| s.children());
        let style = styles.find(|s| attr(*s, "styleId") == Some(id));
        let usual = Document::parse(USUAL_TABLE).expect("is well-formed");
        // Programs name PowerPoint's usual style without describing it.
        let style = match style {
            Some(style) => Some(StyleOf(style)),
            None if id == USUAL_TABLE_ID => Some(StyleOf(usual.root_element())),
            None => None,
        };

        let columns = child(table, "tblGrid")
            .into_iter()
            .flat_map(|g| g.children());
        let columns: Vec<f64> = columns
            .filter(|c| is(*c, "gridCol"))
            .map(|c| number(c, "w").unwrap_or(0.0) / EMU)
            .collect();
        let whole: f64 = columns.iter().sum();
        let _ = write!(
            self.html,
            "<table style=\"width:{}px\"><colgroup>",
            tidy(whole)
        );
        for column in &columns {
            let _ = write!(self.html, "<col style=\"width:{}px\">", tidy(*column));
        }
        self.html.push_str("</colgroup>");
        let rows: Vec<N> = table.children().filter(|n| is(*n, "tr")).collect();
        for (r, row) in rows.iter().enumerate() {
            let high = number(*row, "h").unwrap_or(0.0) / EMU;
            let _ = write!(self.html, "<tr style=\"height:{}px\">", tidy(high));
            let cells: Vec<N> = row.children().filter(|n| is(*n, "tc")).collect();
            for (c, cell) in cells.iter().enumerate() {
                if switched(*cell, "hMerge") || switched(*cell, "vMerge") {
                    continue;
                }
                let head = usize::from(option("firstRow"));
                let mut parts = Vec::new();
                if head == 1 && r == 0 {
                    parts.push("firstRow");
                }
                if option("lastRow") && r + 1 == rows.len() {
                    parts.push("lastRow");
                }
                if option("firstCol") && c == 0 {
                    parts.push("firstCol");
                }
                if option("lastCol") && c + 1 == cells.len() {
                    parts.push("lastCol");
                }
                if option("bandRow") && r >= head {
                    parts.push(if (r - head) % 2 == 0 {
                        "band1H"
                    } else {
                        "band2H"
                    });
                }
                if option("bandCol") {
                    let first = usize::from(option("firstCol"));
                    parts.push(if (c + first) % 2 == 0 {
                        "band1V"
                    } else {
                        "band2V"
                    });
                }
                parts.push("wholeTbl");
                let edges = [r == 0, c == 0, r + 1 == rows.len(), c + 1 == cells.len()];
                let looks = style.as_ref().map(|s| s.cell(&self.palette, &parts, edges));
                self.cell(*cell, looks.unwrap_or_default(), links);
            }
            self.html.push_str("</tr>");
        }
        self.html.push_str("</table>");
    }

    fn cell(&mut self, cell: N<'a>, looks: CellLooks, links: &'a Links) {
        let properties = child(cell, "tcPr");
        let count = |name| number(cell, name).unwrap_or(1.0).clamp(1.0, 1000.0);
        let _ = write!(
            self.html,
            "<td colspan=\"{}\" rowspan=\"{}\" style=\"",
            count("gridSpan"),
            count("rowSpan")
        );
        let own = properties.and_then(|p| match child(p, "noFill") {
            Some(_) => Some(None),
            None => self.palette.of_fill(p, None).map(Some),
        });
        if let Some(fill) = own.unwrap_or(looks.fill) {
            let _ = write!(self.html, "background:{};", fill.css());
        }
        for (side, name, style) in [
            ("top", "lnT", looks.lines[0]),
            ("left", "lnL", looks.lines[1]),
            ("bottom", "lnB", looks.lines[2]),
            ("right", "lnR", looks.lines[3]),
        ] {
            let own = properties.and_then(|p| child(p, name));
            let line = match own {
                Some(line) if child(line, "noFill").is_some() => None,
                Some(line) => {
                    let colour = self.palette.of_fill(line, None);
                    colour.map(|c| (c, number(line, "w").unwrap_or(12_700.0) / EMU))
                }
                None => style,
            };
            if let Some((colour, width)) = line {
                let width = tidy(width.clamp(0.5, 50.0));
                let _ = write!(self.html, "border-{side}:{width}px solid {};", colour.css());
            }
        }
        let inset = |name, usual: f64| {
            let value = properties.and_then(|p| number(p, name));
            tidy(value.unwrap_or(usual) / EMU)
        };
        let anchor = match properties.and_then(|p| attr(p, "anchor")) {
            Some("ctr") => "middle",
            Some("b") => "bottom",
            _ => "top",
        };
        let _ = write!(
            self.html,
            "padding:{}px {}px {}px {}px;vertical-align:{anchor};white-space:pre-wrap;\
             overflow-wrap:break-word\">",
            inset("marT", 45_720.0),
            inset("marR", 91_440.0),
            inset("marB", 45_720.0),
            inset("marL", 91_440.0)
        );
        if let Some(body) = child(cell, "txBody") {
            let base = Base {
                colour: looks.colour,
                bold: looks.bold,
            };
            self.paragraphs(body, &[body], None, &base, links, 1.0, 0.0);
        }
        self.html.push_str("</td>");
    }
}

type Line = Option<(Colour, f64)>;

#[derive(Default)]
struct CellLooks {
    fill: Option<Colour>,
    colour: Option<Colour>,
    bold: bool,
    /// Top, left, bottom, right.
    lines: [Line; 4],
}

struct StyleOf<'a, 'i>(Node<'a, 'i>);

impl StyleOf<'_, '_> {
    /// `parts` of the style from the most particular to the most general. `edges` says where the
    /// cell touches the edge of the table: top, left, bottom, right.
    fn cell(&self, palette: &Palette, parts: &[&str], edges: [bool; 4]) -> CellLooks {
        let mut looks = CellLooks::default();
        let parts: Vec<Node> = parts.iter().filter_map(|p| child(self.0, p)).collect();
        for part in &parts {
            if let Some(text) = child(*part, "tcTxStyle") {
                looks.colour = looks.colour.or_else(|| palette.within(text, None));
                looks.bold |= attr(text, "b") == Some("on");
            }
            let Some(style) = child(*part, "tcStyle") else {
                continue;
            };
            let fill = child(style, "fill");
            looks.fill = looks.fill.or_else(|| palette.of_fill(fill?, None));
            let fill = child(style, "fillRef");
            looks.fill = looks.fill.or_else(|| palette.within(fill?, None));
        }
        let inside = ["insideH", "insideV", "insideH", "insideV"];
        for (index, name) in ["top", "left", "bottom", "right"].into_iter().enumerate() {
            looks.lines[index] = parts.iter().enumerate().find_map(|(at, part)| {
                let borders = below(*part, &["tcStyle", "tcBdr"])?;
                // For the whole table, the outer names mean the outer edges.
                let outer = at + 1 < parts.len() || edges[index];
                let side = child(borders, if outer { name } else { inside[index] })?;
                if let Some(line) = child(side, "ln") {
                    let colour = palette.of_fill(line, None)?;
                    return Some((colour, number(line, "w").unwrap_or(12_700.0) / EMU));
                }
                let by = child(side, "lnRef").filter(|r| number(*r, "idx") != Some(0.0))?;
                Some((palette.within(by, None)?, 1.0))
            });
        }
        looks
    }
}

const USUAL_TABLE_ID: &str = "{5C22544A-7EE6-4342-B048-85BDC9FD1C3A}";
/// "Medium Style 2 - Accent 1".
const USUAL_TABLE: &str = r#"<s><wholeTbl><tcTxStyle><schemeClr val="dk1"/></tcTxStyle><tcStyle><tcBdr>
<left><ln w="12700"><solidFill><schemeClr val="lt1"/></solidFill></ln></left>
<right><ln w="12700"><solidFill><schemeClr val="lt1"/></solidFill></ln></right>
<top><ln w="12700"><solidFill><schemeClr val="lt1"/></solidFill></ln></top>
<bottom><ln w="12700"><solidFill><schemeClr val="lt1"/></solidFill></ln></bottom>
<insideH><ln w="12700"><solidFill><schemeClr val="lt1"/></solidFill></ln></insideH>
<insideV><ln w="12700"><solidFill><schemeClr val="lt1"/></solidFill></ln></insideV></tcBdr>
<fill><solidFill><schemeClr val="accent1"><tint val="20000"/></schemeClr></solidFill></fill></tcStyle></wholeTbl>
<band1H><tcStyle><fill><solidFill><schemeClr val="accent1"><tint val="40000"/></schemeClr></solidFill></fill></tcStyle></band1H>
<band1V><tcStyle><fill><solidFill><schemeClr val="accent1"><tint val="40000"/></schemeClr></solidFill></fill></tcStyle></band1V>
<lastCol><tcTxStyle b="on"><schemeClr val="lt1"/></tcTxStyle><tcStyle><fill><solidFill><schemeClr val="accent1"/></solidFill></fill></tcStyle></lastCol>
<firstCol><tcTxStyle b="on"><schemeClr val="lt1"/></tcTxStyle><tcStyle><fill><solidFill><schemeClr val="accent1"/></solidFill></fill></tcStyle></firstCol>
<lastRow><tcTxStyle b="on"><schemeClr val="lt1"/></tcTxStyle><tcStyle><tcBdr><top><ln w="38100"><solidFill><schemeClr val="lt1"/></solidFill></ln></top></tcBdr>
<fill><solidFill><schemeClr val="accent1"/></solidFill></fill></tcStyle></lastRow>
<firstRow><tcTxStyle b="on"><schemeClr val="lt1"/></tcTxStyle><tcStyle><tcBdr><bottom><ln w="38100"><solidFill><schemeClr val="lt1"/></solidFill></ln></bottom></tcBdr>
<fill><solidFill><schemeClr val="accent1"/></solidFill></fill></tcStyle></firstRow></s>"#;

/// Office's own fonts are missing on most machines. Their usual replacement is wider, so lines would
/// break elsewhere and texts leave their shapes.
const STAND_INS: [(&str, &str, &str, u32); 6] = [
    ("Calibri", "Carlito", "Arial", 91),
    ("Calibri Light", "Carlito", "Arial", 91),
    ("Aptos", "Arial", "Arial", 97),
    ("Aptos Display", "Arial", "Arial", 95),
    ("Cambria", "Caladea", "Times New Roman", 106),
    ("Segoe UI", "Arial", "Arial", 98),
];

fn stand_ins() -> String {
    let mut css = String::new();
    for (name, best, other, percent) in STAND_INS {
        // The browser does not make a bold font out of such a one by itself.
        for (weight, cut) in [("normal", ""), ("bold", " Bold")] {
            let _ = write!(
                css,
                "@font-face{{font-family:'{name} stand-in';font-weight:{weight};\
                 src:local('{best}{cut}'),local('{other}{cut}');size-adjust:{percent}%}}"
            );
        }
    }
    css
}

/// The place for content that a shape, picture or table fills.
fn place<'a>(node: N<'a>) -> Option<N<'a>> {
    let mut parts = node.children().filter(|n| n.is_element());
    parts.find_map(|n| below(n, &["nvPr", "ph"]))
}

fn frame(xfrm: Node, space: Space) -> Option<Frame> {
    let (off, ext) = (child(xfrm, "off")?, child(xfrm, "ext")?);
    let get = |node, name| number(node, name).map(|n| n.clamp(-1e11, 1e11));
    let (sx, sy) = space.scale;
    Some(Frame {
        x: (get(off, "x")? - space.origin.0) * sx,
        y: (get(off, "y")? - space.origin.1) * sy,
        w: (get(ext, "cx")? * sx).max(0.0),
        h: (get(ext, "cy")? * sy).max(0.0),
        turn: number(xfrm, "rot").unwrap_or(0.0) / 60_000.0,
        flip: (switched(xfrm, "flipH"), switched(xfrm, "flipV")),
    })
}

fn switched(node: Node, name: &str) -> bool {
    matches!(attr(node, name), Some("1" | "true"))
}

fn sign(mirrored: bool) -> i8 {
    if mirrored {
        -1
    } else {
        1
    }
}

fn safe(text: &str) -> String {
    let mut safe = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '<' => safe.push_str("&lt;"),
            '&' => safe.push_str("&amp;"),
            // PowerPoint's line break within a run.
            '\u{b}' => safe.push_str("<br>"),
            c if c.is_control() && c != '\t' && c != '\n' => {}
            c => safe.push(c),
        }
    }
    safe
}

/// Marks from fonts that consist of symbols, which other fonts show as letters.
fn symbol(text: &str, font: &str) -> String {
    if !font.starts_with("Wingdings") && font != "Symbol" {
        return one_line(text);
    }
    let code = text.chars().next().map_or(0, |c| u32::from(c) & 0xff);
    match code {
        0xa7 | 0x6e => "▪",
        0xfc => "✓",
        0xfb => "✗",
        0xd8 => "➢",
        0x71 => "❑",
        0x76 => "❖",
        0xe0 | 0xf0 => "→",
        0x2d if font == "Symbol" => "−",
        _ => "•",
    }
    .into()
}

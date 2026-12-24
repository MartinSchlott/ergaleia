//! Colours of Office drawings: named by a theme, then changed step by step.

use super::office::{attr, child, is, number};
use roxmltree::Node;
use std::collections::HashMap;

/// Parts of red, green, blue and opacity, from 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Colour(pub [f64; 4]);

impl Colour {
    fn hex(text: &str) -> Option<Self> {
        let value = u32::from_str_radix(text, 16).ok()?;
        let part = |shift: u32| f64::from((value >> shift) & 0xff) / 255.0;
        (text.len() == 6).then(|| Self([part(16), part(8), part(0), 1.0]))
    }

    pub fn css(&self) -> String {
        let [r, g, b, a] = self.0.map(|p| p.clamp(0.0, 1.0));
        let whole = |p: f64| (p * 255.0).round() as u8;
        format!("rgba({},{},{},{a:.3})", whole(r), whole(g), whole(b))
    }
}

/// The colours of a theme, and which of them a slide means by "text" and "background".
#[derive(Default)]
pub(super) struct Palette {
    pub scheme: HashMap<String, Colour>,
    pub names: HashMap<String, String>,
}

impl Palette {
    pub fn read_scheme(&mut self, theme: Node) {
        let Some(scheme) = theme.descendants().find(|n| is(*n, "clrScheme")) else {
            return;
        };
        for slot in scheme.children().filter(|n| n.is_element()) {
            if let Some(colour) = self.within(slot, None) {
                self.scheme.insert(slot.tag_name().name().into(), colour);
            }
        }
    }

    pub fn read_names(&mut self, map: Node) {
        for a in map.attributes() {
            self.names.insert(a.name().into(), a.value().into());
        }
    }

    pub fn named(&self, name: &str) -> Option<Colour> {
        let slot = self.names.get(name).map_or(name, String::as_str);
        let usual = match slot {
            "tx1" => "dk1",
            "bg1" => "lt1",
            "tx2" => "dk2",
            "bg2" => "lt2",
            slot => slot,
        };
        self.scheme.get(usual).copied()
    }

    /// The first colour below `parent`. `own` is what a theme's drawing calls "the colour of the
    /// shape".
    pub fn within(&self, parent: Node, own: Option<Colour>) -> Option<Colour> {
        parent.children().find_map(|n| self.read(n, own))
    }

    fn read(&self, node: Node, own: Option<Colour>) -> Option<Colour> {
        let value = attr(node, "val").unwrap_or_default();
        let part = |name| number(node, name).unwrap_or(0.0) / 100_000.0;
        let mut colour = match node.tag_name().name() {
            "srgbClr" => Colour::hex(value)?,
            "sysClr" => attr(node, "lastClr").and_then(Colour::hex).or_else(|| {
                Colour::hex(if value == "window" {
                    "FFFFFF"
                } else {
                    "000000"
                })
            })?,
            "schemeClr" if value == "phClr" => own?,
            "schemeClr" => self.named(value)?,
            "scrgbClr" => Colour([gamma(part("r")), gamma(part("g")), gamma(part("b")), 1.0]),
            "hslClr" => {
                let hue = number(node, "hue").unwrap_or(0.0) / 21_600_000.0;
                rgb([hue, part("sat"), part("lum")], 1.0)
            }
            "prstClr" => preset(value)?,
            _ => return None,
        };
        for change in node.children().filter(|n| n.is_element()) {
            let by = number(change, "val").unwrap_or(0.0) / 100_000.0;
            let mut hsl = hsl(colour);
            let a = colour.0[3];
            let linear = |f: &dyn Fn(f64) -> f64| {
                let [r, g, b, _] = colour.0.map(|p| gamma(f(degamma(p))));
                Colour([r, g, b, a])
            };
            colour = match change.tag_name().name() {
                "alpha" => with_alpha(colour, by),
                "alphaMod" => with_alpha(colour, a * by),
                "alphaOff" => with_alpha(colour, a + by),
                "tint" => linear(&|p| p * by + 1.0 - by),
                "shade" => linear(&|p| p * by),
                "gray" => {
                    let [r, g, b, _] = colour.0;
                    let grey = 0.299 * r + 0.587 * g + 0.114 * b;
                    Colour([grey, grey, grey, a])
                }
                "inv" => {
                    let [r, g, b, _] = colour.0;
                    Colour([1.0 - r, 1.0 - g, 1.0 - b, a])
                }
                name => {
                    match name {
                        "lum" => hsl[2] = by,
                        "lumMod" => hsl[2] *= by,
                        "lumOff" => hsl[2] += by,
                        "sat" => hsl[1] = by,
                        "satMod" => hsl[1] *= by,
                        "satOff" => hsl[1] += by,
                        "hueMod" => hsl[0] *= by,
                        "hueOff" => hsl[0] += by * 100_000.0 / 21_600_000.0,
                        _ => continue,
                    }
                    rgb(hsl, a)
                }
            };
        }
        Some(colour)
    }

    /// The colour of a fill, also for places where only one is possible.
    pub fn of_fill(&self, parent: Node, own: Option<Colour>) -> Option<Colour> {
        if let Some(fill) = child(parent, "solidFill") {
            return self.within(fill, own);
        }
        let stops = child(child(parent, "gradFill")?, "gsLst")?;
        let stop = stops.children().find(|n| is(*n, "gs"))?;
        self.within(stop, own)
    }
}

fn with_alpha(Colour([r, g, b, _]): Colour, a: f64) -> Colour {
    Colour([r, g, b, a.clamp(0.0, 1.0)])
}

fn gamma(p: f64) -> f64 {
    let p = p.clamp(0.0, 1.0);
    if p <= 0.003_130_8 {
        p * 12.92
    } else {
        1.055 * p.powf(1.0 / 2.4) - 0.055
    }
}

fn degamma(p: f64) -> f64 {
    if p <= 0.040_45 {
        p / 12.92
    } else {
        ((p + 0.055) / 1.055).powf(2.4)
    }
}

fn hsl(Colour([r, g, b, _]): Colour) -> [f64; 3] {
    let (high, low) = (r.max(g).max(b), r.min(g).min(b));
    let (light, range) = ((high + low) / 2.0, high - low);
    if range < 1e-9 {
        return [0.0, 0.0, light];
    }
    let hue = if high == r {
        ((g - b) / range).rem_euclid(6.0)
    } else if high == g {
        (b - r) / range + 2.0
    } else {
        (r - g) / range + 4.0
    };
    let saturation = range / (1.0 - (2.0 * light - 1.0).abs()).max(1e-9);
    [hue / 6.0, saturation, light]
}

fn rgb([hue, saturation, light]: [f64; 3], a: f64) -> Colour {
    let (saturation, light) = (saturation.clamp(0.0, 1.0), light.clamp(0.0, 1.0));
    let reach = saturation * light.min(1.0 - light);
    let part = |n: f64| {
        let k = (n + hue * 12.0).rem_euclid(12.0);
        light - reach * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)
    };
    Colour([part(0.0), part(8.0), part(4.0), a])
}

/// The names are nearly never used; these are the ones that programs write.
fn preset(name: &str) -> Option<Colour> {
    Colour::hex(match name {
        "black" => "000000",
        "white" => "FFFFFF",
        "red" => "FF0000",
        "green" => "008000",
        "lime" => "00FF00",
        "blue" => "0000FF",
        "yellow" => "FFFF00",
        "orange" => "FFA500",
        "purple" => "800080",
        "cyan" | "aqua" => "00FFFF",
        "magenta" | "fuchsia" => "FF00FF",
        "gray" | "grey" => "808080",
        "ltGray" | "lightGray" => "D3D3D3",
        "dkGray" | "darkGray" => "A9A9A9",
        "silver" => "C0C0C0",
        "navy" => "000080",
        "dkBlue" | "darkBlue" => "00008B",
        "dkRed" | "darkRed" => "8B0000",
        "dkGreen" | "darkGreen" => "006400",
        "brown" => "A52A2A",
        "teal" => "008080",
        "maroon" => "800000",
        "olive" => "808000",
        "pink" => "FFC0CB",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_are_changed_like_in_office() {
        let xml = "<a><schemeClr val=\"accent1\"><lumMod val=\"40000\"/><lumOff val=\"60000\"/>\
                   </schemeClr></a>";
        let doc = roxmltree::Document::parse(xml).unwrap();
        let mut palette = Palette::default();
        let blue = Colour::hex("4472C4").unwrap();
        palette.scheme.insert("accent1".into(), blue);
        let found = palette.within(doc.root_element(), None).unwrap();
        // Office calls it "Blue, Accent 1, Lighter 60%" and shows B4C7E7.
        assert_eq!(found.css(), "rgba(180,199,231,1.000)");
    }
}

//! Outlines of shapes as SVG paths.

use super::office::{attr, child, is, number};
use roxmltree::Node;
use std::collections::HashMap;
use std::f64::consts::{PI, TAU};
use std::fmt::Write;

/// One part of an outline.
pub(super) struct Outline {
    pub path: String,
    pub filled: bool,
    pub stroked: bool,
}

#[derive(Default)]
struct Pen {
    path: String,
    at: (f64, f64),
}

impl Pen {
    fn go(&mut self, command: char, points: &[(f64, f64)]) {
        self.path.push(command);
        for (x, y) in points {
            let _ = write!(self.path, "{} {} ", tidy(*x), tidy(*y));
            self.at = (*x, *y);
        }
    }

    fn close(&mut self) {
        self.path.push('Z');
    }

    /// Angles are in radians, clockwise from the right, as seen on the ellipse.
    fn arc(&mut self, rx: f64, ry: f64, start: f64, sweep: f64) {
        let sweep = sweep.clamp(-TAU, TAU);
        let on_circle = |a: f64| {
            let turns = (a / TAU).floor() * TAU;
            let a = a - turns;
            let t = (rx * a.sin()).atan2(ry * a.cos());
            turns + if t < 0.0 { t + TAU } else { t }
        };
        let (from, to) = (on_circle(start), on_circle(start + sweep));
        let (cx, cy) = (self.at.0 - rx * from.cos(), self.at.1 - ry * from.sin());
        // Half circles and more are ambiguous in SVG.
        for step in 1..=4 {
            let t = from + (to - from) * f64::from(step) / 4.0;
            let end = (cx + rx * t.cos(), cy + ry * t.sin());
            let side = u8::from(sweep > 0.0);
            let (rx, ry) = (tidy(rx.abs()), tidy(ry.abs()));
            let _ = write!(self.path, "A{rx} {ry} 0 0 {side} ");
            let _ = write!(self.path, "{} {} ", tidy(end.0), tidy(end.1));
            self.at = end;
        }
    }
}

/// Numbers come from the file and may be absurd.
pub(super) fn tidy(n: f64) -> f64 {
    if n.is_finite() {
        // Adding zero turns -0 into 0.
        (n.clamp(-1e6, 1e6) * 100.0).round() / 100.0 + 0.0
    } else {
        0.0
    }
}

fn polygon(points: &[(f64, f64)]) -> String {
    let mut pen = Pen::default();
    pen.go('M', &points[..1]);
    pen.go('L', &points[1..]);
    pen.close();
    pen.path
}

/// How far text stays away from the edges of the shape: left, top, right, bottom.
pub(super) fn text_inset(name: &str, w: f64, h: f64) -> [f64; 4] {
    match name {
        "ellipse" | "flowChartConnector" | "donut" | "wedgeEllipseCallout" | "cloud" => {
            let share = 0.146;
            [w * share, h * share, w * share, h * share]
        }
        "roundRect" | "wedgeRoundRectCallout" => [w.min(h) * 0.049; 4],
        "triangle" => [w / 4.0, h / 2.0, w / 4.0, 0.0],
        "rtTriangle" => [w / 12.0, h * 7.0 / 12.0, w * 5.0 / 12.0, h / 12.0],
        "diamond" | "flowChartDecision" => [w / 4.0, h / 4.0, w / 4.0, h / 4.0],
        "chevron" if w > h => [h / 2.0, 0.0, h / 2.0, 0.0],
        "homePlate" => [0.0, 0.0, w.min(h) / 4.0, 0.0],
        "can" => [0.0, w.min(h) / 4.0, 0.0, 0.0],
        _ => [0.0; 4],
    }
}

/// `None` for a shape that we do not know.
pub(super) fn preset(geometry: Node, w: f64, h: f64) -> Option<Vec<Outline>> {
    let name = attr(geometry, "prst").unwrap_or("rect");
    let s = w.min(h);
    // `usual` is in hundred thousandths, like the file.
    let adjusted = |wanted: &str, usual: f64| {
        let list = child(geometry, "avLst");
        let guides = list.into_iter().flat_map(|l| l.children());
        let mut guides = guides.filter(|g| attr(*g, "name") == Some(wanted));
        let value = guides.next().and_then(|g| attr(g, "fmla"));
        let value = value.and_then(|v| v.strip_prefix("val ")?.trim().parse::<f64>().ok());
        value.unwrap_or(usual) / 100_000.0
    };
    let first = |usual: f64| {
        let list = child(geometry, "avLst");
        let single = list.is_none_or(|l| {
            !l.children()
                .any(|g| is(g, "gd") && attr(g, "name") == Some("adj1"))
        });
        adjusted(if single { "adj" } else { "adj1" }, usual)
    };
    let one = |path: String| {
        Some(vec![Outline {
            path,
            filled: true,
            stroked: true,
        }])
    };
    let open = |path: String| {
        Some(vec![Outline {
            path,
            filled: false,
            stroked: true,
        }])
    };
    let mut pen = Pen::default();
    match name {
        "rect" | "flowChartProcess" | "actionButtonBlank" | "bevel" => {
            one(polygon(&[(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)]))
        }
        "roundRect" | "flowChartAlternateProcess" | "flowChartTerminator" => {
            let r = match name {
                "flowChartTerminator" => s / 2.0,
                _ => s * first(16_667.0).clamp(0.0, 0.5),
            };
            one(rounded(w, h, [r; 4]))
        }
        "round1Rect" => one(rounded(
            w,
            h,
            [0.0, s * first(16_667.0).clamp(0.0, 0.5), 0.0, 0.0],
        )),
        "round2SameRect" | "round2DiagRect" => {
            let a = s * adjusted("adj1", 16_667.0).clamp(0.0, 0.5);
            let b = s * adjusted("adj2", 0.0).clamp(0.0, 0.5);
            one(match name {
                "round2SameRect" => rounded(w, h, [a, a, b, b]),
                _ => rounded(w, h, [a, b, a, b]),
            })
        }
        "snip1Rect" | "snip2SameRect" | "snip2DiagRect" => {
            let a = s * first(16_667.0).clamp(0.0, 0.5);
            let (tl, br) = match name {
                "snip1Rect" => (0.0, 0.0),
                "snip2SameRect" => (a, 0.0),
                _ => (0.0, 0.0),
            };
            let bl = if name == "snip2DiagRect" { a } else { 0.0 };
            one(polygon(&[
                (0.0, tl),
                (tl, 0.0),
                (w - a, 0.0),
                (w, a),
                (w, h - br),
                (w - br, h),
                (bl, h),
                (0.0, h - bl),
            ]))
        }
        "ellipse" | "flowChartConnector" | "wedgeEllipseCallout" => {
            pen.go('M', &[(0.0, h / 2.0)]);
            pen.arc(w / 2.0, h / 2.0, PI, TAU);
            pen.close();
            if name == "wedgeEllipseCallout" {
                let tip = tip(&adjusted, w, h);
                let angle = ((tip.1 - h / 2.0) / h).atan2((tip.0 - w / 2.0) / w);
                let foot = |a: f64| (w / 2.0 * (1.0 + a.cos()), h / 2.0 * (1.0 + a.sin()));
                pen.path = String::new();
                pen.go('M', &[tip]);
                pen.go('L', &[foot(angle + 0.2)]);
                let start = (h * (angle + 0.2).sin()).atan2(w * (angle + 0.2).cos());
                pen.arc(w / 2.0, h / 2.0, start, TAU - 0.4);
                pen.close();
            }
            one(pen.path)
        }
        "triangle" | "flowChartExtract" => {
            let top = w * first(50_000.0).clamp(0.0, 1.0);
            one(polygon(&[(0.0, h), (top, 0.0), (w, h)]))
        }
        "flowChartMerge" => one(polygon(&[(0.0, 0.0), (w, 0.0), (w / 2.0, h)])),
        "rtTriangle" => one(polygon(&[(0.0, h), (0.0, 0.0), (w, h)])),
        "diamond" | "flowChartDecision" => one(polygon(&[
            (0.0, h / 2.0),
            (w / 2.0, 0.0),
            (w, h / 2.0),
            (w / 2.0, h),
        ])),
        "parallelogram" | "flowChartInputOutput" => {
            let x = match name {
                "parallelogram" => (s * first(25_000.0)).clamp(0.0, w),
                _ => w / 5.0,
            };
            one(polygon(&[(0.0, h), (x, 0.0), (w, 0.0), (w - x, h)]))
        }
        "trapezoid" => {
            let x = (s * first(25_000.0)).clamp(0.0, w / 2.0);
            one(polygon(&[(0.0, h), (x, 0.0), (w - x, 0.0), (w, h)]))
        }
        "flowChartManualOperation" => {
            one(polygon(&[(0.0, 0.0), (w, 0.0), (w * 0.8, h), (w * 0.2, h)]))
        }
        "pentagon" | "heptagon" | "decagon" | "dodecagon" => {
            let corners = match name {
                "pentagon" => 5,
                "heptagon" => 7,
                "decagon" => 10,
                _ => 12,
            };
            one(regular(corners, w, h))
        }
        "hexagon" | "flowChartPreparation" => {
            let x = match name {
                "hexagon" => (s * first(25_000.0)).clamp(0.0, w / 2.0),
                _ => w / 5.0,
            };
            one(polygon(&[
                (0.0, h / 2.0),
                (x, 0.0),
                (w - x, 0.0),
                (w, h / 2.0),
                (w - x, h),
                (x, h),
            ]))
        }
        "octagon" => {
            let a = s * first(29_289.0).clamp(0.0, 0.5);
            one(polygon(&[
                (0.0, a),
                (a, 0.0),
                (w - a, 0.0),
                (w, a),
                (w, h - a),
                (w - a, h),
                (a, h),
                (0.0, h - a),
            ]))
        }
        "homePlate" => {
            let x = (s * first(50_000.0)).clamp(0.0, w);
            one(polygon(&[
                (0.0, 0.0),
                (w - x, 0.0),
                (w, h / 2.0),
                (w - x, h),
                (0.0, h),
            ]))
        }
        "chevron" => {
            let x = (s * first(50_000.0)).clamp(0.0, w);
            one(polygon(&[
                (0.0, 0.0),
                (w - x, 0.0),
                (w, h / 2.0),
                (w - x, h),
                (0.0, h),
                (x, h / 2.0),
            ]))
        }
        "rightArrow" | "leftArrow" | "upArrow" | "downArrow" | "leftRightArrow" | "upDownArrow"
        | "notchedRightArrow" => {
            let upright = matches!(name, "upArrow" | "downArrow" | "upDownArrow");
            // Drawn to the right, then turned.
            let (long, wide) = if upright { (h, w) } else { (w, h) };
            let both = matches!(name, "leftRightArrow" | "upDownArrow");
            let half = wide * adjusted("adj1", 50_000.0).clamp(0.0, 1.0) / 2.0;
            let most = if both { long / 2.0 } else { long };
            let head = (s * adjusted("adj2", 50_000.0)).clamp(0.0, most);
            let middle = wide / 2.0;
            let mut points = vec![
                (long - head, middle - half),
                (long - head, 0.0),
                (long, middle),
                (long - head, wide),
                (long - head, middle + half),
            ];
            if both {
                points.extend([
                    (head, middle + half),
                    (head, wide),
                    (0.0, middle),
                    (head, 0.0),
                    (head, middle - half),
                ]);
            } else {
                points.push((0.0, middle + half));
                if name == "notchedRightArrow" {
                    points.push((head * half / middle.max(1e-9), middle));
                }
                points.push((0.0, middle - half));
            }
            for (x, y) in &mut points {
                (*x, *y) = match name {
                    "leftArrow" => (long - *x, *y),
                    "downArrow" => (*y, *x),
                    "upArrow" | "upDownArrow" => (*y, long - *x),
                    _ => (*x, *y),
                };
            }
            one(polygon(&points))
        }
        "plus" | "mathPlus" => {
            let (left, top) = match name {
                "plus" => {
                    let a = s * first(25_000.0).clamp(0.0, 0.5);
                    (a, a)
                }
                _ => (w / 2.0 - s * 0.118, h / 2.0 - s * 0.118),
            };
            one(polygon(&[
                (0.0, top),
                (left, top),
                (left, 0.0),
                (w - left, 0.0),
                (w - left, top),
                (w, top),
                (w, h - top),
                (w - left, h - top),
                (w - left, h),
                (left, h),
                (left, h - top),
                (0.0, h - top),
            ]))
        }
        "mathMinus" => one(polygon(&[
            (w * 0.13, h * 0.38),
            (w * 0.87, h * 0.38),
            (w * 0.87, h * 0.62),
            (w * 0.13, h * 0.62),
        ])),
        "star4" | "star5" | "star6" | "star7" | "star8" | "star10" | "star12" | "star16"
        | "star24" | "star32" => {
            let corners: u32 = name[4..].parse().ok()?;
            let usual = match corners {
                4 => 12_500.0,
                5 => 19_098.0,
                6 => 28_868.0,
                7 => 34_601.0,
                10 => 42_533.0,
                _ => 37_500.0,
            };
            let inner = first(usual).clamp(0.0, 0.5) * 2.0;
            let points: Vec<_> = (0..corners * 2)
                .map(|i| {
                    let reach = if i % 2 == 0 { 1.0 } else { inner };
                    on_ellipse(f64::from(i) / f64::from(corners * 2), reach, w, h)
                })
                .collect();
            one(polygon(&points))
        }
        "wedgeRectCallout" | "wedgeRoundRectCallout" => {
            let tip = tip(&adjusted, w, h);
            let (dx, dy) = ((tip.0 - w / 2.0) / w, (tip.1 - h / 2.0) / h);
            // Where the tail begins on the nearest side.
            let near = |along: f64, from: f64| {
                if along < 0.0 {
                    from / 6.0
                } else {
                    from * 7.0 / 12.0
                }
            };
            let (x, y) = (near(dx, w), near(dy, h));
            let mut points = vec![(0.0, 0.0)];
            let (across, sideways) = (dx.abs() <= dy.abs(), dx.abs() > dy.abs());
            if across && dy < 0.0 {
                points.extend([(x, 0.0), tip, (x + w / 4.0, 0.0)]);
            }
            points.push((w, 0.0));
            if sideways && dx > 0.0 {
                points.extend([(w, y), tip, (w, y + h / 4.0)]);
            }
            points.push((w, h));
            if across && dy >= 0.0 {
                points.extend([(x + w / 4.0, h), tip, (x, h)]);
            }
            points.push((0.0, h));
            if sideways && dx <= 0.0 {
                points.extend([(0.0, y + h / 4.0), tip, (0.0, y)]);
            }
            one(polygon(&points))
        }
        "donut" => {
            let edge = s * first(25_000.0).clamp(0.0, 0.5);
            pen.go('M', &[(0.0, h / 2.0)]);
            pen.arc(w / 2.0, h / 2.0, PI, TAU);
            pen.close();
            pen.go('M', &[(edge, h / 2.0)]);
            pen.arc(w / 2.0 - edge, h / 2.0 - edge, PI, -TAU);
            pen.close();
            one(pen.path)
        }
        "frame" => {
            let a = s * first(12_500.0).clamp(0.0, 0.5);
            let outer = polygon(&[(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)]);
            let inner = polygon(&[(a, a), (a, h - a), (w - a, h - a), (w - a, a)]);
            one(outer + &inner)
        }
        "can" | "flowChartMagneticDisk" => {
            let r = match name {
                "can" => (s * first(25_000.0) / 2.0).clamp(0.0, h / 2.0),
                _ => h / 6.0,
            };
            pen.go('M', &[(0.0, r)]);
            pen.arc(w / 2.0, r, PI, PI);
            pen.go('L', &[(w, h - r)]);
            pen.arc(w / 2.0, r, 0.0, PI);
            pen.close();
            let mut lid = Pen::default();
            lid.go('M', &[(w, r)]);
            lid.arc(w / 2.0, r, 0.0, PI);
            let mut parts = one(pen.path)?;
            parts.extend(open(lid.path)?);
            Some(parts)
        }
        "cube" => {
            let a = s * first(25_000.0).clamp(0.0, 1.0);
            let body = polygon(&[
                (0.0, a),
                (a, 0.0),
                (w, 0.0),
                (w, h - a),
                (w - a, h),
                (0.0, h),
            ]);
            let mut edges = Pen::default();
            edges.go('M', &[(0.0, a)]);
            edges.go('L', &[(w - a, a), (w, 0.0)]);
            edges.go('M', &[(w - a, a)]);
            edges.go('L', &[(w - a, h)]);
            let mut parts = one(body)?;
            parts.extend(open(edges.path)?);
            Some(parts)
        }
        "flowChartDocument" => {
            pen.go('M', &[(0.0, 0.0)]);
            pen.go('L', &[(w, 0.0), (w, h * 0.8)]);
            pen.go(
                'C',
                &[(w / 2.0, h * 0.8), (w / 2.0, h * 1.1), (0.0, h * 0.93)],
            );
            pen.close();
            one(pen.path)
        }
        "foldedCorner" => {
            let a = s * first(16_667.0).clamp(0.0, 0.5);
            one(polygon(&[
                (0.0, 0.0),
                (w, 0.0),
                (w, h - a),
                (w - a, h),
                (0.0, h),
            ]))
        }
        "teardrop" => {
            pen.go('M', &[(0.0, h / 2.0)]);
            pen.arc(w / 2.0, h / 2.0, PI, PI / 2.0);
            pen.go('L', &[(w, 0.0), (w, h / 2.0)]);
            pen.arc(w / 2.0, h / 2.0, 0.0, PI);
            pen.close();
            one(pen.path)
        }
        "heart" => {
            pen.go('M', &[(w / 2.0, h / 4.0)]);
            let right = [(w * 0.71, h * -0.33), (w * 1.5, h / 4.0), (w / 2.0, h)];
            pen.go('C', &right);
            let left = [
                (w * -0.5, h / 4.0),
                (w * 0.29, h * -0.33),
                (w / 2.0, h / 4.0),
            ];
            pen.go('C', &left);
            pen.close();
            one(pen.path)
        }
        "arc" | "pie" | "chord" | "blockArc" => {
            let angle =
                |wanted, usual: f64| adjusted(wanted, usual) * 100_000.0 / 10_800_000.0 * PI;
            let (from, to) = match name {
                "arc" => (angle("adj1", 16_200_000.0), angle("adj2", 0.0)),
                "pie" => (angle("adj1", 0.0), angle("adj2", 16_200_000.0)),
                "chord" => (angle("adj1", 2_700_000.0), angle("adj2", 16_200_000.0)),
                _ => (angle("adj1", 10_800_000.0), angle("adj2", 0.0)),
            };
            let mut sweep = (to - from).rem_euclid(TAU);
            if sweep == 0.0 {
                sweep = TAU;
            }
            let (rx, ry) = (w / 2.0, h / 2.0);
            let on = |a: f64, rx: f64, ry: f64| {
                let t = (rx * a.sin()).atan2(ry * a.cos());
                (w / 2.0 + rx * t.cos(), h / 2.0 + ry * t.sin())
            };
            pen.go('M', &[on(from, rx, ry)]);
            pen.arc(rx, ry, from, sweep);
            match name {
                "arc" => return open(pen.path),
                "pie" => pen.go('L', &[(rx, ry)]),
                "blockArc" => {
                    let edge = s * adjusted("adj3", 25_000.0).clamp(0.0, 0.5);
                    let (rx, ry) = (rx - edge, ry - edge);
                    pen.go('L', &[on(to, rx, ry)]);
                    pen.arc(rx, ry, from + sweep, -sweep);
                }
                _ => {}
            }
            pen.close();
            one(pen.path)
        }
        "leftBrace" | "rightBrace" | "leftBracket" | "rightBracket" => {
            let x = |x: f64| if name.starts_with("left") { x } else { w - x };
            let r = (s * first(8_333.0)).clamp(0.0, h / 4.0);
            pen.go('M', &[(x(w), 0.0)]);
            if name.ends_with("Brace") {
                let m = h * adjusted("adj2", 50_000.0).clamp(0.0, 1.0);
                pen.go('Q', &[(x(w / 2.0), 0.0), (x(w / 2.0), r)]);
                pen.go('L', &[(x(w / 2.0), m - r)]);
                pen.go('Q', &[(x(w / 2.0), m), (x(0.0), m)]);
                pen.go('Q', &[(x(w / 2.0), m), (x(w / 2.0), m + r)]);
                pen.go('L', &[(x(w / 2.0), h - r)]);
                pen.go('Q', &[(x(w / 2.0), h), (x(w), h)]);
            } else {
                pen.go('Q', &[(x(0.0), 0.0), (x(0.0), r)]);
                pen.go('L', &[(x(0.0), h - r)]);
                pen.go('Q', &[(x(0.0), h), (x(w), h)]);
            }
            open(pen.path)
        }
        "line" | "straightConnector1" => {
            pen.go('M', &[(0.0, 0.0)]);
            pen.go('L', &[(w, h)]);
            open(pen.path)
        }
        "bentConnector2" => {
            pen.go('M', &[(0.0, 0.0)]);
            pen.go('L', &[(w, 0.0), (w, h)]);
            open(pen.path)
        }
        "bentConnector3" | "bentConnector4" | "bentConnector5" => {
            let x = w * adjusted("adj1", 50_000.0);
            pen.go('M', &[(0.0, 0.0)]);
            match name {
                "bentConnector3" => pen.go('L', &[(x, 0.0), (x, h), (w, h)]),
                "bentConnector4" => {
                    let y = h * adjusted("adj2", 50_000.0);
                    pen.go('L', &[(x, 0.0), (x, y), (w, y), (w, h)]);
                }
                _ => {
                    let y = h * adjusted("adj2", 50_000.0);
                    let z = w * adjusted("adj3", 50_000.0);
                    pen.go('L', &[(x, 0.0), (x, y), (z, y), (z, h), (w, h)]);
                }
            }
            open(pen.path)
        }
        "curvedConnector2" => {
            pen.go('M', &[(0.0, 0.0)]);
            pen.go('C', &[(w / 2.0, 0.0), (w, h / 2.0), (w, h)]);
            open(pen.path)
        }
        "curvedConnector3" | "curvedConnector4" | "curvedConnector5" => {
            let x = w * adjusted("adj1", 50_000.0);
            pen.go('M', &[(0.0, 0.0)]);
            pen.go('Q', &[(x, 0.0), (x, h / 2.0)]);
            pen.go('Q', &[(x, h), (w, h)]);
            open(pen.path)
        }
        _ => None,
    }
}

fn tip(adjusted: &dyn Fn(&str, f64) -> f64, w: f64, h: f64) -> (f64, f64) {
    let (x, y) = (adjusted("adj1", -20_833.0), adjusted("adj2", 62_500.0));
    (w * (0.5 + x), h * (0.5 + y))
}

/// Radii from the upper left, clockwise.
fn rounded(w: f64, h: f64, [tl, tr, br, bl]: [f64; 4]) -> String {
    let mut pen = Pen::default();
    pen.go('M', &[(0.0, tl)]);
    for (r, start, end) in [
        (tl, PI, (w - tr, 0.0)),
        (tr, PI * 1.5, (w, h - br)),
        (br, 0.0, (bl, h)),
        (bl, PI / 2.0, (0.0, tl)),
    ] {
        if r > 0.0 {
            pen.arc(r, r, start, PI / 2.0);
        }
        pen.go('L', &[end]);
    }
    pen.close();
    pen.path
}

/// `turn` is a share of the full circle, from the top.
fn on_ellipse(turn: f64, reach: f64, w: f64, h: f64) -> (f64, f64) {
    let a = turn * TAU;
    let (x, y) = (a.sin() * reach, -a.cos() * reach);
    (w / 2.0 * (1.0 + x), h / 2.0 * (1.0 + y))
}

fn regular(corners: u32, w: f64, h: f64) -> String {
    let point = |i| on_ellipse(f64::from(i) / f64::from(corners), 1.0, 1.0, 1.0);
    let points: Vec<_> = (0..corners).map(point).collect();
    // It fills its frame.
    let range = |of: fn(&(f64, f64)) -> f64| {
        let low = points.iter().map(of).fold(f64::MAX, f64::min);
        let high = points.iter().map(of).fold(f64::MIN, f64::max);
        (low, high - low)
    };
    let ((left, wide), (top, high)) = (range(|p| p.0), range(|p| p.1));
    let points = points.iter();
    let points = points.map(|(x, y)| ((x - left) / wide * w, (y - top) / high * h));
    polygon(&points.collect::<Vec<_>>())
}

/// A shape drawn by hand or converted from another program.
pub(super) fn custom(geometry: Node, w: f64, h: f64) -> Vec<Outline> {
    // Formulas count in the units of the file.
    let mut guides = Guides::new(w * 9525.0, h * 9525.0);
    for list in ["avLst", "gdLst"] {
        for guide in child(geometry, list).into_iter().flat_map(|l| l.children()) {
            if let (Some(name), Some(formula)) = (attr(guide, "name"), attr(guide, "fmla")) {
                let value = guides.formula(formula);
                guides.known.insert(name.into(), value);
            }
        }
    }
    let paths = child(geometry, "pathLst").into_iter();
    let paths = paths.flat_map(|l| l.children()).filter(|n| is(*n, "path"));
    paths
        .map(|path| {
            let scale = |name, real: f64| match number(path, name) {
                Some(own) if own > 0.0 => real / own,
                _ => 1.0 / 9525.0,
            };
            let (sx, sy) = (scale("w", w), scale("h", h));
            let mut pen = Pen::default();
            for step in path.children().filter(|n| n.is_element()) {
                let points = step.children().filter(|n| is(*n, "pt"));
                let value = |n: Node, name| attr(n, name).map_or(0.0, |v| guides.value(v));
                let points: Vec<_> = points
                    .map(|p| (value(p, "x") * sx, value(p, "y") * sy))
                    .collect();
                match step.tag_name().name() {
                    "moveTo" if points.len() == 1 => pen.go('M', &points),
                    // SVG insists on a beginning.
                    _ if pen.path.is_empty() => {}
                    "lnTo" if points.len() == 1 => pen.go('L', &points),
                    "cubicBezTo" if points.len() == 3 => pen.go('C', &points),
                    "quadBezTo" if points.len() == 2 => pen.go('Q', &points),
                    "arcTo" => {
                        let angle = |name| value(step, name) / 10_800_000.0 * PI;
                        let (rx, ry) = (value(step, "wR") * sx, value(step, "hR") * sy);
                        pen.arc(rx, ry, angle("stAng"), angle("swAng"));
                    }
                    "close" => pen.close(),
                    _ => {}
                }
            }
            Outline {
                path: pen.path,
                filled: attr(path, "fill") != Some("none"),
                stroked: !matches!(attr(path, "stroke"), Some("0" | "false")),
            }
        })
        .collect()
}

struct Guides {
    known: HashMap<String, f64>,
}

impl Guides {
    fn new(w: f64, h: f64) -> Self {
        let mut known: HashMap<String, f64> = [
            ("w", w),
            ("h", h),
            ("l", 0.0),
            ("t", 0.0),
            ("r", w),
            ("b", h),
            ("hc", w / 2.0),
            ("vc", h / 2.0),
            ("ss", w.min(h)),
            ("ls", w.max(h)),
            ("cd2", 10_800_000.0),
            ("cd4", 5_400_000.0),
            ("cd8", 2_700_000.0),
            ("3cd4", 16_200_000.0),
            ("3cd8", 8_100_000.0),
            ("5cd8", 13_500_000.0),
            ("7cd8", 18_900_000.0),
        ]
        .map(|(name, value)| (name.to_owned(), value))
        .into();
        for part in [2, 3, 4, 5, 6, 8, 10, 12, 16, 32] {
            for (name, of) in [("wd", w), ("hd", h), ("ssd", w.min(h))] {
                known.insert(format!("{name}{part}"), of / f64::from(part));
            }
        }
        Self { known }
    }

    fn value(&self, text: &str) -> f64 {
        let known = self.known.get(text).copied();
        known.or_else(|| text.parse().ok()).unwrap_or(0.0)
    }

    fn formula(&self, text: &str) -> f64 {
        let mut words = text.split_whitespace();
        let name = words.next().unwrap_or_default();
        let mut next = || words.next().map_or(0.0, |w| self.value(w));
        let (a, b, c) = (next(), next(), next());
        let angle = |a: f64| a / 10_800_000.0 * PI;
        let result = match name {
            "val" => a,
            "*/" => a * b / c,
            "+-" => a + b - c,
            "+/" => (a + b) / c,
            "?:" => {
                if a > 0.0 {
                    b
                } else {
                    c
                }
            }
            "abs" => a.abs(),
            "sqrt" => a.sqrt(),
            "min" => a.min(b),
            "max" => a.max(b),
            "pin" => b.min(c).max(a),
            "mod" => (a * a + b * b + c * c).sqrt(),
            "sin" => a * angle(b).sin(),
            "cos" => a * angle(b).cos(),
            "tan" => a * angle(b).tan(),
            "at2" => b.atan2(a) / PI * 10_800_000.0,
            "cat2" => a * c.atan2(b).cos(),
            "sat2" => a * c.atan2(b).sin(),
            _ => 0.0,
        };
        if result.is_finite() {
            result
        } else {
            0.0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_circle_closes() {
        let doc = roxmltree::Document::parse("<g prst=\"ellipse\"/>").unwrap();
        let parts = preset(doc.root_element(), 100.0, 50.0).unwrap();
        assert_eq!(
            parts[0].path,
            "M0 25 A50 25 0 0 1 50 0 A50 25 0 0 1 100 25 A50 25 0 0 1 50 50 A50 25 0 0 1 0 25 Z"
        );
    }

    #[test]
    fn guides_are_calculated() {
        let mut guides = Guides::new(200.0, 100.0);
        guides.known.insert("a".into(), 30.0);
        assert_eq!(guides.formula("*/ w a 60"), 100.0);
        assert_eq!(guides.formula("pin 0 a 20"), 20.0);
        assert_eq!(guides.formula("*/ 1 1 0"), 0.0);
    }
}

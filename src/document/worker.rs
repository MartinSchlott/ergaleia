//! The part that touches the document. It runs in a process of its own, because documents come
//! from strangers: whatever goes wrong here ends this process and nothing else.

use super::text::{self, Glyph, Line};
use super::{Answer, PageAnswer, Refusal};
use hayro::hayro_interpret::font::{FontQuery, Glyph as Shape, GlyphRun};
use hayro::hayro_interpret::hayro_cmap::{BfString, CidFamily};
use hayro::hayro_interpret::{
    interpret_page, BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image,
    ImageDrawProps, InterpreterCache, InterpreterSettings, InterpreterWarning, SoftMask,
    TransformExt,
};
use hayro::hayro_syntax::{page::Page, DecryptionError, LoadPdfError, Pdf};
use hayro::kurbo::{BezPath, Rect, Shape as _};
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{render, PixmapSettings, RenderCache, RenderSettings};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// A document that needs more is broken or made to do harm. Large scans stay far below.
const MEMORY_LIMIT: u64 = 3 << 30;
/// Drawing instructions may be nested deeply.
const STACK: usize = 256 << 20;

/// `args` are the document, the directory for the results, the wanted pictures and the length
/// of their longer side. The answer goes to standard output as JSON.
pub(super) fn run(args: &[String]) -> Result<(), String> {
    let [file, target, pictures, size] = args else {
        return Err("the document reader is started by Ergaleia itself".into());
    };
    let size: f32 = size.parse().map_err(|_| "bad picture size")?;
    limit_memory();
    let answer = std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(STACK)
            .spawn_scoped(scope, || read(file, Path::new(target), pictures, size))
            .map_err(|e| e.to_string())?
            .join()
            .map_err(|_| "the document could not be processed".to_string())
    })?;
    let answer = match answer {
        Ok(answer) => answer,
        Err(refusal) => Answer {
            refusal: Some(refusal),
            ..Answer::default()
        },
    };
    println!("{}", serde_json::to_string(&answer).expect("plain data"));
    Ok(())
}

fn refuse<T>(message: impl Into<String>, hint: Option<&str>) -> Result<T, Refusal> {
    Err(Refusal {
        message: message.into(),
        hint: hint.map(Into::into),
        ..Refusal::default()
    })
}

fn read(file: &str, target: &Path, pictures: &str, size: f32) -> Result<Answer, Refusal> {
    let failed = |e: std::io::Error| Refusal {
        message: format!("cannot process {file:?}: {e}"),
        ..Refusal::default()
    };
    let data = std::fs::read(file).map_err(failed)?;
    if !data[..data.len().min(1024)]
        .windows(5)
        .any(|w| w == b"%PDF-")
    {
        return refuse(
            format!("{file:?} is not a PDF; other documents cannot be read yet"),
            None,
        );
    }
    let pdf = match Pdf::new(data) {
        Ok(pdf) => pdf,
        Err(LoadPdfError::Decryption(DecryptionError::PasswordProtected)) => {
            return refuse(
                format!("{file:?} is locked with a password"),
                Some("ask for a copy without a password"),
            )
        }
        Err(e) => return refuse(format!("{file:?} is damaged or incomplete: {e}"), None),
    };
    let pages = pdf.pages();
    if pages.is_empty() {
        return refuse(format!("{file:?} has no pages"), None);
    }
    let wanted = wanted(pictures, pages.len())?;

    let warnings: Arc<Mutex<Vec<String>>> = Arc::default();
    let settings = settings(&warnings);
    let mut answer = Answer::default();
    let mut texts: Vec<Vec<Line>> = Vec::new();
    let texts_cache = InterpreterCache::new();
    let mut picture_cache = RenderCache::new();
    std::fs::create_dir_all(target.join("pages")).map_err(failed)?;

    for (index, page) in pages.iter().enumerate() {
        let number = index + 1;
        let (width, height) = page.render_dimensions();
        let sound = width > 0.0 && height > 0.0 && width.is_finite() && height.is_finite();
        let found = sound
            .then(|| protected(|| look(page, (width, height), &texts_cache, &settings)))
            .flatten();
        if found.is_none() {
            note(&warnings, "the text could not be read");
        }
        let mut found = found.unwrap_or_default();
        let lines = text::lines(&found.glyphs);
        let mut result = PageAnswer {
            characters: found
                .glyphs
                .iter()
                .filter(|g| !g.text.trim().is_empty())
                .count(),
            advice: found.advice(&lines, width * height),
            picture: false,
        };
        found.glyphs.clear();

        if wanted.contains(&number) {
            let scale = size / width.max(height);
            let drawn = sound.then(|| {
                protected(|| {
                    let pixmap = PixmapSettings {
                        x_scale: scale.max(1.0 / width),
                        y_scale: scale.max(1.0 / height),
                        bg_color: WHITE,
                    };
                    let page = render(
                        page,
                        &picture_cache,
                        &settings,
                        &RenderSettings::default(),
                        &pixmap,
                    );
                    page.into_png().ok()
                })
            });
            match drawn.flatten().flatten() {
                Some(png) => {
                    let name = format!("pages/{}", super::picture_name(number));
                    std::fs::write(target.join(name), png).map_err(failed)?;
                    result.picture = true;
                }
                None => {
                    // It may be left half filled.
                    picture_cache = RenderCache::new();
                    note(&warnings, "the picture could not be drawn");
                }
            }
        }
        let mut seen: Vec<String> = Vec::new();
        for warning in warnings.lock().unwrap_or_else(|e| e.into_inner()).drain(..) {
            if !seen.contains(&warning) {
                answer.warnings.push(format!("page {number}: {warning}"));
                seen.push(warning);
            }
        }
        answer.pages.push(result);
        texts.push(lines);
    }

    let body = text::body_size(texts.iter().flatten());
    let mut document = String::new();
    for (index, lines) in texts.iter().enumerate() {
        let text = text::markdown(lines, body);
        document.push_str(&format!("<!-- page {} -->\n\n", index + 1));
        if !text.is_empty() {
            document.push_str(&text);
            document.push_str("\n\n");
        }
    }
    std::fs::write(target.join("document.md"), document).map_err(failed)?;
    Ok(answer)
}

fn wanted(pictures: &str, count: usize) -> Result<Vec<usize>, Refusal> {
    let wrong = |message: String| Refusal {
        message,
        request: true,
        ..Refusal::default()
    };
    let wanted: Vec<usize> = match pictures {
        "none" => Vec::new(),
        "all" => (1..=count).collect(),
        list => list.split(',').filter_map(|n| n.parse().ok()).collect(),
    };
    if let Some(page) = wanted.iter().find(|n| **n < 1 || **n > count) {
        return Err(wrong(format!(
            "there is no page {page}; the document has {count}"
        )));
    }
    if wanted.len() > super::MOST_PICTURES {
        return Err(wrong(format!(
            "{count} pages are too many pictures for one job; name at most {} pages",
            super::MOST_PICTURES
        )));
    }
    Ok(wanted)
}

/// A defect in one page must not cost the others.
fn protected<T>(work: impl FnOnce() -> T) -> Option<T> {
    catch_unwind(AssertUnwindSafe(work)).ok()
}

fn note(warnings: &Mutex<Vec<String>>, text: &str) {
    let mut warnings = warnings.lock().unwrap_or_else(|e| e.into_inner());
    warnings.push(text.into());
}

fn settings(warnings: &Arc<Mutex<Vec<String>>>) -> InterpreterSettings {
    let mut settings = InterpreterSettings::default();
    let usual = settings.font_resolver.clone();
    let sink = warnings.clone();
    settings.font_resolver = Arc::new(move |query| {
        if let FontQuery::Fallback(font) = query {
            let family = font.character_collection.as_ref().map(|c| &c.family);
            if matches!(
                family,
                Some(
                    CidFamily::AdobeJapan1
                        | CidFamily::AdobeGB1
                        | CidFamily::AdobeCNS1
                        | CidFamily::AdobeKorea1
                )
            ) {
                note(
                    &sink,
                    "a font for Chinese, Japanese or Korean is not part of the file; the picture \
                     lacks its characters",
                );
            }
        }
        usual(query)
    });
    let sink = warnings.clone();
    settings.warning_sink = Arc::new(move |warning| {
        note(
            &sink,
            match warning {
                InterpreterWarning::UnsupportedFont => "a font could not be used",
                InterpreterWarning::ImageDecodeFailure => "an embedded picture could not be read",
                _ => "a form field or note could not be shown",
            },
        )
    });
    settings
}

fn look<'a>(
    page: &'a Page<'a>,
    (width, height): (f32, f32),
    cache: &InterpreterCache<'a>,
    settings: &InterpreterSettings,
) -> Found {
    let area = Rect::new(0.0, 0.0, width.into(), height.into());
    let transform = page.initial_transform(true).to_kurbo();
    let mut context = Context::new(transform, area, cache, page.xref(), settings.clone());
    let mut found = Found::default();
    interpret_page(page, &mut context, &mut found);
    found
}

/// Collects what is on a page instead of drawing it.
#[derive(Default)]
struct Found {
    glyphs: Vec<Glyph>,
    unknown: usize,
    shapes: usize,
    /// Area of the largest picture.
    picture: f64,
}

impl Found {
    /// Why a reader should look at the page as well.
    fn advice(&self, lines: &[Line], area: f32) -> Option<String> {
        let covered = self.picture / f64::from(area.max(1.0));
        let reason = if lines.is_empty() {
            if self.picture == 0.0 && self.shapes == 0 {
                return None; // Blank.
            }
            "it has no text, probably a scan or a drawing"
        } else if self.unknown * 10 > self.glyphs.len() {
            "many of its characters could not be recognised"
        } else if covered > 0.15 {
            "it contains a large picture"
        } else if text::looks_like_table(lines) {
            "it probably contains a table"
        } else if self.shapes > 60 {
            "it contains drawings"
        } else {
            return None;
        };
        Some(reason.into())
    }
}

impl<'a> Device<'a> for Found {
    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, props: DrawProps<'a>, _: &DrawMode) {
        for glyph in run.glyphs() {
            let place = props.transform * glyph.transform();
            let [a, b, c, d, x, y] = place.as_coeffs();
            // Shapes are given in thousandths of the font size. Characters that are small
            // drawings themselves have a scale of their own.
            let mut size = c.hypot(d) * 1000.0;
            let width = match &**glyph {
                Shape::Outline(shape) => shape.advance_width(),
                Shape::Type3(shape) => {
                    if !(2.0..400.0).contains(&size) {
                        size = 10.0;
                    }
                    shape.advance_width()
                }
            };
            let length = a.hypot(b);
            if !(size > 0.0 && length > 0.0 && x.is_finite() && y.is_finite()) {
                continue;
            }
            let (cos, sin) = (a / length, b / length);
            let start = x * cos + y * sin;
            let width = width.map_or(0.5 * size, |width| f64::from(width) * length);
            let text = match glyph.as_unicode() {
                Some(BfString::Char(c)) => c.to_string(),
                Some(BfString::String(text)) => text,
                None => {
                    self.unknown += 1;
                    '\u{fffd}'.to_string()
                }
            };
            self.glyphs.push(Glyph {
                text,
                start,
                end: start + width.max(0.0),
                baseline: y * cos - x * sin,
                size,
                angle: sin.atan2(cos).to_degrees().round() as i32,
            });
        }
    }

    fn draw_image(&mut self, image: Image<'a, '_>, props: ImageDrawProps<'a>) {
        let size = Rect::new(0.0, 0.0, image.width().into(), image.height().into());
        let area = (props.transform * size.to_path(0.1)).bounding_box().area();
        self.picture = self.picture.max(area);
    }

    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'a>, _: &DrawMode) {
        self.shapes += 1;
    }

    // Backgrounds, rules and the borders of tables.
    fn draw_rect(&mut self, _: &Rect, _: DrawProps<'a>, _: &DrawMode) {}

    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(
        &mut self,
        _: f32,
        _: Option<SoftMask<'a>>,
        _: BlendMode,
        _: bool,
        _: bool,
    ) {
    }
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}
}

/// macOS does not enforce a limit on memory itself, so this process watches its own.
fn limit_memory() {
    std::thread::spawn(|| loop {
        let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
        unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) };
        let unit = if cfg!(target_os = "macos") { 1 } else { 1024 };
        if usage.ru_maxrss as u64 * unit > MEMORY_LIMIT {
            eprintln!("the document needs more memory than a job may use");
            unsafe { libc::_exit(1) };
        }
        std::thread::sleep(Duration::from_millis(20));
    });
}

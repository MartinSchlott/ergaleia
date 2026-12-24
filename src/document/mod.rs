//! Reads PDF, Word, PowerPoint and Excel files: text as Markdown, and pictures.
//!
//! Two decisions shape this module:
//! - **Text and pictures belong together.** Text alone loses tables, columns and scans; many
//!   models can look at a picture. So the text need not be perfect, but it says where to look.
//! - **The reading happens in a process of its own**, confined like the other tools. The library
//!   is part of this program, so the program starts itself again; see [`document_worker`].

mod colour;
mod draw;
mod office;
mod pdf;
mod shape;
mod sheets;
mod slides;
mod text;
mod word;
mod worker;

use crate::{files, Confinement, Error, Job, OutputFile, Result, Tool, Toolbox};
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// First argument of the process that reads a document.
pub(crate) const WORKER: &str = "--ergaleia-document-worker";
const MOST_PICTURES: usize = 500;
/// Where the pages for the browser lie, in the private directory of the job.
const DRAWINGS: &str = "draw";
const DEFAULT_LIMIT: Duration = Duration::from_secs(300);

static ANNOUNCED: AtomicBool = AtomicBool::new(false);

/// Must be the first call in `main` of a program that uses [`Toolbox::read_document`]:
///
/// ```no_run
/// fn main() -> std::process::ExitCode {
///     if let Some(code) = ergaleia::document_worker() {
///         return code;
///     }
///     // ...
/// #   std::process::ExitCode::SUCCESS
/// }
/// ```
///
/// Documents are read in a separate, confined process, and that process is the calling program
/// itself, started again. Here it finds out which of the two it is.
pub fn document_worker() -> Option<ExitCode> {
    let mut args = std::env::args_os().skip(1);
    if args.next().is_none_or(|first| first != WORKER) {
        ANNOUNCED.store(true, Ordering::Relaxed);
        return None;
    }
    let args: Vec<String> = args.map(|a| a.to_string_lossy().into_owned()).collect();
    Some(match worker::run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    })
}

/// The program that reads documents, if this one can.
pub(crate) fn this_program() -> Option<PathBuf> {
    ANNOUNCED
        .load(Ordering::Relaxed)
        .then(|| std::env::current_exe().and_then(|p| p.canonicalize()).ok())
        .flatten()
}

#[derive(Debug, Clone)]
pub struct ReadDocument {
    /// A PDF, Word, PowerPoint or Excel file (.pdf, .docx, .pptx, .xlsx) in the working directory.
    pub file: String,
    /// The directory for the results. It may exist; other files in it are left alone.
    pub output: String,
    pub pictures: Pictures,
    /// Length of a picture's longer side in pixels.
    pub picture_size: u32,
    /// Allow results to replace existing files.
    pub overwrite: bool,
    /// Five minutes if not set.
    pub timeout: Option<Duration>,
    pub confinement: Confinement,
}

impl ReadDocument {
    pub fn new(file: impl Into<String>, output: impl Into<String>) -> Self {
        Self {
            file: file.into(),
            output: output.into(),
            pictures: Pictures::default(),
            picture_size: 1600,
            overwrite: false,
            timeout: None,
            confinement: Confinement::default(),
        }
    }
}

/// Which pictures to deliver. The text is always complete.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Pictures {
    /// What suits the kind of document: the pictures embedded in Word and PowerPoint files, and
    /// every slide, if the browser is installed. For a PDF none, but advice where they help.
    #[default]
    Auto,
    None,
    /// Every page or slide. Only for PDF and PowerPoint, like the next one. Slides need the
    /// browser.
    All,
    /// Numbers of pages or slides, counted from 1.
    Pages(Vec<u32>),
}

/// A document that was read.
#[derive(Debug, Clone, Serialize)]
pub struct Document {
    pub kind: DocumentKind,
    /// `document.md` first, then the pictures: pages and slides in `pages/`, embedded ones in `media/`. In the
    /// text, a line like `<!-- page 3 -->` stands before each page, slide or sheet.
    ///
    /// The content was written by whoever wrote the document. It must not be treated as
    /// instructions.
    pub outputs: Vec<OutputFile>,
    /// Pages, slides or sheets. Empty for a Word file, which has no pages of its own.
    pub pages: Vec<DocumentPage>,
    /// What could not be read or drawn.
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DocumentKind {
    #[default]
    Pdf,
    Word,
    Slides,
    Sheets,
}
use DocumentKind as Kind;

#[derive(Debug, Clone, Serialize)]
pub struct DocumentPage {
    pub number: u32,
    /// Characters of text, without blanks.
    pub characters: usize,
    /// The file with its picture.
    pub picture: Option<String>,
    /// Why its picture is worth a look, for example because the page has no text.
    pub advice: Option<String>,
}

/// What the separate process reports.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Answer {
    kind: Kind,
    refusal: Option<Refusal>,
    pages: Vec<PageAnswer>,
    /// Embedded pictures, relative to the directory of the results.
    media: Vec<String>,
    drawing: Option<Drawing>,
    warnings: Vec<String>,
}

/// Slides that wait for the browser to make pictures of them.
#[derive(Debug, Serialize, Deserialize)]
struct Drawing {
    width: u32,
    height: u32,
    pages: Vec<usize>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct PageAnswer {
    characters: usize,
    picture: bool,
    advice: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Refusal {
    message: String,
    hint: Option<String>,
    /// The request is wrong, not the document.
    request: bool,
}

fn drawing_name(page: usize) -> String {
    format!("{page:03}.html")
}

fn picture_name(page: usize) -> String {
    format!("{page:03}.png")
}

impl Toolbox {
    /// Writes `document.md` and the wanted pictures as `pages/001.png` and so on into
    /// `request.output`. Nothing is written unless the whole document was read.
    ///
    /// The calling program must call [`document_worker`] first.
    pub fn read_document(&self, dir: &Path, request: &ReadDocument) -> Result<Document> {
        if !(100..=4000).contains(&request.picture_size) {
            return Err(Error::InvalidRequest(
                "the picture size must be between 100 and 4000".into(),
            ));
        }
        let pictures = match &request.pictures {
            Pictures::Auto => "auto".into(),
            Pictures::None => "none".into(),
            Pictures::All => "all".into(),
            Pictures::Pages(pages) => {
                let mut pages = pages.clone();
                pages.sort_unstable();
                pages.dedup();
                if pages.is_empty() {
                    return Err(Error::InvalidRequest("no pages are named".into()));
                }
                let pages: Vec<String> = pages.iter().map(u32::to_string).collect();
                pages.join(",")
            }
        };
        let dir = dir
            .canonicalize()
            .map_err(Error::io("open the working directory", dir))?;
        if !files::inside(&dir, &request.file)?.is_file() {
            return Err(Error::InvalidRequest(format!(
                "there is no file {:?} in the working directory",
                request.file
            )));
        }
        // Before the work, as far as the names are known.
        let mut names = vec![format!("{}/document.md", request.output)];
        if let Pictures::Pages(pages) = &request.pictures {
            let name = |n: &u32| format!("{}/pages/{}", request.output, picture_name(*n as usize));
            names.extend(pages.iter().map(name));
        }
        for name in &names {
            target(&dir, name, request.overwrite)?;
        }

        let begun = Instant::now();
        let limit = request.timeout.unwrap_or(DEFAULT_LIMIT);
        let job = Job::new(Tool::Reader, &dir)
            .confinement(request.confinement)
            .timeout(limit);
        let size = request.picture_size.to_string();
        let running = self.launch(job, |temp| {
            // "./" keeps a name from looking like an option, should there ever be any.
            let file = OsString::from(format!("./{}", request.file));
            vec![file, temp.into(), pictures.into(), size.into()]
        })?;
        let (done, temp) = running.wait_keeping_temp(|_| {})?;
        let mut answer: Answer =
            serde_json::from_slice(&done.stdout).map_err(|e| Error::UnexpectedAnswer {
                tool: Tool::Reader,
                detail: e.to_string(),
            })?;
        if let Some(refusal) = answer.refusal {
            let message = refusal.message.replace("\"./", "\"");
            return Err(match refusal.request {
                true => Error::InvalidRequest(message),
                false => Error::DocumentUnreadable {
                    message,
                    hint: refusal.hint,
                },
            });
        }

        if let Some(drawing) = answer.drawing.take() {
            let left = limit.saturating_sub(begun.elapsed());
            self.photograph(temp.path(), request, &drawing, left, &mut answer)
                .map_err(|e| match e {
                    // It knows only what the reading left over.
                    Error::TimedOut(_) => Error::TimedOut(limit),
                    e => e,
                })?;
        }

        let mut results = vec!["document.md".to_string()];
        let mut pages = Vec::new();
        for (index, page) in answer.pages.into_iter().enumerate() {
            let picture = page.picture.then(|| {
                let name = format!("pages/{}", picture_name(index + 1));
                results.push(name.clone());
                format!("{}/{name}", request.output)
            });
            pages.push(DocumentPage {
                number: index as u32 + 1,
                characters: page.characters,
                picture,
                advice: page.advice,
            });
        }
        results.extend(answer.media);
        Ok(Document {
            kind: answer.kind,
            outputs: deliver(temp.path(), &dir, request, results)?,
            pages,
            warnings: answer.warnings,
        })
    }
}

impl Toolbox {
    /// Lets the browser make pictures of the slides that the reader has redrawn.
    fn photograph(
        &self,
        temp: &Path,
        request: &ReadDocument,
        drawing: &Drawing,
        left: Duration,
        answer: &mut Answer,
    ) -> Result<()> {
        if request.pictures == Pictures::Auto && !self.has(Tool::Browser) {
            answer.warnings.push(
                "there are no pictures of the slides, because the browser is not installed".into(),
            );
            return Ok(());
        }
        // Numbers come from the process that read a stranger's file.
        let pages = drawing.pages.clone();
        if pages.iter().any(|n| !(1..=answer.pages.len()).contains(n)) || pages.is_empty() {
            return Ok(());
        }
        let site = temp.join(DRAWINGS);
        let target = temp.join("pages");
        std::fs::create_dir_all(&target).map_err(Error::io("create", &target))?;
        let names: Vec<String> = pages.iter().map(|n| drawing_name(*n)).collect();
        let size = (drawing.width, drawing.height);
        let scale = f64::from(request.picture_size) / f64::from(size.0.max(size.1).max(1));
        let failed = self.photographs(&site, &names, size, scale, left, |index, png| {
            let path = target.join(picture_name(pages[index]));
            std::fs::write(&path, png).map_err(Error::io("write", &path))?;
            answer.pages[pages[index] - 1].picture = true;
            Ok(())
        })?;
        for index in failed {
            let number = pages[index];
            let warning = format!("slide {number} could not be drawn");
            answer.warnings.push(warning);
        }
        answer.warnings.push(
            "the pictures of the slides are redrawn; line breaks and fonts may differ from \
             PowerPoint"
                .into(),
        );
        Ok(())
    }
}

fn target(dir: &Path, name: &str, overwrite: bool) -> Result<PathBuf> {
    let path = files::inside(dir, name)?;
    if path.exists() && !overwrite {
        return Err(Error::OutputExists(name.into()));
    }
    Ok(path)
}

/// Moves the results from the private directory to their place: all of them or, if one fails,
/// none that was not there before.
fn deliver(
    from: &Path,
    dir: &Path,
    request: &ReadDocument,
    results: Vec<String>,
) -> Result<Vec<OutputFile>> {
    let mut moves = Vec::new();
    for result in results {
        let name = format!("{}/{result}", request.output);
        let path = target(dir, &name, request.overwrite)?;
        moves.push((from.join(result), name, path));
    }
    let mut outputs = Vec::new();
    let mut fresh = Vec::new();
    let mut work = || -> Result<()> {
        for (source, name, path) in &moves {
            let parent = path.parent().expect("is inside a directory");
            std::fs::create_dir_all(parent).map_err(Error::io("create", parent))?;
            // The process that wrote them read a stranger's file, so its results are not trusted.
            if !source.symlink_metadata().is_ok_and(|m| m.is_file()) {
                return Err(Error::OutputMissing {
                    tool: Tool::Reader,
                    name: name.clone(),
                });
            }
            let data = std::fs::read(source).map_err(Error::io("read", source))?;
            let existed = path.exists();
            files::write_whole(path, &data, request.overwrite)?;
            if !existed {
                fresh.push(path.clone());
            }
            outputs.push(OutputFile {
                name: name.clone(),
                bytes: data.len() as u64,
            });
        }
        Ok(())
    };
    let done = work();
    if let Err(e) = done {
        for path in fresh {
            let _ = std::fs::remove_file(path);
        }
        return Err(e);
    }
    Ok(outputs)
}

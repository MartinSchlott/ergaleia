//! The command line program. Everything it does goes through the library.

use clap::{Args, Parser, Subcommand};
use ergaleia::{
    document_worker, Canceller, Confinement, Document, DocumentKind, Error, Job, Page, PageSource,
    Pdf, Pictures, Preview, PreviewTimes, Progress, ReadDocument, RenderHtml, Rendered, Screenshot,
    Tool, Toolbox,
};
use serde_json::json;
use std::ffi::OsString;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

/// Runs ffmpeg, ffprobe and ImageMagick as confined jobs, a headless browser for pages, and reads documents.
///
/// A tool can use only files inside the working directory and has no network access. Only the
/// commands that take a page's address use the network.
#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(flatten)]
    common: Common,
    #[command(subcommand)]
    command: Action,
}

#[derive(Args)]
struct Common {
    /// Directory with Ergaleia's tool packs. Without it, the installed tools in PATH are used.
    #[arg(long, global = true, env = "ERGALEIA_TOOLS", value_name = "DIR")]
    tools: Option<PathBuf>,
    /// Working directory; all file names are relative to it.
    #[arg(
        short = 'C',
        long,
        global = true,
        value_name = "DIR",
        default_value = "."
    )]
    dir: PathBuf,
    /// Let the tool reach everything you can reach, network included.
    #[arg(long, global = true)]
    unconfined: bool,
    /// Print one JSON object per line instead of text.
    #[arg(long, global = true)]
    json: bool,
}

#[derive(Subcommand)]
enum Action {
    /// Run a tool with its own arguments: ergaleia run -o clip.mp4 ffmpeg -i talk.mp4 -t 10 clip.mp4
    Run {
        /// A file the tool creates. It is checked afterwards, and removed if the job fails.
        #[arg(short, long = "output", value_name = "FILE")]
        outputs: Vec<String>,
        /// Allow declared outputs to replace existing files.
        #[arg(long)]
        overwrite: bool,
        /// Stop the job after this many seconds.
        #[arg(long, value_name = "SECONDS")]
        timeout: Option<u64>,
        tool: Tool,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<OsString>,
    },
    /// Describe a media file as JSON.
    Probe { file: String },
    /// Write a still or a contact sheet with visible times as JPEG.
    Preview {
        file: String,
        /// Where to write the picture.
        #[arg(short, long, value_name = "FILE")]
        output: PathBuf,
        /// Moments in seconds, separated by commas.
        #[arg(long, value_delimiter = ',', conflicts_with = "count")]
        at: Vec<f64>,
        /// Number of evenly spread moments.
        #[arg(long, default_value_t = 9)]
        count: usize,
        /// Width of one picture in pixels.
        #[arg(long, default_value_t = 480)]
        width: u32,
    },
    /// List what the available tools can do, as JSON.
    Capabilities,
    /// Take a picture of a page as PNG.
    Screenshot {
        #[command(flatten)]
        page: PageArgs,
        /// Where to write the picture.
        #[arg(short, long, value_name = "FILE")]
        output: PathBuf,
        /// The whole page instead of what fits into the window.
        #[arg(long)]
        full_page: bool,
        /// Pixels per CSS pixel.
        #[arg(long, default_value_t = 1.0)]
        scale: f64,
    },
    /// Turn a page into a PDF. Its own `@page` rule for size and margins comes first.
    Pdf {
        #[command(flatten)]
        page: PageArgs,
        #[arg(short, long, value_name = "FILE")]
        output: String,
        #[arg(long)]
        overwrite: bool,
        #[arg(long)]
        landscape: bool,
    },
    /// Print a page as Markdown, after its scripts have run.
    Read {
        #[command(flatten)]
        page: PageArgs,
    },
    /// Read a PDF, Word, PowerPoint or Excel file: its text as Markdown, and pictures.
    ///
    /// Writes DIR/document.md. Pictures embedded in Word and PowerPoint files go to DIR/media, slides and
    /// wanted pages of a PDF to DIR/pages. Pictures of slides need the browser. Lists the pages of a PDF that are worth a look because their text
    /// is missing or incomplete.
    Document {
        /// A .pdf, .docx, .pptx or .xlsx file in the working directory.
        file: String,
        /// Directory for the results.
        #[arg(short, long, value_name = "DIR")]
        output: String,
        /// auto, none, or pages or slides to draw: all, or numbers like 1,4-6.
        #[arg(long, default_value = "auto", value_parser = pictures)]
        pictures: Pictures,
        /// Length of a picture's longer side in pixels.
        #[arg(long, default_value_t = 1600, value_name = "PIXELS")]
        size: u32,
        #[arg(long)]
        overwrite: bool,
        /// Stop after this many seconds.
        #[arg(long, value_name = "SECONDS", default_value_t = 300)]
        timeout: u64,
    },
    /// Film an animated page: ergaleia render title.html -o title.mov --seconds 4 --transparent
    Render {
        /// The page, an HTML file in the working directory.
        file: String,
        /// The film; .mp4, .webm or .mov.
        #[arg(short, long, value_name = "FILE")]
        output: String,
        #[arg(long)]
        overwrite: bool,
        #[arg(long)]
        seconds: f64,
        #[arg(long, default_value_t = 30)]
        fps: u32,
        #[arg(long, default_value_t = 1920)]
        width: u32,
        #[arg(long, default_value_t = 1080)]
        height: u32,
        /// Keep the page's transparency, to lay the film over another one. Prefer .mov.
        #[arg(long)]
        transparent: bool,
    },
}

#[derive(Args)]
struct PageArgs {
    /// An HTML file in the working directory, or an address that begins with http.
    page: String,
    /// Also allow addresses on this machine and in the local network.
    #[arg(long)]
    local: bool,
    /// Width of the window in CSS pixels.
    #[arg(long, default_value_t = 1280)]
    width: u32,
    #[arg(long, default_value_t = 800)]
    height: u32,
    /// Extra seconds after the page has settled.
    #[arg(long, default_value_t = 0.0)]
    wait: f64,
}

impl From<PageArgs> for Page {
    fn from(args: PageArgs) -> Page {
        let address = args.page.starts_with("http://") || args.page.starts_with("https://");
        let mut page = Page::new(match address {
            true => PageSource::Url {
                url: args.page,
                local: args.local,
            },
            false => PageSource::File(args.page),
        });
        page.width = args.width;
        page.height = args.height;
        page.wait = Duration::try_from_secs_f64(args.wait).unwrap_or_default();
        page
    }
}

fn main() -> ExitCode {
    if let Some(code) = document_worker() {
        return code;
    }
    let cli = Cli::parse();
    let json = cli.common.json;
    match act(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            if json {
                println!(
                    "{}",
                    json!({"event": "error", "message": error.to_string()})
                );
            } else {
                eprintln!("ergaleia: {error}");
            }
            ExitCode::from(if matches!(error, Error::Cancelled) {
                130
            } else {
                1
            })
        }
    }
}

fn act(cli: Cli) -> ergaleia::Result<()> {
    let Common {
        tools,
        dir,
        unconfined,
        json,
    } = cli.common;
    let toolbox = match tools {
        Some(root) => Toolbox::from_packs(root)?,
        None => Toolbox::installed(),
    };
    let canceller = Canceller::default();
    let toolbox = toolbox.cancelled_by(canceller.clone());
    ctrlc::set_handler(move || canceller.cancel()).expect("the handler is set only once");
    let confinement = if unconfined {
        Confinement::Off
    } else {
        Confinement::WorkingDirectory
    };
    match cli.command {
        Action::Run {
            outputs,
            overwrite,
            timeout,
            tool,
            args,
        } => {
            let mut job = Job::new(tool, dir)
                .args(args)
                .overwrite(overwrite)
                .confinement(confinement);
            for output in outputs {
                job = job.output(output);
            }
            if let Some(seconds) = timeout {
                job = job.timeout(Duration::from_secs(seconds));
            }
            run(&toolbox, job, json)
        }
        Action::Probe { file } => {
            print_json(json, &toolbox.probe(&dir, &file, confinement)?);
            Ok(())
        }
        Action::Preview {
            file,
            output,
            at,
            count,
            width,
        } => {
            check_ending(&output, &["jpg", "jpeg"])?;
            let times = if at.is_empty() {
                PreviewTimes::Count(count)
            } else {
                PreviewTimes::At(at)
            };
            let preview = Preview {
                times,
                width,
                confinement,
            };
            let image = toolbox.preview(&dir, &file, &preview)?;
            write(&dir, output, &image)
        }
        Action::Capabilities => {
            print_json(json, &toolbox.capabilities(confinement)?);
            Ok(())
        }
        Action::Screenshot {
            page,
            output,
            full_page,
            scale,
        } => {
            check_ending(&output, &["png"])?;
            let shot = toolbox.screenshot(
                &dir,
                &Screenshot {
                    page: page.into(),
                    full_page,
                    scale,
                },
            )?;
            warn(json, &shot.warnings);
            write(&dir, output, &shot.png)
        }
        Action::Pdf {
            page,
            output,
            overwrite,
            landscape,
        } => {
            let pdf = Pdf {
                page: page.into(),
                output,
                overwrite,
                landscape,
            };
            finished(json, &toolbox.render_pdf(&dir, &pdf)?);
            Ok(())
        }
        Action::Read { page } => {
            let page = toolbox.read_page(&dir, &page.into())?;
            if json {
                print_json(true, &page);
            } else {
                warn(false, &page.warnings);
                println!("{}", page.text);
            }
            Ok(())
        }
        Action::Document {
            file,
            output,
            pictures,
            size,
            overwrite,
            timeout,
        } => {
            let mut request = ReadDocument::new(file, output);
            request.pictures = pictures;
            request.picture_size = size;
            request.overwrite = overwrite;
            request.timeout = Some(Duration::from_secs(timeout));
            request.confinement = confinement;
            document(json, &toolbox.read_document(&dir, &request)?);
            Ok(())
        }
        Action::Render {
            file,
            output,
            overwrite,
            seconds,
            fps,
            width,
            height,
            transparent,
        } => {
            let render = RenderHtml {
                file,
                output,
                overwrite,
                seconds,
                fps,
                width,
                height,
                transparent,
                timeout: None,
            };
            let done = toolbox.render_html(&dir, &render, |p| progress(json, p));
            clear_progress(json);
            finished(json, &done?);
            Ok(())
        }
    }
}

fn pictures(text: &str) -> Result<Pictures, String> {
    Ok(match text {
        "auto" => Pictures::Auto,
        "none" => Pictures::None,
        "all" => Pictures::All,
        list => {
            let mut pages = Vec::new();
            for part in list.split(',') {
                let (first, last) = part.split_once('-').unwrap_or((part, part));
                let number = |n: &str| n.trim().parse::<u32>().ok().filter(|n| *n > 0);
                match (number(first), number(last)) {
                    // The reader draws fewer; this only keeps 1-4000000000 from filling the memory.
                    (Some(a), Some(b)) if a <= b && b - a < 10_000 => pages.extend(a..=b),
                    _ => return Err(format!("{part:?} is not a page or a range like 4-6")),
                }
            }
            Pictures::Pages(pages)
        }
    })
}

fn document(json: bool, done: &Document) {
    warn(json, &done.warnings);
    if json {
        println!(
            "{}",
            json!({
                "event": "finished",
                "kind": done.kind,
                "outputs": done.outputs,
                "pages": done.pages,
            })
        );
        return;
    }
    for file in &done.outputs {
        eprintln!("{} ({} bytes)", file.name, file.bytes);
    }
    let name = match done.kind {
        DocumentKind::Slides => "slides",
        DocumentKind::Sheets => "sheets",
        _ => "pages",
    };
    if done.kind != DocumentKind::Word {
        eprintln!("{} {name}", done.pages.len());
    }
    for page in done.pages.iter().filter(|p| p.picture.is_none()) {
        if let Some(advice) = &page.advice {
            eprintln!("page {} is worth a picture: {advice}", page.number);
        }
    }
}

/// The library delivers one format. A name that promises another one would mislead every reader.
fn check_ending(output: &Path, endings: &[&str]) -> ergaleia::Result<()> {
    let ending = output.extension().unwrap_or_default().to_string_lossy();
    if endings.iter().any(|e| ending.eq_ignore_ascii_case(e)) {
        return Ok(());
    }
    Err(Error::InvalidRequest(format!(
        "the picture will be a {} file, so its name must end in .{}",
        endings[0].to_uppercase(),
        endings[0]
    )))
}

fn write(dir: &Path, output: PathBuf, data: &[u8]) -> ergaleia::Result<()> {
    let output = dir.join(output);
    std::fs::write(&output, data).map_err(|source| Error::Io {
        action: "write",
        path: output,
        source,
    })
}

fn warn(json: bool, warnings: &[String]) {
    for warning in warnings {
        if json {
            println!("{}", json!({"event": "warning", "message": warning}));
        } else {
            eprintln!("warning: {warning}");
        }
    }
}

fn finished(json: bool, done: &Rendered) {
    warn(json, &done.warnings);
    if json {
        println!("{}", json!({"event": "finished", "outputs": [done.output]}));
    } else {
        eprintln!("{} ({} bytes)", done.output.name, done.output.bytes);
    }
}

fn is_live(json: bool) -> bool {
    !json && std::io::stderr().is_terminal()
}

fn progress(json: bool, p: Progress) {
    if json {
        println!(
            "{}",
            json!({"event": "progress", "seconds": p.seconds, "frame": p.frame, "speed": p.speed})
        );
    } else if is_live(json) {
        let speed = p.speed.map(|s| format!(" ({s:.2}x)")).unwrap_or_default();
        eprint!("\r\x1b[K{:.1} s{speed}", p.seconds.unwrap_or(0.0));
    }
}

fn clear_progress(json: bool) {
    if is_live(json) {
        eprint!("\r\x1b[K");
    }
}

fn run(toolbox: &Toolbox, job: Job, json: bool) -> ergaleia::Result<()> {
    let done = toolbox.start(job)?.wait(|p| progress(json, p));
    clear_progress(json);
    let done = done?;
    if json {
        println!(
            "{}",
            json!({
                "event": "finished",
                "outputs": done.outputs,
                "stdout": String::from_utf8_lossy(&done.stdout),
                "stdout_truncated": done.stdout_truncated,
                "messages": done.messages,
            })
        );
    } else {
        let _ = std::io::stdout().write_all(&done.stdout);
        eprint!("{}", done.messages);
        for file in &done.outputs {
            eprintln!("{} ({} bytes)", file.name, file.bytes);
        }
    }
    Ok(())
}

fn print_json(one_line: bool, value: &impl serde::Serialize) {
    let text = if one_line {
        serde_json::to_string(value)
    } else {
        serde_json::to_string_pretty(value)
    };
    println!(
        "{}",
        text.expect("plain data can always be written as JSON")
    );
}

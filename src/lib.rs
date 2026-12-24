//! Runs ffmpeg, ffprobe and ImageMagick as confined jobs, a headless browser for pages, and reads
//! PDF, Word, PowerPoint and Excel files.
//!
//! The tools are always separate programs; nothing of them is linked. Only the reader for documents
//! is part of this library, and it too runs in a process of its own (see [`document_worker`]). A [`Job`] names one working
//! directory, and by default the operating system keeps the tool inside it (see [`Confinement`]).
//!
//! ```no_run
//! use ergaleia::{Job, Tool, Toolbox};
//!
//! let tools = Toolbox::from_packs("/path/to/packs")?;
//! let job = Job::new(Tool::Ffmpeg, "/path/to/project")
//!     .args(["-ss", "5", "-i", "talk.mp4", "-t", "10", "-c:v", "libx264", "clip.mp4"])
//!     .output("clip.mp4");
//! let done = tools.start(job)?.wait(|progress| eprintln!("{progress:?}"))?;
//! println!("{} bytes", done.outputs[0].bytes);
//! # Ok::<(), ergaleia::Error>(())
//! ```
//!
//! The library is synchronous. Async callers run [`Running::wait`] on a blocking thread.

#[cfg(not(unix))]
compile_error!("Windows is planned but needs its own guard process and confinement first");

mod browser;
mod capabilities;
mod confine;
mod document;
mod error;
mod files;
mod job;
mod preview;
mod probe;
mod progress;
mod toolbox;

pub use browser::{Page, PageSource, PageText, Pdf, RenderHtml, Rendered, Screenshot, Shot};
pub use capabilities::{Capabilities, Codec, Filter, ImageFormat, ImageTool, MediaTool};
pub use confine::Confinement;
pub use document::{document_worker, Document, DocumentKind, DocumentPage, Pictures, ReadDocument};
pub use error::Error;
pub use job::{Canceller, Finished, Job, OutputFile, Running};
pub use preview::{Preview, PreviewTimes};
pub use progress::Progress;
pub use toolbox::{Pack, Tool, Toolbox};

pub type Result<T> = std::result::Result<T, Error>;

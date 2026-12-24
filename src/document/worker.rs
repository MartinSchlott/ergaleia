//! The process that reads a document. Documents come from strangers: whatever goes wrong here ends
//! this process and nothing else.

use super::office::{self, Package};
use super::{pdf, sheets, slides, word, Answer, Kind, Refusal};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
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

pub(super) fn refuse<T>(message: impl Into<String>, hint: Option<&str>) -> Result<T, Refusal> {
    Err(Refusal {
        message: message.into(),
        hint: hint.map(Into::into),
        ..Refusal::default()
    })
}

pub(super) fn failed(file: &str, e: std::io::Error) -> Refusal {
    Refusal {
        message: format!("cannot process {file:?}: {e}"),
        ..Refusal::default()
    }
}

fn read(file: &str, target: &Path, pictures: &str, size: f32) -> Result<Answer, Refusal> {
    let data = std::fs::read(file).map_err(|e| failed(file, e))?;
    if data[..data.len().min(1024)]
        .windows(5)
        .any(|w| w == b"%PDF-")
    {
        return pdf::read(data, file, target, pictures, size);
    }
    if data.starts_with(b"\xd0\xcf\x11\xe0") {
        // The frame of the old formats also wraps locked files of the new ones.
        let name: Vec<u8> = "EncryptedPackage".bytes().flat_map(|b| [b, 0]).collect();
        if data.windows(name.len()).any(|w| w == name) {
            return locked(file);
        }
        return refuse(
            format!("{file:?} has an old Office format, which cannot be read"),
            Some("ask for it as .docx, .pptx, .xlsx or PDF"),
        );
    }
    let unknown = || Refusal {
        message: format!("{file:?} is not a document that can be read"),
        hint: Some("PDF, .docx, .pptx and .xlsx can be read".into()),
        ..Refusal::default()
    };
    if !data.starts_with(b"PK") {
        return Err(unknown());
    }
    let media = (pictures != "none").then(|| target.to_path_buf());
    let mut package = Package::open(data.clone(), media).ok_or_else(|| office::damaged(file))?;
    let (main, kind) = package.main_part().ok_or_else(unknown)?;
    if kind != office::Kind::Slides && !matches!(pictures, "auto" | "none") {
        return Err(Refusal {
            message: "pictures of pages can be made of PDF and PowerPoint files only".into(),
            hint: Some("leave `pictures` at `auto`, or ask for the document as PDF".into()),
            request: true,
        });
    }
    let mut drawing = None;
    let (kind, (text, pages)) = match kind {
        office::Kind::Word => {
            drop(data);
            (
                Kind::Word,
                (word::read(&mut package, &main, file)?, Vec::new()),
            )
        }
        office::Kind::Slides => {
            drop(data);
            let (text, pages, drawn) = slides::read(&mut package, &main, file, pictures, target)?;
            drawing = drawn;
            (Kind::Slides, (text, pages))
        }
        office::Kind::Sheets => (Kind::Sheets, sheets::read(&mut package, data, file)?),
    };
    std::fs::write(target.join("document.md"), text + "\n").map_err(|e| failed(file, e))?;
    Ok(Answer {
        kind,
        pages,
        media: package.media_files,
        drawing,
        warnings: package.warnings,
        refusal: None,
    })
}

pub(super) fn locked<T>(file: &str) -> Result<T, Refusal> {
    refuse(
        format!("{file:?} is locked with a password"),
        Some("ask for a copy without a password"),
    )
}

pub(super) fn wanted(pictures: &str, count: usize) -> Result<Vec<usize>, Refusal> {
    let wrong = |message: String| Refusal {
        message,
        request: true,
        ..Refusal::default()
    };
    let wanted: Vec<usize> = match pictures {
        "auto" | "none" => Vec::new(),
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
pub(super) fn protected<T>(work: impl FnOnce() -> T) -> Option<T> {
    catch_unwind(AssertUnwindSafe(work)).ok()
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

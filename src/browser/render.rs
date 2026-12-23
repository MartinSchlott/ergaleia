//! Turns an animated page into a film.
//!
//! The page's clock is replaced (see `clock.js`). For every frame it is set to that moment, a
//! picture is taken, and ffmpeg receives the pictures through a named pipe.

use super::chrome::{Chrome, Limits};
use super::proxy::Network;
use super::{decoded, invalid, new_file, site, site_root, window};
use crate::{Error, Job, OutputFile, Progress, Result, Running, Tool, Toolbox};
use serde_json::json;
use std::ffi::CString;
use std::fs::File;
use std::io::{ErrorKind, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender};
use std::time::{Duration, Instant};

const MAX_FRAMES: f64 = 36_000.0;
/// More browsers than this did not make it faster on an M4, and each needs about 300 MB.
const MAX_BROWSERS: usize = 4;
/// Starting another browser costs more than it saves below this number of frames for each.
const FRAMES_PER_BROWSER: usize = 15;

#[derive(Debug, Clone)]
pub struct RenderHtml {
    /// The page, an HTML file in the working directory.
    pub file: String,
    /// The film. Its ending selects the format: `.mp4` (H.264), `.webm` (VP9) or `.mov` (ProRes
    /// 4444).
    pub output: String,
    pub overwrite: bool,
    pub seconds: f64,
    pub fps: u32,
    pub width: u32,
    pub height: u32,
    /// Keep the page's transparency, for laying the film over another one. Needs `.mov` or
    /// `.webm`. Prefer `.mov`: ffmpeg silently ignores the transparency of a WebM input unless
    /// `-c:v libvpx-vp9` precedes it.
    pub transparent: bool,
    pub timeout: Option<Duration>,
}

/// A file made from a page.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Rendered {
    pub output: OutputFile,
    /// Failed scripts and blocked requests, for whoever wrote the page.
    pub warnings: Vec<String>,
}

/// Either a frame, or why there are no more.
type Frame = Result<Vec<u8>>;

impl Toolbox {
    /// Films a page from the moment it opens. `on_progress` is called on this thread.
    pub fn render_html(
        &self,
        dir: &Path,
        render: &RenderHtml,
        mut on_progress: impl FnMut(Progress),
    ) -> Result<Rendered> {
        let frames = (render.seconds * f64::from(render.fps)).round();
        if !(1..=120).contains(&render.fps) {
            return invalid("fps must be between 1 and 120");
        }
        if !(1.0..=MAX_FRAMES).contains(&frames) {
            return invalid("a film must have between 1 and 36000 frames");
        }
        let frames = frames as usize;
        let encoder = encoder(render)?;
        let root = site_root(dir, &render.file)?;
        new_file(dir, &render.output, render.overwrite)?;

        let limits = self.limits(render.timeout);
        let begin = Instant::now();
        let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
        let browsers = frames
            .div_ceil(FRAMES_PER_BROWSER)
            .min(cores.div_ceil(2))
            .min(MAX_BROWSERS);

        std::thread::scope(|scope| {
            // However this ends, the browsers must not go on.
            let _stop = StopAtEnd(&limits);
            let mut pictures = Vec::new();
            let mut workers = Vec::new();
            for index in 0..browsers {
                let (sender, receiver) = sync_channel(2);
                pictures.push(receiver);
                let (root, limits) = (root.clone(), limits.clone());
                workers.push(scope.spawn(move || {
                    let share = (index..frames).step_by(browsers);
                    self.film(render, root, limits, share, &sender)
                        .unwrap_or_else(|e| {
                            let _ = sender.send(Err(e));
                            Vec::new()
                        })
                }));
            }
            // Do not start ffmpeg for a page that does not even open.
            let mut first = Some(next_frame(&pictures[0], &limits)?);

            let mut fifo = PathBuf::new();
            let mut made = Ok(());
            let mut job = Job::new(Tool::Ffmpeg, dir)
                .output(render.output.clone())
                .overwrite(render.overwrite);
            if let Some((at, _)) = limits.deadline {
                job = job.timeout(at.saturating_duration_since(Instant::now()));
            }
            let mut ffmpeg = self.launch(job, |temp| {
                fifo = temp.join("frames");
                made = make_pipe(&fifo);
                let mut args: Vec<std::ffi::OsString> =
                    ["-v", "warning", "-f", "image2pipe"].map(Into::into).into();
                args.extend(["-framerate".into(), render.fps.to_string().into()]);
                args.extend([
                    "-c:v".into(),
                    "png".into(),
                    "-i".into(),
                    fifo.clone().into(),
                ]);
                args.extend(encoder.iter().map(Into::into));
                args.push(format!("file:{}", render.output).into());
                args
            })?;
            made?;
            let mut pipe = open_pipe(&fifo, &mut ffmpeg, &limits)?;
            if let Some(pipe) = &mut pipe {
                for index in 0..frames {
                    let picture = match first.take() {
                        Some(picture) => picture,
                        None => next_frame(&pictures[index % browsers], &limits)?,
                    };
                    if !write(pipe, &picture, &mut ffmpeg, &limits)? {
                        break; // ffmpeg has failed and says why below.
                    }
                    if index % (render.fps as usize).div_ceil(4) == 0 || index + 1 == frames {
                        let seconds = (index + 1) as f64 / f64::from(render.fps);
                        on_progress(Progress {
                            seconds: Some(seconds),
                            frame: Some(index as u64 + 1),
                            speed: Some(seconds / begin.elapsed().as_secs_f64()),
                        });
                    }
                }
            }
            drop(pipe);
            drop(pictures);
            let mut done = ffmpeg.wait(|_| {})?;
            let mut warnings = Vec::new();
            for worker in workers {
                for warning in worker.join().unwrap_or_default() {
                    if !warnings.contains(&warning) {
                        warnings.push(warning);
                    }
                }
            }
            Ok(Rendered {
                output: done.outputs.remove(0),
                warnings,
            })
        })
    }

    /// One browser. It takes pictures of its share only, but goes through every frame: a page's
    /// scripts may depend on what they did in the frame before.
    fn film(
        &self,
        render: &RenderHtml,
        root: PathBuf,
        limits: Limits,
        share: impl Iterator<Item = usize>,
        pictures: &SyncSender<Frame>,
    ) -> Result<Vec<String>> {
        let mut chrome: Chrome = self.browser(Some(root), Network::None, limits)?;
        window(&mut chrome, render.width, render.height, 1.0)?;
        if render.transparent {
            chrome.call(
                "Emulation.setDefaultBackgroundColorOverride",
                json!({"color": {"r": 0, "g": 0, "b": 0, "a": 0}}),
            )?;
        }
        let source = include_str!("clock.js");
        chrome.call(
            "Page.addScriptToEvaluateOnNewDocument",
            json!({"source": source}),
        )?;
        chrome.open(&site::address(&render.file))?;
        let mut at = 0;
        for frame in share {
            while at <= frame {
                let time = at as f64 * 1000.0 / f64::from(render.fps);
                let exact = at == frame;
                chrome.evaluate(&format!("__ergaleia_seek({time}, {exact})"))?;
                at += 1;
            }
            let answer = chrome.call(
                "Page.captureScreenshot",
                json!({"format": "png", "optimizeForSpeed": true}),
            )?;
            if pictures.send(decoded(&answer)).is_err() {
                break; // Nobody wants more.
            }
        }
        Ok(std::mem::take(&mut chrome.warnings))
    }
}

struct StopAtEnd<'a>(&'a Limits);

impl Drop for StopAtEnd<'_> {
    fn drop(&mut self) {
        self.0.stop.cancel();
    }
}

fn next_frame(from: &Receiver<Frame>, limits: &Limits) -> Frame {
    loop {
        match from.recv_timeout(Duration::from_millis(50)) {
            Ok(frame) => return frame,
            Err(RecvTimeoutError::Timeout) => limits.check()?,
            Err(RecvTimeoutError::Disconnected) => {
                limits.check()?;
                return Err(super::unexpected("the browser delivered no picture".into()));
            }
        }
    }
}

/// Opens ffmpeg's input. Returns `None` if ffmpeg ended before it opened the other end.
fn open_pipe(path: &Path, ffmpeg: &mut Running, limits: &Limits) -> Result<Option<File>> {
    loop {
        // Without waiting, because nobody may ever come. Until ffmpeg reads, this fails.
        let open = File::options()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(path);
        match open {
            Ok(file) => return Ok(Some(file)),
            Err(e) if e.raw_os_error() == Some(libc::ENXIO) => {}
            Err(e) => return Err(Error::io("open", path)(e)),
        }
        if ffmpeg.has_ended() {
            return Ok(None);
        }
        limits.check()?;
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Returns false if ffmpeg no longer reads.
fn write(pipe: &mut File, mut data: &[u8], ffmpeg: &mut Running, limits: &Limits) -> Result<bool> {
    while !data.is_empty() {
        match pipe.write(data) {
            Ok(n) => data = &data[n..],
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                if ffmpeg.has_ended() {
                    return Ok(false);
                }
                limits.check()?;
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(_) => return Ok(false),
        }
    }
    Ok(true)
}

fn make_pipe(path: &Path) -> Result<()> {
    let name = CString::new(path.as_os_str().as_bytes()).expect("a path has no zero byte");
    if unsafe { libc::mkfifo(name.as_ptr(), 0o600) } == 0 {
        return Ok(());
    }
    Err(Error::io("create", path)(std::io::Error::last_os_error()))
}

fn encoder(render: &RenderHtml) -> Result<Vec<String>> {
    let ending = Path::new(&render.output).extension();
    let ending = ending.map(|e| e.to_ascii_lowercase());
    let ending = ending.as_deref().and_then(|e| e.to_str()).unwrap_or("");
    let alpha = render.transparent;
    let even = render.width.is_multiple_of(2) && render.height.is_multiple_of(2);
    let codec = match ending {
        "mp4" if alpha => {
            return invalid("an .mp4 film cannot be transparent; use .mov, or .webm for the web")
        }
        "mp4" | "webm" if !even => return invalid("width and height must be even for this format"),
        "mp4" => "-c:v libx264 -preset medium -crf 18 -pix_fmt yuv420p -movflags +faststart",
        "webm" if alpha => {
            "-c:v libvpx-vp9 -crf 24 -b:v 0 -row-mt 1 -auto-alt-ref 0 -pix_fmt yuva420p"
        }
        "webm" => "-c:v libvpx-vp9 -crf 24 -b:v 0 -row-mt 1 -pix_fmt yuv420p",
        "mov" => "-c:v prores_ks -profile:v 4444 -pix_fmt yuva444p10le",
        _ => return invalid("the film's name must end with .mp4, .webm or .mov"),
    };
    // ffmpeg would otherwise use the colour matrix of old television and not say so in the file.
    let colour = "-vf scale=out_color_matrix=bt709:out_range=tv -colorspace bt709 \
                  -color_primaries bt709 -color_trc bt709 -color_range tv";
    Ok(format!("{colour} {codec}")
        .split_whitespace()
        .map(str::to_owned)
        .collect())
}

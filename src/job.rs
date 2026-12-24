use crate::confine::{self, Confinement};
use crate::progress::Parser;
use crate::{files, Error, Progress, Result, Tool, Toolbox};
use serde::Serialize;
use std::ffi::OsString;
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tempfile::TempDir;

/// See the comments in the script.
const GUARD: &str = include_str!("guard.sh");

/// Standard output kept per job. ffprobe can print one record per frame, so there is an end.
const STDOUT_LIMIT: usize = 16 * 1024 * 1024;
const STDERR_LIMIT: usize = 64 * 1024;
/// Lines of the tool's messages that go into an error.
const ERROR_LINES: usize = 20;

/// One run of one tool. Arguments reach the tool unchanged and never pass through a shell.
#[derive(Debug, Clone)]
pub struct Job {
    pub(crate) tool: Tool,
    pub(crate) dir: PathBuf,
    pub(crate) args: Vec<OsString>,
    outputs: Vec<String>,
    overwrite: bool,
    timeout: Option<Duration>,
    confinement: Confinement,
}

impl Job {
    /// `dir` is the working directory: arguments name files relative to it, and by default the
    /// tool can reach nothing else.
    pub fn new(tool: Tool, dir: impl Into<PathBuf>) -> Self {
        Self {
            tool,
            dir: dir.into(),
            args: Vec::new(),
            outputs: Vec::new(),
            overwrite: false,
            timeout: None,
            confinement: Confinement::default(),
        }
    }

    pub fn args<A: Into<OsString>>(mut self, args: impl IntoIterator<Item = A>) -> Self {
        self.args.extend(args.into_iter().map(Into::into));
        self
    }

    /// Declares a file the job creates, relative to the working directory. A declared file is
    /// checked after the run, and removed if the job fails or is cancelled.
    pub fn output(mut self, name: impl Into<String>) -> Self {
        self.outputs.push(name.into());
        self
    }

    /// Lets declared outputs replace existing files. A file that existed before is left as the
    /// tool left it when the job fails, possibly incomplete.
    pub fn overwrite(mut self, yes: bool) -> Self {
        self.overwrite = yes;
        self
    }

    /// Counted from the start of the job. Without it a job may run forever.
    pub fn timeout(mut self, limit: Duration) -> Self {
        self.timeout = Some(limit);
        self
    }

    pub fn confinement(mut self, confinement: Confinement) -> Self {
        self.confinement = confinement;
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OutputFile {
    /// As declared in the job.
    pub name: String,
    pub bytes: u64,
}

/// A job that succeeded.
#[derive(Debug)]
pub struct Finished {
    pub outputs: Vec<OutputFile>,
    /// What the tool printed to standard output, at most 16 MiB.
    pub stdout: Vec<u8>,
    pub stdout_truncated: bool,
    /// The end of the tool's messages: warnings, measurements, statistics.
    pub messages: String,
}

/// Cancels a job from any thread.
#[derive(Debug, Clone, Default)]
pub struct Canceller(Arc<AtomicBool>);

impl Canceller {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// A started job. Dropping it stops the tool and removes incomplete outputs.
#[derive(Debug)]
pub struct Running {
    tool: Tool,
    args: Vec<OsString>,
    confined: bool,
    child: Child,
    /// Closing this end tells the guard that we are gone. The operating system closes it for us
    /// when this process crashes.
    _lifeline: Option<ChildStdin>,
    stdout: Option<JoinHandle<(Vec<u8>, bool)>>,
    stderr: Option<JoinHandle<Vec<u8>>>,
    outputs: Vec<(String, PathBuf)>,
    /// Outputs that did not exist before, to be removed unless the job succeeds.
    fresh: Vec<PathBuf>,
    deadline: Option<(Instant, Duration)>,
    canceller: Canceller,
    scrub: Vec<(String, &'static str)>,
    ended: bool,
    temp: Option<TempDir>,
}

impl Toolbox {
    /// Starts a job and returns at once.
    pub fn start(&self, job: Job) -> Result<Running> {
        self.launch(job, |_| Vec::new())
    }

    /// `more` adds arguments that need the job's private temporary directory.
    pub(crate) fn launch(
        &self,
        job: Job,
        more: impl FnOnce(&Path) -> Vec<OsString>,
    ) -> Result<Running> {
        let tool = self.locate(job.tool)?;
        let cwd = job
            .dir
            .canonicalize()
            .map_err(Error::io("open the working directory", &job.dir))?;
        if !cwd.is_dir() {
            return Err(Error::InvalidRequest(format!(
                "{:?} is not a directory",
                job.dir
            )));
        }

        let mut outputs = Vec::new();
        let mut fresh = Vec::new();
        for name in job.outputs {
            let path = files::inside(&cwd, &name)?;
            if !path.exists() {
                fresh.push(path.clone());
            } else if !job.overwrite {
                return Err(Error::OutputExists(name));
            }
            outputs.push((name, path));
        }

        let temp = tempfile::Builder::new()
            .prefix("ergaleia-")
            .tempdir()
            .map_err(Error::io(
                "create a temporary directory in",
                std::env::temp_dir(),
            ))?;
        let temp_path = temp
            .path()
            .canonicalize()
            .map_err(Error::io("open", temp.path()))?;

        let confined = job.confinement == Confinement::WorkingDirectory;
        let mut line: Vec<OsString> = if confined {
            confine::command(&tool, &cwd, &temp_path)?
        } else {
            vec![tool.program.clone().into()]
        };
        match job.tool {
            Tool::Ffmpeg => {
                let mut target = OsString::from("file:");
                target.push(temp_path.join("progress"));
                line.extend(["-hide_banner", "-nostdin", "-nostats"].map(Into::into));
                line.extend([
                    "-stats_period".into(),
                    "0.25".into(),
                    "-progress".into(),
                    target,
                ]);
                line.push(if job.overwrite { "-y" } else { "-n" }.into());
            }
            Tool::Ffprobe => line.push("-hide_banner".into()),
            Tool::Magick => {}
            // Only `read_document` can add the arguments; without them the reader refuses.
            Tool::Reader => line.push(crate::document::WORKER.into()),
            Tool::Browser => {
                return Err(Error::InvalidRequest(
                    "the browser takes no arguments; use its own calls".into(),
                ))
            }
        }
        line.extend(job.args.iter().cloned());
        line.extend(more(&temp_path));

        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", GUARD, "ergaleia-guard"])
            .args(&line)
            .current_dir(&cwd)
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            // Never the caller's environment: a shared service has that of whoever started it.
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("LANG", "en_US.UTF-8")
            .env("HOME", &temp_path)
            .env("TMPDIR", &temp_path)
            .env("MAGICK_TEMPORARY_PATH", &temp_path);
        if let Some(config) = &tool.magick_config {
            command.env("MAGICK_CONFIGURE_PATH", config);
        }

        let mut child = spawn(&mut command).map_err(Error::io("start", &tool.program))?;
        let stdout = child.stdout.take().expect("stdout is piped");
        let stderr = child.stderr.take().expect("stderr is piped");

        let mut scrub = vec![(tool.program.display().to_string(), job.tool.name())];
        for (path, short) in [(&cwd, "."), (&temp_path, "<temp>")] {
            let path = path.display().to_string();
            if path != "/" {
                scrub.push((path, short));
            }
        }

        Ok(Running {
            tool: job.tool,
            args: job.args,
            confined,
            _lifeline: child.stdin.take(),
            child,
            stdout: Some(std::thread::spawn(move || read_head(stdout, STDOUT_LIMIT))),
            stderr: Some(std::thread::spawn(move || read_tail(stderr, STDERR_LIMIT))),
            outputs,
            fresh,
            deadline: job.timeout.map(|limit| (Instant::now() + limit, limit)),
            canceller: self.canceller.clone().unwrap_or_default(),
            scrub,
            ended: false,
            temp: Some(temp),
        })
    }
}

impl Running {
    pub fn canceller(&self) -> Canceller {
        self.canceller.clone()
    }

    /// Whether the tool has ended. Its result still has to be fetched with [`Running::wait`].
    pub(crate) fn has_ended(&mut self) -> bool {
        !matches!(self.child.try_wait(), Ok(None))
    }

    /// Waits for the end and reports progress on the way. `on_progress` is called on this thread,
    /// a few times per second at most.
    pub fn wait(self, on_progress: impl FnMut(Progress)) -> Result<Finished> {
        self.wait_keeping_temp(on_progress).map(|(done, _)| done)
    }

    pub(crate) fn wait_keeping_temp(
        mut self,
        mut on_progress: impl FnMut(Progress),
    ) -> Result<(Finished, TempDir)> {
        let temp = self.temp.take().expect("only taken here");
        let progress_file = temp.path().join("progress");
        let mut parser = Parser::default();
        let mut read_up_to = 0;
        // Short jobs should not wait for a long pause to end.
        let mut pause = Duration::from_millis(2);

        let status = loop {
            let status = self
                .child
                .try_wait()
                .map_err(Error::io("wait for", self.tool.name()))?;
            if self.tool == Tool::Ffmpeg {
                let text = read_from(&progress_file, &mut read_up_to);
                if let Some(progress) = parser.feed(&text) {
                    on_progress(progress);
                }
            }
            if let Some(status) = status {
                self.ended = true;
                break status;
            }
            if self.canceller.is_cancelled() {
                return Err(Error::Cancelled); // Drop stops the tool.
            }
            if let Some((at, limit)) = self.deadline {
                if Instant::now() >= at {
                    return Err(Error::TimedOut(limit));
                }
            }
            std::thread::sleep(pause);
            pause = (pause * 2).min(Duration::from_millis(50));
        };

        let (stdout, stdout_truncated) = join(self.stdout.take()).unwrap_or_default();
        let messages = join(self.stderr.take()).unwrap_or_default();
        let messages = self.scrubbed(&String::from_utf8_lossy(&messages));

        if !status.success() {
            let lines: Vec<&str> = messages.trim_end().lines().collect();
            let message = lines[lines.len().saturating_sub(ERROR_LINES)..].join("\n");
            return Err(Error::ToolFailed {
                tool: self.tool,
                status: describe(status),
                hint: self
                    .confined
                    .then(|| confine::hint(&message, &self.args))
                    .flatten(),
                message,
            });
        }
        let mut outputs = Vec::new();
        for (name, path) in &self.outputs {
            match path.symlink_metadata() {
                Ok(m) if m.is_file() && m.len() > 0 => outputs.push(OutputFile {
                    name: name.clone(),
                    bytes: m.len(),
                }),
                _ => {
                    return Err(Error::OutputMissing {
                        tool: self.tool,
                        name: name.clone(),
                    })
                }
            }
        }
        self.fresh.clear();
        let finished = Finished {
            outputs,
            stdout,
            stdout_truncated,
            messages,
        };
        Ok((finished, temp))
    }

    /// Removes the host's directory names, which callers of a service must not learn.
    fn scrubbed(&self, text: &str) -> String {
        self.scrub
            .iter()
            .fold(text.to_owned(), |text, (path, short)| {
                text.replace(path, short)
            })
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if !self.ended {
            // The guard has not been waited for, so its process group cannot be anybody else's.
            unsafe { libc::kill(-(self.child.id() as libc::pid_t), libc::SIGKILL) };
            let _ = self.child.wait();
            // The pipes close once every process of the group is gone. Only then is it certain
            // that nothing writes to the outputs any more.
            join(self.stdout.take());
            join(self.stderr.take());
        }
        for path in &self.fresh {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Starts a program that is connected to us by pipes.
///
/// On macOS a pipe becomes private to this process only a moment after it is created. Another
/// program started in that moment would inherit it and keep it open, and then nobody would notice
/// that we are gone.
pub(crate) fn spawn(command: &mut Command) -> std::io::Result<Child> {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _lock = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    command.spawn()
}

fn join<T>(thread: Option<JoinHandle<T>>) -> Option<T> {
    thread.and_then(|t| t.join().ok())
}

fn describe(status: std::process::ExitStatus) -> String {
    match status.code() {
        // A shell reports a signal as 128 + number. ffmpeg uses other high codes itself.
        Some(code @ (132..=134 | 137..=139)) => format!("ended by signal {}", code - 128),
        Some(code) => format!("exit code {code}"),
        None => status.to_string(),
    }
}

/// Keeps the first `limit` bytes but reads everything, so that the tool never blocks.
fn read_head(mut from: impl Read, limit: usize) -> (Vec<u8>, bool) {
    let mut kept = Vec::new();
    let _ = from.by_ref().take(limit as u64).read_to_end(&mut kept);
    let dropped = std::io::copy(&mut from, &mut std::io::sink()).unwrap_or(0);
    (kept, dropped > 0)
}

/// Keeps the last `limit` bytes.
fn read_tail(mut from: impl Read, limit: usize) -> Vec<u8> {
    let mut kept = Vec::new();
    let mut block = [0; 8192];
    while let Ok(n @ 1..) = from.read(&mut block) {
        kept.extend_from_slice(&block[..n]);
        if kept.len() > 2 * limit {
            kept.drain(..kept.len() - limit);
        }
    }
    kept.drain(..kept.len().saturating_sub(limit));
    kept
}

fn read_from(path: &Path, position: &mut u64) -> String {
    let mut text = String::new();
    if let Ok(mut file) = std::fs::File::open(path) {
        if file.seek(SeekFrom::Start(*position)).is_ok() {
            // ffmpeg writes this file as plain ASCII, so a read never splits a character.
            *position += file.read_to_string(&mut text).unwrap_or(0) as u64;
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn head_and_tail_keep_the_right_end() {
        let data: Vec<u8> = (0..50_000u32).map(|i| i as u8).collect();
        assert_eq!(read_head(&data[..], 100), (data[..100].to_vec(), true));
        assert_eq!(read_head(&data[..], data.len()), (data.clone(), false));
        assert_eq!(read_tail(&data[..], 100), data[data.len() - 100..]);
    }
}

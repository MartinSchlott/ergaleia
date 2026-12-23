//! The command line program. Everything it does goes through the library.

use clap::{Args, Parser, Subcommand};
use ergaleia::{Confinement, Error, Job, Preview, PreviewTimes, Tool, Toolbox};
use serde_json::json;
use std::ffi::OsString;
use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

/// Runs ffmpeg, ffprobe and ImageMagick as confined jobs.
///
/// A tool can use only files inside the working directory and has no network access.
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
}

fn main() -> ExitCode {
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
            let output = dir.join(output);
            std::fs::write(&output, image).map_err(|source| Error::Io {
                action: "write",
                path: output,
                source,
            })
        }
        Action::Capabilities => {
            print_json(json, &toolbox.capabilities(confinement)?);
            Ok(())
        }
    }
}

fn run(toolbox: &Toolbox, job: Job, json: bool) -> ergaleia::Result<()> {
    // Installed before the start, so that no signal can end us between start and handler. An early
    // one is remembered by the flag.
    let interrupted = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let canceller = Arc::new(OnceLock::<ergaleia::Canceller>::new());
    {
        let (interrupted, canceller) = (interrupted.clone(), canceller.clone());
        ctrlc::set_handler(move || {
            interrupted.store(true, std::sync::atomic::Ordering::SeqCst);
            if let Some(c) = canceller.get() {
                c.cancel();
            }
        })
        .expect("the handler is set only once");
    }
    let running = toolbox.start(job)?;
    let handle = running.canceller();
    let _ = canceller.set(handle.clone());
    if interrupted.load(std::sync::atomic::Ordering::SeqCst) {
        handle.cancel();
    }

    let live = !json && std::io::stderr().is_terminal();
    let done = running.wait(|p| {
        if json {
            println!(
                "{}",
                json!({"event": "progress", "seconds": p.seconds, "frame": p.frame, "speed": p.speed})
            );
        } else if live {
            let speed = p.speed.map(|s| format!(" ({s}x)")).unwrap_or_default();
            eprint!("\r\x1b[K{:.1} s{speed}", p.seconds.unwrap_or(0.0));
        }
    });
    if live {
        eprint!("\r\x1b[K");
    }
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

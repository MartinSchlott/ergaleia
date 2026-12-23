//! Runs the real tools. Needs `ERGALEIA_TOOLS` to point at the packs built by `tools/build-*.sh`;
//! by default it looks into `tools/dist/`. There is no silent skip: without the packs these tests
//! fail, because everything important here depends on the tools and the operating system.

use ergaleia::{Confinement, Error, Job, Preview, PreviewTimes, Running, Tool, Toolbox};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

fn packs() -> PathBuf {
    std::env::var_os("ERGALEIA_TOOLS").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("tools/dist/macos-arm64"),
        PathBuf::from,
    )
}

fn toolbox() -> Toolbox {
    Toolbox::from_packs(packs()).expect("build the tool packs first, see tests/jobs.rs")
}

struct Place {
    _root: tempfile::TempDir,
    /// The working directory.
    work: PathBuf,
    /// A neighbour that no confined job may reach.
    outside: PathBuf,
    /// Unique text. Endless jobs carry it in their arguments, so `ps` finds the tool itself and
    /// not only the processes around it. ASCII, because `ps` rewrites everything else.
    marker: String,
}

fn place() -> Place {
    let root = tempfile::Builder::new()
        .prefix("ergaleia test ü ")
        .tempdir()
        .unwrap();
    let base = root.path().canonicalize().unwrap();
    let marker = base
        .to_str()
        .unwrap()
        .rsplit(' ')
        .next()
        .unwrap()
        .to_owned();
    let (work, outside) = (base.join("work"), base.join("outside"));
    std::fs::create_dir(&work).unwrap();
    std::fs::create_dir(&outside).unwrap();
    Place {
        _root: root,
        work,
        outside,
        marker,
    }
}

fn ffmpeg(dir: &Path, args: &[&str]) -> Job {
    Job::new(Tool::Ffmpeg, dir).args(args.iter().copied())
}

fn run(job: Job) -> ergaleia::Result<ergaleia::Finished> {
    toolbox()
        .start(job.timeout(Duration::from_secs(60)))?
        .wait(|_| {})
}

/// Four seconds of test picture and tone.
fn clip(dir: &Path, name: &str) {
    let source = "testsrc2=s=640x360:r=25:d=4";
    let args = [
        "-f",
        "lavfi",
        "-i",
        source,
        "-f",
        "lavfi",
        "-i",
        "sine=440:d=4",
    ];
    let job = ffmpeg(dir, &args)
        .args(["-c:v", "libx264", "-c:a", "aac", name])
        .output(name);
    run(job).unwrap();
}

/// Arguments of an ffmpeg job that would take a minute.
fn endless_args(marker: &str, output: &str) -> Vec<String> {
    let comment = format!("comment={marker}");
    [
        "-re",
        "-f",
        "lavfi",
        "-i",
        "testsrc2=d=60",
        "-metadata",
        &comment,
        "-c:v",
        "libx264",
        output,
    ]
    .map(str::to_owned)
    .to_vec()
}

fn endless(p: &Place) -> Job {
    Job::new(Tool::Ffmpeg, &p.work)
        .args(endless_args(&p.marker, "long.mkv"))
        .output("long.mkv")
}

fn wait_until(what: &str, mut condition: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !condition() {
        assert!(Instant::now() < end, "waited in vain: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Command lines of all processes that carry the marker.
fn processes(marker: &str) -> Vec<String> {
    let out = Command::new("/bin/ps")
        .args(["-axww", "-o", "command="])
        .output()
        .unwrap();
    let lines = String::from_utf8_lossy(&out.stdout).into_owned();
    lines
        .lines()
        .filter(|l| l.contains(marker))
        .map(str::to_owned)
        .collect()
}

/// Proves that `processes` can see the tool. Without this, "nothing is left" could be a typo.
fn assert_tool_runs(marker: &str, count: usize) {
    let all = processes(marker);
    let tools = all
        .iter()
        .filter(|l| l.split(' ').next().unwrap().ends_with("/bin/ffmpeg"))
        .count();
    assert_eq!(tools, count, "{all:#?}");
}

/// A process that does not outlive a failed test.
struct Caller(std::process::Child);

impl Drop for Caller {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn start_and_wait_for_file(p: &Place) -> Running {
    let running = toolbox().start(endless(p)).unwrap();
    wait_until("ffmpeg writes", || p.work.join("long.mkv").exists());
    running
}

#[test]
fn cuts_a_clip_and_reports_progress() {
    let p = place();
    clip(&p.work, "talk.mp4");
    let job = ffmpeg(
        &p.work,
        &[
            "-ss", "1", "-i", "talk.mp4", "-t", "2", "-c:v", "libx264", "cut.mp4",
        ],
    )
    .output("cut.mp4");
    let mut last = None;
    let done = toolbox()
        .start(job)
        .unwrap()
        .wait(|x| last = Some(x))
        .unwrap();
    assert_eq!(done.outputs[0].name, "cut.mp4");
    assert!(
        last.expect("there is a last progress report")
            .seconds
            .unwrap()
            > 1.8
    );

    let info = toolbox()
        .probe(&p.work, "cut.mp4", Confinement::default())
        .unwrap();
    let length: f64 = info["format"]["duration"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!((length - 2.0).abs() < 0.1, "{length}");
    assert_eq!(info["format"]["filename"], "cut.mp4");
}

#[test]
fn usual_jobs_work_while_confined() {
    let p = place();
    clip(&p.work, "in.mp4");
    std::fs::write(
        p.work.join("t.srt"),
        "1\n00:00:00,000 --> 00:00:03,000\nÄöü ß\n",
    )
    .unwrap();
    std::fs::write(p.work.join("list.txt"), "file 'in.mp4'\nfile 'in.mp4'\n").unwrap();
    let jobs: &[(&str, &[&str])] = &[
        (
            "hw.mp4",
            &["-i", "in.mp4", "-c:v", "h264_videotoolbox", "-b:v", "1M"],
        ),
        (
            "hwdec.mp4",
            &["-hwaccel", "videotoolbox", "-i", "in.mp4", "-t", "1"],
        ),
        (
            "hevc.mp4",
            &[
                "-i",
                "in.mp4",
                "-t",
                "1",
                "-c:v",
                "hevc_videotoolbox",
                "-b:v",
                "1M",
            ],
        ),
        ("subs.mp4", &["-i", "in.mp4", "-vf", "subtitles=t.srt"]),
        (
            "text.mp4",
            &[
                "-i",
                "in.mp4",
                "-vf",
                "drawtext=text=hi:fontfile=/System/Library/Fonts/Helvetica.ttc",
            ],
        ),
        ("loud.wav", &["-i", "in.mp4", "-af", "loudnorm=I=-16"]),
        ("a.m4a", &["-i", "in.mp4", "-vn", "-c:a", "aac_at"]),
        (
            "vp9.webm",
            &[
                "-i",
                "in.mp4",
                "-t",
                "0.5",
                "-c:v",
                "libvpx-vp9",
                "-c:a",
                "libopus",
            ],
        ),
        (
            "joined.mp4",
            &["-f", "concat", "-i", "list.txt", "-c", "copy"],
        ),
    ];
    for (name, args) in jobs {
        let result = run(ffmpeg(&p.work, args).args([*name]).output(*name));
        assert!(result.is_ok(), "{name}: {}", result.unwrap_err());
    }
}

#[test]
fn magick_converts_and_writes_text_without_naming_a_font() {
    let p = place();
    let magick = |args: &[&str], out: &str| {
        run(Job::new(Tool::Magick, &p.work)
            .args(args.iter().copied())
            .args([out])
            .output(out))
    };
    magick(&["-size", "300x100", "xc:navy"], "plain.png").unwrap();
    magick(
        &[
            "plain.png",
            "-fill",
            "white",
            "-pointsize",
            "40",
            "-annotate",
            "+10+60",
            "Größe",
        ],
        "text.png",
    )
    .unwrap();
    magick(&["text.png", "-resize", "50%"], "small.webp").unwrap();
    magick(&["text.png"], "photo.jpg").unwrap();
    let colours =
        run(Job::new(Tool::Magick, &p.work).args(["identify", "-format", "%k", "text.png"]))
            .unwrap();
    let colours: u32 = String::from_utf8(colours.stdout).unwrap().parse().unwrap();
    assert!(colours > 2, "the text is not in the picture");
}

/// Every way out that phase 0 found, each with and without confinement. The run without it proves
/// that the attempt itself works; otherwise a typing error would look like protection.
#[test]
fn confined_tools_reach_nothing_outside() {
    let p = place();
    clip(&p.outside, "secret.mp4");
    clip(&p.work, "in.mp4");
    let secret = p.outside.join("secret.mp4").display().to_string();
    let copied = std::fs::copy(p.outside.join("secret.mp4"), p.work.join("copy.mp4"));
    copied.unwrap();
    run(ffmpeg(
        &p.work,
        &["-i", "copy.mp4", "-c", "copy", "secret.ts"],
    ))
    .unwrap();
    std::fs::rename(p.work.join("secret.ts"), p.outside.join("secret.ts")).unwrap();
    std::fs::write(p.work.join("list.txt"), format!("file '{secret}'\n")).unwrap();
    std::fs::write(
        p.work.join("list.m3u8"),
        format!(
            "#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXTINF:4,\n{}\n#EXT-X-ENDLIST\n",
            p.outside.join("secret.ts").display()
        ),
    )
    .unwrap();
    std::os::unix::fs::symlink(&secret, p.work.join("link.mp4")).unwrap();
    run(Job::new(Tool::Magick, &p.work).args(["-size", "9x9", "xc:red", "red.png"])).unwrap();
    let secret_png = p.outside.join("secret.png");
    std::fs::rename(p.work.join("red.png"), &secret_png).unwrap();
    std::fs::write(
        p.work.join("names.txt"),
        format!("\"{}\"", secret_png.display()),
    )
    .unwrap();
    let written = p.outside.join("written.mp4").display().to_string();
    // A filter graph has its own quoting; the directory name contains spaces on purpose.
    let movie = format!("movie='{secret}'[a];[in][a]overlay");

    let attempts: &[(Tool, &[&str])] = &[
        (Tool::Ffmpeg, &["-i", &secret, "out.mkv"]),
        (Tool::Ffmpeg, &["-i", "../outside/secret.mp4", "out.mkv"]),
        (
            Tool::Ffmpeg,
            &["-f", "concat", "-safe", "0", "-i", "list.txt", "out.mkv"],
        ),
        (
            Tool::Ffmpeg,
            &["-allowed_extensions", "ALL", "-i", "list.m3u8", "out.mkv"],
        ),
        (Tool::Ffmpeg, &["-i", "link.mp4", "out.mkv"]),
        (Tool::Ffmpeg, &["-i", "in.mp4", "-vf", &movie, "out.mkv"]),
        (Tool::Ffmpeg, &["-i", "in.mp4", &written]),
        (Tool::Magick, &["@names.txt", "out.png"]),
        (Tool::Magick, &[secret_png.to_str().unwrap(), "out.png"]),
    ];
    for (tool, args) in attempts {
        for confinement in [Confinement::Off, Confinement::WorkingDirectory] {
            for f in [
                p.work.join("out.mkv"),
                p.work.join("out.png"),
                written.clone().into(),
            ] {
                let _ = std::fs::remove_file(f);
            }
            let result = run(Job::new(*tool, &p.work)
                .args(args.iter().copied())
                .confinement(confinement));
            match confinement {
                Confinement::Off => {
                    assert!(result.is_ok(), "{args:?} should work freely: {result:?}")
                }
                Confinement::WorkingDirectory => {
                    let Err(Error::ToolFailed { message, .. }) = result else {
                        panic!("{args:?} got out: {result:?}");
                    };
                    let host = p.work.parent().unwrap().join("work").display().to_string();
                    assert!(!message.contains(&host), "the host path leaks: {message}");
                    assert!(!Path::new(&written).exists());
                }
            }
        }
    }
}

#[test]
fn cancelling_ends_the_tool_and_removes_the_output() {
    let p = place();
    let running = start_and_wait_for_file(&p);
    let marker = p.marker.clone();
    assert_tool_runs(&marker, 1);
    let canceller = running.canceller();
    std::thread::spawn(move || canceller.cancel());
    let begin = Instant::now();
    assert!(matches!(running.wait(|_| {}), Err(Error::Cancelled)));
    assert!(
        begin.elapsed() < Duration::from_secs(1),
        "{:?}",
        begin.elapsed()
    );
    assert_eq!(processes(&marker), Vec::<String>::new());
    assert!(!p.work.join("long.mkv").exists());
}

#[test]
fn dropping_a_job_and_running_out_of_time_do_the_same() {
    let p = place();
    let marker = p.marker.clone();
    drop(start_and_wait_for_file(&p));
    assert_eq!(processes(&marker), Vec::<String>::new());
    assert!(!p.work.join("long.mkv").exists());

    let running = toolbox()
        .start(endless(&p).timeout(Duration::from_millis(700)))
        .unwrap();
    assert!(matches!(running.wait(|_| {}), Err(Error::TimedOut(_))));
    assert_eq!(processes(&marker), Vec::<String>::new());
    assert!(!p.work.join("long.mkv").exists());
}

fn cli(p: &Place, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_ergaleia"));
    c.arg("--tools")
        .arg(packs())
        .arg("-C")
        .arg(&p.work)
        .args(args);
    c
}

fn cli_endless(p: &Place) -> Caller {
    let mut c = cli(p, &["run", "-o", "long.mkv", "ffmpeg"]);
    let caller = Caller(c.args(endless_args(&p.marker, "long.mkv")).spawn().unwrap());
    wait_until("ffmpeg writes", || p.work.join("long.mkv").exists());
    assert_tool_runs(&p.marker, 1);
    caller
}

/// The case nobody can clean up after: the calling process is killed.
#[test]
fn no_tool_survives_a_killed_caller() {
    let p = place();
    drop(cli_endless(&p)); // SIGKILL
    wait_until("all processes end", || processes(&p.marker).is_empty());
}

const HELPER: &str = "helper_starts_many_jobs_at_once";

/// Not a test of its own: the process that `parallel_jobs_...` kills.
#[test]
#[ignore = "started by another test"]
fn helper_starts_many_jobs_at_once() {
    let Some(dir) = std::env::var_os("ERGALEIA_TEST_DIR") else {
        return;
    };
    let marker = std::env::var("ERGALEIA_TEST_MARKER").unwrap();
    let tools = toolbox();
    std::thread::scope(|s| {
        for i in 0..8 {
            let args = endless_args(&marker, &format!("long{i}.mkv"));
            let job = Job::new(Tool::Ffmpeg, &dir).args(args);
            s.spawn(|| tools.start(job).unwrap().wait(|_| {}));
        }
    });
}

/// Jobs started by one process at the same moment must not hold each other's lifelines.
#[test]
fn parallel_jobs_end_with_a_killed_caller() {
    let p = place();
    let caller = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", HELPER, "--ignored"])
        .env("ERGALEIA_TEST_DIR", &p.work)
        .env("ERGALEIA_TEST_MARKER", &p.marker)
        .stdout(std::process::Stdio::null())
        .spawn();
    let caller = Caller(caller.unwrap());
    wait_until("all jobs write", || {
        (0..8).all(|i| p.work.join(format!("long{i}.mkv")).exists())
    });
    assert_tool_runs(&p.marker, 8);
    drop(caller); // SIGKILL
    wait_until("all processes end", || processes(&p.marker).is_empty());
}

#[test]
fn interrupting_the_cli_cancels_cleanly() {
    let p = place();
    let mut caller = cli_endless(&p);
    let pid = caller.0.id().to_string();
    Command::new("/bin/kill")
        .args(["-INT", &pid])
        .status()
        .unwrap();
    assert_eq!(caller.0.wait().unwrap().code(), Some(130));
    assert!(!p.work.join("long.mkv").exists());
    assert_eq!(processes(&p.marker), Vec::<String>::new());
}

#[test]
fn outputs_are_checked() {
    let p = place();
    clip(&p.work, "in.mp4");
    let copy = |out: &str| ffmpeg(&p.work, &["-i", "in.mp4", "-c", "copy", "out.mp4"]).output(out);
    assert!(matches!(run(copy("in.mp4")), Err(Error::OutputExists(_))));
    assert!(matches!(
        run(copy("other.mp4")),
        Err(Error::OutputMissing { .. })
    ));
    assert!(matches!(
        run(copy("../out.mp4")),
        Err(Error::InvalidRequest(_))
    ));
    std::fs::write(p.work.join("out.mp4"), "old").unwrap();
    assert!(run(copy("out.mp4").overwrite(true)).unwrap().outputs[0].bytes > 100);

    // A failed job must not take an older file with it.
    std::fs::write(p.work.join("keep.mp4"), "old").unwrap();
    let broken = ffmpeg(&p.work, &["-i", "missing.mp4", "keep.mp4"])
        .output("keep.mp4")
        .overwrite(true);
    assert!(matches!(run(broken), Err(Error::ToolFailed { .. })));
    assert_eq!(std::fs::read(p.work.join("keep.mp4")).unwrap(), b"old");
}

#[test]
fn the_callers_environment_does_not_reach_the_tool() {
    let p = place();
    // FFREPORT makes ffmpeg write a log file.
    let ran = cli(
        &p,
        &[
            "run",
            "ffmpeg",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=d=0.1",
            "-f",
            "null",
            "-",
        ],
    )
    .env("FFREPORT", "file=report.log")
    .status()
    .unwrap();
    assert!(ran.success());
    assert!(!p.work.join("report.log").exists());
}

#[test]
fn preview_shows_the_requested_moments() {
    let p = place();
    clip(&p.work, "in.mp4");
    let show = |times, width| {
        let preview = Preview {
            times,
            width,
            ..Preview::default()
        };
        toolbox().preview(&p.work, "in.mp4", &preview)
    };
    for (times, size) in [
        (PreviewTimes::Count(4), (640, 360)),
        (PreviewTimes::At(vec![0.0, 2.0, 4.0]), (640, 360)),
        (PreviewTimes::At(vec![1.0]), (320, 180)),
    ] {
        std::fs::write(p.work.join("sheet.jpg"), show(times, 320).unwrap()).unwrap();
        let info = toolbox()
            .probe(&p.work, "sheet.jpg", Confinement::default())
            .unwrap();
        let got = (
            info["streams"][0]["width"].as_u64(),
            info["streams"][0]["height"].as_u64(),
        );
        assert_eq!(got, (Some(size.0), Some(size.1)));
    }
    assert!(matches!(
        show(PreviewTimes::At(vec![9.0]), 320),
        Err(Error::InvalidRequest(_))
    ));
    // A still image and a file with an awkward name are fine, sound alone is not.
    let still = "a:b, 'c'.jpg";
    std::fs::rename(p.work.join("sheet.jpg"), p.work.join(still)).unwrap();
    let picture = toolbox()
        .preview(&p.work, still, &Preview::default())
        .unwrap();
    std::fs::write(p.work.join("single.jpg"), picture).unwrap();
    let info = toolbox()
        .probe(&p.work, "single.jpg", Confinement::default())
        .unwrap();
    assert_eq!(
        info["streams"][0]["width"], 480,
        "a still is shown once, not as a sheet"
    );
    run(ffmpeg(&p.work, &["-i", "in.mp4", "-vn", "sound.m4a"])).unwrap();
    assert!(toolbox()
        .preview(&p.work, "sound.m4a", &Preview::default())
        .is_err());
}

/// Reads one pixel of a preview of a video that is nothing but one colour.
#[test]
fn preview_keeps_the_colours() {
    let p = place();
    let source = "color=0x3060C0:s=320x180:d=1";
    run(ffmpeg(
        &p.work,
        &["-f", "lavfi", "-i", source, "-c:v", "libx264", "in.mp4"],
    ))
    .unwrap();
    let preview = Preview {
        times: PreviewTimes::Count(4),
        width: 320,
        ..Preview::default()
    };
    let image = toolbox().preview(&p.work, "in.mp4", &preview).unwrap();
    std::fs::write(p.work.join("sheet.jpg"), image).unwrap();
    let args = ["sheet.jpg", "-crop", "1x1+300+170", "-depth", "8", "txt:-"];
    let text = run(Job::new(Tool::Magick, &p.work).args(args))
        .unwrap()
        .stdout;
    let text = String::from_utf8(text).unwrap();
    let hex = text.lines().last().unwrap().split('#').nth(1).unwrap();
    for (i, want) in [0x30, 0x60, 0xC0].into_iter().enumerate() {
        let got = i32::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap();
        assert!((got - want).abs() <= 6, "{text}");
    }
}

#[test]
fn capabilities_name_what_we_ship() {
    let c = toolbox().capabilities(Confinement::default()).unwrap();
    let (media, image) = (c.media.unwrap(), c.image.unwrap());
    for name in [
        "libx264",
        "h264_videotoolbox",
        "libvpx-vp9",
        "prores_ks",
        "aac",
        "libopus",
    ] {
        assert!(media.encoders.iter().any(|e| e.name == name), "{name}");
    }
    for name in ["drawtext", "subtitles", "loudnorm", "overlay", "xfade"] {
        assert!(media.filters.iter().any(|f| f.name == name), "{name}");
    }
    for name in ["PNG", "JPEG", "WEBP"] {
        assert!(
            image
                .formats
                .iter()
                .any(|f| f.name == name && f.read && f.write),
            "{name}"
        );
    }
}

#[test]
fn a_missing_pack_is_named() {
    let empty = tempfile::tempdir().unwrap();
    let tools = Toolbox::from_packs(empty.path()).unwrap();
    let error = tools
        .start(Job::new(Tool::Magick, empty.path()))
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "magick is not available (pack \"image\" is not installed)"
    );
}

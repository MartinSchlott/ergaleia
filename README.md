# Ergaleia

*Ergaleia* (ἐργαλεῖα, "tools") runs ffmpeg, ffprobe and ImageMagick as controlled jobs: confined to
one directory, with progress, cancellation and checked results. It is a Rust library and a command
line program, made for AI agents and other programs that work on media files.

You keep the full power of the tools. Their arguments are passed through unchanged, and there is no
new language to learn.

Status: version 0.1, macOS on Apple silicon. Not published yet.

## Command line

```bash
# Cut ten seconds
ergaleia run -o clip.mp4 ffmpeg -ss 5 -i talk.mp4 -t 10 -c:v libx264 clip.mp4

# Look at a video: nine pictures with their times on one sheet
ergaleia preview talk.mp4 -o sheet.jpg

# Describe a file, or list what the tools can do
ergaleia probe talk.mp4
ergaleia capabilities
```

- `-C DIR` sets the working directory. All file names are relative to it.
- `--tools DIR` (or `ERGALEIA_TOOLS`) names the directory with Ergaleia's own tool packs. Without it,
  the tools installed in `PATH` are used; those may lack features, `preview` for example needs
  ffmpeg with `drawtext`.
- `--json` prints one JSON object per line: `progress`, then `finished` or `error`.
- `--unconfined` lifts the confinement.
- `-o FILE` declares a result. It is checked after the run, removed if the job fails or is
  cancelled, and never replaces an existing file unless `--overwrite` is given.

## What a tool can reach

By default macOS itself keeps the tool inside the working directory. It can use the system's fonts,
libraries and video hardware, and it has no network access. Copy material from elsewhere into the
working directory first.

Three limits you should know:

- Within the working directory the tool may change and delete everything. Without `-o`, a `-y` among
  ffmpeg's arguments overwrites files as usual.
- ffmpeg can report success although it stopped early at a damaged input. Ergaleia checks that a result
  exists and is not empty, not that it is complete. `probe` tells you its length.
- It relies on `sandbox-exec`, which Apple has marked as deprecated but still ships.

On other systems Ergaleia refuses to run a tool unless you pass `--unconfined`. It never drops
the protection silently.

## Library

```toml
ergaleia = { version = "0.1", default-features = false }
```

```rust
let tools = Toolbox::from_packs("/path/to/packs")?;
let job = Job::new(Tool::Ffmpeg, "/path/to/project")
    .args(["-ss", "5", "-i", "talk.mp4", "-t", "10", "-c:v", "libx264", "clip.mp4"])
    .output("clip.mp4");
let done = tools.start(job)?.wait(|progress| eprintln!("{progress:?}"))?;
```

`Running::canceller` stops a job from another thread. If the calling process crashes, the tool ends too.

## Building

```bash
cargo build --release
tools/build-macos-arm64.sh        # tool packs, about three minutes; needs cmake, ninja, pkg-config
cargo test                        # runs the real tools from tools/dist/
```

Why things are the way they are: [docs/decisions.md](docs/decisions.md).

## Licences

Ergaleia's own code is under the [MIT licence](LICENSE). The tools are separate programs with their
own licences, contained in each pack under `licenses/`. The ffmpeg build includes x264 and is under
the GPL. Each pack is built together with an archive of its complete source.

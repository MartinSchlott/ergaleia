//! Runs the real browser. Needs the packs in `tools/dist/`, like `jobs.rs`.

use ergaleia::{Error, Job, Pack, Page, PageSource, Pdf, RenderHtml, Screenshot, Tool, Toolbox};
use std::io::{Read, Write};
use std::net::{TcpListener, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tempfile::TempDir;

fn dist(pack: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tools/dist/macos-arm64")
        .join(pack)
}

/// The packs, with a copy of the browser outside the project. macOS asks the user before a program
/// may use "Documents", and Chrome's graphics process waits for the answer while it loads its own
/// libraries. A project may well lie there.
fn packs() -> &'static Path {
    static PACKS: OnceLock<PathBuf> = OnceLock::new();
    PACKS.get_or_init(|| {
        let source = dist("browser");
        assert!(
            source.is_dir(),
            "run tools/fetch-browser-macos-arm64.sh first"
        );
        let packs = std::env::temp_dir().join("ergaleia-test-packs");
        std::fs::create_dir_all(&packs).unwrap();
        let copy = packs.join("browser");
        if !copy.is_dir() {
            let half = tempfile::tempdir_in(&packs).unwrap();
            let mut cp = Command::new("cp");
            cp.arg("-Rc").arg(source).arg(half.path().join("browser"));
            assert!(cp.status().unwrap().success());
            // Another test run may have been faster.
            let _ = std::fs::rename(half.path().join("browser"), &copy);
        }
        for pack in ["media", "image"] {
            let _ = std::os::unix::fs::symlink(dist(pack), packs.join(pack));
        }
        packs
    })
}

fn toolbox() -> Toolbox {
    Toolbox::from_pack_dirs([
        (Pack::Media, dist("media")),
        (Pack::Browser, packs().join("browser")),
    ])
    .expect("build the tool packs first")
}

fn place(files: &[(&str, &str)]) -> TempDir {
    let dir = tempfile::Builder::new()
        .prefix("ergaleia test ü ")
        .tempdir()
        .unwrap();
    for (name, content) in files {
        std::fs::write(dir.path().join(name), content).unwrap();
    }
    dir
}

fn file(name: &str) -> Page {
    Page::new(PageSource::File(name.into()))
}

fn film(output: &str, seconds: f64, width: u32, height: u32) -> RenderHtml {
    RenderHtml {
        file: "page.html".into(),
        output: output.into(),
        overwrite: false,
        seconds,
        fps: 30,
        width,
        height,
        transparent: false,
        timeout: Some(Duration::from_secs(60)),
    }
}

/// All frames as RGBA.
fn frames(dir: &Path, film: &str, decoder: &[&str]) -> Vec<u8> {
    let job = Job::new(Tool::Ffmpeg, dir)
        .args(["-v", "error"])
        .args(decoder.iter().copied())
        .args(["-i", film])
        .args(["-vf", "scale=in_color_matrix=bt709", "-pix_fmt", "rgba"])
        .args(["-f", "rawvideo", "-"]);
    let done = toolbox().start(job).unwrap().wait(|_| {}).unwrap();
    assert!(!done.stdout_truncated, "make the test film smaller");
    done.stdout
}

/// Each box moves in its own way to a place that is known for every moment.
const MOVING: &str = r#"<!doctype html><meta charset=utf-8><style>
body{margin:0;background:transparent;overflow:hidden}
div,svg{position:absolute;left:0;width:10px;height:10px;background:#f00}
@keyframes go{to{transform:translateX(300px)}}
@keyframes half{to{transform:translateX(150px)}}
</style>
<div id=b0 style="animation:go 1.5s linear forwards"></div>
<div id=b1 style="animation:go 1s linear .5s forwards"></div>
<div id=b2></div><div id=b3></div><div id=b4></div>
<div id=b5 style="transition:transform .5s linear"></div>
<div id=b6 style="animation:half .5s linear forwards"></div>
<div id=b7></div><div id=b8></div><div id=b9></div>
<svg id=b10 style="width:400px;background:none"><rect width=10 height=10 fill=red>
<animate attributeName=x from=0 to=300 dur=1.5s fill=freeze /></rect></svg>
<canvas id=b11 width=400 height=10 style="position:absolute;left:0"></canvas>
<div id=b12 style="left:350px;background:rgba(255,0,0,.5)"></div>
<div id=b13 style="animation:go 1.5s linear forwards paused"></div>
<script>
for (let i = 0; i < 14; i++) document.getElementById('b' + i).style.top = i * 14 + 'px';
const at = (e, x) => { e.style.transform = `translateX(${x}px)`; };
const to = (e, from, x, ms) => e.animate(
  [{transform: `translateX(${from}px)`}, {transform: `translateX(${x}px)`}],
  {duration: ms, fill: 'forwards'});
to(b2, 0, 300, 1500);
const start = performance.now();
const paint = b11.getContext('2d');
paint.fillStyle = 'red';
let count = 0;
const frame = (now) => {
  at(b3, (now - start) * .2);
  at(b9, count++ * 5);
  paint.clearRect(0, 0, 400, 10);
  paint.fillRect((Date.now() - began) * .2, 0, 10, 10);
  requestAnimationFrame(frame);
};
const began = Date.now();
requestAnimationFrame(frame);
setTimeout(() => at(b4, 200), 700);
setTimeout(() => at(b5, 200), 300);
b6.addEventListener('animationend', () => to(b6, 150, 300, 500));
to(b7, 0, 150, 500).finished.then(() => to(b7, 150, 300, 500));
at(b8, Math.floor(Math.random() * 300));
</script>"#;

#[test]
fn a_film_shows_every_movement_at_its_time() {
    let dir = place(&[("page.html", MOVING)]);
    let mut render = film("film.mov", 1.5, 400, 200);
    render.transparent = true;
    let mut seen = 0;
    let done = toolbox()
        .render_html(dir.path(), &render, |p| seen = p.frame.unwrap())
        .unwrap();
    assert_eq!(done.warnings, Vec::<String>::new());
    assert_eq!(seen, 45);

    let raw = frames(dir.path(), "film.mov", &[]);
    let size = 400 * 200 * 4;
    assert_eq!(raw.len(), 45 * size);
    let pixel = |frame: usize, x: usize, y: usize| {
        let i = frame * size + (y * 400 + x) * 4;
        [raw[i], raw[i + 1], raw[i + 2], raw[i + 3]]
    };
    let left = |frame: usize, row: usize| {
        let found = (0..400).find(|x| pixel(frame, *x, row * 14 + 5)[3] > 127);
        found.map_or(-999.0, |x| x as f64)
    };
    // From the second part on, `then` runs in the frame that follows the end of the first.
    let chained = |t: f64| (t * 300.0).min(300.0);
    let expected: [(usize, &dyn Fn(f64) -> f64); 12] = [
        (0, &|t| t * 200.0),
        (1, &|t| (t - 0.5).max(0.0) * 300.0),
        (2, &|t| t * 200.0),
        (3, &|t| t * 200.0),
        (4, &|t| if t >= 0.7 { 200.0 } else { 0.0 }),
        (5, &|t| ((t - 0.3) * 400.0).clamp(0.0, 200.0)),
        (6, &chained),
        (7, &chained),
        (9, &|t| (t * 30.0).round() * 5.0),
        (10, &|t| t * 200.0),
        (11, &|t| t * 200.0),
        (13, &|_| 0.0),
    ];
    let chance = left(0, 8);
    assert!(chance >= 0.0);
    for frame in 0..45 {
        let time = frame as f64 / 30.0;
        for (row, place) in &expected {
            let (is, should) = (left(frame, *row), place(time));
            assert!(
                (is - should).abs() <= 1.5,
                "box {row} in frame {frame}: {is} instead of {should}"
            );
        }
        // Several browsers share the work, and chance must be the same in all.
        assert_eq!(left(frame, 8), chance);
        // Transparent, half transparent.
        assert_eq!(pixel(frame, 395, 195)[3], 0);
        assert!((120..=136).contains(&pixel(frame, 354, 12 * 14 + 5)[3]));
    }
}

#[test]
fn films_of_all_formats_keep_the_colours() {
    let page = "<body style='margin:0;background:rgb(200,60,20)'>";
    let dir = place(&[("page.html", page)]);
    let tools = toolbox();
    let near = |is: &[u8], should: [i32; 3]| {
        let close = is
            .iter()
            .zip(should)
            .all(|(a, b)| (i32::from(*a) - b).abs() <= 4);
        assert!(close, "{is:?} instead of {should:?}");
    };
    for output in ["a.mp4", "a.webm", "a.mov"] {
        tools
            .render_html(dir.path(), &film(output, 0.2, 64, 64), |_| {})
            .unwrap();
        near(&frames(dir.path(), output, &[])[..3], [200, 60, 20]);
    }

    let half = "<body style='background:rgba(0,0,255,.5)'>";
    std::fs::write(dir.path().join("page.html"), half).unwrap();
    let mut clear = film("b.webm", 0.2, 64, 64);
    clear.transparent = true;
    tools.render_html(dir.path(), &clear, |_| {}).unwrap();
    let raw = frames(dir.path(), "b.webm", &["-c:v", "libvpx-vp9"]);
    assert!((120..=136).contains(&raw[3]), "alpha is {}", raw[3]);

    let refused = |change: &dyn Fn(&mut RenderHtml)| {
        let mut render = film("c.mp4", 0.2, 64, 64);
        change(&mut render);
        let result = tools.render_html(dir.path(), &render, |_| {});
        assert!(
            matches!(result, Err(Error::InvalidRequest(_))),
            "{result:?}"
        );
    };
    refused(&|r| r.transparent = true);
    refused(&|r| r.width = 63);
    refused(&|r| r.output = "c.gif".into());
    refused(&|r| r.output = "../c.mp4".into());
    refused(&|r| r.file = "none.html".into());
    refused(&|r| r.fps = 0);
    refused(&|r| r.seconds = f64::NAN);
    let again = tools.render_html(dir.path(), &film("a.mp4", 0.2, 64, 64), |_| {});
    assert!(matches!(again, Err(Error::OutputExists(_))));
}

#[test]
fn a_video_in_a_page_follows_the_film() {
    let page = "<body style='margin:0'><video src=ramp.webm muted autoplay \
                style='width:64px;height:64px'></video>";
    let dir = place(&[("page.html", page)]);
    let tools = toolbox();
    // Brightness is the time in hundredths of a second.
    let job = Job::new(Tool::Ffmpeg, dir.path())
        .args(["-f", "lavfi", "-i"])
        .args(["color=black:s=64x64:r=30:d=2,geq=lum=16+T*100:cb=128:cr=128"])
        .args(["-c:v", "libvpx-vp9", "-crf", "10", "-b:v", "0", "ramp.webm"]);
    tools.start(job).unwrap().wait(|_| {}).unwrap();
    tools
        .render_html(dir.path(), &film("film.mp4", 1.5, 64, 64), |_| {})
        .unwrap();
    let raw = frames(dir.path(), "film.mp4", &[]);
    for frame in 0..45 {
        let is = f64::from(raw[(frame * 64 * 64 + 32 * 64 + 32) * 4]);
        // Limited range becomes full range: 219 steps become 255.
        let should = frame as f64 / 30.0 * 100.0 * 255.0 / 219.0;
        assert!(
            (is - should).abs() < 9.0,
            "frame {frame}: {is}, not {should}"
        );
    }
}

/// Answers every request with `answer` and remembers the paths.
fn server(answer: &'static str) -> (u16, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let log = Arc::new(Mutex::new(Vec::new()));
    let seen = log.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let (mut stream, seen) = (stream.unwrap(), seen.clone());
            std::thread::spawn(move || {
                let mut head = [0; 4096];
                let n = stream.read(&mut head).unwrap_or(0);
                let head = String::from_utf8_lossy(&head[..n]).into_owned();
                let path = head.split(' ').nth(1).unwrap_or("?").to_owned();
                seen.lock().unwrap().push(path.clone());
                if path == "/slow" {
                    std::thread::sleep(Duration::from_secs(30));
                }
                let status = if path == "/none" {
                    "404 Not Found"
                } else {
                    "200 OK"
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\
                     Connection: close\r\n\r\n{answer}",
                    answer.len()
                );
            });
        }
    });
    (port, log)
}

#[test]
fn a_local_page_reaches_nothing_outside() {
    let outside = place(&[("secret.txt", "TOPSECRET"), ("secret.html", "TOPSECRET")]);
    let (port, seen) = server("REACHED");
    let udp = UdpSocket::bind(("127.0.0.1", port)).unwrap();
    udp.set_nonblocking(true).unwrap();
    let secret = outside.path().canonicalize().unwrap();
    let page = r#"<!doctype html><body><p id=out>nothing</p><script>
      const say = (x) => { document.body.append(` ${x}`); };
      const web = 'http://127.0.0.1:PORT', name = 'http://localhost:PORT', disk = 'file://SECRET';
      for (const base of [web, name, disk, '', '/%2e%2e/%2e%2e'])
        for (const path of ['/secret.txt', '/link.txt']) {
          fetch(base + path).then((r) => r.text()).then(say).catch(() => {});
          const f = document.createElement('iframe'); f.src = base + path;
          f.onload = () => { try { say(f.contentDocument.body.innerText) } catch {} };
          document.body.append(f);
          new Image().src = base + path;
        }
      const s = new WebSocket('ws://127.0.0.1:PORT/ws'); s.onopen = () => say('REACHED');
      const c = new RTCPeerConnection({iceServers: [{urls: 'stun:127.0.0.1:PORT'}]});
      c.createDataChannel('x'); c.createOffer().then((o) => c.setLocalDescription(o));
      open(disk + '/secret.html'); navigator.sendBeacon(web + '/beacon', 'x');
      const w = new Worker(URL.createObjectURL(new Blob(
        [`fetch('${web}/worker').then(() => postMessage('REACHED'))`])));
      w.onmessage = (m) => say(m.data);
      const box = document.createElement('iframe'); box.sandbox = 'allow-scripts';
      box.srcdoc = `<img src="${web}/box"><script>fetch('${web}/boxed')<\/script>`;
      document.body.append(box);
    </script>"#
        .replace("PORT", &port.to_string())
        .replace("SECRET", secret.to_str().unwrap());
    let dir = place(&[("page.html", &page)]);
    std::os::unix::fs::symlink(secret.join("secret.txt"), dir.path().join("link.txt")).unwrap();
    let mut open = file("page.html");
    open.wait = Duration::from_secs(2);
    let text = toolbox().read_page(dir.path(), &open).unwrap();
    assert!(text.text.contains("nothing"));
    for word in ["TOPSECRET", "REACHED"] {
        assert!(!text.text.contains(word), "{}", text.text);
    }
    assert_eq!(*seen.lock().unwrap(), Vec::<String>::new());
    assert!(udp.recv(&mut [0; 64]).is_err(), "a packet arrived");
    let said = text.warnings.join("\n");
    assert!(said.contains("no network access"), "{said}");

    // The same page as a picture: what a script cannot read might still be visible.
    let shot = Screenshot {
        page: open,
        full_page: true,
        scale: 1.0,
    };
    let picture = toolbox().screenshot(dir.path(), &shot).unwrap();
    if let Some(path) = std::env::var_os("ERGALEIA_KEEP") {
        std::fs::write(path, picture.png).unwrap();
    }
}

#[test]
fn addresses_on_this_machine_need_permission() {
    let secret = place(&[("secret.txt", "TOPSECRET")]);
    let path = secret.path().canonicalize().unwrap();
    let (port, seen) = server(
        "<title>App</title><h1>My app</h1><script>\
         fetch('file:///etc/hosts').then(r => r.text()).then(t => document.body.append(t))\
         </script><iframe src='file:///etc/hosts'></iframe>",
    );
    let page = |local, path: &str| {
        Page::new(PageSource::Url {
            url: format!("http://localhost:{port}{path}"),
            local,
        })
    };
    let tools = toolbox();
    let refused = tools.read_page(&path, &page(false, "/")).unwrap_err();
    assert!(refused.to_string().contains("hint:"), "{refused}");
    assert!(seen.lock().unwrap().is_empty());

    let read = tools.read_page(&path, &page(true, "/")).unwrap();
    assert_eq!((read.title.as_str(), read.status), ("App", Some(200)));
    assert_eq!(read.text, "# My app");
    assert_eq!(read.url, Some(format!("http://localhost:{port}/")));
    let missing = tools.read_page(&path, &page(true, "/none")).unwrap();
    assert_eq!(missing.status, Some(404));

    for bad in ["file:///etc/hosts", "chrome://version", "javascript:1", ""] {
        let page = Page::new(PageSource::Url {
            url: bad.into(),
            local: true,
        });
        let result = tools.read_page(&path, &page);
        assert!(matches!(result, Err(Error::InvalidRequest(_))), "{bad}");
    }
}

#[test]
fn a_page_becomes_text() {
    let dir = place(&[
        (
            "page.html",
            r#"<!doctype html><meta charset=utf-8><title>Bericht</title>
            <style>.gone{display:none}</style><h1>Der  <em>Titel</em></h1>
            <p>Ein <a href="https://example.com/a">Link</a> und <b>fett</b>.<br>Neue Zeile</p>
            <p class=gone>unsichtbar</p><p style="visibility:hidden">auch nicht</p>
            <ul><li>eins<li>zwei<ol><li>innen</ol></ul>
            <table><tr><th>A<th>B<tr><td>1<td>x|y</table>
            <pre>a
  b</pre><img src=x.png alt="Ein Bild">
            <input name=ort value=Kiel><input type=password value=geheim><button>Los</button>
            <div id=late></div><script type=module>
            import {word} from './part.js';
            const data = await (await fetch('data.json')).json();
            late.textContent = word + data.n;
            nothere();
            </script>"#,
        ),
        ("part.js", "export const word = 'Modul ';"),
        ("data.json", r#"{"n": 42}"#),
    ]);
    let page = toolbox().read_page(dir.path(), &file("page.html")).unwrap();
    assert_eq!((page.title.as_str(), page.url), ("Bericht", None));
    let expected = "# Der Titel

Ein [Link](https://example.com/a) und fett.
Neue Zeile

- eins
- zwei
  1. innen

| A | B |
| --- | --- |
| 1 | x\\|y |

```
a
  b
```

[image: Ein Bild] [field ort: Kiel][button: Los]
Modul 42";
    assert_eq!(page.text, expected);
    let said = page.warnings.join("\n");
    assert!(said.contains("nothere") && said.contains("x.png"), "{said}");
}

#[test]
fn a_page_becomes_a_picture_or_a_pdf() {
    let page = "<!doctype html><body style='margin:0;background:rgb(0,128,255)'>\
                <div style='height:1500px'></div><script>alert('stop')</script>";
    let dir = place(&[("page.html", page)]);
    let tools = toolbox();
    let size = |full_page, scale| {
        let mut page = file("page.html");
        (page.width, page.height) = (300, 200);
        let shot = Screenshot {
            page,
            full_page,
            scale,
        };
        let png = tools.screenshot(dir.path(), &shot).unwrap().png;
        assert!(png.starts_with(b"\x89PNG"));
        let number = |i: usize| u32::from_be_bytes(png[i..i + 4].try_into().unwrap());
        (number(16), number(20))
    };
    assert_eq!(size(false, 1.0), (300, 200));
    assert_eq!(size(true, 1.0), (300, 1500));
    assert_eq!(size(false, 2.0), (600, 400));

    let pdf = |landscape| Pdf {
        page: file("page.html"),
        output: "page.pdf".into(),
        overwrite: landscape,
        landscape,
    };
    let done = tools.render_pdf(dir.path(), &pdf(false)).unwrap();
    let data = std::fs::read(dir.path().join("page.pdf")).unwrap();
    assert!(data.starts_with(b"%PDF"));
    assert_eq!(done.output.bytes, data.len() as u64);
    let again = tools.render_pdf(dir.path(), &pdf(false));
    assert!(matches!(again, Err(Error::OutputExists(_))));
    tools.render_pdf(dir.path(), &pdf(true)).unwrap();
}

#[test]
fn a_page_that_never_rests_does_not_block() {
    let (port, _) = server("<body>here<script>setInterval(() => fetch('/slow'), 100)</script>");
    let begin = Instant::now();
    let page = Page::new(PageSource::Url {
        url: format!("http://127.0.0.1:{port}/"),
        local: true,
    });
    let dir = place(&[("page.html", "<script>for(;;);</script>")]);
    assert_eq!(toolbox().read_page(dir.path(), &page).unwrap().text, "here");
    assert!(begin.elapsed() < Duration::from_secs(12));

    let mut endless = file("page.html");
    endless.timeout = Some(Duration::from_secs(2));
    let begin = Instant::now();
    let result = toolbox().read_page(dir.path(), &endless);
    assert!(matches!(result, Err(Error::TimedOut(_))), "{result:?}");
    assert!(begin.elapsed() < Duration::from_secs(5));
}

fn until(what: &str, mut condition: impl FnMut() -> bool) {
    let begin = Instant::now();
    while !condition() {
        assert!(begin.elapsed() < Duration::from_secs(15), "never: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn nothing_remains_of_a_cancelled_or_killed_film() {
    for (signal, code) in [("-INT", Some(130)), ("-KILL", None)] {
        let dir = place(&[("page.html", MOVING)]);
        // Chrome's profile lies in here, which makes its processes recognisable.
        let temp = tempfile::Builder::new().prefix("egfilm").tempdir().unwrap();
        let mark = temp
            .path()
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        let running = || {
            let ps = Command::new("ps").args(["-axww", "-o", "args"]).output();
            let list = String::from_utf8_lossy(&ps.unwrap().stdout).into_owned();
            list.lines().filter(|l| l.contains(&mark)).count()
        };
        let mut caller = Command::new(env!("CARGO_BIN_EXE_ergaleia"))
            .arg("--tools")
            .arg(packs())
            .arg("-C")
            .arg(dir.path())
            .args(["render", "page.html", "-o", "long.mp4", "--seconds", "600"])
            .env("TMPDIR", temp.path())
            .spawn()
            .unwrap();
        let output = dir.path().join("long.mp4");
        until("the film began", || output.exists());
        assert!(running() > 4);
        let mut kill = Command::new("kill");
        kill.args([signal, &caller.id().to_string()]);
        assert!(kill.status().unwrap().success());
        assert_eq!(caller.wait().unwrap().code(), code);
        until("all processes ended", || running() == 0);
        if code.is_some() {
            assert!(!output.exists());
            let left = std::fs::read_dir(temp.path()).unwrap().count();
            assert_eq!(left, 0, "temporary files remain");
        }
    }
}

#[test]
fn a_film_can_be_laid_over_another() {
    // What it is all for. The colours of the result show both.
    let page = "<body style='margin:0;background:transparent'>\
                <div style='width:32px;height:64px;background:rgb(0,0,255)'>";
    let dir = place(&[("page.html", page)]);
    let tools = toolbox();
    let mut title = film("title.mov", 0.5, 64, 64);
    title.transparent = true;
    tools.render_html(dir.path(), &title, |_| {}).unwrap();
    let job = Job::new(Tool::Ffmpeg, dir.path())
        .args([
            "-f",
            "lavfi",
            "-i",
            "color=red:s=64x64:r=30:d=0.5",
            "-i",
            "title.mov",
        ])
        .args([
            "-filter_complex",
            "overlay=format=auto",
            "-c:v",
            "libx264",
            "out.mp4",
        ])
        .output("out.mp4");
    tools.start(job).unwrap().wait(|_| {}).unwrap();
    let raw = frames(dir.path(), "out.mp4", &[]);
    let pixel = |x: usize| &raw[(32 * 64 + x) * 4..][..3];
    assert!(pixel(10)[2] > 200 && pixel(10)[0] < 60, "{:?}", pixel(10));
    assert!(pixel(54)[0] > 200 && pixel(54)[2] < 60, "{:?}", pixel(54));
}

//! Reads real PDF files through the command line program, which is also the separate process that
//! does the work. Needs no tool packs.
//!
//! The files are written here, so that every test shows what is special about its own.

use ergaleia::{Canceller, Document, Error, Pictures, ReadDocument, Toolbox};
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

const PROGRAM: &str = env!("CARGO_BIN_EXE_ergaleia");

fn toolbox() -> Toolbox {
    Toolbox::installed().document_reader(PROGRAM)
}

fn place() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("ergaleia test ü ")
        .tempdir()
        .unwrap()
}

/// Puts numbered objects together. The first must be the catalogue.
fn pdf(objects: &[Vec<u8>]) -> Vec<u8> {
    let mut file = b"%PDF-1.7\n".to_vec();
    let mut places = Vec::new();
    for (i, object) in objects.iter().enumerate() {
        places.push(file.len());
        file.extend(format!("{} 0 obj ", i + 1).bytes());
        file.extend(object);
        file.extend(b"\nendobj\n");
    }
    let table = file.len();
    file.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
    for place in places {
        file.extend(format!("{place:010} 00000 n \n").bytes());
    }
    let size = objects.len() + 1;
    file.extend(format!("trailer <</Size {size}/Root 1 0 R>>\nstartxref\n{table}\n%%EOF").bytes());
    file
}

fn stream(entries: &str, data: &[u8]) -> Vec<u8> {
    let mut object = format!("<<{entries}/Length {}>> stream\n", data.len()).into_bytes();
    object.extend(data);
    object.extend(b"\nendstream");
    object
}

const FONT: &str =
    "/Font <</F <</Type/Font/Subtype/Type1/BaseFont/Helvetica/Encoding/WinAnsiEncoding>>>>";

/// A document with one page per drawing. `resources` is for all of them, `more` begins with
/// object 3.
fn document(resources: &str, more: Vec<Vec<u8>>, pages: &[&str]) -> Vec<u8> {
    let first = 3 + more.len();
    let kids: Vec<_> = (0..pages.len())
        .map(|i| format!("{} 0 R", first + 2 * i))
        .collect();
    let mut objects = vec![
        b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
        format!(
            "<</Type/Pages/Count {}/Kids[{}]>>",
            pages.len(),
            kids.join(" ")
        )
        .into_bytes(),
    ];
    objects.extend(more);
    for (i, page) in pages.iter().enumerate() {
        let content = first + 2 * i + 1;
        objects.push(
            format!(
                "<</Type/Page/Parent 2 0 R/MediaBox[0 0 600 800]/Resources<<{resources}>>\
                 /Contents {content} 0 R>>"
            )
            .into_bytes(),
        );
        // Latin-1, which is what the font's encoding expects.
        let latin: Vec<u8> = page.chars().map(|c| c as u8).collect();
        objects.push(stream("", &latin));
    }
    pdf(&objects)
}

fn text_at(x: u32, y: u32, size: u32, text: &str) -> String {
    format!("BT /F {size} Tf {x} {y} Td ({text}) Tj ET\n")
}

fn read(dir: &Path, file: &[u8], pictures: Pictures) -> ergaleia::Result<Document> {
    std::fs::write(dir.join("in.pdf"), file).unwrap();
    let mut request = ReadDocument::new("in.pdf", "out");
    request.pictures = pictures;
    request.timeout = Some(Duration::from_secs(60));
    toolbox().read_document(dir, &request)
}

fn text(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("out/document.md")).unwrap()
}

/// Width, height and whether anything but white is on it. PNG keeps the size at a fixed place.
fn size(png: &Path) -> (u32, u32) {
    let data = std::fs::read(png).unwrap();
    assert_eq!(&data[1..4], b"PNG");
    let number = |at: usize| u32::from_be_bytes(data[at..at + 4].try_into().unwrap());
    (number(16), number(20))
}

/// The most important property: a wrong number is worse than none. Every number once in one piece
/// and once with each character placed on its own, as many programs write them.
#[test]
fn numbers_arrive_unchanged() {
    let numbers = [
        "1.250,00",
        "1.310,50",
        "11.111,11",
        "-17,10",
        "2011-11-01",
        "71 %",
    ];
    let mut page = String::new();
    let widths = |c: char| match c {
        '.' | ',' | ' ' => 278,
        '-' => 333,
        '%' => 889,
        _ => 556,
    };
    for (i, number) in numbers.iter().enumerate() {
        let y = 700 - 40 * i as u32;
        page += &text_at(50, y, 11, number);
        let mut x = 300.0;
        for c in number.chars() {
            page += &format!("BT /F 11 Tf {x:.3} {y} Td ({c}) Tj ET\n");
            x += f64::from(widths(c)) * 11.0 / 1000.0;
        }
    }
    let dir = place();
    read(
        dir.path(),
        &document(FONT, vec![], &[&page]),
        Pictures::Auto,
    )
    .unwrap();
    let text = text(dir.path());
    let found: Vec<_> = text.lines().filter(|l| l.contains('\t')).collect();
    let wanted: Vec<_> = numbers.iter().map(|n| format!("{n}\t{n}")).collect();
    assert_eq!(found, wanted, "{text}");
}

#[test]
fn headings_paragraphs_columns_and_umlauts() {
    let page = [
        text_at(50, 740, 22, "Größe und Übermaß"),
        text_at(50, 700, 11, "Links steht der erste Satz,"),
        text_at(50, 687, 11, "der hier weitergeht."),
        text_at(50, 650, 11, "Ein neuer Absatz links."),
        text_at(320, 700, 11, "Rechts geht es danach weiter."),
    ]
    .concat();
    let dir = place();
    let done = read(
        dir.path(),
        &document(FONT, vec![], &[&page]),
        Pictures::Auto,
    )
    .unwrap();
    assert_eq!(
        text(dir.path()),
        "<!-- page 1 -->\n\n# Größe und Übermaß\n\nLinks steht der erste Satz,\nder hier \
         weitergeht.\n\nEin neuer Absatz links.\n\nRechts geht es danach weiter.\n\n"
    );
    assert_eq!(done.outputs[0].name, "out/document.md");
    assert_eq!(done.outputs.len(), 1, "a PDF has no pictures unless asked");
    assert_eq!(done.pages[0].advice, None);
    assert!(done.warnings.is_empty(), "{:?}", done.warnings);
}

#[test]
fn a_page_says_when_it_needs_a_look() {
    let table: String = (0..4)
        .flat_map(|row| (0..4).map(move |cell| (row, cell)))
        .map(|(row, cell)| text_at(50 + 120 * cell, 700 - 20 * row, 11, "Wert"))
        .collect();
    let scan = "q 600 0 0 800 0 0 cm /I Do Q";
    let picture = stream(
        "/Type/XObject/Subtype/Image/Width 2/Height 2/ColorSpace/DeviceGray/BitsPerComponent 8",
        &[0, 255, 255, 0],
    );
    let plain = text_at(50, 700, 11, "Nur Text.");
    let resources = format!("{FONT}/XObject<</I 3 0 R>>");
    let file = document(&resources, vec![picture], &[&plain, scan, "", &table]);
    let dir = place();
    let done = read(dir.path(), &file, Pictures::Pages(vec![2, 2])).unwrap();
    let advice: Vec<_> = done.pages.iter().map(|p| p.advice.as_deref()).collect();
    assert_eq!(advice[0], None);
    assert!(advice[1].unwrap().contains("no text"), "{advice:?}");
    assert_eq!(advice[2], None, "a blank page is no scan");
    assert!(advice[3].unwrap().contains("table"), "{advice:?}");
    assert_eq!(done.pages[1].characters, 0);
    assert_eq!(done.pages[1].picture.as_deref(), Some("out/pages/002.png"));
    assert!(text(dir.path()).contains("<!-- page 4 -->"));

    // 600 x 800 points, drawn with the longer side at 1600 pixels.
    assert_eq!(size(&dir.path().join("out/pages/002.png")), (1200, 1600));
    let files = std::fs::read_dir(dir.path().join("out/pages")).unwrap();
    assert_eq!(files.count(), 1);
}

#[test]
fn results_replace_nothing_unless_allowed() {
    let file = document(FONT, vec![], &[&text_at(50, 700, 11, "eins"), ""]);
    let dir = place();
    let out = dir.path().join("out");
    std::fs::create_dir_all(out.join("pages")).unwrap();
    std::fs::write(out.join("pages/002.png"), "mine").unwrap();
    std::fs::write(out.join("notes.txt"), "mine").unwrap();

    let refused = read(dir.path(), &file, Pictures::All);
    assert!(matches!(&refused, Err(Error::OutputExists(n)) if n == "out/pages/002.png"));
    assert!(!out.join("document.md").exists(), "all or nothing");
    assert!(!out.join("pages/001.png").exists(), "all or nothing");

    let mut request = ReadDocument::new("in.pdf", "out");
    request.pictures = Pictures::All;
    request.overwrite = true;
    let done = toolbox().read_document(dir.path(), &request).unwrap();
    assert_eq!(done.outputs.len(), 3);
    assert_ne!(std::fs::read(out.join("pages/002.png")).unwrap(), b"mine");
    assert_eq!(std::fs::read(out.join("notes.txt")).unwrap(), b"mine");
}

#[test]
fn unusable_requests_and_files_are_explained() {
    let dir = place();
    let file = document(FONT, vec![], &[&text_at(50, 700, 11, "eins")]);
    let unreadable = |file: &[u8]| match read(dir.path(), file, Pictures::Auto) {
        Err(Error::DocumentUnreadable { message, .. }) => message,
        other => panic!("{other:?}"),
    };
    assert!(unreadable(include_bytes!("data/locked.pdf")).contains("password"));
    assert!(unreadable(b"PK\x03\x04 a Word file").contains("not a PDF"));
    assert!(unreadable(b"").contains("not a PDF"));
    assert!(unreadable(b"%PDF-1.7\nnothing else").contains("damaged"));

    let far = read(dir.path(), &file, Pictures::Pages(vec![1, 7]));
    assert!(
        matches!(&far, Err(Error::InvalidRequest(m)) if m.contains("no page 7")),
        "{far:?}"
    );
    for (name, output) in [
        ("../in.pdf", "out"),
        ("in.pdf", "../out"),
        ("gone.pdf", "out"),
    ] {
        let done = toolbox().read_document(dir.path(), &ReadDocument::new(name, output));
        assert!(matches!(done, Err(Error::InvalidRequest(_))), "{done:?}");
    }
    assert!(!dir.path().join("out").exists());
}

/// A program that forgot to call `document_worker` must not be started again as something else.
#[test]
fn a_program_without_the_first_call_is_told() {
    let dir = place();
    std::fs::write(dir.path().join("in.pdf"), "").unwrap();
    let done = Toolbox::installed().read_document(dir.path(), &ReadDocument::new("in.pdf", "out"));
    assert!(matches!(done, Err(Error::ToolMissing { .. })), "{done:?}");
}

/// Eight levels of drawings, each repeating the next one thirty times: 3 KB that never end.
fn endless() -> Vec<u8> {
    let forms = (0..9)
        .map(|level| {
            let (next, content) = match level {
                8 => (3, "0 0 10 10 re f".into()),
                _ => (4 + level, "/F Do ".repeat(30)),
            };
            let entries = format!(
                "/Type/XObject/Subtype/Form/BBox[0 0 9 9]/Resources<</XObject<</F {next} 0 R>>>>"
            );
            stream(&entries, content.as_bytes())
        })
        .collect();
    document("/XObject<</F 3 0 R>>", forms, &["/F Do"])
}

#[test]
fn an_endless_document_is_stopped() {
    let dir = place();
    std::fs::write(dir.path().join("in.pdf"), endless()).unwrap();
    let mut request = ReadDocument::new("in.pdf", "out");
    request.timeout = Some(Duration::from_secs(1));
    let begin = Instant::now();
    let done = toolbox().read_document(dir.path(), &request);
    assert!(matches!(done, Err(Error::TimedOut(_))), "{done:?}");

    request.timeout = None;
    let canceller = Canceller::default();
    let tools = toolbox().cancelled_by(canceller.clone());
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(500));
        canceller.cancel();
    });
    let done = tools.read_document(dir.path(), &request);
    assert!(matches!(done, Err(Error::Cancelled)), "{done:?}");
    assert!(begin.elapsed() < Duration::from_secs(20));
    assert!(!dir.path().join("out").exists());
}

/// 6 KB that unpack to a picture of 3.6 GB.
#[test]
fn a_document_cannot_fill_the_memory() {
    let dir = place();
    let done = read(dir.path(), include_bytes!("data/bomb.pdf"), Pictures::All);
    let message = done.unwrap_err().to_string();
    assert!(message.contains("memory"), "{message}");
}

#[test]
fn command_line() {
    let dir = place();
    let page = text_at(50, 700, 11, "eins");
    std::fs::write(
        dir.path().join("-in.pdf"),
        document(FONT, vec![], &[&page, &page, &page]),
    )
    .unwrap();
    let run = |args: &[&str]| {
        let mut command = Command::new(PROGRAM);
        command.arg("-C").arg(dir.path()).args(args);
        let done = command.output().unwrap();
        let text = String::from_utf8(done.stdout).unwrap();
        (done.status.success(), text)
    };
    let (ok, answer) = run(&[
        "--json",
        "document",
        "-o",
        "out",
        "--pictures",
        "1,3-3",
        "--size",
        "200",
        "--",
        "-in.pdf",
    ]);
    assert!(ok, "{answer}");
    let answer: serde_json::Value = serde_json::from_str(&answer).unwrap();
    assert_eq!(answer["pages"][2]["picture"], "out/pages/003.png");
    assert_eq!(answer["pages"][1]["picture"], serde_json::Value::Null);
    assert_eq!(size(&dir.path().join("out/pages/001.png")), (150, 200));
    for wrong in ["0", "3-1", "x", "1-4000000000", ""] {
        assert!(!run(&["document", "-o", "b", "--pictures", wrong, "--", "-in.pdf"]).0);
    }

    // Before any browser is started: the picture would be a PNG file with a wrong name.
    let (ok, answer) = run(&["--json", "screenshot", "page.html", "-o", "page.jpg"]);
    assert!(!ok && answer.contains(".png"), "{answer}");
    let (ok, answer) = run(&["--json", "preview", "film.mp4", "-o", "sheet.png"]);
    assert!(!ok && answer.contains(".jpg"), "{answer}");
}

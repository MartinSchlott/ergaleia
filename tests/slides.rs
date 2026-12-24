//! Draws slides with the real browser. Needs the pack `browser`, like `browser.rs`.
//!
//! The pictures are checked at single points: what is where, and in which colour.

use ergaleia::{Document, Error, Pack, Pictures, ReadDocument, Toolbox};
use std::path::{Path, PathBuf};
use std::process::Command;

mod shared;
use shared::{links, office, place, xml};

const SCHEME: &str = "<a:themeElements><a:clrScheme><a:dk1><a:srgbClr val=\"000000\"/></a:dk1><a:lt1>\
    <a:srgbClr val=\"FFFFFF\"/></a:lt1><a:accent1><a:srgbClr val=\"0000FF\"/></a:accent1><a:accent2>\
    <a:srgbClr val=\"00FF00\"/></a:accent2></a:clrScheme></a:themeElements>";

/// `None` stands for a machine without the browser.
fn toolbox(browser: bool) -> Toolbox {
    let tools = match browser {
        true => Toolbox::from_pack_dirs([(Pack::Browser, browser_copy())]).unwrap(),
        false => Toolbox::from_pack_dirs([]).unwrap(),
    };
    tools.document_reader(env!("CARGO_BIN_EXE_ergaleia"))
}

/// Outside of "Documents", as `browser.rs` explains.
fn browser_copy() -> PathBuf {
    let source = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tools/dist/macos-arm64")
        .join("browser");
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
        // Another test may have been faster.
        let _ = std::fs::rename(half.path().join("browser"), &copy);
    }
    copy
}

fn read(dir: &Path, file: &[u8], pictures: Pictures, browser: bool) -> ergaleia::Result<Document> {
    std::fs::write(dir.join("in.pptx"), file).unwrap();
    let mut request = ReadDocument::new("in.pptx", "out");
    request.pictures = pictures;
    request.picture_size = 1000;
    request.overwrite = true;
    toolbox(browser).read_document(dir, &request)
}

/// Red, green and blue of a point of the slide, which is 1000 by 500 pixels large.
fn points<const N: usize>(dir: &Path, page: u32, at: [(u32, u32); N]) -> [[u8; 3]; N] {
    let file = std::fs::File::open(dir.join(format!("out/pages/{page:03}.png"))).unwrap();
    let mut picture = png::Decoder::new(std::io::BufReader::new(file))
        .read_info()
        .unwrap();
    let mut data = vec![0; picture.output_buffer_size().unwrap()];
    let info = picture.next_frame(&mut data).unwrap();
    assert_eq!((info.width, info.height), (1000, 500));
    let samples = info.color_type.samples();
    at.map(|(x, y)| {
        let start = y as usize * info.line_size + x as usize * samples;
        data[start..start + 3].try_into().unwrap()
    })
}

const WHITE: [u8; 3] = [255; 3];
const RED: [u8; 3] = [255, 0, 0];
const BLUE: [u8; 3] = [0, 0, 255];
const GREEN: [u8; 3] = [0, 255, 0];

/// Positions in pixels.
fn xfrm(name: &str, [x, y, w, h]: [i32; 4], more: &str) -> String {
    let [x, y, w, h] = [x, y, w, h].map(|n| n * 9525);
    format!(
        "<{name}><a:off x=\"{x}\" y=\"{y}\"/><a:ext cx=\"{w}\" cy=\"{h}\"/>{more}</{}>",
        name.split(' ').next().unwrap()
    )
}

fn shape(xfrm: &str, geometry: &str, fill: &str) -> String {
    format!(
        "<p:sp><p:nvSpPr><p:cNvPr id=\"2\" name=\"x\"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr>{xfrm}\
         <a:prstGeom prst=\"{geometry}\"><a:avLst/></a:prstGeom><a:solidFill>{fill}</a:solidFill>\
         </p:spPr></p:sp>"
    )
}

fn at(position: [i32; 4]) -> String {
    xfrm("a:xfrm", position, "")
}

fn scheme(name: &str) -> String {
    format!("<a:schemeClr val=\"{name}\"/>")
}

fn tree(shapes: &str) -> String {
    format!("<p:cSld><p:spTree>{shapes}</p:spTree></p:cSld>")
}

/// Id, kind and target.
type Link<'a> = (&'a str, &'a str, &'a str);

/// Slides with their own references, on a common layout, master and theme.
fn deck(slides: &[(&str, &[Link])], more: Vec<(&'static str, Vec<u8>)>) -> Vec<u8> {
    let names: Vec<(String, String, String)> = (1..=slides.len())
        .map(|n| {
            (
                format!("rId{n}"),
                format!("ppt/slides/slide{n}.xml"),
                format!("ppt/slides/_rels/slide{n}.xml.rels"),
            )
        })
        .collect();
    let list: String = names
        .iter()
        .map(|(id, _, _)| format!("<p:sldId r:id=\"{id}\"/>"))
        .collect();
    let list = format!(
        "<p:sldIdLst>{list}</p:sldIdLst><p:sldSz cx=\"{}\" cy=\"{}\"/>",
        1000 * 9525,
        500 * 9525
    );
    let targets: Vec<_> = names
        .iter()
        .map(|(id, part, _)| (id.as_str(), "slide", part.strip_prefix("ppt/").unwrap()))
        .collect();
    // The master gives the title its place, the layout only mentions it.
    let title = format!(
        "<p:sp><p:nvSpPr><p:cNvPr id=\"3\" name=\"t\"/><p:cNvSpPr/><p:nvPr><p:ph type=\"title\"/>\
         </p:nvPr></p:nvSpPr><p:spPr>{}</p:spPr><p:txBody><a:bodyPr/><a:p><a:r><a:t>MUSTER</a:t></a:r>\
         </a:p></p:txBody></p:sp>",
        at([0, 400, 1000, 100])
    );
    let bar = shape(&at([980, 0, 20, 500]), "rect", &scheme("accent2"));
    let master = tree(&(title.clone() + &bar))
        + "<p:clrMap bg1=\"lt1\" tx1=\"dk1\" accent1=\"accent1\" accent2=\"accent2\"/>";
    let layout = tree(&title.replace(&at([0, 400, 1000, 100]), ""));
    let mut parts = vec![
        ("ppt/presentation.xml", xml("p:presentation", &list)),
        ("ppt/_rels/presentation.xml.rels", links(&targets)),
        (
            "ppt/slideLayouts/slideLayout1.xml",
            xml("p:sldLayout", &layout),
        ),
        (
            "ppt/slideLayouts/_rels/slideLayout1.xml.rels",
            links(&[("rId1", "slideMaster", "../slideMasters/slideMaster1.xml")]),
        ),
        (
            "ppt/slideMasters/slideMaster1.xml",
            xml("p:sldMaster", &master),
        ),
        (
            "ppt/slideMasters/_rels/slideMaster1.xml.rels",
            links(&[("rId1", "theme", "../theme/theme1.xml")]),
        ),
        ("ppt/theme/theme1.xml", xml("a:theme", SCHEME)),
    ];
    for ((_, part, list), (content, own)) in names.iter().zip(slides) {
        let mut all = vec![("rId100", "slideLayout", "../slideLayouts/slideLayout1.xml")];
        all.extend(own.iter());
        parts.push((part, xml("p:sld", content)));
        parts.push((list, links(&all)));
    }
    parts.extend(more);
    office("ppt/presentation.xml", "presentationml.presentation", parts)
}

#[test]
fn shapes_lie_where_the_slide_puts_them() {
    let red = "<a:srgbClr val=\"FF0000\"/>";
    let group = format!(
        "<p:grpSp><p:grpSpPr>{}</p:grpSpPr>{}</p:grpSp>",
        // Twice as large as inside.
        xfrm(
            "a:xfrm",
            [400, 100, 200, 200],
            "<a:chOff x=\"0\" y=\"0\"/><a:chExt cx=\"952500\" cy=\"952500\"/>"
        ),
        shape(&at([50, 50, 50, 50]), "rect", red)
    );
    let title = "<p:sp><p:nvSpPr><p:cNvPr id=\"9\" name=\"t\"/><p:cNvSpPr/><p:nvPr><p:ph type=\"title\"/>\
                 </p:nvPr></p:nvSpPr><p:spPr><a:solidFill><a:schemeClr val=\"tx1\"/></a:solidFill></p:spPr>\
                 </p:sp>";
    let first = tree(
        &[
            shape(&at([0, 0, 100, 100]), "rect", &scheme("accent1")),
            shape(&at([200, 0, 100, 100]), "ellipse", red),
            // A quarter turn makes the flat one upright.
            shape(
                &xfrm("a:xfrm rot=\"5400000\"", [650, 100, 200, 20], ""),
                "rect",
                red,
            ),
            group,
            title.into(),
        ]
        .concat(),
    );
    let dark =
        "<p:cSld><p:bg><p:bgPr><a:solidFill><a:srgbClr val=\"FF0000\"/></a:solidFill></p:bgPr>\
                </p:bg><p:spTree/></p:cSld>";
    let dir = place();
    let file = deck(&[(&first, &[]), (dark, &[])], vec![]);
    let done = read(dir.path(), &file, Pictures::Auto, true).unwrap();
    let pictures: Vec<_> = done.pages.iter().map(|p| p.picture.as_deref()).collect();
    assert_eq!(
        pictures,
        [Some("out/pages/001.png"), Some("out/pages/002.png")]
    );
    assert!(done.warnings.iter().any(|w| w.contains("redrawn")));
    let seen = points(
        dir.path(),
        1,
        [
            (50, 50),
            (205, 5),
            (250, 50),
            (450, 150),
            (550, 250),
            (750, 20),
            (670, 110),
            (10, 450),
            (990, 250),
        ],
    );
    let black = [0; 3];
    assert_eq!(
        seen,
        [BLUE, WHITE, RED, WHITE, RED, RED, WHITE, black, GREEN]
    );
    assert_eq!(
        points(dir.path(), 2, [(500, 250), (990, 250)]),
        [RED, GREEN]
    );
}

#[test]
fn pictures_tables_and_diagrams_are_drawn() {
    // Left half red, right half blue.
    let mut picture = Vec::new();
    let mut encoder = png::Encoder::new(&mut picture, 2, 1);
    encoder.set_color(png::ColorType::Rgb);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&[255, 0, 0, 0, 0, 255]).unwrap();
    writer.finish().unwrap();
    let pic = |position, cut: &str| {
        format!(
            "<p:pic><p:nvPicPr><p:cNvPr id=\"4\" name=\"b\"/><p:nvPr/></p:nvPicPr><p:blipFill><a:blip \
             r:embed=\"rId1\"/>{cut}</p:blipFill><p:spPr>{}<a:prstGeom prst=\"rect\"/></p:spPr></p:pic>",
            at(position)
        )
    };
    let frame = |position, content: &str| {
        format!(
            "<p:graphicFrame>{}<a:graphic><a:graphicData>{content}</a:graphicData></a:graphic>\
             </p:graphicFrame>",
            xfrm("p:xfrm", position, "")
        )
    };
    let cell = |fill: &str| format!("<a:tc><a:txBody/><a:tcPr>{fill}</a:tcPr></a:tc>");
    let green = "<a:solidFill><a:schemeClr val=\"accent2\"/></a:solidFill>";
    // The style is only named, which is how some programs write it.
    let table = format!(
        "<a:tbl><a:tblPr firstRow=\"1\"><a:tableStyleId>{{5C22544A-7EE6-4342-B048-85BDC9FD1C3A}}\
         </a:tableStyleId></a:tblPr><a:tblGrid><a:gridCol w=\"952500\"/><a:gridCol w=\"952500\"/>\
         </a:tblGrid><a:tr h=\"476250\">{0}{0}</a:tr><a:tr h=\"476250\">{0}{1}</a:tr></a:tbl>",
        cell(""),
        cell(green)
    );
    let slide = tree(
        &[
            pic([0, 0, 200, 100], ""),
            pic([0, 200, 200, 100], "<a:srcRect l=\"50000\"/>"),
            frame([300, 0, 200, 100], &table),
            frame([600, 0, 200, 200], "<a:relIds r:dm=\"rId2\"/>"),
        ]
        .concat(),
    );
    let drawing = tree(&shape(
        &at([100, 100, 100, 100]),
        "rect",
        &scheme("accent1"),
    ))
    .replace("<p:cSld>", "")
    .replace("</p:cSld>", "");
    let own = [
        ("rId1", "image", "../media/a.png"),
        ("rId2", "diagramData", "../diagrams/data1.xml"),
        ("rId3", "diagramDrawing", "../diagrams/drawing1.xml"),
    ];
    let more = vec![
        ("ppt/media/a.png", picture),
        (
            "ppt/diagrams/data1.xml",
            xml("a:dataModel", "<a:dataModelExt relId=\"rId3\"/>"),
        ),
        ("ppt/diagrams/drawing1.xml", xml("p:drawing", &drawing)),
    ];
    let dir = place();
    let file = deck(&[(&slide, &own)], more);
    read(dir.path(), &file, Pictures::All, true).unwrap();
    let seen = points(
        dir.path(),
        1,
        [
            (20, 50),
            (180, 50),
            (150, 250),
            (350, 20),
            (450, 80),
            (650, 50),
            (750, 150),
        ],
    );
    assert_eq!(seen, [RED, BLUE, BLUE, BLUE, GREEN, WHITE, BLUE]);
}

/// Text cannot become part of the page, and the page has no network.
#[test]
fn a_slide_cannot_run_anything() {
    let text =
        "&lt;/style&gt;&lt;/p&gt;&lt;script&gt;document.body.innerHTML=''&lt;/script&gt;&lt;img \
                src='https://example.com/'&gt;";
    let font = "x';}*{display:none}";
    let shape = shape(
        &at([0, 0, 1000, 500]),
        "rect",
        "<a:srgbClr val=\"FF0000\"/>",
    )
    .replace(
        "</p:sp>",
        &format!(
            "<p:txBody><a:bodyPr/><a:p><a:r><a:rPr><a:latin typeface=\"{font}\"/></a:rPr>\
             <a:t>{text}</a:t></a:r></a:p></p:txBody></p:sp>"
        ),
    );
    let dir = place();
    let done = read(
        dir.path(),
        &deck(&[(&tree(&shape), &[])], vec![]),
        Pictures::All,
        true,
    );
    assert_eq!(done.unwrap().warnings.len(), 1);
    assert_eq!(points(dir.path(), 1, [(900, 450)]), [RED]);
}

#[test]
fn slides_without_the_browser() {
    let slide = tree("");
    let file = deck(&[(&slide, &[]), (&slide, &[])], vec![]);
    let dir = place();
    let done = read(dir.path(), &file, Pictures::Auto, false).unwrap();
    assert_eq!(done.outputs.len(), 1);
    assert!(
        done.warnings[0].contains("not installed"),
        "{:?}",
        done.warnings
    );
    let quiet = read(dir.path(), &file, Pictures::None, false).unwrap();
    assert!(quiet.warnings.is_empty(), "{:?}", quiet.warnings);

    let wanted = read(dir.path(), &file, Pictures::Pages(vec![2]), false).unwrap_err();
    assert!(matches!(wanted, Error::ToolMissing { .. }), "{wanted:?}");
    let absent = read(dir.path(), &file, Pictures::Pages(vec![3]), true).unwrap_err();
    assert!(absent.to_string().contains("no page 3"), "{absent}");
    let done = read(dir.path(), &file, Pictures::Pages(vec![2]), true).unwrap();
    assert_eq!(done.pages[0].picture, None);
    assert_eq!(done.pages[1].picture.as_deref(), Some("out/pages/002.png"));
}

//! Puts Office files together from their parts.

use std::io::Write;
use zip::write::SimpleFileOptions;

const HEAD: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#;
const SPACES: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"
 xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"
 xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"
 xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
 xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart"
 xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"
 xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"
 xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"
 xmlns:v="urn:schemas-microsoft-com:vml"
 xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006""#;

pub fn place() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("ergaleia test ü ")
        .tempdir()
        .unwrap()
}

/// `parts` are names and contents.
pub fn archive(parts: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, data) in parts {
        zip.start_file(*name, SimpleFileOptions::default()).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

pub fn xml(root: &str, content: &str) -> Vec<u8> {
    format!("{HEAD}\n<{root} {SPACES}>{content}</{root}>").into_bytes()
}

/// Entries are id, type and target; an address counts as external.
pub fn links(entries: &[(&str, &str, &str)]) -> Vec<u8> {
    let entries: String = entries
        .iter()
        .map(|(id, kind, target)| {
            let mode = match target.starts_with("http") {
                true => r#" TargetMode="External""#,
                false => "",
            };
            format!(
                "<Relationship Id=\"{id}\" Target=\"{target}\"{mode} Type=\"http://schemas.\
                 openxmlformats.org/officeDocument/2006/relationships/{kind}\"/>"
            )
        })
        .collect();
    format!(
        "{HEAD}<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/\
         relationships\">{entries}</Relationships>"
    )
    .into_bytes()
}

pub fn office(main: &str, kind: &str, parts: Vec<(&str, Vec<u8>)>) -> Vec<u8> {
    let types = format!(
        "{HEAD}<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
         <Override PartName=\"/{main}\" ContentType=\"application/vnd.openxmlformats-officedocument.\
         {kind}.main+xml\"/></Types>"
    );
    let mut all = vec![
        ("[Content_Types].xml", types.into_bytes()),
        ("_rels/.rels", links(&[("rId1", "officeDocument", main)])),
    ];
    all.extend(parts);
    archive(&all)
}

//! Gives a local page its files.
//!
//! The page does not come from `file://`. Chrome gives such pages no origin, so script modules,
//! `fetch` and web fonts fail, which authors do not expect. Instead the working directory appears
//! as a web site whose name cannot exist (RFC 2606), and we answer its requests ourselves.

use crate::files;
use serde_json::Value;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

pub(super) const ORIGIN: &str = "https://page.invalid/";

/// Larger files are handed out in pieces, which Chrome requests for video and sound.
const WHOLE_FILE_LIMIT: u64 = 64 << 20;
const PIECE: u64 = 4 << 20;

pub(super) struct Served {
    pub status: u16,
    pub headers: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
}

/// The address of a file in the working directory.
pub(super) fn address(name: &str) -> String {
    let mut url = String::from(ORIGIN);
    for byte in name.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b'.' | b'-' | b'_' => {
                url.push(byte.into())
            }
            _ => url.push_str(&format!("%{byte:02X}")),
        }
    }
    url
}

pub(super) fn serve(dir: &Path, url: &str, headers: &Value) -> Result<Served, String> {
    let Some(rest) = url.strip_prefix(ORIGIN) else {
        return Err(
            "local pages have no network access; put the file into the working directory".into(),
        );
    };
    let name = rest.split(['?', '#']).next().unwrap_or_default();
    let name = decode(name).ok_or("the address is malformed")?;
    // Chrome asks for it on its own.
    if name == "favicon.ico" {
        return Ok(empty(204));
    }
    let path = files::inside(dir, &name).map_err(|e| e.to_string())?;
    let read = || -> std::io::Result<Served> {
        let mut file = File::open(&path)?;
        let size = file.metadata()?.len();
        let range = headers.as_object().and_then(|h| {
            let (_, range) = h.iter().find(|(k, _)| k.eq_ignore_ascii_case("range"))?;
            parse_range(range.as_str()?)
        });
        let mut served = empty(200);
        served.headers = vec![
            ("Content-Type", media_type(&name).into()),
            ("Accept-Ranges", "bytes".into()),
        ];
        let (start, length) = match range {
            Some((start, _)) if start >= size => return Ok(empty(416)),
            Some((start, end)) => {
                let end = end.unwrap_or(u64::MAX).min(size - 1).min(start + PIECE - 1);
                served.status = 206;
                let value = format!("bytes {start}-{end}/{size}");
                served.headers.push(("Content-Range", value));
                (start, end - start + 1)
            }
            None if size > WHOLE_FILE_LIMIT => {
                return Err(std::io::Error::other("the file is too large for a page"))
            }
            None => (0, size),
        };
        file.seek(SeekFrom::Start(start))?;
        file.take(length).read_to_end(&mut served.body)?;
        Ok(served)
    };
    if !path.is_file() {
        return Err("there is no such file in the working directory".into());
    }
    read().map_err(|e| e.to_string())
}

fn empty(status: u16) -> Served {
    Served {
        status,
        headers: Vec::new(),
        body: Vec::new(),
    }
}

/// `bytes=5-` or `bytes=5-9`. Chrome uses no other form.
fn parse_range(text: &str) -> Option<(u64, Option<u64>)> {
    let (start, end) = text.strip_prefix("bytes=")?.split_once('-')?;
    let end = match end {
        "" => None,
        end => Some(end.parse().ok()?),
    };
    let start = start.parse().ok()?;
    end.is_none_or(|e| e >= start).then_some((start, end))
}

fn decode(text: &str) -> Option<String> {
    let mut bytes = Vec::new();
    let mut rest = text.bytes();
    while let Some(byte) = rest.next() {
        if byte == b'%' {
            let digits = [rest.next()?, rest.next()?];
            let digits = std::str::from_utf8(&digits).ok()?;
            bytes.push(u8::from_str_radix(digits, 16).ok()?);
        } else {
            bytes.push(byte);
        }
    }
    String::from_utf8(bytes).ok()
}

fn media_type(name: &str) -> &'static str {
    let ending = name.rsplit('.').next().unwrap_or_default();
    match ending.to_ascii_lowercase().as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "wav" => "audio/wav",
        "wasm" => "application/wasm",
        "txt" | "md" | "csv" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_files_of_the_directory_are_served() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::write(root.join("a ü.txt"), "0123456789").unwrap();
        std::os::unix::fs::symlink("/etc/hosts", root.join("link")).unwrap();
        let get = |url: &str, headers| serve(&root, url, &headers);

        let whole = get(&address("a ü.txt"), json!({})).unwrap();
        assert_eq!((whole.status, whole.body.len()), (200, 10));
        let part = get(&address("a ü.txt"), json!({"range": "bytes=2-4"})).unwrap();
        assert_eq!((part.status, part.body.as_slice()), (206, &b"234"[..]));
        assert_eq!(part.headers[2].1, "bytes 2-4/10");
        let behind = get(&address("a ü.txt"), json!({"Range": "bytes=10-"}));
        assert_eq!(behind.unwrap().status, 416);

        for bad in [
            "https://example.com/a",
            "file:///etc/hosts",
            "https://page.invalid/../a",
            "https://page.invalid/%2e%2e/%2e%2e/etc/hosts",
            "https://page.invalid//etc/hosts",
            "https://page.invalid/link",
            "https://page.invalid/none",
            "https://page.invalid/%zz",
        ] {
            assert!(get(bad, json!({})).is_err(), "{bad} was served");
        }
    }
}

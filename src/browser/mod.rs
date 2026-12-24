//! What Chrome does for us: pictures, PDF, text of pages, and films of animated pages.
//!
//! Chrome's own sandbox does not start inside the confinement that the other tools use, and
//! switching it off would expose the user to malicious pages. So Chrome keeps its own sandbox and
//! is restricted in two other ways: local files come only from [`site`], connections only through
//! [`proxy`]. Every call uses a fresh browser with an empty profile.

mod chrome;
mod proxy;
mod render;
mod site;

pub use render::{RenderHtml, Rendered};

use crate::probe::existing;
use crate::{files, Canceller, Error, OutputFile, Result, Tool, Toolbox};
use base64::prelude::{Engine, BASE64_STANDARD};
use chrome::{unexpected, Chrome, Limits};
use proxy::Network;
use serde::Serialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// A page may take this long, unless the caller sets a limit.
const DEFAULT_LIMIT: Duration = Duration::from_secs(60);
/// Text beyond this is cut off.
const TEXT_LIMIT: usize = 1 << 20;
/// Chrome cannot draw higher pictures.
const MAX_HEIGHT: f64 = 16384.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PageSource {
    /// An HTML file in the working directory. It can use the other files there, but no network.
    File(String),
    /// A web page. It cannot use local files.
    Url {
        url: String,
        /// Also allow addresses on this machine and in its local network, for example an app
        /// under development. Off by default, because a page or a caller could otherwise reach
        /// services that trust everybody who can connect.
        local: bool,
    },
}

/// How a page is opened.
#[derive(Debug, Clone)]
pub struct Page {
    pub source: PageSource,
    /// Size of the window in CSS pixels.
    pub width: u32,
    pub height: u32,
    /// Extra time after the page has settled.
    pub wait: Duration,
    /// Limit for the whole call. The default is one minute.
    pub timeout: Option<Duration>,
}

impl Page {
    pub fn new(source: PageSource) -> Self {
        Self {
            source,
            width: 1280,
            height: 800,
            wait: Duration::ZERO,
            timeout: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Screenshot {
    pub page: Page,
    /// The whole page instead of what fits into the window.
    pub full_page: bool,
    /// Pixels per CSS pixel.
    pub scale: f64,
}

/// A picture as PNG.
#[derive(Debug, Clone)]
pub struct Shot {
    pub png: Vec<u8>,
    /// Failed scripts and blocked requests, for whoever wrote the page.
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Pdf {
    pub page: Page,
    /// Where to write it.
    pub output: String,
    pub overwrite: bool,
    /// Sideways A4. The page's own `@page` rule for size and margins comes first.
    pub landscape: bool,
}

/// A page as Markdown, after its scripts have run.
#[derive(Debug, Clone, Serialize)]
pub struct PageText {
    /// Where the page really is, after redirections. `None` for a local file.
    pub url: Option<String>,
    pub status: Option<u16>,
    pub title: String,
    pub text: String,
    pub truncated: bool,
    pub warnings: Vec<String>,
}

impl Toolbox {
    pub fn screenshot(&self, dir: &Path, shot: &Screenshot) -> Result<Shot> {
        if !(0.1..=4.0).contains(&shot.scale) {
            return invalid("scale must be between 0.1 and 4");
        }
        let mut chrome = self.open(dir, &shot.page, shot.scale)?;
        let mut params = json!({"format": "png"});
        if shot.full_page {
            let layout = chrome.call("Page.getLayoutMetrics", json!({}))?;
            let size = |name: &str| layout["cssContentSize"][name].as_f64().unwrap_or(1.0);
            let limit = MAX_HEIGHT / shot.scale;
            if size("height") > limit {
                chrome.warn(format!(
                    "the page is longer than {limit} pixels and was cut off"
                ));
            }
            params["captureBeyondViewport"] = json!(true);
            params["clip"] = json!({
                "x": 0, "y": 0, "scale": 1,
                "width": size("width"), "height": size("height").min(limit),
            });
        }
        let png = decoded(&chrome.call("Page.captureScreenshot", params)?)?;
        let warnings = std::mem::take(&mut chrome.warnings);
        Ok(Shot { png, warnings })
    }

    pub fn render_pdf(&self, dir: &Path, pdf: &Pdf) -> Result<Rendered> {
        let target = new_file(dir, &pdf.output, pdf.overwrite)?;
        let mut chrome = self.open(dir, &pdf.page, 1.0)?;
        let answer = chrome.call(
            "Page.printToPDF",
            json!({
                "printBackground": true,
                "preferCSSPageSize": true,
                "landscape": pdf.landscape,
                "paperWidth": 8.27,
                "paperHeight": 11.69,
            }),
        )?;
        let data = decoded(&answer)?;
        files::write_whole(&target, &data, pdf.overwrite)?;
        Ok(Rendered {
            output: OutputFile {
                name: pdf.output.clone(),
                bytes: data.len() as u64,
            },
            warnings: std::mem::take(&mut chrome.warnings),
        })
    }

    pub fn read_page(&self, dir: &Path, page: &Page) -> Result<PageText> {
        let mut chrome = self.open(dir, page, 1.0)?;
        let mut found = chrome.evaluate(include_str!("read.js"))?;
        let text = |value: &mut Value| match value.take() {
            Value::String(text) => text,
            _ => String::new(),
        };
        let mut content = text(&mut found["text"]);
        let truncated = content.len() > TEXT_LIMIT;
        if truncated {
            let end = (0..=TEXT_LIMIT).rfind(|i| content.is_char_boundary(*i));
            content.truncate(end.unwrap_or(0));
        }
        Ok(PageText {
            url: matches!(page.source, PageSource::Url { .. }).then(|| text(&mut found["url"])),
            status: chrome.status,
            title: text(&mut found["title"]),
            text: content,
            truncated,
            warnings: std::mem::take(&mut chrome.warnings),
        })
    }

    /// Pictures of several local pages that are complete as soon as they are loaded, all in one
    /// browser. Returns which of them failed.
    pub(crate) fn photographs(
        &self,
        site: &Path,
        names: &[String],
        (width, height): (u32, u32),
        scale: f64,
        limit: Duration,
        mut done: impl FnMut(usize, Vec<u8>) -> Result<()>,
    ) -> Result<Vec<usize>> {
        let site = site.canonicalize().map_err(Error::io("open", site))?;
        let mut chrome = self.browser(Some(site), Network::None, self.limits(Some(limit)))?;
        window(&mut chrome, width, height, scale)?;
        let mut failed = Vec::new();
        for (index, name) in names.iter().enumerate() {
            let mut take = || {
                chrome.load(&site::address(name))?;
                decoded(&chrome.call("Page.captureScreenshot", json!({"format": "png"}))?)
            };
            match take() {
                Ok(png) => done(index, png)?,
                // The page is too much for the browser; the next one may not be.
                Err(Error::PageFailed { .. }) => failed.push(index),
                Err(e) => return Err(e),
            }
        }
        Ok(failed)
    }

    fn open(&self, dir: &Path, page: &Page, scale: f64) -> Result<Chrome> {
        let limits = self.limits(Some(page.timeout.unwrap_or(DEFAULT_LIMIT)));
        let (url, site, network) = match &page.source {
            PageSource::File(name) => (
                site::address(name),
                Some(site_root(dir, name)?),
                Network::None,
            ),
            PageSource::Url { url, local } => {
                let lower = url.trim_start().to_ascii_lowercase();
                if !lower.starts_with("http://") && !lower.starts_with("https://") {
                    return invalid("an address must begin with http:// or https://");
                }
                let network = match local {
                    true => Network::Everything,
                    false => Network::Public,
                };
                (url.clone(), None, network)
            }
        };
        let mut chrome = self.browser(site, network, limits)?;
        window(&mut chrome, page.width, page.height, scale)?;
        chrome.open(&url)?;
        chrome.pause(page.wait)?;
        Ok(chrome)
    }

    fn browser(&self, site: Option<PathBuf>, network: Network, limits: Limits) -> Result<Chrome> {
        let program = self.locate(Tool::Browser)?.program;
        Chrome::start(&program, site, network, limits)
    }

    fn limits(&self, limit: Option<Duration>) -> Limits {
        Limits {
            canceller: self.canceller.clone().unwrap_or_default(),
            stop: Canceller::default(),
            deadline: limit.map(|limit| (Instant::now() + limit, limit)),
        }
    }
}

fn invalid<T>(message: &str) -> Result<T> {
    Err(Error::InvalidRequest(message.into()))
}

fn window(chrome: &mut Chrome, width: u32, height: u32, scale: f64) -> Result<()> {
    if !(16..=8192).contains(&width) || !(16..=8192).contains(&height) {
        return invalid("width and height must be between 16 and 8192");
    }
    chrome.call(
        "Emulation.setDeviceMetricsOverride",
        json!({"width": width, "height": height, "deviceScaleFactor": scale, "mobile": false}),
    )?;
    Ok(())
}

/// The directory whose files a local page may use, after checking that the page exists.
fn site_root(dir: &Path, page: &str) -> Result<PathBuf> {
    existing(dir, page)?;
    dir.canonicalize()
        .map_err(Error::io("open the working directory", dir))
}

fn new_file(dir: &Path, name: &str, overwrite: bool) -> Result<PathBuf> {
    let dir = dir
        .canonicalize()
        .map_err(Error::io("open the working directory", dir))?;
    let path = files::inside(&dir, name)?;
    if path.exists() && !overwrite {
        return Err(Error::OutputExists(name.into()));
    }
    Ok(path)
}

fn decoded(answer: &Value) -> Result<Vec<u8>> {
    let data = answer["data"].as_str().unwrap_or_default();
    BASE64_STANDARD
        .decode(data)
        .map_err(|e| unexpected(e.to_string()))
}

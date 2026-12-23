use crate::{Confinement, Error, Job, Result, Tool, Toolbox};
use serde::Serialize;
use std::time::Duration;

/// What the present tools can really do. Models tend to assume a full ffmpeg.
#[derive(Debug, Clone, Serialize)]
pub struct Capabilities {
    /// `None` if ffmpeg is not available.
    pub media: Option<MediaTool>,
    /// `None` if ImageMagick is not available.
    pub image: Option<ImageTool>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MediaTool {
    pub version: String,
    pub encoders: Vec<Codec>,
    pub decoders: Vec<Codec>,
    pub filters: Vec<Filter>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Codec {
    pub name: String,
    /// `video`, `audio` or `subtitle`.
    pub kind: &'static str,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Filter {
    pub name: String,
    pub description: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ImageTool {
    pub version: String,
    pub formats: Vec<ImageFormat>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ImageFormat {
    pub name: String,
    pub read: bool,
    pub write: bool,
}

impl Toolbox {
    /// Asks the tools themselves. A missing tool is not an error here.
    pub fn capabilities(&self, confinement: Confinement) -> Result<Capabilities> {
        let ask = |tool: Tool, args: &[&str]| -> Result<String> {
            let job = Job::new(tool, std::env::temp_dir())
                .args(args.iter().copied())
                .timeout(Duration::from_secs(30))
                .confinement(confinement);
            let done = self.start(job)?.wait(|_| {})?;
            Ok(String::from_utf8_lossy(&done.stdout).into_owned())
        };
        let version = |tool: Tool, text: &str, skip: usize| -> Result<String> {
            text.split_whitespace()
                .nth(skip)
                .map(str::to_owned)
                .ok_or_else(|| Error::UnexpectedAnswer {
                    tool,
                    detail: "no version".into(),
                })
        };
        let media = if self.has(Tool::Ffmpeg) {
            let ask = |arg: &str| ask(Tool::Ffmpeg, &[arg]);
            Some(MediaTool {
                version: version(Tool::Ffmpeg, &ask("-version")?, 2)?,
                encoders: codecs(&ask("-encoders")?),
                decoders: codecs(&ask("-decoders")?),
                filters: filters(&ask("-filters")?),
            })
        } else {
            None
        };
        let image = if self.has(Tool::Magick) {
            Some(ImageTool {
                version: version(Tool::Magick, &ask(Tool::Magick, &["-version"])?, 2)?,
                formats: formats(&ask(Tool::Magick, &["-list", "format"])?),
            })
        } else {
            None
        };
        Ok(Capabilities { media, image })
    }
}

/// Lines like ` V....D libx264   libx264 H.264 / AVC (codec h264)`, after a legend ending in `---`.
fn codecs(text: &str) -> Vec<Codec> {
    text.lines()
        .skip_while(|l| !l.trim_start().starts_with("---"))
        .filter_map(|line| {
            let (flags, rest) = line.trim_start().split_once(' ')?;
            let (name, description) = rest.trim_start().split_once(' ')?;
            let kind = match flags.chars().next()? {
                'V' => "video",
                'A' => "audio",
                'S' => "subtitle",
                _ => return None,
            };
            Some(Codec {
                name: name.into(),
                kind,
                description: description.trim().into(),
            })
        })
        .collect()
}

/// Lines like ` TS scale   V->V   Scale the input video size`.
fn filters(text: &str) -> Vec<Filter> {
    text.lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace().skip(1);
            let name = words.next()?;
            words.next().filter(|io| io.contains("->"))?;
            Some(Filter {
                name: name.into(),
                description: words.collect::<Vec<_>>().join(" "),
            })
        })
        .collect()
}

/// Lines like `     PNG* rw-   Portable Network Graphics (libpng 1.6)`; some versions print the
/// module as an extra column.
fn formats(text: &str) -> Vec<ImageFormat> {
    text.lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let name = words.next()?.trim_end_matches('*');
            let mode = words.take(2).find(|w| {
                w.len() == 3
                    && w.starts_with(['r', '-'])
                    && w[1..].starts_with(['w', '-'])
                    && w.ends_with(['+', '-'])
            })?;
            Some(ImageFormat {
                name: name.into(),
                read: mode.starts_with('r'),
                write: mode[1..].starts_with('w'),
            })
        })
        .filter(|f| f.read || f.write)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_lists() {
        let c = codecs(" V..... = Video\n ------\n V....D libx264    libx264 H.264 (codec h264)\n");
        assert_eq!(c.len(), 1);
        assert_eq!((c[0].name.as_str(), c[0].kind), ("libx264", "video"));
        let f = filters("  T.. = Timeline\n TS scale    V->V       Scale the input\n");
        assert_eq!(f[0].name, "scale");
        assert_eq!(f.len(), 1);
        let i = formats(
            "   Format  Mode  Description\n      PNG* rw-   Portable\n      MSL  ---   Script\n",
        );
        assert_eq!(
            i,
            [ImageFormat {
                name: "PNG".into(),
                read: true,
                write: true
            }]
        );
    }
}

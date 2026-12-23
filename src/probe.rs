use crate::{files, Confinement, Error, Job, Result, Tool, Toolbox};
use serde_json::Value;
use std::path::Path;
use std::time::Duration;

impl Toolbox {
    /// Describes a media file: ffprobe's own JSON with `format`, `streams` and `chapters`. The
    /// shape is ffprobe's on purpose, because models already know it.
    pub fn probe(&self, dir: &Path, file: &str, confinement: Confinement) -> Result<Value> {
        existing(dir, file)?;
        let job = Job::new(Tool::Ffprobe, dir)
            .args(["-v", "error", "-of", "json"])
            .args(["-show_format", "-show_streams", "-show_chapters", "-i"])
            .args([files::as_ffmpeg_url(file)])
            .timeout(Duration::from_secs(60))
            .confinement(confinement);
        let done = self.start(job)?.wait(|_| {})?;
        let mut info: Value =
            serde_json::from_slice(&done.stdout).map_err(|e| Error::UnexpectedAnswer {
                tool: Tool::Ffprobe,
                detail: e.to_string(),
            })?;
        if let Some(name) = info.pointer_mut("/format/filename") {
            *name = file.into();
        }
        Ok(info)
    }
}

/// Fails early and clearly instead of leaving it to the tool.
pub(crate) fn existing(dir: &Path, file: &str) -> Result<()> {
    let dir = dir
        .canonicalize()
        .map_err(Error::io("open the working directory", dir))?;
    if !files::inside(&dir, file)?.is_file() {
        return Err(Error::InvalidRequest(format!("there is no file {file:?}")));
    }
    Ok(())
}

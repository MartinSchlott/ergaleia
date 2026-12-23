use crate::probe::existing;
use crate::{files, Confinement, Error, Job, Result, Tool, Toolbox};
use serde_json::Value;
use std::path::Path;
use std::time::Duration;

/// More pictures than this are too small to judge, and each opens the file once more.
const MAX_TIMES: usize = 36;

/// Which moments of a video to show.
#[derive(Debug, Clone)]
pub enum PreviewTimes {
    /// Seconds from the start.
    At(Vec<f64>),
    /// This many moments, spread evenly.
    Count(usize),
}

/// One picture of a video, or a contact sheet with several, each labelled with its time.
#[derive(Debug, Clone)]
pub struct Preview {
    pub times: PreviewTimes,
    /// Width of one picture in pixels.
    pub width: u32,
    pub confinement: Confinement,
}

impl Default for Preview {
    fn default() -> Self {
        Self {
            times: PreviewTimes::Count(9),
            width: 480,
            confinement: Confinement::default(),
        }
    }
}

impl Toolbox {
    /// Returns a JPEG image, meant to be shown to a model or a person.
    pub fn preview(&self, dir: &Path, file: &str, preview: &Preview) -> Result<Vec<u8>> {
        existing(dir, file)?;
        if !(16..=3840).contains(&preview.width) {
            return Err(Error::InvalidRequest(
                "width must be between 16 and 3840".into(),
            ));
        }
        let info = self.probe(dir, file, preview.confinement)?;
        let (length, frame) = video_length(&info)
            .ok_or_else(|| Error::InvalidRequest(format!("{file:?} contains no video")))?;
        let times = moments(&preview.times, length, frame)?;

        let mut job = Job::new(Tool::Ffmpeg, dir)
            .args(["-v", "error"])
            .timeout(Duration::from_secs(120))
            .confinement(preview.confinement);
        let mut filter = String::new();
        for (i, time) in times.iter().enumerate() {
            if length.is_some() {
                job = job.args(["-ss".to_owned(), format!("{time:.3}")]);
            }
            job = job.args(["-i".to_owned(), files::as_ffmpeg_url(file)]);
            filter += &format!(
                "[{i}:v:0]trim=end_frame=1,setpts=0,scale={}:-2,setsar=1,format=rgb24,drawtext=\
                 fontfile={}:text='{}':fontsize=h/12:fontcolor=white:box=1:boxcolor=black@0.6:\
                 boxborderw=6:x=8:y=8[p{i}];",
                preview.width & !1,
                label_font()?,
                label(*time).replace(':', "\\:"),
            );
        }
        for i in 0..times.len() {
            filter += &format!("[p{i}]");
        }
        // The pictures are joined as RGB: `concat` forgets whether YUV values use the full range,
        // and JPEG then gets wrong colours or an error.
        let columns = (times.len() as f64).sqrt().ceil() as usize;
        let rows = times.len().div_ceil(columns);
        filter += &format!(
            "concat=n={},tile={columns}x{rows},format=yuvj420p",
            times.len()
        );
        job = job.args(["-filter_complex".to_owned(), filter]).args([
            "-frames:v",
            "1",
            "-update",
            "1",
            "-q:v",
            "3",
            "-c:v",
            "mjpeg",
        ]);

        let running = self.launch(job, |temp| vec![temp.join("preview.jpg").into()])?;
        let (_, temp) = running.wait_keeping_temp(|_| {})?;
        let image = temp.path().join("preview.jpg");
        std::fs::read(&image).map_err(Error::io("read", image))
    }
}

/// Length of the video if it has one (a still image has none), and of a single frame.
/// `None` if there is no video at all.
fn video_length(info: &Value) -> Option<(Option<f64>, f64)> {
    let number = |v: &Value| v.as_str()?.parse::<f64>().ok();
    let video = info["streams"]
        .as_array()?
        .iter()
        .find(|s| s["codec_type"] == "video")?;
    // ffprobe gives a still image the length of one frame.
    let still = info["format"]["format_name"]
        .as_str()
        .is_some_and(|f| f == "image2" || f.ends_with("_pipe"));
    let length = number(&video["duration"])
        .or_else(|| number(&info["format"]["duration"]))
        .filter(|_| !still)
        .filter(|l| *l > 0.0);
    let frame = video["avg_frame_rate"]
        .as_str()
        .and_then(|r| r.split_once('/'))
        .and_then(|(n, d)| Some(d.parse::<f64>().ok()? / n.parse::<f64>().ok()?))
        .filter(|f| f.is_finite() && *f > 0.0)
        .unwrap_or(0.04);
    Some((length, frame))
}

fn moments(times: &PreviewTimes, length: Option<f64>, frame: f64) -> Result<Vec<f64>> {
    let Some(length) = length else {
        return Ok(vec![0.0]);
    };
    let bad = |text: String| Err(Error::InvalidRequest(text));
    let count = match times {
        PreviewTimes::At(t) => t.len(),
        PreviewTimes::Count(n) => *n,
    };
    if !(1..=MAX_TIMES).contains(&count) {
        return bad(format!(
            "a preview shows 1 to {MAX_TIMES} moments, not {count}"
        ));
    }
    // Seeking behind the last frame yields no picture at all.
    let last = (length - 1.5 * frame).max(0.0);
    match times {
        PreviewTimes::At(at) => {
            if let Some(t) = at.iter().find(|t| !(0.0..=length).contains(*t)) {
                return bad(format!(
                    "time {t} is outside the video, which is {length:.2} s long"
                ));
            }
            Ok(at.iter().map(|t| t.min(last)).collect())
        }
        PreviewTimes::Count(n) => Ok((0..*n)
            .map(|i| ((i as f64 + 0.5) * length / *n as f64).min(last))
            .collect()),
    }
}

fn label(seconds: f64) -> String {
    let tenths = (seconds * 10.0).floor() as u64;
    let (h, m, s) = (tenths / 36_000, tenths / 600 % 60, tenths / 10 % 60);
    let rest = format!("{m:02}:{s:02}.{}", tenths % 10);
    if h > 0 {
        format!("{h}:{rest}")
    } else {
        rest
    }
}

fn label_font() -> Result<&'static str> {
    [
        "/System/Library/Fonts/Helvetica.ttc",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    ]
    .into_iter()
    .find(|f| Path::new(f).is_file())
    .ok_or_else(|| Error::InvalidRequest("found no font for the time labels".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels() {
        assert_eq!(label(0.0), "00:00.0");
        assert_eq!(label(83.46), "01:23.4");
        assert_eq!(label(3723.5), "1:02:03.5");
    }

    #[test]
    fn moments_are_spread_and_never_behind_the_last_frame() {
        let of = |t: PreviewTimes| moments(&t, Some(10.0), 0.04);
        assert_eq!(of(PreviewTimes::Count(2)).unwrap(), [2.5, 7.5]);
        assert_eq!(of(PreviewTimes::At(vec![0.0, 10.0])).unwrap(), [0.0, 9.94]);
        assert!(of(PreviewTimes::At(vec![10.1])).is_err());
        assert!(of(PreviewTimes::At(vec![f64::NAN])).is_err());
        assert!(of(PreviewTimes::At(vec![])).is_err());
        assert!(of(PreviewTimes::Count(37)).is_err());
    }
}

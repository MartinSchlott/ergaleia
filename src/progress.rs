use serde::Serialize;

/// How far an ffmpeg job is. The other tools report no progress.
///
/// There is no percentage: ffmpeg does not know how long the result will be. A caller who does
/// can divide `seconds` by it.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Progress {
    /// Length of the result written so far.
    pub seconds: Option<f64>,
    pub frame: Option<u64>,
    /// Processed media time per real time; 2.0 is twice as fast as playback.
    pub speed: Option<f64>,
}

/// Reads the `key=value` lines of ffmpeg's `-progress`. A block ends with `progress=...`.
#[derive(Default)]
pub(crate) struct Parser {
    rest: String,
    current: Progress,
}

impl Parser {
    /// Takes new text and returns the newest complete block in it, if any.
    pub fn feed(&mut self, text: &str) -> Option<Progress> {
        self.rest.push_str(text);
        let mut newest = None;
        while let Some(end) = self.rest.find('\n') {
            let line: String = self.rest.drain(..=end).collect();
            let Some((key, value)) = line.trim().split_once('=') else {
                continue;
            };
            let value = value.trim();
            match key {
                "out_time_us" => {
                    self.current.seconds =
                        value.parse::<i64>().ok().map(|us| us.max(0) as f64 / 1e6)
                }
                "frame" => self.current.frame = value.parse().ok(),
                "speed" => self.current.speed = value.trim_end_matches('x').trim().parse().ok(),
                "progress" => newest = Some(std::mem::take(&mut self.current)),
                _ => {}
            }
        }
        newest
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_may_arrive_in_pieces() {
        let mut p = Parser::default();
        assert_eq!(p.feed("frame=12\nout_time_us=15"), None);
        let got = p
            .feed("00000\nspeed= 2.5x\nprogress=continue\nframe=13")
            .unwrap();
        assert_eq!(
            (got.seconds, got.frame, got.speed),
            (Some(1.5), Some(12), Some(2.5))
        );
    }

    #[test]
    fn values_ffmpeg_does_not_know_yet_are_none() {
        let got = Parser::default().feed("out_time_us=N/A\nspeed=N/A\nprogress=continue\n");
        assert_eq!(got, Some(Progress::default()));
    }
}

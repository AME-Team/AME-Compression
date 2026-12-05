//! Parses the `key=value` blocks that `ffmpeg -progress pipe:1` writes.
//!
//! ffmpeg prints one line per key and closes each block with `progress=`; the
//! block is only complete at that line, so the parser buffers the fields and
//! emits them together.
//!
//! Both `out_time_ms` and `out_time_us` carry **microseconds** (the `_ms` name
//! is a long-standing ffmpeg quirk), so the parser stores microseconds and
//! [`ProgressUpdate::out_time_ms`] converts once for the UI.

use crate::error::FfmpegError;

/// One completed `-progress` block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProgressUpdate {
    /// Encoded frame count, when ffmpeg reported one for this block.
    pub frame: Option<u64>,
    /// Output timestamp in microseconds.
    pub out_time_us: Option<u64>,
    /// true when the run reached the end of the output.
    pub finished: bool,
}

impl ProgressUpdate {
    /// Completion fraction against a media duration, for the progress bar.
    ///
    /// Returns `None` when the duration is unknown (a broken or still-growing
    /// container) or the block carried no timestamp, so the caller never
    /// divides by zero or reports a fraction it cannot justify. A timestamp
    /// beyond the duration is clamped to `1.0` instead of overshooting.
    #[must_use]
    pub fn fraction_of(&self, duration_us: u64) -> Option<f64> {
        use num_traits::ToPrimitive;

        if duration_us == 0 {
            return None;
        }
        let elapsed = self.out_time_us?.to_f64()?;
        let total = duration_us.to_f64()?;
        Some((elapsed / total).clamp(0.0, 1.0))
    }

    /// Output timestamp in whole milliseconds, for the progress panel.
    #[must_use]
    pub fn out_time_ms(&self) -> Option<u64> {
        self.out_time_us
            .and_then(|micros| micros.checked_div(1_000))
    }
}

/// Accumulates one `-progress` block at a time.
#[derive(Debug, Default)]
pub struct ProgressParser {
    /// Frame count read since the last `progress=` line.
    frame: Option<u64>,
    /// Output timestamp read since the last `progress=` line.
    out_time_us: Option<u64>,
}

impl ProgressParser {
    /// Creates a parser positioned before the first block.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds one line of stdout.
    ///
    /// Returns the update when the line closes a block, and `None` for every
    /// other line. Numeric fields that ffmpeg writes as `N/A` or as a negative
    /// sentinel (it does both before the first frame) are dropped instead of
    /// failing, so a run never stops reporting because of one unreadable key.
    ///
    /// # Errors
    ///
    /// Returns [`FfmpegError::Progress`] when the status line is neither
    /// `continue` nor `end`.
    pub fn push_line(&mut self, line: &str) -> Result<Option<ProgressUpdate>, FfmpegError> {
        let Some((key, value)) = line.split_once('=') else {
            return Ok(None);
        };
        // Windows pipes CRLF through `pipe:1`; the status must still match.
        let trimmed = value.trim_end_matches(['\r', '\n']);
        match key {
            "frame" => self.frame = parse_u64(trimmed),
            "out_time_us" | "out_time_ms" => self.out_time_us = parse_u64(trimmed),
            "progress" => return self.close_block(trimmed),
            _ => {}
        }
        Ok(None)
    }

    /// Emits the buffered block when `value` is a known status.
    fn close_block(&mut self, value: &str) -> Result<Option<ProgressUpdate>, FfmpegError> {
        let finished = match value {
            "end" => true,
            "continue" => false,
            other => return Err(FfmpegError::Progress(format!("progress={other}"))),
        };
        Ok(Some(ProgressUpdate {
            frame: self.frame.take(),
            out_time_us: self.out_time_us.take(),
            finished,
        }))
    }
}

/// Parses a non-negative integer, treating anything else as "not reported".
fn parse_u64(value: &str) -> Option<u64> {
    value.trim().parse::<u64>().ok()
}

#[cfg(test)]
mod tests {
    use super::{ProgressParser, ProgressUpdate};
    use crate::error::FfmpegError;

    fn feed(parser: &mut ProgressParser, lines: &[&str]) -> Vec<ProgressUpdate> {
        let mut updates = Vec::new();
        for line in lines {
            if let Some(update) = parser.push_line(line).expect("the fixture is valid") {
                updates.push(update);
            }
        }
        updates
    }

    #[test]
    fn a_block_is_emitted_when_the_status_line_arrives() {
        let mut parser = ProgressParser::new();

        let updates = feed(
            &mut parser,
            &[
                "frame=120",
                "fps=30.0",
                "out_time_ms=4000000",
                "progress=continue",
            ],
        );

        assert_eq!(
            updates,
            vec![ProgressUpdate {
                frame: Some(120),
                out_time_us: Some(4_000_000),
                finished: false
            }]
        );
        assert_eq!(
            updates.first().and_then(ProgressUpdate::out_time_ms),
            Some(4_000)
        );
    }

    #[test]
    fn the_end_status_closes_the_run() {
        let mut parser = ProgressParser::new();

        let updates = feed(
            &mut parser,
            &["frame=600", "out_time_us=20000000", "progress=end"],
        );

        assert_eq!(updates.len(), 1);
        assert!(updates.first().is_some_and(|update| update.finished));
    }

    #[test]
    fn fields_do_not_leak_between_blocks() {
        let mut parser = ProgressParser::new();

        let updates = feed(
            &mut parser,
            &[
                "frame=10",
                "progress=continue",
                "out_time_us=500",
                "progress=continue",
            ],
        );

        assert_eq!(
            updates,
            vec![
                ProgressUpdate {
                    frame: Some(10),
                    out_time_us: None,
                    finished: false
                },
                ProgressUpdate {
                    frame: None,
                    out_time_us: Some(500),
                    finished: false
                }
            ]
        );
    }

    #[test]
    fn unknown_keys_are_ignored() {
        let mut parser = ProgressParser::new();

        let updates = feed(
            &mut parser,
            &[
                "bitrate=  1234.5kbits/s",
                "speed=1.02x",
                "frame=5",
                "progress=continue",
            ],
        );

        assert_eq!(updates.len(), 1);
        assert_eq!(updates.first().and_then(|update| update.frame), Some(5));
    }

    #[test]
    fn unreadable_numbers_do_not_stop_the_run() {
        let mut parser = ProgressParser::new();

        let updates = feed(
            &mut parser,
            &[
                "frame=N/A",
                "out_time_ms=-9223372036854775808",
                "frame=42",
                "progress=continue",
            ],
        );

        assert_eq!(
            updates,
            vec![ProgressUpdate {
                frame: Some(42),
                out_time_us: None,
                finished: false
            }]
        );
    }

    #[test]
    fn an_unknown_status_is_reported() {
        let mut parser = ProgressParser::new();

        let error = parser
            .push_line("progress=sideways")
            .expect_err("must fail");

        assert!(matches!(error, FfmpegError::Progress(_)), "{error:?}");
    }

    #[test]
    fn a_crlf_block_closes_like_an_lf_block() {
        let mut parser = ProgressParser::new();

        let updates = feed(
            &mut parser,
            &[
                "frame=7\r\n",
                "out_time_ms=2000\r\n",
                "progress=continue\r\n",
            ],
        );

        assert_eq!(
            updates,
            vec![ProgressUpdate {
                frame: Some(7),
                out_time_us: Some(2_000),
                finished: false
            }]
        );
    }

    #[test]
    fn the_end_status_is_recognised_with_a_trailing_carriage_return() {
        let mut parser = ProgressParser::new();

        let updates = feed(&mut parser, &["frame=9\r", "progress=end\r"]);

        assert!(updates.first().is_some_and(|update| update.finished));
    }

    #[test]
    fn a_line_without_a_separator_is_ignored() {
        let mut parser = ProgressParser::new();

        assert_eq!(parser.push_line("frame").expect("ignored"), None);
    }

    #[test]
    fn a_fraction_needs_a_known_duration_and_a_timestamp() {
        let update = ProgressUpdate {
            frame: Some(3),
            out_time_us: Some(500_000),
            finished: false,
        };

        assert_eq!(update.fraction_of(1_000_000), Some(0.5));
        assert_eq!(
            update.fraction_of(0),
            None,
            "an unknown duration has no fraction"
        );
        assert_eq!(
            ProgressUpdate {
                frame: None,
                out_time_us: None,
                finished: false,
            }
            .fraction_of(1_000_000),
            None
        );
    }

    #[test]
    fn a_timestamp_past_the_duration_is_clamped() {
        let update = ProgressUpdate {
            frame: None,
            out_time_us: Some(3_000_000),
            finished: true,
        };

        assert_eq!(update.fraction_of(1_000_000), Some(1.0));
    }
}

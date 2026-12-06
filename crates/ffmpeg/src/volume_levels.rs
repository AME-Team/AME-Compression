//! Reads the two numbers `volumedetect` prints.
//!
//! `FFmpeg` writes them to stderr as part of its normal run:
//!
//! ```text
//! [Parsed_volumedetect_0 @ …] mean_volume: -27.5 dB
//! [Parsed_volumedetect_0 @ …] max_volume: -5.2 dB
//! ```
//!
//! The analysis command feeds these to `ame_core::volume::recommended_gain`.

/// The levels `volumedetect` reported.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VolumeLevels {
    /// Mean level in dB.
    pub mean_db: f64,
    /// Peak level in dB.
    pub max_db: f64,
}

/// Extracts the mean and peak levels from `volumedetect` output.
///
/// Returns `None` when either line is missing: a partial reading would produce
/// a gain computed from a guess.
#[must_use]
pub fn parse_volumedetect(output: &str) -> Option<VolumeLevels> {
    let mut mean_db = None;
    let mut max_db = None;
    for line in output.lines() {
        if let Some(value) = level_after(line, "mean_volume:") {
            mean_db = Some(value);
        } else if let Some(value) = level_after(line, "max_volume:") {
            max_db = Some(value);
        }
    }
    Some(VolumeLevels {
        mean_db: mean_db?,
        max_db: max_db?,
    })
}

/// Reads `<marker> <number> dB` from one line.
fn level_after(line: &str, marker: &str) -> Option<f64> {
    let rest = line.split_once(marker)?.1;
    let number = rest.trim_start().split_whitespace().next()?;
    number.parse::<f64>().ok()
}

#[cfg(test)]
mod tests {
    use super::parse_volumedetect;

    const REAL: &str = "\
[Parsed_volumedetect_0 @ 0000021c] n_samples: 960000
[Parsed_volumedetect_0 @ 0000021c] mean_volume: -27.5 dB
[Parsed_volumedetect_0 @ 0000021c] max_volume: -5.2 dB
[Parsed_volumedetect_0 @ 0000021c] histogram_0db: 12
";

    #[test]
    fn the_two_levels_are_read() {
        let levels = parse_volumedetect(REAL).expect("both lines are present");
        assert!((levels.mean_db + 27.5).abs() < f64::EPSILON);
        assert!((levels.max_db + 5.2).abs() < f64::EPSILON);
    }

    #[test]
    fn a_positive_level_is_read_too() {
        let output = "mean_volume: 0.0 dB\nmax_volume: -0.1 dB\n";
        let levels = parse_volumedetect(output).expect("both lines are present");
        assert!((levels.mean_db - 0.0).abs() < f64::EPSILON);
        assert!((levels.max_db + 0.1).abs() < 1e-9);
    }

    #[test]
    fn a_missing_line_is_not_half_a_reading() {
        assert_eq!(parse_volumedetect("mean_volume: -20.0 dB\n"), None);
        assert_eq!(parse_volumedetect("max_volume: -3.0 dB\n"), None);
        assert_eq!(parse_volumedetect(""), None);
    }

    #[test]
    fn unreadable_numbers_are_ignored() {
        assert_eq!(
            parse_volumedetect("mean_volume:  dB\nmax_volume: -5.0 dB\n"),
            None
        );
    }
}

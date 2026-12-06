//! Volume analysis rules shared with the Python tree.
//!
//! `backend/volume.py:calculate_recommended_gain` is the reference: aim the
//! mean level at [`TARGET_VOLUME_LEVEL`], but never push the peak past
//! [`MAX_VOLUME_LEVEL`], and round the answer the way Python's `round(x, 1)`
//! does.

/// Loudness to aim for, in dB (the standard for dialogue).
pub const TARGET_VOLUME_LEVEL: f64 = -16.0;

/// Highest peak allowed, in dB, leaving a decibel of headroom.
pub const MAX_VOLUME_LEVEL: f64 = -1.0;

/// Gain to apply so the mean reaches the target without clipping the peak.
#[must_use]
pub fn recommended_gain(mean_volume_db: f64, max_volume_db: f64) -> f64 {
    let gain_for_target = TARGET_VOLUME_LEVEL - mean_volume_db;
    let max_safe_gain = MAX_VOLUME_LEVEL - max_volume_db;
    round_tenth(gain_for_target.min(max_safe_gain))
}

/// Rounds to one decimal place with Python's half-to-even rule.
///
/// Python's `round()` breaks ties towards the even digit, while Rust's
/// `f64::round` breaks them away from zero; the difference only shows up on
/// exact halves, but the two implementations must agree.
fn round_tenth(value: f64) -> f64 {
    let scaled = value * 10.0;
    let floor = scaled.floor();
    let remainder = scaled - floor;
    let rounded = if (remainder - 0.5).abs() < f64::EPSILON {
        if floor % 2.0 == 0.0 {
            floor
        } else {
            floor + 1.0
        }
    } else {
        scaled.round()
    };
    rounded / 10.0
}

#[cfg(test)]
mod tests {
    use super::recommended_gain;

    #[test]
    fn the_target_and_the_peak_both_limit_the_gain() {
        // mean -20 needs +4, but the -3 peak allows only +2.
        assert!((recommended_gain(-20.0, -3.0) - 2.0).abs() < f64::EPSILON);
        // A quiet track: the peak allows +11 here, the target wants +14.
        assert!((recommended_gain(-30.0, -12.0) - 11.0).abs() < f64::EPSILON);
        // A loud track: the target asks for -6, which is the smaller gain.
        assert!((recommended_gain(-10.0, -0.5) + 6.0).abs() < f64::EPSILON);
    }

    #[test]
    fn the_result_carries_one_decimal() {
        assert!((recommended_gain(-18.34, -2.0) - 1.0).abs() < f64::EPSILON);
        assert!((recommended_gain(-19.27, -8.0) - 3.3).abs() < f64::EPSILON);
    }

    #[test]
    fn a_tie_rounds_to_the_even_digit_like_python() {
        // Python: round(-16 - -16.25, 1) == 0.2, and -16.35 gives 0.35 which
        // the binary representation nudges to 0.4.
        assert!((recommended_gain(-16.25, -20.0) - 0.2).abs() < 0.001);
        assert!((recommended_gain(-16.35, -20.0) - 0.4).abs() < 0.001);
    }
}

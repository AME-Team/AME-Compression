//! Quality heuristics shared with the Python tree.
//!
//! Ports `backend/analyzer.py`: bits per pixel drives the recommended CRF and
//! whether denoising pays off. The coefficients are copied verbatim so the two
//! trees answer the same thing while both exist.

/// CRF used when the bitrate is unknown.
pub const DEFAULT_CRF: u8 = 25;

/// Lowest CRF the recommendation may reach.
pub const CRF_MIN: u8 = 0;

/// Highest CRF the recommendation may reach.
pub const CRF_MAX: u8 = 63;

/// Denoise strength used when denoising is recommended.
pub const DEFAULT_DENOISE_LEVEL: f32 = 0.15;

/// Bits per pixel per frame, or `0.0` when a factor is missing.
#[must_use]
#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "bitrates stay far below the 2^52 where f64 is still exact"
)]
pub fn bits_per_pixel(width: u32, height: u32, fps: f64, bit_rate: u64) -> f64 {
    if width == 0 || height == 0 || fps <= 0.0 || bit_rate == 0 {
        return 0.0;
    }
    bit_rate as f64 / (f64::from(width) * f64::from(height) * fps)
}

/// CRF that suits a source of this bits-per-pixel density.
///
/// Denser sources can afford a higher CRF; already-thin ones must keep theirs
/// low so the encode does not degrade further.
#[must_use]
pub fn recommended_crf(bits_per_pixel: f64) -> u8 {
    if bits_per_pixel <= 0.0 {
        return DEFAULT_CRF;
    }
    let thresholds: [(f64, u8); 8] = [
        (0.03, 20),
        (0.05, 25),
        (0.08, 28),
        (0.12, 30),
        (0.18, 33),
        (0.25, 36),
        (0.35, 38),
        (0.50, 40),
    ];
    for (threshold, crf) in thresholds {
        if bits_per_pixel < threshold {
            return crf.clamp(CRF_MIN, CRF_MAX);
        }
    }
    42
}

/// Whether the source is dense enough that denoising helps compression.
#[must_use]
pub fn recommend_denoise(bits_per_pixel: f64) -> bool {
    bits_per_pixel > 0.25
}

#[cfg(test)]
mod tests {
    use super::{DEFAULT_CRF, bits_per_pixel, recommend_denoise, recommended_crf};

    #[test]
    fn a_missing_factor_yields_zero() {
        assert!((bits_per_pixel(0, 1080, 30.0, 1_000_000)).abs() < f64::EPSILON);
        assert!((bits_per_pixel(1920, 0, 30.0, 1_000_000)).abs() < f64::EPSILON);
        assert!((bits_per_pixel(1920, 1080, 0.0, 1_000_000)).abs() < f64::EPSILON);
        assert!((bits_per_pixel(1920, 1080, 30.0, 0)).abs() < f64::EPSILON);
    }

    #[test]
    fn a_known_source_gives_the_expected_density() {
        // 5 Mbps at 1920x1080p30 is 0.0804 bits per pixel.
        let bpp = bits_per_pixel(1920, 1080, 30.0, 5_000_000);
        assert!((bpp - 0.080_375_514_403_292_19).abs() < 1e-12);
    }

    #[test]
    fn each_threshold_belongs_to_the_band_above_it() {
        // The comparison is strict, so a value exactly on a threshold falls
        // into the next band, as in Python.
        let cases = [
            (0.0299, 20),
            (0.03, 25),
            (0.0499, 25),
            (0.05, 28),
            (0.08, 30),
            (0.12, 33),
            (0.18, 36),
            (0.25, 38),
            (0.35, 40),
            (0.50, 42),
            (9.0, 42),
        ];
        for (bpp, expected) in cases {
            assert_eq!(recommended_crf(bpp), expected, "bpp {bpp}");
        }
    }

    #[test]
    fn an_unknown_density_falls_back_to_the_default() {
        assert_eq!(recommended_crf(0.0), DEFAULT_CRF);
        assert_eq!(recommended_crf(-1.0), DEFAULT_CRF);
    }

    #[test]
    fn denoise_starts_above_a_quarter_bit_per_pixel() {
        assert!(!recommend_denoise(0.25));
        assert!(recommend_denoise(0.250_000_1));
    }
}

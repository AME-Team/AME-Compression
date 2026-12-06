//! Resolution scaling that preserves the aspect ratio.
//!
//! Mirrors `backend/utils.py:calculate_scaled_resolution`. Downscaled output
//! dimensions are always even because SVT-AV1 encodes chroma in 4:2:0, and
//! never below two pixels. An input that already fits the bounds is returned
//! as `None`, which keeps the source resolution untouched — including an odd
//! width or height, exactly like the Python implementation.

use crate::config::{MAX_HEIGHT, MAX_WIDTH};

/// Scales `width` x `height` so the result fits inside the given bounds.
///
/// Returns `None` when the input already fits, when a dimension is zero, or
/// when the result cannot be represented, which means "encode at the source
/// resolution". Even dimensions are guaranteed only for a scaled result: an
/// input inside the bounds keeps its own (possibly odd) dimensions.
#[must_use]
pub fn fit_within(width: u32, height: u32, max_width: u32, max_height: u32) -> Option<(u32, u32)> {
    if width == 0 || height == 0 || max_width < 2 || max_height < 2 {
        return None;
    }
    if width <= max_width && height <= max_height {
        return None;
    }
    let limit_width = even_limit(max_width);
    let limit_height = even_limit(max_height);
    let width_ratio_is_smaller = u128::from(limit_width).saturating_mul(u128::from(height))
        <= u128::from(limit_height).saturating_mul(u128::from(width));
    let (scaled_width, scaled_height) = if width_ratio_is_smaller {
        (
            u64::from(limit_width),
            scale_along(height, limit_width, width)?,
        )
    } else {
        (
            scale_along(width, limit_height, height)?,
            u64::from(limit_height),
        )
    };
    Some((
        u32::try_from(scaled_width).ok()?,
        u32::try_from(scaled_height).ok()?,
    ))
}

/// Rounds a bound down to an even number so the fixed edge stays even too.
fn even_limit(value: u32) -> u32 {
    value.max(2) & !1
}

/// Scales one dimension to `limit` and rounds down to an even number.
fn scale_along(dimension: u32, limit: u32, denominator: u32) -> Option<u64> {
    let product = u64::from(dimension).checked_mul(u64::from(limit))?;
    let scaled = product.checked_div(u64::from(denominator))?;
    let even = scaled.checked_div(2)?.checked_mul(2)?;
    Some(even.max(2))
}

/// Scales to the default 4K bounds.
#[must_use]
pub fn fit_within_4k(width: u32, height: u32) -> Option<(u32, u32)> {
    fit_within(width, height, MAX_WIDTH, MAX_HEIGHT)
}

#[cfg(test)]
mod tests {
    use super::{fit_within, fit_within_4k};
    use crate::config::{MAX_HEIGHT, MAX_WIDTH};

    #[test]
    fn leaves_smaller_video_untouched() {
        assert_eq!(fit_within(1920, 1080, MAX_WIDTH, MAX_HEIGHT), None);
    }

    #[test]
    fn leaves_exact_4k_untouched() {
        assert_eq!(fit_within_4k(MAX_WIDTH, MAX_HEIGHT), None);
    }

    #[test]
    fn halves_8k_keeping_aspect_ratio() {
        assert_eq!(fit_within_4k(7680, 4320), Some((3840, 2160)));
    }

    #[test]
    fn limits_the_longer_edge() {
        assert_eq!(fit_within(4000, 1000, 1920, 1080), Some((1920, 480)));
        assert_eq!(fit_within(1000, 4000, 1920, 1080), Some((270, 1080)));
    }

    #[test]
    fn forces_even_dimensions() {
        assert_eq!(fit_within(1000, 1000, 640, 480), Some((480, 480)));
    }

    #[test]
    fn rejects_bounds_below_two_pixels() {
        assert_eq!(fit_within(5, 5, 1, 1), None);
        assert_eq!(fit_within(5, 5, 2, 2), Some((2, 2)));
    }

    #[test]
    fn rejects_zero_dimensions() {
        assert_eq!(fit_within(0, 1080, MAX_WIDTH, MAX_HEIGHT), None);
        assert_eq!(fit_within(1920, 0, MAX_WIDTH, MAX_HEIGHT), None);
        assert_eq!(fit_within(1920, 1080, 0, MAX_HEIGHT), None);
        assert_eq!(fit_within(0, 5000, MAX_WIDTH, MAX_HEIGHT), None);
        assert_eq!(fit_within(5000, 0, MAX_WIDTH, MAX_HEIGHT), None);
        assert_eq!(fit_within(5000, 1080, 0, MAX_HEIGHT), None);
        assert_eq!(fit_within(5000, 1080, MAX_WIDTH, 0), None);
    }

    #[test]
    fn never_returns_less_than_two_pixels() {
        assert_eq!(fit_within(10_000, 1, 3840, 2160), Some((3840, 2)));
    }

    #[test]
    fn in_range_odd_input_keeps_the_source_resolution() {
        assert_eq!(fit_within(1919, 1079, 1920, 1080), None);
    }

    #[test]
    fn odd_bounds_are_rounded_down_to_even() {
        assert_eq!(fit_within(2000, 1000, 1921, 1081), Some((1920, 960)));
    }
}

/// Parses the resolution string the window sends.
///
/// Accepts `"WxH"` and the preset names the picker offers (`"1080p"`,
/// `"720p"`, `"480p"`, `"360p"`), returning the box the encoder may not exceed.
#[must_use]
pub fn parse_resolution(raw: &str) -> Option<(u32, u32)> {
    let text = raw.trim().to_ascii_lowercase();
    if let Some((left, right)) = text.split_once('x') {
        let width = left.trim().parse::<u32>().ok()?;
        let height = right.trim().parse::<u32>().ok()?;
        if width == 0 || height == 0 {
            return None;
        }
        return Some((width, height));
    }
    match text.as_str() {
        "2160p" => Some((3840, 2160)),
        "1440p" => Some((2560, 1440)),
        "1080p" => Some((1920, 1080)),
        "720p" => Some((1280, 720)),
        "480p" => Some((854, 480)),
        "360p" => Some((640, 360)),
        _ => None,
    }
}

#[cfg(test)]
mod parse_tests {
    use super::parse_resolution;

    #[test]
    fn every_preset_maps_to_the_box_the_picker_offers() {
        for (text, expected) in [
            ("2160p", (3840, 2160)),
            ("1440p", (2560, 1440)),
            ("1080p", (1920, 1080)),
            ("720p", (1280, 720)),
            ("480p", (854, 480)),
            ("360p", (640, 360)),
        ] {
            assert_eq!(parse_resolution(text), Some(expected), "{text}");
        }
        assert_eq!(
            parse_resolution("1080P"),
            Some((1920, 1080)),
            "the picker's value is matched case-insensitively"
        );
    }

    #[test]
    fn an_explicit_size_is_taken() {
        assert_eq!(parse_resolution("1600x900"), Some((1600, 900)));
    }

    #[test]
    fn nonsense_is_rejected() {
        assert_eq!(parse_resolution("original"), None);
        assert_eq!(parse_resolution("0x720"), None);
        assert_eq!(parse_resolution("wide"), None);
    }
}

//! Analysis answers the window expects, ported from `backend/analyzer.py`.
//!
//! The key names and the wording must match the Python tree exactly: the
//! window reads `result.recommended_crf` and shows `reason` as-is.

/// MP3 bitrates offered to the encoder, in kbps.
const MP3_BITRATES: [u32; 7] = [64, 96, 128, 160, 192, 256, 320];

/// MP3 bitrate to use for a source encoded at `source_kbps`.
///
/// Never exceeds the source for lossy files, and caps at the top of the table
/// for everything denser than 320 kbps.
#[must_use]
pub fn recommended_mp3_bitrate(source_kbps: u32) -> u32 {
    for bitrate in MP3_BITRATES {
        if source_kbps <= bitrate {
            return bitrate;
        }
    }
    320
}

/// Explanation for an audio recommendation, worded as Python words it.
#[must_use]
pub fn audio_reason(codec_name: &str, source_kbps: u32, recommended_kbps: u32) -> String {
    if recommended_kbps >= source_kbps {
        format!(
            "The source audio ({codec_name}, {source_kbps} kbps) has a bitrate of {source_kbps} kbps. A bitrate of {recommended_kbps} kbps is recommended to maintain quality."
        )
    } else {
        format!(
            "The source audio ({codec_name}, {source_kbps} kbps) has a high bitrate. An output bitrate of {recommended_kbps} kbps provides excellent quality with good compression."
        )
    }
}

/// Explanation for the recommendation, worded as the Python tree words it.
#[must_use]
pub fn quality_reason(
    width: u32,
    height: u32,
    bit_rate: u64,
    bits_per_pixel: f64,
    recommended_crf: u8,
) -> String {
    #[expect(
        clippy::as_conversions,
        clippy::cast_precision_loss,
        reason = "bitrates stay far below the 2^52 where f64 is still exact"
    )]
    let bitrate_mbps = bit_rate as f64 / 1_000_000.0;
    let resolution = format!("{width}x{height}");
    if bits_per_pixel > 0.25 {
        format!(
            "The video ({resolution}, {bitrate_mbps:.1} Mbps, BPP: {bits_per_pixel:.3}) has a very \
             high bitrate relative to its resolution. A higher CRF ({recommended_crf}) can \
             significantly reduce file size with minimal quality loss. Denoise is recommended to \
             improve compression efficiency."
        )
    } else if bits_per_pixel > 0.1 {
        format!(
            "The video ({resolution}, {bitrate_mbps:.1} Mbps, BPP: {bits_per_pixel:.3}) has a \
             moderate bitrate. CRF {recommended_crf} provides a good balance of quality and file \
             size."
        )
    } else if bits_per_pixel > 0.05 {
        format!(
            "The video ({resolution}, {bitrate_mbps:.1} Mbps, BPP: {bits_per_pixel:.3}) is already \
             moderately compressed. CRF {recommended_crf} is recommended to maintain quality."
        )
    } else {
        format!(
            "The video ({resolution}, {bitrate_mbps:.1} Mbps, BPP: {bits_per_pixel:.3}) is already \
             heavily compressed. A conservative CRF ({recommended_crf}) is recommended to avoid \
             further quality degradation."
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{audio_reason, quality_reason, recommended_mp3_bitrate};

    #[test]
    fn the_table_never_exceeds_the_source() {
        // Every boundary: exactly on a rung keeps that rung.
        let cases = [
            (1, 64),
            (64, 64),
            (65, 96),
            (96, 96),
            (97, 128),
            (160, 160),
            (192, 192),
            (200, 256),
            (256, 256),
            (320, 320),
            (999, 320),
        ];
        for (source, expected) in cases {
            assert_eq!(recommended_mp3_bitrate(source), expected, "source {source}");
        }
    }

    #[test]
    fn an_audio_reason_switches_on_whether_the_source_fits() {
        assert_eq!(
            audio_reason("aac", 96, 96),
            "The source audio (aac, 96 kbps) has a bitrate of 96 kbps. A bitrate of 96 kbps is recommended to maintain quality."
        );
        assert_eq!(
            audio_reason("aac", 320, 256),
            "The source audio (aac, 320 kbps) has a high bitrate. An output bitrate of 256 kbps provides excellent quality with good compression."
        );
    }

    #[test]
    fn the_reason_names_the_numbers_the_window_shows() {
        let reason = quality_reason(1920, 1080, 20_000_000, 0.32, 36);
        assert_eq!(
            reason,
            "The video (1920x1080, 20.0 Mbps, BPP: 0.320) has a very high bitrate relative to its \
             resolution. A higher CRF (36) can significantly reduce file size with minimal quality \
             loss. Denoise is recommended to improve compression efficiency."
        );
    }

    #[test]
    fn a_value_exactly_on_a_band_edge_belongs_to_the_lower_band() {
        // Python compares with `>`, so 0.25 is not "very high".
        assert!(quality_reason(640, 480, 1_000_000, 0.25, 30).contains("has a moderate bitrate"));
        assert!(quality_reason(640, 480, 1_000_000, 0.1, 30).contains("moderately compressed"));
        assert!(quality_reason(640, 480, 1_000_000, 0.05, 30).contains("heavily compressed"));
        assert!(
            quality_reason(640, 480, 1_000_000, 0.250_000_1, 36)
                .contains("has a very high bitrate")
        );
    }

    #[test]
    fn each_band_gets_its_own_wording() {
        let moderate = quality_reason(1280, 720, 3_000_000, 0.101, 30);
        assert!(moderate.contains("has a moderate bitrate. CRF 30"));
        let partly = quality_reason(1280, 720, 2_000_000, 0.06, 28);
        assert!(partly.contains("is already moderately compressed. CRF 28"));
        let heavy = quality_reason(640, 480, 300_000, 0.04, 25);
        assert!(heavy.contains("A conservative CRF (25)"));
    }
}

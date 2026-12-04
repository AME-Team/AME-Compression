//! Target-size budget for two-pass video compression.
//!
//! Mirrors `backend/size_target.py`: a byte budget (absolute size or a
//! percentage of the input) becomes a video bitrate for a two-pass VBR
//! encode, with the container overhead and the audio track reserved up front.
//! Every rejection returns a user-facing Japanese message, exactly like the
//! Python implementation it replaces.

use core::fmt;

use num_traits::ToPrimitive;

use crate::bitrate::{BitrateError, BitrateKbps};
use crate::config::{
    CONTAINER_OVERHEAD_RATIO, DEFAULT_AUDIO_BITRATE_KBPS, MAX_AUDIO_BITRATE_KBPS, MB_IN_BYTES,
    MIN_VIDEO_BITRATE_KBPS, TARGET_SIZE_MAX_MB, TARGET_SIZE_MIN_MB, TARGET_SIZE_PERCENT_MAX,
    TARGET_SIZE_PERCENT_MIN,
};

/// User-supplied size target; at most one of the two fields is set.
///
/// Both fields are public so the command layer can build the struct straight
/// from the request payload, but exactly one must be present when the target
/// is resolved.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SizeTarget {
    /// Absolute target size in bytes.
    pub size_bytes: Option<u64>,
    /// Target size as a percentage of the input file size.
    pub percent: Option<f64>,
}

impl SizeTarget {
    /// Creates an absolute size target.
    #[must_use]
    pub const fn bytes(size_bytes: u64) -> Self {
        Self {
            size_bytes: Some(size_bytes),
            percent: None,
        }
    }

    /// Creates a percentage size target.
    #[must_use]
    pub const fn percent(percent: f64) -> Self {
        Self {
            size_bytes: None,
            percent: Some(percent),
        }
    }

    /// Builds a target from optional request fields without validating them.
    #[must_use]
    pub const fn from_parts(size_bytes: Option<u64>, percent: Option<f64>) -> Self {
        Self {
            size_bytes,
            percent,
        }
    }
}

impl Default for SizeTarget {
    fn default() -> Self {
        Self::from_parts(None, None)
    }
}

/// Resolved bitrate budget for a target-size encode.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TargetBitratePlan {
    /// Size the output file should not exceed, in bytes.
    pub target_bytes: u64,
    /// Media duration in seconds used for the budget.
    pub duration: f64,
    /// Bitrate budget for the whole file, in kbps.
    pub total_kbps: f64,
    /// Bitrate reserved for the audio track, in kbps.
    pub audio_kbps: u32,
    /// Bitrate budget left for the video track (pass two), in kbps.
    pub video_kbps: u32,
    /// Bytes the video track alone may occupy.
    pub video_only_bytes: u64,
}

/// Why a target-size request cannot be honoured.
///
/// Every message is shown in the UI, so it states what is wrong and what the
/// user can do about it.
#[derive(Debug, Clone, PartialEq)]
pub enum TargetSizeError {
    /// The input file size is unknown or zero.
    MissingInputSize,
    /// The absolute target is below the minimum.
    AbsoluteTooSmall {
        /// Minimum accepted size in mebibytes.
        min_mb: u64,
    },
    /// The absolute target is above the maximum.
    AbsoluteTooLarge {
        /// Maximum accepted size in mebibytes.
        max_mb: u64,
    },
    /// The percentage lies outside the accepted range.
    PercentOutOfRange {
        /// Minimum accepted percentage.
        min_percent: f64,
        /// Maximum accepted percentage.
        max_percent: f64,
    },
    /// Both an absolute size and a percentage were supplied.
    BothTargetsSet,
    /// Neither an absolute size nor a percentage was supplied.
    NoTarget,
    /// The media duration is unknown, so a bitrate cannot be derived.
    MissingDuration,
    /// The audio bitrate string could not be parsed.
    InvalidAudioBitrate {
        /// The value exactly as the request supplied it.
        value: String,
    },
    /// The requested size leaves too little for the video track.
    VideoBitrateTooLow {
        /// Audio bitrate reserved from the budget, in kbps.
        audio_kbps: u32,
        /// Video bitrate that would remain, in kbps.
        video_kbps: u32,
        /// Minimum usable video bitrate, in kbps.
        min_video_kbps: u32,
    },
    /// A computed value no longer fits the target type.
    ArithmeticOverflow,
}

impl fmt::Display for TargetSizeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingInputSize => {
                formatter.write_str("入力ファイルのサイズを取得できませんでした。")
            }
            Self::AbsoluteTooSmall { min_mb } => {
                write!(
                    formatter,
                    "目標サイズは {min_mb} MB 以上を指定してください。"
                )
            }
            Self::AbsoluteTooLarge { max_mb } => {
                write!(
                    formatter,
                    "目標サイズは {max_mb} MB 以下を指定してください。"
                )
            }
            Self::PercentOutOfRange {
                min_percent,
                max_percent,
            } => write!(
                formatter,
                "割合は {min_percent}% から {max_percent}% の範囲で指定してください。"
            ),
            Self::BothTargetsSet => formatter
                .write_str("目標サイズは絶対サイズと割合のどちらか一方だけを指定してください。"),
            Self::NoTarget => formatter.write_str(
                "目標サイズが指定されていません。絶対サイズ (MB) か割合 (%) を入力してください。",
            ),
            Self::MissingDuration => formatter.write_str(
                "動画の長さを取得できないため、目標サイズからのビットレートを計算できません。",
            ),
            Self::InvalidAudioBitrate { value } => {
                write!(formatter, "オーディオビットレートの値が不正です: {value}")
            }
            Self::VideoBitrateTooLow {
                audio_kbps,
                video_kbps,
                min_video_kbps,
            } => write!(
                formatter,
                "目標サイズが小さすぎます。音声 {audio_kbps} kbps を差し引くと \
                 映像に {video_kbps} kbps しか残らず、最低 {min_video_kbps} kbps を下回ります。\
                 目標サイズを大きくするか、音声ビットレートを下げてください。"
            ),
            Self::ArithmeticOverflow => {
                formatter.write_str("目標サイズの計算結果が扱える範囲を超えました。")
            }
        }
    }
}

impl std::error::Error for TargetSizeError {}

/// Resolves the requested output size in bytes.
///
/// Exactly one of `target.size_bytes` and `target.percent` must be set;
/// passing both (or neither) is reported to the user instead of silently
/// preferring one of them.
///
/// # Errors
///
/// Returns [`TargetSizeError`] when the input size is unknown, when both or
/// neither target field is set, or when the value lies outside the accepted
/// range.
#[must_use = "the resolved byte target drives the whole encode"]
pub fn resolve_target_bytes(input_size: u64, target: SizeTarget) -> Result<u64, TargetSizeError> {
    if input_size == 0 {
        return Err(TargetSizeError::MissingInputSize);
    }
    match (target.size_bytes, target.percent) {
        (Some(_), Some(_)) => Err(TargetSizeError::BothTargetsSet),
        (Some(size_bytes), None) => validate_absolute_bytes(size_bytes),
        (None, Some(percent)) => validate_percent(input_size, percent),
        (None, None) => Err(TargetSizeError::NoTarget),
    }
}

/// Validates an absolute byte target.
const fn validate_absolute_bytes(size_bytes: u64) -> Result<u64, TargetSizeError> {
    let min_bytes = TARGET_SIZE_MIN_MB.saturating_mul(MB_IN_BYTES);
    let max_bytes = TARGET_SIZE_MAX_MB.saturating_mul(MB_IN_BYTES);
    if size_bytes < min_bytes {
        return Err(TargetSizeError::AbsoluteTooSmall {
            min_mb: TARGET_SIZE_MIN_MB,
        });
    }
    if size_bytes > max_bytes {
        return Err(TargetSizeError::AbsoluteTooLarge {
            max_mb: TARGET_SIZE_MAX_MB,
        });
    }
    Ok(size_bytes)
}

/// Validates a percentage target and converts it to bytes.
fn validate_percent(input_size: u64, percent: f64) -> Result<u64, TargetSizeError> {
    if !(TARGET_SIZE_PERCENT_MIN..=TARGET_SIZE_PERCENT_MAX).contains(&percent) {
        return Err(TargetSizeError::PercentOutOfRange {
            min_percent: TARGET_SIZE_PERCENT_MIN,
            max_percent: TARGET_SIZE_PERCENT_MAX,
        });
    }
    let bytes = (to_f64(input_size)? * percent / 100.0)
        .trunc()
        .to_u64()
        .ok_or(TargetSizeError::ArithmeticOverflow)?;
    Ok(bytes.max(1))
}

/// Resolves the audio bitrate that the request layer and the budget share.
///
/// Applies the default and the ceiling used by the encoder, and returns the
/// value the budget subtracts and `FFmpeg` receives as `-b:a`.
///
/// # Errors
///
/// Returns [`BitrateError`] when the supplied value is not a bitrate.
#[must_use = "the budget subtracts this bitrate from the total"]
pub fn resolve_audio_bitrate(raw: Option<&str>) -> Result<BitrateKbps, BitrateError> {
    let parsed = match raw.map(str::trim).filter(|value| !value.is_empty()) {
        Some(value) => value.parse::<BitrateKbps>()?,
        None => BitrateKbps::from_kbps(DEFAULT_AUDIO_BITRATE_KBPS),
    };
    Ok(BitrateKbps::from_kbps(
        parsed.value().min(MAX_AUDIO_BITRATE_KBPS),
    ))
}

/// Converts a size target into a two-pass video bitrate budget.
///
/// The audio track keeps its own bitrate, container overhead is reserved at
/// [`CONTAINER_OVERHEAD_RATIO`], and the remainder becomes the video bitrate
/// for the second pass.
///
/// # Errors
///
/// Returns [`TargetSizeError`] when the target is invalid, the duration is
/// unknown, the audio bitrate cannot be parsed, or the requested size leaves
/// less than [`MIN_VIDEO_BITRATE_KBPS`] for the video track.
#[must_use = "the plan is the encode's bitrate budget"]
pub fn resolve_target_bitrate(
    input_size: u64,
    duration: Option<f64>,
    audio_bitrate: Option<&str>,
    target: SizeTarget,
    audio_enabled: bool,
) -> Result<TargetBitratePlan, TargetSizeError> {
    let target_bytes = resolve_target_bytes(input_size, target)?;
    let duration_seconds = duration
        .filter(|value| value.is_finite() && *value > 0.0)
        .ok_or(TargetSizeError::MissingDuration)?;
    let total_kbps = (to_f64(target_bytes)? * 8.0) / duration_seconds / 1_000.0;
    let available_kbps = total_kbps * (1.0 - CONTAINER_OVERHEAD_RATIO);
    let audio_kbps = if audio_enabled {
        resolve_audio_bitrate(audio_bitrate)
            .map_err(|_error| TargetSizeError::InvalidAudioBitrate {
                value: audio_bitrate.unwrap_or_default().to_owned(),
            })?
            .value()
    } else {
        0
    };
    let video_budget = available_kbps - f64::from(audio_kbps);
    let video_kbps = video_budget
        .max(0.0)
        .trunc()
        .to_u32()
        .ok_or(TargetSizeError::ArithmeticOverflow)?;
    if video_kbps < MIN_VIDEO_BITRATE_KBPS {
        return Err(TargetSizeError::VideoBitrateTooLow {
            audio_kbps,
            video_kbps,
            min_video_kbps: MIN_VIDEO_BITRATE_KBPS,
        });
    }
    let video_only_bytes = (f64::from(video_kbps) * 1_000.0 * duration_seconds / 8.0)
        .trunc()
        .to_u64()
        .ok_or(TargetSizeError::ArithmeticOverflow)?;
    Ok(TargetBitratePlan {
        target_bytes,
        duration: duration_seconds,
        total_kbps: (total_kbps * 100.0).round() / 100.0,
        audio_kbps,
        video_kbps,
        video_only_bytes,
    })
}

/// Converts a `u64` into an `f64` without an unchecked cast.
fn to_f64(value: u64) -> Result<f64, TargetSizeError> {
    value.to_f64().ok_or(TargetSizeError::ArithmeticOverflow)
}

#[cfg(test)]
mod tests {
    use super::{
        SizeTarget, TargetSizeError, resolve_audio_bitrate, resolve_target_bitrate,
        resolve_target_bytes,
    };
    use crate::bitrate::BitrateKbps;
    use crate::config::{CONTAINER_OVERHEAD_RATIO, MB_IN_BYTES, TARGET_SIZE_MAX_MB};

    /// Floating-point comparison used by the assertions below.
    fn close(left: f64, right: f64) -> bool {
        (left - right).abs() < 1e-6
    }

    #[test]
    fn absolute_bytes_are_kept() {
        let target = SizeTarget::bytes(100 * MB_IN_BYTES);
        assert_eq!(
            resolve_target_bytes(500 * MB_IN_BYTES, target),
            Ok(100 * MB_IN_BYTES)
        );
    }

    #[test]
    fn percent_is_taken_from_the_input() {
        let target = SizeTarget::percent(25.0);
        assert_eq!(
            resolve_target_bytes(200 * MB_IN_BYTES, target),
            Ok(50 * MB_IN_BYTES)
        );
    }

    #[test]
    fn percent_never_rounds_to_zero() {
        assert_eq!(resolve_target_bytes(10, SizeTarget::percent(1.0)), Ok(1));
    }

    #[test]
    fn percent_below_the_minimum_is_rejected() {
        assert!(matches!(
            resolve_target_bytes(MB_IN_BYTES, SizeTarget::percent(0.5)),
            Err(TargetSizeError::PercentOutOfRange { .. })
        ));
    }

    #[test]
    fn both_targets_are_rejected() {
        let target = SizeTarget::from_parts(Some(MB_IN_BYTES), Some(50.0));
        assert_eq!(
            resolve_target_bytes(MB_IN_BYTES, target),
            Err(TargetSizeError::BothTargetsSet)
        );
    }

    #[test]
    fn missing_target_is_rejected() {
        assert_eq!(
            resolve_target_bytes(MB_IN_BYTES, SizeTarget::default()),
            Err(TargetSizeError::NoTarget)
        );
    }

    #[test]
    fn percent_above_the_maximum_is_rejected() {
        assert!(matches!(
            resolve_target_bytes(MB_IN_BYTES, SizeTarget::percent(150.0)),
            Err(TargetSizeError::PercentOutOfRange { .. })
        ));
    }

    #[test]
    fn exact_absolute_bounds_are_accepted() {
        assert_eq!(
            resolve_target_bytes(MB_IN_BYTES, SizeTarget::bytes(MB_IN_BYTES)),
            Ok(MB_IN_BYTES)
        );
        let max_bytes = TARGET_SIZE_MAX_MB * MB_IN_BYTES;
        assert_eq!(
            resolve_target_bytes(MB_IN_BYTES, SizeTarget::bytes(max_bytes)),
            Ok(max_bytes)
        );
    }

    #[test]
    fn absolute_bounds_are_enforced() {
        assert!(matches!(
            resolve_target_bytes(MB_IN_BYTES, SizeTarget::bytes(0)),
            Err(TargetSizeError::AbsoluteTooSmall { .. })
        ));
        assert!(matches!(
            resolve_target_bytes(
                MB_IN_BYTES,
                SizeTarget::bytes((TARGET_SIZE_MAX_MB + 1) * MB_IN_BYTES)
            ),
            Err(TargetSizeError::AbsoluteTooLarge { .. })
        ));
    }

    #[test]
    fn unknown_input_size_is_rejected() {
        assert_eq!(
            resolve_target_bytes(0, SizeTarget::bytes(MB_IN_BYTES)),
            Err(TargetSizeError::MissingInputSize)
        );
    }

    #[test]
    fn absolute_target_subtracts_audio_and_overhead() {
        let duration = 60.0;
        let target_bytes = 30 * MB_IN_BYTES;
        let plan = resolve_target_bitrate(
            100 * MB_IN_BYTES,
            Some(duration),
            Some("192k"),
            SizeTarget::bytes(target_bytes),
            true,
        );
        assert!(plan.is_ok(), "a workable target must produce a plan");
        let resolved = plan.unwrap();
        let expected_total =
            (8.0 * 30.0 * 1_048_576.0 / duration / 1_000.0 * 100.0).round() / 100.0;
        assert!(
            close(resolved.total_kbps, expected_total),
            "total kbps {} should be {}",
            resolved.total_kbps,
            expected_total
        );
        assert_eq!(resolved.audio_kbps, 192);
        let expected_video = expected_total
            .mul_add(1.0 - CONTAINER_OVERHEAD_RATIO, -192.0)
            .trunc();
        assert!(
            close(f64::from(resolved.video_kbps), expected_video),
            "video kbps {} should be {}",
            resolved.video_kbps,
            expected_video
        );
        assert!(
            resolved.video_only_bytes > 0,
            "video bytes must be positive"
        );
    }

    #[test]
    fn percent_target_plan_uses_the_input_size() {
        let plan = resolve_target_bitrate(
            400 * MB_IN_BYTES,
            Some(120.0),
            Some("128k"),
            SizeTarget::percent(50.0),
            true,
        );
        assert!(plan.is_ok(), "a 50 percent target must produce a plan");
        let resolved = plan.unwrap();
        assert_eq!(resolved.target_bytes, 200 * MB_IN_BYTES);
        assert_eq!(resolved.audio_kbps, 128);
    }

    #[test]
    fn disabled_audio_keeps_the_full_budget() {
        let plan = resolve_target_bitrate(
            100 * MB_IN_BYTES,
            Some(60.0),
            Some("192k"),
            SizeTarget::bytes(30 * MB_IN_BYTES),
            false,
        );
        assert!(plan.is_ok(), "audio-disabled plan must resolve");
        assert_eq!(plan.unwrap().audio_kbps, 0);
    }

    #[test]
    fn video_bitrate_at_the_minimum_is_accepted() {
        let plan = resolve_target_bitrate(
            100 * MB_IN_BYTES,
            Some(1_000.0),
            Some("50k"),
            SizeTarget::bytes(12_950_000),
            true,
        );
        assert!(plan.is_ok(), "a 50 kbps video budget must be accepted");
        assert_eq!(plan.unwrap().video_kbps, 50);
    }

    #[test]
    fn video_bitrate_below_the_minimum_is_rejected() {
        assert!(matches!(
            resolve_target_bitrate(
                100 * MB_IN_BYTES,
                Some(1_000.0),
                Some("51k"),
                SizeTarget::bytes(12_900_000),
                true,
            ),
            Err(TargetSizeError::VideoBitrateTooLow { video_kbps: 49, .. })
        ));
    }

    #[test]
    fn video_only_bytes_follow_the_bitrate_and_duration() {
        let plan = resolve_target_bitrate(
            100 * MB_IN_BYTES,
            Some(10.0),
            Some("192k"),
            SizeTarget::bytes(1_536_325),
            true,
        );
        assert!(plan.is_ok(), "the plan must resolve");
        let resolved = plan.unwrap();
        assert_eq!(resolved.video_kbps, 1_000);
        assert_eq!(resolved.video_only_bytes, 1_250_000);
    }

    #[test]
    fn target_too_small_for_audio_is_rejected() {
        assert!(matches!(
            resolve_target_bitrate(
                100 * MB_IN_BYTES,
                Some(3_600.0),
                Some("320k"),
                SizeTarget::bytes(60 * MB_IN_BYTES),
                true,
            ),
            Err(TargetSizeError::VideoBitrateTooLow { .. })
        ));
    }

    #[test]
    fn unknown_duration_is_rejected() {
        assert_eq!(
            resolve_target_bitrate(
                100 * MB_IN_BYTES,
                Some(0.0),
                Some("192k"),
                SizeTarget::percent(50.0),
                true,
            ),
            Err(TargetSizeError::MissingDuration)
        );
    }

    #[test]
    fn invalid_audio_bitrate_is_rejected() {
        assert!(matches!(
            resolve_target_bitrate(
                100 * MB_IN_BYTES,
                Some(60.0),
                Some("fast"),
                SizeTarget::percent(50.0),
                true,
            ),
            Err(TargetSizeError::InvalidAudioBitrate { .. })
        ));
    }

    #[test]
    fn user_facing_messages_state_the_problem() {
        let cases = [
            (TargetSizeError::MissingInputSize, "サイズを取得できません"),
            (TargetSizeError::AbsoluteTooSmall { min_mb: 1 }, "1 MB 以上"),
            (
                TargetSizeError::AbsoluteTooLarge { max_mb: 10 },
                "10 MB 以下",
            ),
            (
                TargetSizeError::PercentOutOfRange {
                    min_percent: 1.0,
                    max_percent: 100.0,
                },
                "範囲",
            ),
            (TargetSizeError::BothTargetsSet, "どちらか一方"),
            (TargetSizeError::NoTarget, "指定されていません"),
            (TargetSizeError::MissingDuration, "長さを取得できない"),
            (
                TargetSizeError::InvalidAudioBitrate {
                    value: "fast".to_owned(),
                },
                "オーディオビットレート",
            ),
            (
                TargetSizeError::VideoBitrateTooLow {
                    audio_kbps: 320,
                    video_kbps: 10,
                    min_video_kbps: 50,
                },
                "小さすぎます",
            ),
            (TargetSizeError::ArithmeticOverflow, "範囲を超えました"),
        ];
        for (error, expected) in cases {
            assert!(
                error.to_string().contains(expected),
                "message {:?} should contain {:?}",
                error.to_string(),
                expected
            );
        }
    }

    #[test]
    fn audio_bitrate_defaults_and_is_capped() {
        assert_eq!(resolve_audio_bitrate(None).map(BitrateKbps::value), Ok(192));
        assert_eq!(
            resolve_audio_bitrate(Some("640k")).map(BitrateKbps::value),
            Ok(320)
        );
        assert_eq!(
            resolve_audio_bitrate(Some("  ")).map(BitrateKbps::value),
            Ok(192)
        );
    }
}

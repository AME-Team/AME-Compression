//! Parsing of audio bitrate strings such as `192k`, `1.5m` or `192`.
//!
//! The accepted forms match `backend/utils.py:parse_bitrate`: an optional
//! decimal fraction is only allowed with the `m` suffix, exactly as Python's
//! `int()` conversion behaves.

use core::fmt;
use core::str::FromStr;

use num_traits::ToPrimitive;

/// A bitrate in kilobits per second.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BitrateKbps(u32);

impl BitrateKbps {
    /// Creates a bitrate from an already validated kbps value.
    #[must_use]
    pub const fn from_kbps(value: u32) -> Self {
        Self(value)
    }

    /// Returns the bitrate in kilobits per second.
    #[must_use]
    pub const fn value(self) -> u32 {
        self.0
    }
}

impl fmt::Display for BitrateKbps {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}k", self.0)
    }
}

/// Why a bitrate string could not be parsed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BitrateError {
    /// The input was empty or only whitespace.
    Empty,
    /// The numeric part was not a valid number.
    Invalid,
    /// The input carried a negative sign.
    Negative,
    /// The value does not fit into a 32-bit kbps count.
    TooLarge,
}

impl fmt::Display for BitrateError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::Empty => "ビットレートが指定されていません。",
            Self::Invalid => "ビットレートの形式が不正です（例: 192k, 1.5m）。",
            Self::Negative => "ビットレートに負の値は指定できません。",
            Self::TooLarge => "ビットレートの値が大きすぎます。",
        };
        formatter.write_str(message)
    }
}

impl std::error::Error for BitrateError {}

impl FromStr for BitrateKbps {
    type Err = BitrateError;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        parse(input)
    }
}

/// Parses one bitrate string into a [`BitrateKbps`].
fn parse(input: &str) -> Result<BitrateKbps, BitrateError> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(BitrateError::Empty);
    }
    if trimmed.starts_with('-') {
        return Err(BitrateError::Negative);
    }
    let lowered = trimmed.to_ascii_lowercase();
    let (number, multiplier) = lowered.strip_suffix('k').map_or_else(
        || {
            lowered
                .strip_suffix('m')
                .map_or((lowered.as_str(), 1_u32), |rest| (rest, 1_000_u32))
        },
        |rest| (rest, 1_u32),
    );
    if number.is_empty() {
        return Err(BitrateError::Invalid);
    }
    let kbps = if multiplier == 1 {
        match number.parse::<u32>() {
            Ok(value) => value,
            Err(_error) if number.chars().all(|character| character.is_ascii_digit()) => {
                return Err(BitrateError::TooLarge);
            }
            Err(_error) => return Err(BitrateError::Invalid),
        }
    } else {
        parse_megabit_rate(number)?
    };
    Ok(BitrateKbps(kbps))
}

/// Parses the numeric part of a value that carries the `m` suffix.
fn parse_megabit_rate(number: &str) -> Result<u32, BitrateError> {
    let value = number
        .parse::<f64>()
        .map_err(|_error| BitrateError::Invalid)?;
    if !value.is_finite() {
        return Err(BitrateError::Invalid);
    }
    let kbps = (value * 1_000.0)
        .trunc()
        .to_u32()
        .ok_or(BitrateError::TooLarge)?;
    Ok(kbps)
}

#[cfg(test)]
mod tests {
    use super::{BitrateError, BitrateKbps};

    #[test]
    fn parses_kilo_suffix() {
        assert_eq!(
            "192k".parse::<BitrateKbps>(),
            Ok(BitrateKbps::from_kbps(192))
        );
    }

    #[test]
    fn parses_bare_number() {
        assert_eq!(
            "192".parse::<BitrateKbps>(),
            Ok(BitrateKbps::from_kbps(192))
        );
    }

    #[test]
    fn parses_mega_suffix_with_fraction() {
        assert_eq!(
            "1.5m".parse::<BitrateKbps>(),
            Ok(BitrateKbps::from_kbps(1_500))
        );
    }

    #[test]
    fn is_case_insensitive_and_trims() {
        assert_eq!(
            "  320K ".parse::<BitrateKbps>(),
            Ok(BitrateKbps::from_kbps(320))
        );
    }

    #[test]
    fn rejects_empty_input() {
        assert_eq!("   ".parse::<BitrateKbps>(), Err(BitrateError::Empty));
    }

    #[test]
    fn rejects_a_bare_suffix() {
        assert_eq!("k".parse::<BitrateKbps>(), Err(BitrateError::Invalid));
    }

    #[test]
    fn rejects_non_numeric_input() {
        assert_eq!("abc".parse::<BitrateKbps>(), Err(BitrateError::Invalid));
    }

    #[test]
    fn rejects_negative_input() {
        assert_eq!("-5k".parse::<BitrateKbps>(), Err(BitrateError::Negative));
        assert_eq!("-1m".parse::<BitrateKbps>(), Err(BitrateError::Negative));
    }

    #[test]
    fn rejects_non_finite_mega_values() {
        assert_eq!("nanm".parse::<BitrateKbps>(), Err(BitrateError::Invalid));
    }

    #[test]
    fn rejects_fraction_without_mega_suffix() {
        assert_eq!("192.5k".parse::<BitrateKbps>(), Err(BitrateError::Invalid));
    }

    #[test]
    fn rejects_values_that_do_not_fit() {
        assert_eq!(
            "99999999999k".parse::<BitrateKbps>(),
            Err(BitrateError::TooLarge)
        );
    }

    #[test]
    fn error_messages_are_user_facing() {
        let cases = [
            (BitrateError::Empty, "指定されていません"),
            (BitrateError::Invalid, "形式が不正"),
            (BitrateError::Negative, "負の値"),
            (BitrateError::TooLarge, "大きすぎます"),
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
    fn displays_with_kilo_suffix() {
        assert_eq!(BitrateKbps::from_kbps(192).to_string(), "192k");
    }
}

use std::ops::Not;

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const BYTES_PER_GB: u64 = 1024 * 1024 * 1024;
pub const BYTES_PER_MB: u64 = 1024 * 1024;
pub const SECONDS_PER_MINUTE: u64 = 60;
pub const SECONDS_PER_HOUR: u64 = 60 * SECONDS_PER_MINUTE;
pub const SECONDS_PER_DAY: u64 = 24 * SECONDS_PER_HOUR;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tri {
    True,
    False,
    Unknown,
}

impl Tri {
    pub const fn and(self, rhs: Self) -> Self {
        match (self, rhs) {
            (Self::False, _) | (_, Self::False) => Self::False,
            (Self::Unknown, _) | (_, Self::Unknown) => Self::Unknown,
            (Self::True, Self::True) => Self::True,
        }
    }

    pub const fn or(self, rhs: Self) -> Self {
        match (self, rhs) {
            (Self::True, _) | (_, Self::True) => Self::True,
            (Self::Unknown, _) | (_, Self::Unknown) => Self::Unknown,
            (Self::False, Self::False) => Self::False,
        }
    }

    pub fn all(values: impl IntoIterator<Item = Self>) -> Self {
        values.into_iter().fold(Self::True, Self::and)
    }

    pub fn any(values: impl IntoIterator<Item = Self>) -> Self {
        values.into_iter().fold(Self::False, Self::or)
    }

    /// Automatic deletion is allowed only for an exact true result.
    pub const fn allows_delete(self) -> bool {
        matches!(self, Self::True)
    }
}

impl From<bool> for Tri {
    fn from(value: bool) -> Self {
        if value { Self::True } else { Self::False }
    }
}

impl Not for Tri {
    type Output = Self;

    fn not(self) -> Self::Output {
        match self {
            Self::True => Self::False,
            Self::False => Self::True,
            Self::Unknown => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstanceState {
    Normal,
    Reclaiming,
    WaitingNoCandidate,
    Offline,
    SpaceUnknown,
    RuleSuspended,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum UnitError {
    #[error("value must be a non-negative decimal with at most two decimal places")]
    InvalidDecimal,
    #[error("value is too large")]
    Overflow,
}

pub fn parse_gb_to_bytes(value: &str) -> Result<u64, UnitError> {
    parse_decimal_to_base_units(value, BYTES_PER_GB)
}

pub fn parse_mbps_to_bytes_per_second(value: &str) -> Result<u64, UnitError> {
    parse_decimal_to_base_units(value, BYTES_PER_MB)
}

pub fn format_bytes_as_gb(bytes: u64) -> String {
    format_base_units(bytes, BYTES_PER_GB)
}

pub fn format_bytes_per_second_as_mbps(bytes: u64) -> String {
    format_base_units(bytes, BYTES_PER_MB)
}

pub fn minutes_to_seconds(minutes: u64) -> Result<u64, UnitError> {
    minutes
        .checked_mul(SECONDS_PER_MINUTE)
        .ok_or(UnitError::Overflow)
}

pub fn hours_to_seconds(hours: u64) -> Result<u64, UnitError> {
    hours
        .checked_mul(SECONDS_PER_HOUR)
        .ok_or(UnitError::Overflow)
}

pub fn days_to_seconds(days: u64) -> Result<u64, UnitError> {
    days.checked_mul(SECONDS_PER_DAY).ok_or(UnitError::Overflow)
}

pub fn utc_now_seconds() -> i64 {
    chrono::Utc::now().timestamp()
}

fn parse_decimal_to_base_units(value: &str, base: u64) -> Result<u64, UnitError> {
    let value = value.trim();
    if value.is_empty() || value.starts_with('-') || value.starts_with('+') {
        return Err(UnitError::InvalidDecimal);
    }

    let mut parts = value.split('.');
    let whole = parts.next().ok_or(UnitError::InvalidDecimal)?;
    let fraction = parts.next();
    if parts.next().is_some()
        || whole.is_empty()
        || !whole.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Err(UnitError::InvalidDecimal);
    }

    let fraction_hundredths = match fraction {
        None => 0_u64,
        Some("") => return Err(UnitError::InvalidDecimal),
        Some(value) if value.len() <= 2 && value.bytes().all(|byte| byte.is_ascii_digit()) => {
            let parsed = value
                .parse::<u64>()
                .map_err(|_| UnitError::InvalidDecimal)?;
            if value.len() == 1 {
                parsed * 10
            } else {
                parsed
            }
        }
        Some(_) => return Err(UnitError::InvalidDecimal),
    };

    let hundredths = whole
        .parse::<u64>()
        .map_err(|_| UnitError::Overflow)?
        .checked_mul(100)
        .and_then(|whole| whole.checked_add(fraction_hundredths))
        .ok_or(UnitError::Overflow)?;

    let scaled = u128::from(hundredths) * u128::from(base);
    u64::try_from((scaled + 50) / 100).map_err(|_| UnitError::Overflow)
}

fn format_base_units(value: u64, base: u64) -> String {
    let hundredths = (u128::from(value) * 100 + u128::from(base / 2)) / u128::from(base);
    format!("{}.{:02}", hundredths / 100, hundredths % 100)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tri_and_truth_table_is_kleene_logic() {
        let cases = [
            (Tri::True, Tri::True, Tri::True),
            (Tri::True, Tri::False, Tri::False),
            (Tri::True, Tri::Unknown, Tri::Unknown),
            (Tri::False, Tri::True, Tri::False),
            (Tri::False, Tri::False, Tri::False),
            (Tri::False, Tri::Unknown, Tri::False),
            (Tri::Unknown, Tri::True, Tri::Unknown),
            (Tri::Unknown, Tri::False, Tri::False),
            (Tri::Unknown, Tri::Unknown, Tri::Unknown),
        ];
        for (left, right, expected) in cases {
            assert_eq!(left.and(right), expected, "{left:?} AND {right:?}");
        }
    }

    #[test]
    fn tri_or_truth_table_is_kleene_logic() {
        let cases = [
            (Tri::True, Tri::True, Tri::True),
            (Tri::True, Tri::False, Tri::True),
            (Tri::True, Tri::Unknown, Tri::True),
            (Tri::False, Tri::True, Tri::True),
            (Tri::False, Tri::False, Tri::False),
            (Tri::False, Tri::Unknown, Tri::Unknown),
            (Tri::Unknown, Tri::True, Tri::True),
            (Tri::Unknown, Tri::False, Tri::Unknown),
            (Tri::Unknown, Tri::Unknown, Tri::Unknown),
        ];
        for (left, right, expected) in cases {
            assert_eq!(left.or(right), expected, "{left:?} OR {right:?}");
        }
    }

    #[test]
    fn unknown_never_allows_deletion() {
        assert!(Tri::True.allows_delete());
        assert!(!Tri::False.allows_delete());
        assert!(!Tri::Unknown.allows_delete());
    }

    #[test]
    fn capacity_and_speed_conversion_use_binary_base_units() {
        assert_eq!(parse_gb_to_bytes("280.00"), Ok(280 * BYTES_PER_GB));
        assert_eq!(
            parse_gb_to_bytes("1.5"),
            Ok(BYTES_PER_GB + BYTES_PER_GB / 2)
        );
        assert_eq!(format_bytes_as_gb(280 * BYTES_PER_GB), "280.00");
        assert_eq!(parse_mbps_to_bytes_per_second("0.01"), Ok(10_486));
        assert_eq!(format_bytes_per_second_as_mbps(BYTES_PER_MB / 100), "0.01");
    }

    #[test]
    fn invalid_or_over_precise_display_values_are_rejected() {
        for value in ["", "-1", "+1", "1.", ".5", "1.001", "one"] {
            assert_eq!(
                parse_gb_to_bytes(value),
                Err(UnitError::InvalidDecimal),
                "{value}"
            );
        }
    }

    #[test]
    fn duration_conversion_is_exact_integer_seconds() {
        assert_eq!(minutes_to_seconds(3), Ok(180));
        assert_eq!(hours_to_seconds(24), Ok(86_400));
        assert_eq!(days_to_seconds(6), Ok(518_400));
    }
}

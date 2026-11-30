//! Relative execution time and civil timestamps are distinct quantities.
//!
//! [`LogicalTime`] counts signed nanoseconds from a run's logical zero.
//! [`Duration`] is a signed difference, not an instant. Logical arithmetic
//! saturates at the i64 bounds; civil arithmetic on [`Timestamp`] is checked.
//! A run's immutable civil origin relates the two only when time is observed
//! or a `slot` instance's civil start is identified.

use alloc::string::String;
use core::fmt;
use core::ops::{Add, Sub};

const NANOS_PER_SECOND: i64 = 1_000_000_000;

/// An instant on the relative execution timeline, in nanoseconds.
///
/// The first boot is at [`Self::ZERO`]. Recovery continues that same timeline.
/// Addition accepts a duration, never another instant:
///
/// ```compile_fail
/// use rastok_core::time::LogicalTime;
/// let invalid = LogicalTime::ZERO + LogicalTime::ZERO;
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct LogicalTime(i64);

impl LogicalTime {
    /// The first instant of a run.
    pub const ZERO: Self = Self(0);
    /// Lower bound of signed logical arithmetic.
    pub const MIN: Self = Self(i64::MIN);
    /// Upper bound of signed logical arithmetic.
    pub const MAX: Self = Self(i64::MAX);

    /// Constructs a logical instant from its nanosecond count.
    pub const fn from_nanoseconds(nanoseconds: i64) -> Self {
        Self(nanoseconds)
    }

    /// The signed count used at serialization and observation boundaries.
    pub const fn as_nanoseconds(self) -> i64 {
        self.0
    }
}

/// A signed duration in nanoseconds. The DSL's duration value has the same
/// range; this type distinguishes runtime durations from logical instants.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct Duration(i64);

impl Duration {
    /// No elapsed time.
    pub const ZERO: Self = Self(0);
    /// Smallest representable signed duration.
    pub const MIN: Self = Self(i64::MIN);
    /// Largest representable signed duration.
    pub const MAX: Self = Self(i64::MAX);

    /// Constructs a duration from its signed nanosecond count.
    pub const fn from_nanoseconds(nanoseconds: i64) -> Self {
        Self(nanoseconds)
    }

    /// The signed duration in nanoseconds.
    pub const fn as_nanoseconds(self) -> i64 {
        self.0
    }
}

fn write_fraction(f: &mut impl fmt::Write, mut nanos: u32) -> fmt::Result {
    if nanos != 0 {
        let mut width = 9;
        while nanos.is_multiple_of(10) {
            nanos /= 10;
            width -= 1;
        }
        write!(f, ".{nanos:0width$}")?;
    }
    Ok(())
}

impl fmt::Display for Duration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let magnitude = self.0.unsigned_abs();
        if self.0 < 0 {
            f.write_str("-")?;
        }
        write!(f, "{}", magnitude / 1_000_000_000)?;
        write_fraction(f, (magnitude % 1_000_000_000) as u32)?;
        f.write_str("s")
    }
}

impl Add<Duration> for LogicalTime {
    type Output = Self;

    fn add(self, duration: Duration) -> Self {
        Self(self.0.saturating_add(duration.0))
    }
}

impl Sub for LogicalTime {
    type Output = Duration;

    fn sub(self, earlier: Self) -> Duration {
        Duration(self.0.saturating_sub(earlier.0))
    }
}

/// A normalized civil instant: signed seconds from the Unix epoch and a
/// nonnegative fraction smaller than one second. For example, one nanosecond
/// before the epoch is `(-1, 999_999_999)`.
///
/// The carrier is independent of a port's declared precision or zone. Type
/// checking applies those constraints separately. This pair also carries
/// zone-less timestamp values; their interpretation belongs to their datatype.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Timestamp {
    seconds: i64,
    nanoseconds: u32,
}

/// A civil timestamp whose fractional component is outside its domain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimestampError {
    /// The fraction must be strictly smaller than one second.
    InvalidNanoseconds {
        /// Rejected fractional component.
        nanoseconds: u32,
    },
}

impl fmt::Display for Timestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(utc) = self.to_utc_string() {
            write!(f, "timestamp(\"{utc}\")")
        } else {
            write!(
                f,
                "<timestamp: {} seconds, {} ns since 1970-01-01>",
                self.seconds, self.nanoseconds
            )
        }
    }
}

impl Timestamp {
    /// Reads a UTC civil date with a required `Z` and up to nine fractional digits.
    pub fn parse_utc(text: &str) -> Option<Self> {
        // RFC 3339 has fixed widths; checking them first also bounds every
        // component before any arithmetic, so nothing below can overflow.
        let field = |part: Option<&str>, width: usize| -> Option<i64> {
            let part = part?;
            if part.len() != width || !part.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            part.parse().ok()
        };
        let rest = text.strip_suffix('Z')?;
        let (date, time) = rest.split_once('T')?;
        let mut date_parts = date.splitn(3, '-');
        let year = field(date_parts.next(), 4)?;
        let month = field(date_parts.next(), 2)?;
        let day = field(date_parts.next(), 2)?;
        let (clock, fraction) = match time.split_once('.') {
            Some((clock, fraction)) => (clock, Some(fraction)),
            None => (time, None),
        };
        let mut clock_parts = clock.splitn(3, ':');
        let hour = field(clock_parts.next(), 2)?;
        let minute = field(clock_parts.next(), 2)?;
        let second = field(clock_parts.next(), 2)?;
        if !(1..=12).contains(&month)
            || !(0..24).contains(&hour)
            || !(0..60).contains(&minute)
            || !(0..60).contains(&second)
        {
            return None;
        }
        // A timestamp-shaped string is not yet a timestamp: the calendar
        // must agree (no February 31st).
        let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
        let days_in_month = match month {
            4 | 6 | 9 | 11 => 30,
            2 => {
                if leap {
                    29
                } else {
                    28
                }
            }
            _ => 31,
        };
        if !(1..=days_in_month).contains(&day) {
            return None;
        }
        let nanos_fraction: i64 = match fraction {
            None => 0,
            Some(digits) => {
                if digits.is_empty()
                    || digits.len() > 9
                    || !digits.bytes().all(|b| b.is_ascii_digit())
                {
                    return None;
                }
                let value: i64 = digits.parse().ok()?;
                value * 10_i64.pow(9 - digits.len() as u32)
            }
        };
        let days = days_from_civil(year, month, day);
        let seconds = days * 86_400 + hour * 3_600 + minute * 60 + second;
        Self::try_new(seconds, nanos_fraction as u32).ok()
    }

    /// Canonical UTC spelling, or none when the year is outside 0001–9999.
    pub fn to_utc_string(self) -> Option<String> {
        use core::fmt::Write as _;
        let days = self.seconds.div_euclid(86_400);
        if !(days_from_civil(1, 1, 1)..days_from_civil(10_000, 1, 1)).contains(&days) {
            return None;
        }
        // Inverse of days_from_civil: count complete March-based Gregorian eras.
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097);
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = doy - (153 * mp + 2) / 5 + 1;
        let month = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = era * 400 + yoe + i64::from(month <= 2);
        let second = self.seconds.rem_euclid(86_400);
        let mut text = String::new();
        write!(
            &mut text,
            "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}",
            second / 3600,
            second / 60 % 60,
            second % 60
        )
        .ok()?;
        write_fraction(&mut text, self.nanoseconds).ok()?;
        text.push('Z');
        Some(text)
    }

    /// 1970-01-01T00:00:00Z, the Lab's default civil origin.
    pub const UNIX_EPOCH: Self = Self {
        seconds: 0,
        nanoseconds: 0,
    };
    /// Earliest representable civil instant.
    pub const MIN: Self = Self {
        seconds: i64::MIN,
        nanoseconds: 0,
    };
    /// Latest representable civil instant.
    pub const MAX: Self = Self {
        seconds: i64::MAX,
        nanoseconds: 999_999_999,
    };

    /// Constructs an already normalized civil pair.
    ///
    /// # Errors
    /// Returns [`TimestampError::InvalidNanoseconds`] for a fraction at or
    /// above one billion; the constructor does not silently normalize it.
    pub const fn try_new(seconds: i64, nanoseconds: u32) -> Result<Self, TimestampError> {
        if nanoseconds >= NANOS_PER_SECOND as u32 {
            return Err(TimestampError::InvalidNanoseconds { nanoseconds });
        }
        Ok(Self {
            seconds,
            nanoseconds,
        })
    }

    /// Converts signed epoch nanoseconds, normalizing negative fractions.
    pub const fn from_nanoseconds(nanoseconds: i64) -> Self {
        Self {
            seconds: nanoseconds.div_euclid(NANOS_PER_SECOND),
            nanoseconds: nanoseconds.rem_euclid(NANOS_PER_SECOND) as u32,
        }
    }

    /// Whole seconds from the epoch, rounded toward negative infinity.
    pub const fn seconds(self) -> i64 {
        self.seconds
    }

    /// Nonnegative nanosecond fraction, strictly below one billion.
    pub const fn nanoseconds(self) -> u32 {
        self.nanoseconds
    }

    /// Adds a signed duration, refusing overflow of the civil carrier.
    pub fn checked_add(self, duration: Duration) -> Option<Self> {
        let fraction = i64::from(self.nanoseconds) + duration.0.rem_euclid(NANOS_PER_SECOND);
        // Combine the fractional carry before checking the seconds. Otherwise
        // adding -1 ns to (i64::MIN, 1) would report a false overflow.
        let seconds = duration.0.div_euclid(NANOS_PER_SECOND) + fraction / NANOS_PER_SECOND;
        Some(Self {
            seconds: self.seconds.checked_add(seconds)?,
            nanoseconds: (fraction % NANOS_PER_SECOND) as u32,
        })
    }

    /// Subtracts a signed duration, refusing overflow of the civil carrier.
    pub fn checked_sub(self, duration: Duration) -> Option<Self> {
        let fraction = i64::from(self.nanoseconds) - duration.0.rem_euclid(NANOS_PER_SECOND);
        // Do not negate the duration: i64::MIN is a valid duration.
        let seconds =
            duration.0.div_euclid(NANOS_PER_SECOND) - fraction.div_euclid(NANOS_PER_SECOND);
        Some(Self {
            seconds: self.seconds.checked_sub(seconds)?,
            nanoseconds: fraction.rem_euclid(NANOS_PER_SECOND) as u32,
        })
    }

    /// Returns the exact difference if it fits the signed nanosecond duration.
    pub fn checked_duration_since(self, earlier: Self) -> Option<Duration> {
        let mut seconds = self.seconds.checked_sub(earlier.seconds)?;
        let mut fraction = i64::from(self.nanoseconds) - i64::from(earlier.nanoseconds);
        // Give the fraction the difference's sign before multiplication. At
        // either i64 nanosecond boundary, the unadjusted product can overflow
        // even though the complete difference is representable.
        if seconds > 0 && fraction < 0 {
            seconds -= 1;
            fraction += NANOS_PER_SECOND;
        } else if seconds < 0 && fraction > 0 {
            seconds += 1;
            fraction -= NANOS_PER_SECOND;
        }
        seconds
            .checked_mul(NANOS_PER_SECOND)?
            .checked_add(fraction)
            .map(Duration)
    }
}

/// Days since 1970-01-01 for a proleptic-Gregorian civil date
/// (Howard Hinnant's `days_from_civil`).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let adjusted_year = if month <= 2 { year - 1 } else { year };
    let era = adjusted_year.div_euclid(400);
    let year_of_era = adjusted_year - era * 400;
    let month_shifted = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * month_shifted + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_text_round_trips_across_epoch_leap_days_and_calendar_bounds() {
        for spelling in [
            "0001-01-01T00:00:00Z",
            "1900-03-01T00:00:00Z",
            "1969-12-31T23:59:59.999999999Z",
            "2000-02-29T08:30:00.25Z",
            "9999-12-31T23:59:59.999999999Z",
        ] {
            let instant = Timestamp::parse_utc(spelling).unwrap();
            assert_eq!(instant.to_utc_string().as_deref(), Some(spelling));
        }
        assert!(Timestamp::MIN.to_utc_string().is_none());
        assert!(Timestamp::MAX.to_utc_string().is_none());
    }

    #[test]
    fn logical_arithmetic_saturates_at_both_signed_bounds() {
        let one = Duration::from_nanoseconds(1);
        let minus_one = Duration::from_nanoseconds(-1);
        assert_eq!(LogicalTime::MAX + one, LogicalTime::MAX);
        assert_eq!(LogicalTime::MIN + minus_one, LogicalTime::MIN);
        assert_eq!(LogicalTime::MAX - LogicalTime::MIN, Duration::MAX);
        assert_eq!(LogicalTime::MIN - LogicalTime::MAX, Duration::MIN);
        assert_eq!(LogicalTime::ZERO + Duration::MIN, LogicalTime::MIN);
        assert_eq!(LogicalTime::ZERO + Duration::MAX, LogicalTime::MAX);
        assert_eq!(LogicalTime::from_nanoseconds(5) + minus_one, LogicalTime(4));
        assert_eq!(LogicalTime(4) - LogicalTime(5), minus_one);
    }

    #[test]
    fn timestamp_fraction_is_normalized_and_bounded() {
        assert_eq!(
            Timestamp::from_nanoseconds(-1),
            Timestamp::try_new(-1, 999_999_999).unwrap()
        );
        assert_eq!(
            Timestamp::from_nanoseconds(1_000_000_000),
            Timestamp::try_new(1, 0).unwrap()
        );
        assert_eq!(Timestamp::try_new(i64::MIN, 0), Ok(Timestamp::MIN));
        assert_eq!(
            Timestamp::try_new(i64::MAX, 999_999_999),
            Ok(Timestamp::MAX)
        );
        for nanoseconds in [1_000_000_000, u32::MAX] {
            assert_eq!(
                Timestamp::try_new(0, nanoseconds),
                Err(TimestampError::InvalidNanoseconds { nanoseconds })
            );
        }
    }

    #[test]
    fn civil_arithmetic_checks_the_pair_without_false_boundary_overflow() {
        let one = Duration::from_nanoseconds(1);
        let minus_one = Duration::from_nanoseconds(-1);
        assert_eq!(Timestamp::MAX.checked_add(one), None);
        assert_eq!(Timestamp::MIN.checked_add(minus_one), None);
        assert_eq!(Timestamp::MIN.checked_sub(one), None);
        assert_eq!(Timestamp::MAX.checked_sub(minus_one), None);
        assert_eq!(
            Timestamp::try_new(i64::MIN, 1)
                .unwrap()
                .checked_add(minus_one),
            Some(Timestamp::MIN)
        );
        assert_eq!(
            Timestamp::try_new(i64::MAX, 999_999_998)
                .unwrap()
                .checked_sub(minus_one),
            Some(Timestamp::MAX)
        );
        assert_eq!(
            Timestamp::UNIX_EPOCH.checked_add(Duration::MIN),
            Some(Timestamp::from_nanoseconds(i64::MIN))
        );
        assert_eq!(
            Timestamp::from_nanoseconds(i64::MIN).checked_sub(Duration::MIN),
            Some(Timestamp::UNIX_EPOCH)
        );
    }

    #[test]
    fn civil_difference_is_exact_at_nanosecond_bounds() {
        for nanoseconds in [i64::MIN, -1, 0, 1, i64::MAX] {
            let timestamp = Timestamp::from_nanoseconds(nanoseconds);
            assert_eq!(
                timestamp.checked_duration_since(Timestamp::UNIX_EPOCH),
                Some(Duration::from_nanoseconds(nanoseconds))
            );
        }
        assert_eq!(
            Timestamp::from_nanoseconds(i64::MAX)
                .checked_add(Duration::from_nanoseconds(1))
                .unwrap()
                .checked_duration_since(Timestamp::UNIX_EPOCH),
            None
        );
        assert_eq!(
            Timestamp::from_nanoseconds(i64::MIN)
                .checked_sub(Duration::from_nanoseconds(1))
                .unwrap()
                .checked_duration_since(Timestamp::UNIX_EPOCH),
            None
        );
        assert_eq!(Timestamp::MAX.checked_duration_since(Timestamp::MIN), None);
        assert_eq!(Timestamp::MIN.checked_duration_since(Timestamp::MAX), None);
    }

    #[test]
    fn civil_arithmetic_matches_independent_nanosecond_constructions() {
        for instant in [-20_000_000_001, -999_999_999, 0, 1, 20_000_000_001] {
            for nanoseconds in [-30_000_000_001, -1, 0, 999_999_999, 30_000_000_001] {
                let timestamp = Timestamp::from_nanoseconds(instant);
                let duration = Duration::from_nanoseconds(nanoseconds);
                assert_eq!(
                    timestamp.checked_add(duration),
                    Some(Timestamp::from_nanoseconds(instant + nanoseconds))
                );
                assert_eq!(
                    timestamp.checked_sub(duration),
                    Some(Timestamp::from_nanoseconds(instant - nanoseconds))
                );
                let later = Timestamp::from_nanoseconds(instant + nanoseconds);
                assert_eq!(later.checked_duration_since(timestamp), Some(duration));
            }
        }
    }
}

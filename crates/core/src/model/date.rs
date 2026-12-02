//! The UTC date for conflict copy names, without a time-zone crate.

use crate::api::Timestamp;

/// The UTC calendar date of `at` (days-from-civil, Howard Hinnant's algorithm).
pub(crate) fn utc_date(at: Timestamp) -> (i64, u32, u32) {
    let days = at.as_millis().div_euclid(86_400_000);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (
        year,
        u32::try_from(month).unwrap_or(1),
        u32::try_from(day).unwrap_or(1),
    )
}

/// `(conflict YYYY-MM-DD)` for the UTC date of `at`.
pub(crate) fn conflict_suffix(at: Timestamp) -> String {
    let (y, m, d) = utc_date(at);
    format!("(conflict {y:04}-{m:02}-{d:02})")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(utc_date(Timestamp::from_millis(0)), (1970, 1, 1));
        // 2 December 2026, 23:59:59 UTC.
        assert_eq!(
            utc_date(Timestamp::from_millis(1_796_255_999_000)),
            (2026, 12, 2)
        );
        assert_eq!(
            utc_date(Timestamp::from_millis(951_782_400_000)),
            (2000, 2, 29)
        );
        assert_eq!(utc_date(Timestamp::from_millis(-1)), (1969, 12, 31));
        assert_eq!(
            conflict_suffix(Timestamp::from_millis(1_796_255_999_000)),
            "(conflict 2026-12-02)"
        );
    }
}

//! The 6-month limit of a Spotify authorization (SPEC §3, step 7): refresh
//! tokens expire 6 months after the initial authorization, whatever the
//! refreshes in between.

use time::{Date, Duration, Month, OffsetDateTime};

/// How long before the expiry the tray warns (J-7).
pub const EXPIRY_WARNING: Duration = Duration::days(7);
const LIFETIME_MONTHS: u8 = 6;

/// `authorized_at` + 6 calendar months, same time of day. A day that does not
/// exist in the target month becomes its last day (31/08 → 28/02 or 29/02).
pub fn expires_at(authorized_at: OffsetDateTime) -> OffsetDateTime {
    let date = authorized_at.date();
    let months = u32::from(date.month() as u8 - 1) + u32::from(LIFETIME_MONTHS);
    let year = date.year() + (months / 12) as i32;
    let month = Month::try_from((months % 12 + 1) as u8).expect("1..=12");
    let day = date.day().min(month.length(year));
    let date = Date::from_calendar_date(year, month, day).expect("day clamped to the month");
    authorized_at.replace_date(date)
}

/// When the J-7 warning starts.
pub fn warning_from(expires_at: OffsetDateTime) -> OffsetDateTime {
    expires_at - EXPIRY_WARNING
}

/// « Reconnexion requise avant le JJ/MM », with the expiry date in the given
/// offset (the local one in the app).
pub fn reconnect_message(expires_at: OffsetDateTime) -> String {
    format!(
        "Reconnexion requise avant le {:02}/{:02}",
        expires_at.day(),
        u8::from(expires_at.month())
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    #[test]
    fn six_calendar_months_later() {
        for (authorized, expected) in [
            (datetime!(2026-06-15 10:30 UTC), datetime!(2026-12-15 10:30 UTC)),
            (datetime!(2026-01-01 00:00 UTC), datetime!(2026-07-01 00:00 UTC)),
            // Across the year end.
            (datetime!(2026-07-01 00:00 UTC), datetime!(2027-01-01 00:00 UTC)),
            (datetime!(2026-09-15 08:00 UTC), datetime!(2027-03-15 08:00 UTC)),
            (datetime!(2026-12-31 23:59:59 UTC), datetime!(2027-06-30 23:59:59 UTC)),
            // The 31st into a shorter month.
            (datetime!(2026-08-31 12:00 UTC), datetime!(2027-02-28 12:00 UTC)),
            (datetime!(2027-08-31 12:00 UTC), datetime!(2028-02-29 12:00 UTC)),
            (datetime!(2026-03-31 12:00 UTC), datetime!(2026-09-30 12:00 UTC)),
            (datetime!(2026-05-31 12:00 UTC), datetime!(2026-11-30 12:00 UTC)),
            (datetime!(2026-10-31 12:00 UTC), datetime!(2027-04-30 12:00 UTC)),
            // A 29 February.
            (datetime!(2028-02-29 12:00 UTC), datetime!(2028-08-29 12:00 UTC)),
        ] {
            assert_eq!(expires_at(authorized), expected, "{authorized}");
        }
    }

    #[test]
    fn warning_starts_seven_days_before() {
        let expiry = datetime!(2027-01-03 10:00 UTC);
        assert_eq!(warning_from(expiry), datetime!(2026-12-27 10:00 UTC));
        let expiry = datetime!(2027-03-01 00:00 UTC);
        assert_eq!(warning_from(expiry), datetime!(2027-02-22 00:00 UTC));
    }

    #[test]
    fn message_shows_day_and_month() {
        assert_eq!(
            reconnect_message(datetime!(2027-02-05 10:00 UTC)),
            "Reconnexion requise avant le 05/02"
        );
        // The date in the offset given (Paris, UTC+1 in winter).
        assert_eq!(
            reconnect_message(datetime!(2027-02-28 23:30 UTC).to_offset(time::macros::offset!(+1))),
            "Reconnexion requise avant le 01/03"
        );
    }
}

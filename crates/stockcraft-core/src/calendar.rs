//! Days that bend demand: public holidays of Austria and Germany and the
//! shopping seasons around them. School holidays are not here: they differ by
//! federal state and year and cannot be computed.

use crate::{Result, StockError};
use chrono::{Datelike, Duration, NaiveDate, Weekday};
use serde::{Deserialize, Serialize};

/// Countries with a built-in calendar.
pub const COUNTRIES: [&str; 2] = ["AT", "DE"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalendarDay {
    pub date: String,
    pub name: String,
    /// `public_holiday` (shops are closed nationwide) or `season` (a day
    /// people buy for).
    pub kind: String,
}

/// Easter Sunday of a year in the Gregorian calendar (the "anonymous
/// Gregorian" computus). chrono has no Easter, and every moving holiday
/// hangs on this date.
pub fn easter_sunday(year: i32) -> Option<NaiveDate> {
    let a = year % 19;
    let b = year / 100;
    let c = year % 100;
    let d = b / 4;
    let e = b % 4;
    let f = (b + 8) / 25;
    let g = (b - f + 1) / 3;
    let h = (19 * a + b - d - g + 15) % 30;
    let i = c / 4;
    let k = c % 4;
    let l = (32 + 2 * e + 2 * i - h - k) % 7;
    let m = (a + 11 * h + 22 * l) / 451;
    let month = (h + l - 7 * m + 114) / 31;
    let day = (h + l - 7 * m + 114) % 31 + 1;
    NaiveDate::from_ymd_opt(year, u32::try_from(month).ok()?, u32::try_from(day).ok()?)
}

/// The `n`th given weekday of a month, counted from 1.
fn nth_weekday(year: i32, month: u32, weekday: Weekday, n: u8) -> Option<NaiveDate> {
    NaiveDate::from_weekday_of_month_opt(year, month, weekday, n)
}

/// The first Sunday of Advent: the fourth Sunday before Christmas Day.
fn first_advent(year: i32) -> Option<NaiveDate> {
    let christmas = NaiveDate::from_ymd_opt(year, 12, 25)?;
    let back_to_sunday = i64::from(christmas.weekday().num_days_from_sunday());
    let fourth_advent = if back_to_sunday == 0 {
        christmas - Duration::days(7)
    } else {
        christmas - Duration::days(back_to_sunday)
    };
    Some(fourth_advent - Duration::days(21))
}

/// Public holidays that hold in the whole country, and the shopping seasons,
/// in date order. Holidays of single federal states are left out.
pub fn calendar(country: &str, year: i32) -> Result<Vec<CalendarDay>> {
    let country = country.trim().to_ascii_uppercase();
    if !COUNTRIES.contains(&country.as_str()) {
        return Err(StockError::Invalid(format!(
            "no calendar for country '{country}'; available: {}",
            COUNTRIES.join(", ")
        )));
    }
    let bad_year = || StockError::Invalid(format!("no calendar for year {year}"));
    let easter = easter_sunday(year).ok_or_else(bad_year)?;
    let fixed = |m: u32, d: u32| NaiveDate::from_ymd_opt(year, m, d);
    let after_easter = |days: i64| Some(easter + Duration::days(days));

    let mut holidays: Vec<(Option<NaiveDate>, &str)> = vec![
        (fixed(1, 1), "New Year's Day"),
        (after_easter(1), "Easter Monday"),
        (fixed(5, 1), "Labour Day"),
        (after_easter(39), "Ascension Day"),
        (after_easter(50), "Whit Monday"),
        (fixed(12, 25), "Christmas Day"),
        (fixed(12, 26), "Second Christmas Day"),
    ];
    if country == "AT" {
        holidays.extend([
            (fixed(1, 6), "Epiphany"),
            (after_easter(60), "Corpus Christi"),
            (fixed(8, 15), "Assumption Day"),
            (fixed(10, 26), "National Day"),
            (fixed(11, 1), "All Saints' Day"),
            (fixed(12, 8), "Immaculate Conception"),
        ]);
    } else {
        holidays.extend([
            (after_easter(-2), "Good Friday"),
            (fixed(10, 3), "German Unity Day"),
        ]);
    }
    let seasons: Vec<(Option<NaiveDate>, &str)> = vec![
        (fixed(2, 14), "Valentine's Day"),
        (Some(easter), "Easter Sunday"),
        (nth_weekday(year, 5, Weekday::Sun, 2), "Mother's Day"),
        (first_advent(year), "First Sunday of Advent"),
        (fixed(12, 6), "St Nicholas' Day"),
        (fixed(12, 24), "Christmas Eve"),
        (fixed(12, 31), "New Year's Eve"),
    ];

    let mut out = Vec::new();
    for (list, kind) in [(holidays, "public_holiday"), (seasons, "season")] {
        for (date, name) in list {
            out.push(CalendarDay {
                date: date.ok_or_else(bad_year)?.to_string(),
                name: name.to_string(),
                kind: kind.to_string(),
            });
        }
    }
    out.sort_by(|a, b| (&a.date, &a.name).cmp(&(&b.date, &b.name)));
    Ok(out)
}

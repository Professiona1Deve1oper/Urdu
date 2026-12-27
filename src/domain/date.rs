use std::{fmt, str::FromStr};

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

/// A calendar day, held as days since 1 January 1970.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Date(i32);

const MONTHS: [&str; 12] =
    ["JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC"];

impl Date {
    /// Days beyond the end of the month count as its last day.
    pub fn new(year: i32, month: u32, day: u32) -> Date {
        let first = Date::from_civil(year, month, 1);
        let (next_year, next_month) = if month == 12 { (year + 1, 1) } else { (year, month + 1) };
        let length = Date::from_civil(next_year, next_month, 1).0 - first.0;
        Date(first.0 + (day as i32).clamp(1, length) - 1)
    }

    // Counts years from March, so that leap days come last. Works for any date after year 0.
    fn from_civil(year: i32, month: u32, day: u32) -> Date {
        let year = if month <= 2 { year - 1 } else { year };
        let day_of_year = (153 * ((month as i32 + 9) % 12) + 2) / 5 + day as i32 - 1;
        Date(365 * year + year / 4 - year / 100 + year / 400 + day_of_year - 719_468)
    }

    pub fn parts(self) -> (i32, u32, u32) {
        let days = self.0 + 719_468;
        let era = days / 146_097;
        let of_era = days % 146_097;
        let year_of_era = (of_era - of_era / 1_460 + of_era / 36_524 - of_era / 146_096) / 365;
        let day_of_year = of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        let shifted = (5 * day_of_year + 2) / 153;
        let day = day_of_year - (153 * shifted + 2) / 5 + 1;
        let month = if shifted < 10 { shifted + 3 } else { shifted - 9 };
        let year = era * 400 + year_of_era + i32::from(month <= 2);
        (year, month as u32, day as u32)
    }

    pub fn add_days(self, days: i32) -> Date {
        Date(self.0 + days)
    }

    pub fn add_months(self, months: i32) -> Date {
        let (year, month, day) = self.parts();
        let total = year * 12 + month as i32 - 1 + months;
        Date::new(total.div_euclid(12), total.rem_euclid(12) as u32 + 1, day)
    }

    pub fn first_of_month(self) -> Date {
        let (year, month, _) = self.parts();
        Date::new(year, month, 1)
    }

    /// 0 is Monday and 6 is Sunday.
    pub fn weekday(self) -> i32 {
        (self.0 + 3).rem_euclid(7)
    }

    /// The first day of its week.
    pub fn monday(self) -> Date {
        self.add_days(-self.weekday())
    }

    /// The same day, or the following Monday on a weekend.
    pub fn business_day(self) -> Date {
        self.add_days((7 - self.weekday()) % 7 * i32::from(self.weekday() >= 5))
    }

    pub fn next_business_day(self) -> Date {
        self.add_days(1).business_day()
    }

    pub fn days_until(self, later: Date) -> i32 {
        later.0 - self.0
    }

    pub fn years_until(self, later: Date) -> f64 {
        f64::from(self.days_until(later)) / 365.25
    }

    /// For symbols, such as `MAR27`.
    pub fn month_code(self) -> String {
        let (year, month, _) = self.parts();
        format!("{}{:02}", MONTHS[month as usize - 1], year % 100)
    }

    /// For symbols, such as `22JAN27`.
    pub fn day_code(self) -> String {
        format!("{:02}{}", self.parts().2, self.month_code())
    }
}

impl fmt::Display for Date {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (year, month, day) = self.parts();
        write!(f, "{year:04}-{month:02}-{day:02}")
    }
}

impl FromStr for Date {
    type Err = String;
    fn from_str(text: &str) -> Result<Self, String> {
        let bad = || format!("\"{text}\" is not a date like 2027-01-31");
        let mut parts = text.split('-').map(|part| part.parse::<u32>());
        let (Some(Ok(year)), Some(Ok(month @ 1..=12)), Some(Ok(day)), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(bad());
        };
        let date = Date::new(year as i32, month, day);
        if (1970..=9999).contains(&year) && date.parts().2 == day { Ok(date) } else { Err(bad()) }
    }
}

impl Serialize for Date {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Date {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?.parse().map_err(de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_the_calendar() {
        assert_eq!(Date::new(1970, 1, 1), Date(0));
        let mut date = Date::new(1999, 12, 31);
        let mut previous = date.parts();
        for _ in 0..40_000 {
            date = date.add_days(1);
            let (year, month, day) = date.parts();
            assert_eq!(Date::new(year, month, day), date);
            assert!((year, month, day) > previous);
            previous = (year, month, day);
        }
        assert_eq!(date.to_string(), "2109-07-07");
        assert_eq!("2028-02-29".parse(), Ok(Date::new(2028, 2, 29)));
        assert!("2027-02-29".parse::<Date>().is_err());
    }

    #[test]
    fn knows_weekends_and_month_ends() {
        let friday = Date::new(2027, 1, 1);
        assert_eq!(friday.weekday(), 4);
        assert_eq!(friday.next_business_day(), Date::new(2027, 1, 4));
        assert_eq!(Date::new(2027, 1, 31).add_months(1), Date::new(2027, 2, 28));
        assert_eq!(Date::new(2027, 1, 15).add_months(-6), Date::new(2026, 7, 15));
        assert_eq!(Date::new(2027, 1, 22).day_code(), "22JAN27");
    }
}

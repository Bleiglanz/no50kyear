// SPDX-License-Identifier: MIT OR Apache-2.0

//! Numbers, dates and times in the form of a language (ADR 8 §3). The only
//! place that formats them for people; REST uses the canonical forms.
//!
//! | | German | English |
//! |---|---|---|
//! | Number | `1.234,56` | `1,234.56` |
//! | Date | `20.11.2026` | `2026-11-20` |
//! | Time | `14:30` | `14:30` |
//!
//! Each `parse_*` accepts everything its formatter emits, so a shown value
//! can be typed back (ADR 4 §4), and more where the meaning is not in doubt
//! (Q65).

use crate::i18n::Locale;
use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, Utc, Weekday};
use chrono_tz::Tz;

/// (between groups of three digits, before the fraction)
fn separators(locale: Locale) -> (char, char) {
    match locale {
        Locale::En => (',', '.'),
        Locale::De => ('.', ','),
    }
}

/// The first day of a week in calendars.
pub fn week_start(_locale: Locale) -> Weekday {
    Weekday::Mon
}

fn all_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn grouped(digits: &str, separator: char) -> String {
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(separator);
        }
        out.push(c);
    }
    out
}

/// A whole number: `-1.234.567` / `-1,234,567`.
pub fn integer(locale: Locale, value: i64) -> String {
    decimal(locale, &value.to_string())
}

/// A canonical decimal string (`-1234.50`) in the form of the language. The
/// digits after the point are kept as they are. Anything that is not a
/// canonical decimal comes back unchanged.
pub fn decimal(locale: Locale, canonical: &str) -> String {
    let (sign, unsigned) = match canonical.strip_prefix('-') {
        Some(rest) => ("-", rest),
        None => ("", canonical),
    };
    let (whole, fraction) = match unsigned.split_once('.') {
        Some((w, f)) => (w, Some(f)),
        None => (unsigned, None),
    };
    if !all_digits(whole) || fraction.is_some_and(|f| !all_digits(f)) {
        return canonical.to_string();
    }
    let (group, point) = separators(locale);
    let mut out = format!("{sign}{}", grouped(whole, group));
    if let Some(fraction) = fraction {
        out.push(point);
        out.push_str(fraction);
    }
    out
}

/// Groups of digits as the formatter writes them: one to three, then threes.
fn joined(whole: &str, group: char) -> Option<String> {
    let mut parts = whole.split(group);
    let first = parts.next()?;
    let mut digits = first.to_string();
    for part in parts {
        if part.len() != 3 || first.is_empty() || first.len() > 3 {
            return None;
        }
        digits.push_str(part);
    }
    Some(digits)
}

/// A typed number as a canonical decimal string. Read leniently (Q65):
///
/// - With both `.` and `,` the last one is the decimal separator, whatever
///   the language: `1,234.5` is 1234.5 in German too.
/// - A single separator is the decimal separator, unless it is the group
///   separator of the language standing where the formatter puts it:
///   in German `1.234` is 1234 (so a shown number can be typed back), but
///   `1.5` is 1.5 and `1234.567` is 1234.567.
/// - Spaces and apostrophes between digits, a leading `+` and a missing zero
///   before the separator (`,5`) are accepted.
pub fn parse_number(locale: Locale, input: &str) -> Option<String> {
    let input = input.trim();
    let (negative, unsigned) = match input.strip_prefix(['-', '\u{2212}']) {
        Some(rest) => (true, rest),
        None => (false, input.strip_prefix('+').unwrap_or(input)),
    };
    let spaced = |c: char| matches!(c, ' ' | '\u{a0}' | '\u{202f}' | '\'');
    if unsigned.starts_with(spaced) || unsigned.ends_with(spaced) {
        return None;
    }
    let unsigned: String = unsigned.chars().filter(|c| !spaced(*c)).collect();
    let (group, point) = separators(locale);
    let count = |c: char| unsigned.matches(c).count();
    let point = match (count(group), count(point)) {
        (0, 0) => None,
        (0, 1) => Some(point),
        (0, _) => return None,
        (1, 0) => {
            let (before, after) = unsigned.split_once(group)?;
            // The formatter never starts a grouped number with a zero.
            let as_formatted =
                (1..=3).contains(&before.len()) && !before.starts_with('0') && after.len() == 3;
            (!as_formatted).then_some(group)
        }
        (_, 0) => None,
        // Both: the one that comes last separates the fraction.
        _ => Some(if unsigned.rfind(group) > unsigned.rfind(point) {
            group
        } else {
            point
        }),
    };
    let (whole, fraction) = match point {
        Some(point) => {
            let (w, f) = unsigned.rsplit_once(point)?;
            (w, Some(f))
        }
        None => (unsigned.as_str(), None),
    };
    if fraction.is_some_and(|f| !all_digits(f)) {
        return None;
    }
    let other = if point == Some(group) {
        separators(locale).1
    } else {
        group
    };
    let digits = match (whole.is_empty(), fraction) {
        (true, Some(_)) => "0".to_string(),
        _ => joined(whole, other)?,
    };
    if !all_digits(&digits) {
        return None;
    }
    let whole = digits.trim_start_matches('0');
    let whole = if whole.is_empty() { "0" } else { whole };
    let zero = whole == "0" && fraction.is_none_or(|f| f.bytes().all(|b| b == b'0'));
    let mut out = String::new();
    if negative && !zero {
        out.push('-');
    }
    out.push_str(whole);
    if let Some(fraction) = fraction {
        out.push('.');
        out.push_str(fraction);
    }
    Some(out)
}

/// `20.11.2026` / `2026-11-20`.
pub fn date(locale: Locale, value: NaiveDate) -> String {
    match locale {
        Locale::En => value.format("%Y-%m-%d").to_string(),
        Locale::De => value.format("%d.%m.%Y").to_string(),
    }
}

/// `14:30`, the same in both languages.
pub fn time(value: NaiveTime) -> String {
    value.format("%H:%M").to_string()
}

/// `20.11.2026 14:30` / `2026-11-20 14:30`.
pub fn date_time(locale: Locale, value: NaiveDateTime) -> String {
    format!("{} {}", date(locale, value.date()), time(value.time()))
}

/// A point in time, shown in a time zone (the user's, `usr.time_zone`).
pub fn instant(locale: Locale, value: DateTime<Utc>, zone: Tz) -> String {
    date_time(locale, value.with_timezone(&zone).naive_local())
}

fn number<T: std::str::FromStr>(s: &str, min_len: usize, max_len: usize) -> Option<T> {
    ((min_len..=max_len).contains(&s.len()) && all_digits(s))
        .then(|| s.parse().ok())
        .flatten()
}

/// A year as typed: four digits, or two with the century a spreadsheet
/// would assume (00–29 are 2000–2029, 30–99 are 1930–1999).
fn year(s: &str) -> Option<i32> {
    match s.len() {
        4 => number(s, 4, 4),
        2 => number::<i32>(s, 2, 2).map(|y| if y < 30 { 2000 + y } else { 1900 + y }),
        _ => None,
    }
}

/// A typed date, read leniently (Q65): `2026-11-20` or `2026-2-3`, and day
/// first with dots, `20.11.2026`, `3.2.2026`, `3. 2. 2026` or `3.2.26`, in
/// both languages. Dates with `/` are refused: their order is not known.
pub fn parse_date(_locale: Locale, input: &str) -> Option<NaiveDate> {
    let input = input.trim();
    let pieces = |separator: char| -> Option<[&str; 3]> {
        let mut it = input.split(separator).map(str::trim);
        let found = [it.next()?, it.next()?, it.next()?];
        it.next().is_none().then_some(found)
    };
    if let Some([y, m, d]) = pieces('-') {
        return NaiveDate::from_ymd_opt(number(y, 4, 4)?, number(m, 1, 2)?, number(d, 1, 2)?);
    }
    let [d, m, y] = pieces('.')?;
    NaiveDate::from_ymd_opt(year(y)?, number(m, 1, 2)?, number(d, 1, 2)?)
}

/// A typed time of day: `14:30`, `9:05`, `9:5`, `14.30` or `14:30:15`; an
/// hour alone (`14`) is the full hour.
pub fn parse_time(input: &str) -> Option<NaiveTime> {
    let input = input.trim();
    let separator = if input.contains(':') { ':' } else { '.' };
    let mut it = input.split(separator);
    let (h, m, s) = (it.next()?, it.next(), it.next());
    if it.next().is_some() {
        return None;
    }
    let part = |p: Option<&str>| -> Option<u32> {
        match p {
            Some(p) => number(p, 1, 2),
            None => Some(0),
        }
    };
    NaiveTime::from_hms_opt(number(h, 1, 2)?, part(m)?, part(s)?)
}

/// A typed date with time: a date, then spaces, a comma or `T`, then a time.
/// The date may contain spaces after its dots, so the time is the last word.
pub fn parse_date_time(locale: Locale, input: &str) -> Option<NaiveDateTime> {
    let (day, clock) = input.trim().rsplit_once([' ', 'T'])?;
    let day = day.trim_end().trim_end_matches(',');
    Some(parse_date(locale, day)?.and_time(parse_time(clock)?))
}

/// An appointment from `start` to `end` in a time zone: `15.07.2026
/// 14:00 – 15:30`, or with the end's date where it ends on another day.
pub fn span(locale: Locale, start: DateTime<Utc>, end: DateTime<Utc>, zone: Tz) -> String {
    let (from, to) = (
        start.with_timezone(&zone).naive_local(),
        end.with_timezone(&zone).naive_local(),
    );
    if from.date() == to.date() {
        format!("{} – {}", date_time(locale, from), time(to.time()))
    } else {
        format!("{} – {}", date_time(locale, from), date_time(locale, to))
    }
}

/// An appointment as typed: a date and time, a dash (`–`, or `-` between
/// spaces), and a date and time or a time alone, which is on the day of the
/// start — or the day after, if it is not later than the start (`22:00 –
/// 02:00`). Local times, not yet in a time zone.
pub fn parse_span(locale: Locale, input: &str) -> Option<(NaiveDateTime, NaiveDateTime)> {
    let (from, to) = input.split_once('–').or_else(|| input.split_once(" - "))?;
    let from = parse_date_time(locale, from)?;
    let to = to.trim();
    let to = match parse_time(to) {
        Some(clock) => {
            let same_day = from.date().and_time(clock);
            if same_day > from {
                same_day
            } else {
                from.date().succ_opt()?.and_time(clock)
            }
        }
        None => parse_date_time(locale, to)?,
    };
    Some((from, to))
}

/// Longest duration, in seconds: a million hours either way.
pub const DURATION_MAX: i64 = 3_600_000_000;

/// A duration as hours, minutes and seconds: `1:30`, `26:05`, `0:00:45`,
/// `-0:10`; the seconds only where there are some. The same in both
/// languages, as a stopwatch shows it.
pub fn duration(seconds: i64) -> String {
    let sign = if seconds < 0 { "-" } else { "" };
    let all = seconds.unsigned_abs();
    let (h, m, s) = (all / 3600, all / 60 % 60, all % 60);
    if s == 0 {
        format!("{sign}{h}:{m:02}")
    } else {
        format!("{sign}{h}:{m:02}:{s:02}")
    }
}

/// The unit a word names, in seconds: English and German, long and short.
fn duration_unit(word: &str) -> Option<i64> {
    let word = word.trim_end_matches('.').to_lowercase();
    Some(match word.as_str() {
        "d" | "day" | "days" | "t" | "tag" | "tage" | "tagen" => 86_400,
        "h" | "hr" | "hrs" | "hour" | "hours" | "std" | "stunde" | "stunden" => 3_600,
        "m" | "min" | "mins" | "minute" | "minutes" | "minuten" => 60,
        "s" | "sec" | "secs" | "second" | "seconds" | "sek" | "sekunde" | "sekunden" => 1,
        _ => return None,
    })
}

/// A number of a duration as typed: digits, with a point or a comma before
/// the fraction (in either language: a duration has no thousands).
fn duration_number(text: &str) -> Option<f64> {
    let text = text.replace(',', ".");
    if text.is_empty()
        || !text.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        || text.bytes().filter(|b| *b == b'.').count() > 1
        || text == "."
    {
        return None;
    }
    text.parse().ok()
}

/// A typed duration in seconds, rounded to the second (PROGRESS Q122):
/// `1:30` and `1:30:15` (hours first), `90 min`, `1,5 h`, `2 h 15 min`,
/// `1 Std. 30 Min.`, `2d 4h`; a number alone is hours. A `-` in front makes
/// it negative.
pub fn parse_duration(input: &str) -> Option<i64> {
    let input = input.trim();
    let (negative, rest) = match input.strip_prefix('-') {
        Some(rest) => (true, rest.trim_start()),
        None => (false, input.strip_prefix('+').unwrap_or(input).trim_start()),
    };
    if rest.is_empty() {
        return None;
    }
    let seconds: f64 = if rest.contains(':') {
        let parts: Vec<&str> = rest.split(':').collect();
        if parts.len() > 3 || parts.iter().any(|p| p.is_empty() || !all_digits(p)) {
            return None;
        }
        let h: f64 = parts[0].parse().ok()?;
        let m: f64 = parts[1].parse().ok()?;
        let s: f64 = parts.get(2).map_or(Some(0.0), |p| p.parse().ok())?;
        if m >= 60.0
            || s >= 60.0
            || parts[1].len() != 2
            || parts.get(2).is_some_and(|p| p.len() != 2)
        {
            return None;
        }
        h * 3600.0 + m * 60.0 + s
    } else if let Some(hours) = duration_number(rest) {
        hours * 3600.0
    } else {
        // Pairs of a number and a unit, with or without a space between.
        let mut total = 0.0;
        let mut text = rest;
        let mut any = false;
        while !text.is_empty() {
            let digits = text
                .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == ','))
                .unwrap_or(text.len());
            let n = duration_number(&text[..digits])?;
            text = text[digits..].trim_start();
            let word = text
                .find(|c: char| c.is_whitespace() || c.is_ascii_digit())
                .unwrap_or(text.len());
            let unit = duration_unit(&text[..word])?;
            text = text[word..].trim_start();
            total += n * unit as f64;
            any = true;
        }
        if !any {
            return None;
        }
        total
    };
    let seconds = seconds.round();
    if !seconds.is_finite() || seconds > DURATION_MAX as f64 {
        return None;
    }
    let seconds = seconds as i64;
    Some(if negative { -seconds } else { seconds })
}

#[cfg(test)]
mod tests {
    use super::*;
    use Locale::{De, En};

    #[test]
    fn appointments_are_read_with_a_dash_and_shown_with_the_end_short_on_the_same_day() {
        let at = |text: &str| NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M").unwrap();
        for (typed, from, to) in [
            (
                "15.7.2026 14:00 – 15:30",
                "2026-07-15 14:00",
                "2026-07-15 15:30",
            ),
            (
                "15.7.2026 14:00 - 15:30",
                "2026-07-15 14:00",
                "2026-07-15 15:30",
            ),
            (
                "15.7.2026 14:00–16.7.2026 10:00",
                "2026-07-15 14:00",
                "2026-07-16 10:00",
            ),
            (
                "2026-07-15 22:00 – 02:00",
                "2026-07-15 22:00",
                "2026-07-16 02:00",
            ),
            (
                "2026-07-15T09:00 - 2026-07-15T10:00",
                "2026-07-15 09:00",
                "2026-07-15 10:00",
            ),
        ] {
            assert_eq!(parse_span(De, typed), Some((at(from), at(to))), "{typed}");
        }
        for wrong in [
            "15.7.2026 14:00",
            "15.7.2026 14:00 – later",
            "2026-07-15-2026-07-16",
        ] {
            assert_eq!(parse_span(En, wrong), None, "{wrong}");
        }
        let utc = |text: &str| at(text).and_utc();
        let berlin: Tz = "Europe/Berlin".parse().unwrap();
        assert_eq!(
            span(De, utc("2026-07-15 12:00"), utc("2026-07-15 13:30"), berlin),
            "15.07.2026 14:00 – 15:30"
        );
        assert_eq!(
            span(En, utc("2026-07-15 12:00"), utc("2026-07-16 08:00"), berlin),
            "2026-07-15 14:00 – 2026-07-16 10:00"
        );
    }

    #[test]
    fn durations_are_read_in_many_forms_and_shown_as_hours_and_minutes() {
        for (typed, seconds) in [
            ("1:30", 5400),
            ("1:30:15", 5415),
            ("0:05", 300),
            ("26:00", 93_600),
            ("90 min", 5400),
            ("90min", 5400),
            ("1,5 h", 5400),
            ("1.5h", 5400),
            ("2 h 15 min", 8100),
            ("2h15m", 8100),
            ("1 Std. 30 Min.", 5400),
            ("2 Stunden", 7200),
            ("45 s", 45),
            ("45 Sek.", 45),
            ("1 day 2 hours", 93_600),
            ("2 Tage", 172_800),
            ("1,5", 5400),
            ("2", 7200),
            ("-0:10", -600),
            ("- 15 min", -900),
            ("0", 0),
        ] {
            assert_eq!(parse_duration(typed), Some(seconds), "{typed}");
        }
        for wrong in [
            "",
            "abc",
            "1:3",
            "1:60",
            "1:30:5",
            "1:",
            ":30",
            "1:30:00:00",
            "15 apples",
            "min",
            "1e3",
            "1,2,3 h",
            "1.2.3",
            "9999999 h",
        ] {
            assert_eq!(parse_duration(wrong), None, "{wrong}");
        }
        for (seconds, shown) in [
            (5400, "1:30"),
            (5415, "1:30:15"),
            (0, "0:00"),
            (45, "0:00:45"),
            (93_600, "26:00"),
            (-600, "-0:10"),
        ] {
            assert_eq!(duration(seconds), shown);
            assert_eq!(parse_duration(shown), Some(seconds));
        }
    }

    #[test]
    fn numbers_are_grouped_in_the_form_of_the_language() {
        for (value, de, en) in [
            (0, "0", "0"),
            (999, "999", "999"),
            (1000, "1.000", "1,000"),
            (-1234567, "-1.234.567", "-1,234,567"),
            (
                i64::MIN,
                "-9.223.372.036.854.775.808",
                "-9,223,372,036,854,775,808",
            ),
        ] {
            assert_eq!(integer(De, value), de);
            assert_eq!(integer(En, value), en);
        }
        assert_eq!(decimal(De, "1234.56"), "1.234,56");
        assert_eq!(decimal(En, "1234.56"), "1,234.56");
        assert_eq!(decimal(De, "-0.50"), "-0,50");
        assert_eq!(decimal(De, "1234567.000100"), "1.234.567,000100");
        for odd in ["", "-", "1.", ".5", "1e3", "1,5", "abc", "--1"] {
            assert_eq!(decimal(De, odd), odd);
        }
    }

    #[test]
    fn a_shown_number_can_be_typed_back() {
        for canonical in [
            "0",
            "7",
            "1234.56",
            "-1234567.000100",
            "-0.50",
            "999999999999999999999.1",
        ] {
            for locale in Locale::ALL {
                let shown = decimal(locale, canonical);
                assert_eq!(
                    parse_number(locale, &shown).as_deref(),
                    Some(canonical),
                    "{shown}"
                );
            }
        }
    }

    #[test]
    fn typed_numbers_are_read_leniently_but_not_guessed() {
        for (locale, typed, canonical) in [
            (De, " 1234,5 ", "1234.5"),
            (En, "1234.5", "1234.5"),
            (De, "007", "7"),
            (De, "-0,00", "0.00"),
            // The group separator where the formatter puts it.
            (De, "1.234", "1234"),
            (En, "1,234", "1234"),
            (De, "1.234.567", "1234567"),
            // The separator of the other language, where it cannot be a group.
            (De, "1.5", "1.5"),
            (De, "1234.567", "1234.567"),
            (De, "0.123", "0.123"),
            (De, "1.2345", "1.2345"),
            (En, "1,5", "1.5"),
            (En, "1.234", "1.234"),
            // Both: the last one separates the fraction.
            (De, "1,234.5", "1234.5"),
            (En, "1.234,5", "1234.5"),
            (De, "1.234.567,89", "1234567.89"),
            (De, "1,234,567.89", "1234567.89"),
            // Small freedoms.
            (De, "+1", "1"),
            (De, "\u{2212}5", "-5"),
            (De, ",5", "0.5"),
            (En, "-.5", "-0.5"),
            (De, "1 000", "1000"),
            (De, "1\u{a0}234,5", "1234.5"),
            (En, "1'234.5", "1234.5"),
        ] {
            assert_eq!(
                parse_number(locale, typed).as_deref(),
                Some(canonical),
                "{typed}"
            );
        }
        for (locale, wrong) in [
            (De, ""),
            (De, "-"),
            (De, ","),
            (De, "1,"),
            (De, "1,2,3"),
            (De, "1.23.456"),
            (De, "1234.567.890"),
            (De, "1.234.5,6"),
            (De, "1,5.5,5"),
            (De, "1.234,5.6"),
            (De, "1e3"),
            (De, "12a"),
            (De, "--1"),
            (De, "+-1"),
            (De, " ' "),
            (De, "١٢"),
        ] {
            assert_eq!(parse_number(locale, wrong), None, "{wrong}");
        }
    }

    #[test]
    fn dates_and_times_have_the_form_of_the_language() {
        let day = NaiveDate::from_ymd_opt(2026, 11, 20).unwrap();
        let at = day.and_hms_opt(14, 30, 59).unwrap();
        assert_eq!(date(De, day), "20.11.2026");
        assert_eq!(date(En, day), "2026-11-20");
        assert_eq!(time(at.time()), "14:30");
        assert_eq!(date_time(De, at), "20.11.2026 14:30");
        assert_eq!(date_time(En, at), "2026-11-20 14:30");
        let early = NaiveDate::from_ymd_opt(987, 1, 2).unwrap();
        assert_eq!(date(De, early), "02.01.0987");
        assert_eq!(date(En, early), "0987-01-02");
        assert_eq!(week_start(De), Weekday::Mon);
        assert_eq!(week_start(En), Weekday::Mon);
    }

    #[test]
    fn an_instant_is_shown_in_the_time_zone_given() {
        let utc = |s: &str| s.parse::<DateTime<Utc>>().unwrap();
        let berlin: Tz = "Europe/Berlin".parse().unwrap();
        let new_york: Tz = "America/New_York".parse().unwrap();
        // Winter, summer, and a day that differs between the zones.
        assert_eq!(
            instant(De, utc("2026-01-15T12:00:00Z"), berlin),
            "15.01.2026 13:00"
        );
        assert_eq!(
            instant(De, utc("2026-07-15T12:00:00Z"), berlin),
            "15.07.2026 14:00"
        );
        assert_eq!(
            instant(En, utc("2026-12-31T23:30:00Z"), berlin),
            "2027-01-01 00:30"
        );
        assert_eq!(
            instant(En, utc("2026-12-31T23:30:00Z"), new_york),
            "2026-12-31 18:30"
        );
        assert_eq!(
            instant(En, utc("2026-12-31T23:30:00Z"), Tz::UTC),
            "2026-12-31 23:30"
        );
    }

    #[test]
    fn a_shown_date_or_time_can_be_typed_back() {
        let day = NaiveDate::from_ymd_opt(2026, 2, 3).unwrap();
        let at = day.and_hms_opt(9, 5, 0).unwrap();
        for locale in Locale::ALL {
            assert_eq!(parse_date(locale, &date(locale, day)), Some(day));
            assert_eq!(parse_date_time(locale, &date_time(locale, at)), Some(at));
            // ISO is read in both languages.
            assert_eq!(parse_date(locale, "2026-02-03"), Some(day));
            assert_eq!(parse_date_time(locale, "2026-02-03T09:05:00"), Some(at));
        }
        assert_eq!(parse_time(&time(at.time())), Some(at.time()));
    }

    #[test]
    fn typed_dates_and_times_are_read_leniently_but_not_guessed() {
        let day = NaiveDate::from_ymd_opt(2026, 2, 3);
        for locale in Locale::ALL {
            for typed in [
                " 3.2.2026 ",
                "03.02.2026",
                "3. 2. 2026",
                "3.2.26",
                "2026-2-3",
            ] {
                assert_eq!(parse_date(locale, typed), day, "{typed}");
            }
        }
        assert_eq!(
            parse_date(De, "1.1.29"),
            NaiveDate::from_ymd_opt(2029, 1, 1)
        );
        assert_eq!(
            parse_date(De, "1.1.30"),
            NaiveDate::from_ymd_opt(1930, 1, 1)
        );
        assert_eq!(
            parse_date(De, "29.02.2028"),
            NaiveDate::from_ymd_opt(2028, 2, 29)
        );
        for wrong in [
            "",
            "31.02.2026",
            "29.02.2026",
            "3.2.",
            "3.2",
            "3.2.2026.",
            "3.2.026",
            "2026-13-01",
            "02/03/2026",
            "3/2/26",
            "+3.2.2026",
            "2026-02-03-01",
            "26-02-03",
            "x.2.2026",
        ] {
            assert_eq!(parse_date(De, wrong), None, "{wrong}");
        }

        for (typed, h, m, s) in [
            ("9:05", 9, 5, 0),
            ("9:5", 9, 5, 0),
            ("14.30", 14, 30, 0),
            ("14:30:15", 14, 30, 15),
            ("14", 14, 0, 0),
            (" 0:00 ", 0, 0, 0),
        ] {
            assert_eq!(
                parse_time(typed),
                NaiveTime::from_hms_opt(h, m, s),
                "{typed}"
            );
        }
        for wrong in [
            "",
            "24:00",
            "14:60",
            "14:",
            "14:30:",
            "14:30:15:00",
            "2:30 pm",
            "143",
            "14:30.15",
        ] {
            assert_eq!(parse_time(wrong), None, "{wrong}");
        }

        let at = NaiveDate::from_ymd_opt(2026, 2, 3)
            .unwrap()
            .and_hms_opt(9, 5, 0);
        for typed in [
            "3.2.2026 9:05",
            "3. 2. 2026,  09:05",
            "03.02.26, 9.05",
            "2026-02-03T09:05",
        ] {
            assert_eq!(parse_date_time(De, typed), at, "{typed}");
        }
        for wrong in [
            "2026-02-03",
            "03.02.2026",
            "03.02.2026 25:00",
            "x 09:05",
            "9:05 3.2.2026",
        ] {
            assert_eq!(parse_date_time(De, wrong), None, "{wrong}");
        }
    }
}

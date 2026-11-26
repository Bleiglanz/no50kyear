//! Parsing of typed or pasted cell text into a value PostgreSQL can cast.

use crate::Col;

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Text,
    Int,
    Dec,
    Date,
    Choice,
}

impl Kind {
    pub fn cast(self) -> &'static str {
        match self {
            Kind::Text | Kind::Choice => "",
            Kind::Int => "::int4",
            Kind::Dec => "::numeric",
            Kind::Date => "::date",
        }
    }
    pub fn class(self) -> &'static str {
        match self {
            Kind::Text => "k-text",
            Kind::Int => "k-int",
            Kind::Dec => "k-dec",
            Kind::Date => "k-date",
            Kind::Choice => "k-choice",
        }
    }
}

/// Ok(None) is the empty value. The locale decides how "1.234,56" is read.
pub fn parse(c: &Col, raw: &str, locale: &str) -> Result<Option<String>, &'static str> {
    let s = raw.trim();
    if s.is_empty() {
        return if c.required {
            Err("required")
        } else {
            Ok(None)
        };
    }
    match c.kind {
        Kind::Text => Ok(Some(raw.to_string())),
        Kind::Choice => {
            if crate::choices().iter().any(|o| o == s) {
                Ok(Some(s.to_string()))
            } else {
                Err("not one of the choices")
            }
        }
        Kind::Int => {
            let n = number(s, locale).ok_or("not a number")?;
            match n.parse::<i32>() {
                Ok(i) if i >= 0 => Ok(Some(i.to_string())),
                Ok(_) => Err("must not be negative"),
                Err(_) => Err("not a whole number"),
            }
        }
        Kind::Dec => {
            let n = number(s, locale).ok_or("not a number")?;
            let (int, frac) = n.split_once('.').unwrap_or((&n, ""));
            if frac.len() > 2 {
                return Err("at most 2 decimal places");
            }
            if int.trim_start_matches('-').len() > 10 {
                return Err("too large");
            }
            Ok(Some(n))
        }
        Kind::Date => date(s).map(Some).ok_or("not a date"),
    }
}

/// Normalises a number to `-123.45` form.
fn number(s: &str, locale: &str) -> Option<String> {
    let (group, dec) = if locale == "de" {
        ('.', ',')
    } else {
        (',', '.')
    };
    let mut out = String::new();
    let mut seen_dec = false;
    for (i, ch) in s.chars().enumerate() {
        match ch {
            '-' if i == 0 => out.push('-'),
            '0'..='9' => out.push(ch),
            c if c == group && !seen_dec => {}
            c if c == dec && !seen_dec => {
                seen_dec = true;
                out.push('.');
            }
            ' ' | '\u{a0}' | '€' => {}
            _ => return None,
        }
    }
    let digits = out.chars().filter(char::is_ascii_digit).count();
    (digits > 0 && !out.ends_with('.')).then_some(out)
}

/// Accepts 2026-11-20, 20.11.2026 and 11/20/2026; returns ISO.
fn date(s: &str) -> Option<String> {
    let nums = |sep: char| -> Option<Vec<u32>> {
        let p: Vec<&str> = s.split(sep).collect();
        (p.len() == 3).then(|| {
            p.iter()
                .map(|x| x.parse().ok())
                .collect::<Option<Vec<u32>>>()
        })?
    };
    let (y, m, d) = if let Some(p) = nums('-') {
        (p[0], p[1], p[2])
    } else if let Some(p) = nums('.') {
        (p[2], p[1], p[0])
    } else if let Some(p) = nums('/') {
        (p[2], p[0], p[1])
    } else {
        return None;
    };
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let days = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    ((1..=9999).contains(&y) && (1..=days).contains(&d)).then(|| format!("{y:04}-{m:02}-{d:02}"))
}

/// What the user sees and types, for locale `de`: 1234,50 and 20.11.2026.
/// `parse` reads this form back, so copy, fill down and undo can work on cell text.
pub fn display(kind: Kind, raw: &str) -> String {
    match kind {
        Kind::Dec => raw.replace('.', ","),
        Kind::Date if raw.len() == 10 => format!("{}.{}.{}", &raw[8..10], &raw[5..7], &raw[0..4]),
        _ => raw.to_string(),
    }
}

// SPDX-License-Identifier: MIT OR Apache-2.0

//! The message catalogues (ADR 8): one TOML file per language in
//! `assets/i18n/`, embedded in the binary. Every text a user sees comes from
//! here; operator output (command line, log) is English and does not.
//!
//! A key written in code is a literal argument of [`t`] or [`t_with`], so
//! that the check in `tests/i18n_keys.rs` finds it. A key computed at run
//! time (an error code) goes through [`message`].

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Locale {
    En,
    De,
}

impl Locale {
    /// English first: it is the reference and the fallback.
    pub const ALL: [Locale; 2] = [Locale::En, Locale::De];

    pub fn code(self) -> &'static str {
        match self {
            Locale::En => "en",
            Locale::De => "de",
        }
    }

    pub fn from_code(code: &str) -> Option<Locale> {
        Locale::ALL.into_iter().find(|l| l.code() == code)
    }

    /// The best match of an `Accept-Language` header (ADR 8 §2).
    pub fn from_accept(header: &str) -> Option<Locale> {
        let mut best: Option<(f32, Locale)> = None;
        for part in header.split(',') {
            let mut pieces = part.trim().split(';');
            let tag = pieces.next().unwrap_or("").trim().to_ascii_lowercase();
            let q = pieces
                .find_map(|p| p.trim().strip_prefix("q=")?.parse::<f32>().ok())
                .unwrap_or(1.0);
            let primary = tag.split('-').next().unwrap_or("");
            if let Some(locale) = Locale::from_code(primary)
                && q > 0.0
                && best.is_none_or(|(b, _)| q > b)
            {
                best = Some((q, locale));
            }
        }
        best.map(|(_, locale)| locale)
    }

    fn source(self) -> &'static str {
        match self {
            Locale::En => include_str!("../../../assets/i18n/en.toml"),
            Locale::De => include_str!("../../../assets/i18n/de.toml"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Part {
    Text(String),
    Param(String),
}

/// A text cut at its placeholders, so that a value is never read as a placeholder.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Template(Vec<Part>);

impl Template {
    fn parse(text: &str) -> Result<Template, String> {
        let mut parts = Vec::new();
        let mut rest = text;
        while let Some(open) = rest.find('{') {
            if open > 0 {
                parts.push(Part::Text(rest[..open].to_string()));
            }
            let after = &rest[open + 1..];
            let close = after
                .find('}')
                .ok_or_else(|| format!("\"{text}\": a {{ is not closed"))?;
            let name = &after[..close];
            let valid = name.starts_with(|c: char| c.is_ascii_lowercase())
                && name
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
            if !valid {
                return Err(format!("\"{text}\": {{{name}}} is not a placeholder name"));
            }
            parts.push(Part::Param(name.to_string()));
            rest = &after[close + 1..];
        }
        if rest.contains('}') {
            return Err(format!("\"{text}\": a }} has no {{"));
        }
        if !rest.is_empty() {
            parts.push(Part::Text(rest.to_string()));
        }
        if parts.is_empty() {
            return Err("an empty text".to_string());
        }
        Ok(Template(parts))
    }

    fn placeholders(&self) -> impl Iterator<Item = &str> {
        self.0.iter().filter_map(|p| match p {
            Part::Param(name) => Some(name.as_str()),
            Part::Text(_) => None,
        })
    }

    fn render(&self, params: &[(&str, String)]) -> String {
        let mut out = String::new();
        for part in &self.0 {
            match part {
                Part::Text(text) => out.push_str(text),
                Part::Param(name) => match params.iter().find(|(n, _)| n == name) {
                    Some((_, value)) => out.push_str(value),
                    None => {
                        debug_assert!(false, "no value for {{{name}}}");
                        out.push('{');
                        out.push_str(name);
                        out.push('}');
                    }
                },
            }
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Message {
    Plain(Template),
    /// Chosen by the value of the placeholder `by`: `one` for 1, else `other`.
    Plural {
        by: String,
        one: Template,
        other: Template,
    },
}

impl Message {
    fn placeholders(&self) -> BTreeSet<&str> {
        match self {
            Message::Plain(t) => t.placeholders().collect(),
            Message::Plural { by, one, other } => one
                .placeholders()
                .chain(other.placeholders())
                .chain([by.as_str()])
                .collect(),
        }
    }

    fn render(&self, params: &[(&str, String)]) -> String {
        match self {
            Message::Plain(t) => t.render(params),
            Message::Plural { by, one, other } => {
                let count = params.iter().find(|(n, _)| n == by).map(|(_, v)| v.trim());
                debug_assert!(count.is_some(), "no value for {{{by}}}");
                if count == Some("1") {
                    // The form for one may leave the number out.
                    one.render(params)
                } else {
                    other.render(params)
                }
            }
        }
    }
}

/// The texts of one language.
#[derive(Debug, Clone, Default)]
pub struct Catalogue {
    messages: BTreeMap<String, Message>,
}

impl Catalogue {
    /// Reads a catalogue file. The error names the key.
    pub fn parse(source: &str) -> Result<Catalogue, String> {
        let table: toml::Table = source.parse().map_err(|e| format!("not TOML: {e}"))?;
        let mut messages = BTreeMap::new();
        collect(&table, "", &mut messages)?;
        Ok(Catalogue { messages })
    }

    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.messages.keys().map(String::as_str)
    }

    pub fn has(&self, key: &str) -> bool {
        self.messages.contains_key(key)
    }

    /// What two catalogues do not have in common: keys in one only, a plain
    /// text against a plural one, different placeholders. Empty when they match.
    pub fn differences(&self, other: &Catalogue) -> Vec<String> {
        let mut found = Vec::new();
        for key in self.keys() {
            if !other.has(key) {
                found.push(format!("{key}: missing in the second catalogue"));
            }
        }
        for (key, theirs) in &other.messages {
            let Some(ours) = self.messages.get(key) else {
                found.push(format!("{key}: missing in the first catalogue"));
                continue;
            };
            match (ours, theirs) {
                (Message::Plain(_), Message::Plural { .. })
                | (Message::Plural { .. }, Message::Plain(_)) => {
                    found.push(format!("{key}: plural in one catalogue only"));
                }
                (Message::Plural { by: a, .. }, Message::Plural { by: b, .. }) if a != b => {
                    found.push(format!("{key}: counted by {a} and by {b}"));
                }
                _ => {}
            }
            if ours.placeholders() != theirs.placeholders() {
                found.push(format!(
                    "{key}: placeholders {:?} and {:?}",
                    ours.placeholders(),
                    theirs.placeholders()
                ));
            }
        }
        found
    }

    fn render(&self, key: &str, params: &[(&str, String)]) -> Option<String> {
        self.messages.get(key).map(|m| m.render(params))
    }
}

const PLURAL_KEYS: [&str; 3] = ["by", "one", "other"];

fn collect(
    table: &toml::Table,
    prefix: &str,
    into: &mut BTreeMap<String, Message>,
) -> Result<(), String> {
    for (name, value) in table {
        let key = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}.{name}")
        };
        let valid = name.starts_with(|c: char| c.is_ascii_lowercase())
            && name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
        if !valid {
            return Err(format!("{key}: not a key name"));
        }
        let named = |e: String| format!("{key}: {e}");
        match value {
            toml::Value::String(text) => {
                into.insert(
                    key.clone(),
                    Message::Plain(Template::parse(text).map_err(named)?),
                );
            }
            toml::Value::Table(inner) if inner.contains_key("other") => {
                let form = |name: &str| -> Result<Template, String> {
                    match inner.get(name) {
                        Some(toml::Value::String(text)) => Template::parse(text),
                        _ => Err(format!("a plural text needs the form `{name}`")),
                    }
                };
                if let Some(extra) = inner.keys().find(|k| !PLURAL_KEYS.contains(&k.as_str())) {
                    return Err(named(format!("`{extra}` next to the plural forms")));
                }
                let by = match inner.get("by") {
                    None => "count".to_string(),
                    Some(toml::Value::String(by)) => by.clone(),
                    Some(_) => return Err(named("`by` must be a placeholder name".into())),
                };
                let (one, other) = (form("one").map_err(named)?, form("other").map_err(named)?);
                if !other.placeholders().any(|p| p == by) {
                    return Err(named(format!("the form `other` does not show {{{by}}}")));
                }
                into.insert(key.clone(), Message::Plural { by, one, other });
            }
            toml::Value::Table(inner) => collect(inner, &key, into)?,
            _ => return Err(named("a text must be a string".into())),
        }
    }
    Ok(())
}

static CATALOGUES: LazyLock<[Catalogue; 2]> = LazyLock::new(|| {
    Locale::ALL.map(|locale| {
        Catalogue::parse(locale.source())
            .unwrap_or_else(|e| panic!("assets/i18n/{}.toml: {e}", locale.code()))
    })
});

/// The embedded catalogue of a language.
pub fn catalogue(locale: Locale) -> &'static Catalogue {
    match locale {
        Locale::En => &CATALOGUES[0],
        Locale::De => &CATALOGUES[1],
    }
}

/// Whether a key exists (in the reference catalogue; the others match it).
pub fn has(key: &str) -> bool {
    catalogue(Locale::En).has(key)
}

/// The text for a key that is only known at run time, with its placeholders
/// filled. `None` when there is no such key.
///
/// A placeholder `{x}` without a parameter `x` takes `x.<code>` of the
/// language it is rendered in: a text given in every language (the
/// refusal of an automation) travels as one parameter per language.
pub fn message(locale: Locale, key: &str, params: &[(&str, String)]) -> Option<String> {
    let render = |locale: Locale| {
        let suffix = format!(".{}", locale.code());
        let mut all = params.to_vec();
        for (name, value) in params {
            if let Some(plain) = name.strip_suffix(suffix.as_str())
                && params.iter().all(|(n, _)| *n != plain)
            {
                all.push((plain, value.clone()));
            }
        }
        catalogue(locale).render(key, &all)
    };
    render(locale).or_else(|| render(Locale::En))
}

/// The text for a key. A missing key is a defect; it shows as the key.
pub fn t(locale: Locale, key: &str) -> String {
    t_with(locale, key, &[])
}

/// The text with its `{name}` placeholders filled. For a plural text the
/// counting placeholder chooses the form.
pub fn t_with(locale: Locale, key: &str, params: &[(&str, String)]) -> String {
    message(locale, key, params).unwrap_or_else(|| {
        debug_assert!(false, "no text for {key}");
        key.to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
        top = "Top"
        [grid]
        hint = "{done} of {total} cells"
        [grid.rows]
        one = "One row"
        other = "{count} rows"
        [wait]
        by = "seconds"
        one = "one second"
        other = "{seconds} seconds"
    "#;

    fn p(pairs: &[(&'static str, &str)]) -> Vec<(&'static str, String)> {
        pairs.iter().map(|(n, v)| (*n, v.to_string())).collect()
    }

    #[test]
    fn a_text_in_every_language_is_given_in_the_readers() {
        let params = p(&[("message.en", "No"), ("message.de", "Nein")]);
        assert_eq!(
            message(Locale::De, "error.automation.refused", &params).as_deref(),
            Some("Nein")
        );
        assert_eq!(
            message(Locale::En, "error.automation.refused", &params).as_deref(),
            Some("No")
        );
    }

    #[test]
    fn nested_tables_become_dotted_keys() {
        let c = Catalogue::parse(SAMPLE).unwrap();
        let keys: Vec<&str> = c.keys().collect();
        assert_eq!(keys, ["grid.hint", "grid.rows", "top", "wait"]);
    }

    #[test]
    fn placeholders_are_filled_once_and_values_are_not_read_as_placeholders() {
        let c = Catalogue::parse(SAMPLE).unwrap();
        let text = c.render("grid.hint", &p(&[("done", "{total}"), ("total", "7")]));
        assert_eq!(text.unwrap(), "{total} of 7 cells");
        assert_eq!(c.render("nothing", &[]), None);
    }

    #[test]
    fn the_count_chooses_the_plural_form() {
        let c = Catalogue::parse(SAMPLE).unwrap();
        let rows = |n: &str| c.render("grid.rows", &p(&[("count", n)])).unwrap();
        assert_eq!(rows("1"), "One row");
        assert_eq!(rows("0"), "0 rows");
        assert_eq!(rows("2"), "2 rows");
        assert_eq!(rows("1.000"), "1.000 rows");
        let wait = |n: &str| c.render("wait", &p(&[("seconds", n)])).unwrap();
        assert_eq!(wait("1"), "one second");
        assert_eq!(wait("30"), "30 seconds");
    }

    #[test]
    fn a_catalogue_with_a_mistake_is_refused_with_the_key() {
        for (source, expected) in [
            ("a = \"x {\"", "a: \"x {\": a { is not closed"),
            ("a = \"x }\"", "a: \"x }\": a } has no {"),
            (
                "a = \"{Name}\"",
                "a: \"{Name}\": {Name} is not a placeholder name",
            ),
            ("a = \"\"", "a: an empty text"),
            ("a = 3", "a: a text must be a string"),
            ("[a]\nB = \"x\"", "a.B: not a key name"),
            (
                "[a]\nother = \"{count}\"",
                "a: a plural text needs the form `one`",
            ),
            (
                "[a]\none = \"x\"\nother = \"many\"",
                "a: the form `other` does not show {count}",
            ),
            (
                "[a]\none = \"x\"\nother = \"{count}\"\nfew = \"y\"",
                "a: `few` next to the plural forms",
            ),
        ] {
            assert_eq!(Catalogue::parse(source).unwrap_err(), expected, "{source}");
        }
        assert!(
            Catalogue::parse("a = ")
                .unwrap_err()
                .starts_with("not TOML")
        );
    }

    #[test]
    fn differences_between_two_catalogues_are_named() {
        let a = Catalogue::parse(SAMPLE).unwrap();
        assert_eq!(a.differences(&a), Vec::<String>::new());
        let b = Catalogue::parse(
            r#"
            extra = "Mehr"
            wait = "warten"
            [grid]
            hint = "{done} von {all} Zellen"
            [grid.rows]
            by = "rows"
            one = "Eine Zeile"
            other = "{rows} Zeilen"
            "#,
        )
        .unwrap();
        assert_eq!(
            a.differences(&b),
            [
                "top: missing in the second catalogue",
                "extra: missing in the first catalogue",
                "grid.hint: placeholders {\"done\", \"total\"} and {\"all\", \"done\"}",
                "grid.rows: counted by count and by rows",
                "grid.rows: placeholders {\"count\"} and {\"rows\"}",
                "wait: plural in one catalogue only",
                "wait: placeholders {\"seconds\"} and {}",
            ]
        );
    }

    #[test]
    fn the_embedded_catalogues_load_and_answer_in_both_languages() {
        assert_eq!(t(Locale::En, "login.title"), "Sign in");
        assert_eq!(t(Locale::De, "login.title"), "Anmelden");
        assert!(has("error.internal") && !has("error.nothing"));
        let wait = |n: u32| {
            t_with(
                Locale::De,
                "error.auth.too_many_attempts",
                &[("retry_after", n.to_string())],
            )
        };
        assert_eq!(
            wait(30),
            "Zu viele Versuche. Bitte in 30 Sekunden erneut versuchen."
        );
        assert_eq!(
            wait(1),
            "Zu viele Versuche. Bitte in einer Sekunde erneut versuchen."
        );
        assert_eq!(message(Locale::En, "error.nothing", &[]), None);
    }

    #[test]
    fn accept_language_picks_the_preferred_known_language() {
        let pick = Locale::from_accept;
        assert_eq!(pick("de-DE,de;q=0.9,en;q=0.8"), Some(Locale::De));
        assert_eq!(pick("fr, en;q=0.5, de;q=0.7"), Some(Locale::De));
        assert_eq!(pick("en-GB"), Some(Locale::En));
        assert_eq!(pick("fr-FR, it"), None);
        assert_eq!(pick("de;q=0, en;q=0.1"), Some(Locale::En));
        assert_eq!(pick(""), None);
    }
}

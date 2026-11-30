// SPDX-License-Identifier: MIT OR Apache-2.0

//! Mail templates (plan 6.5a, step6-goal.md Q11): a subject and a plain
//! text, optionally an HTML part, in the main language of a workspace and
//! in others; `{field}` stands for the text of a field of the record, as
//! in the texts of print layouts. There is no template language: no
//! conditions, no loops.
//!
//! What a placeholder becomes is decided by the caller (the field's text
//! as the recipient's language shows it); here it is put in its place —
//! escaped in the HTML part, which is then cleaned by the rich-text
//! allow-list like every stored rich text.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::error::FieldError;
use crate::print::{fill, placeholders};

/// The longest subject, in characters.
pub const SUBJECT_MAX: usize = 200;
/// The longest text or HTML part, in characters.
pub const TEXT_MAX: usize = 20_000;

/// The texts of a mail in one language.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Texts {
    pub subject: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub html: Option<String>,
}

/// A mail with placeholders: its texts in the main language, and those of
/// other languages by their code.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Template {
    #[serde(flatten)]
    pub main: Texts,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub other: BTreeMap<String, Texts>,
}

/// A mail made from a template: what goes to one recipient.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rendered {
    pub subject: String,
    pub text: String,
    pub html: Option<String>,
}

impl Template {
    /// Every language's texts, the main one first.
    fn all(&self) -> impl Iterator<Item = &Texts> {
        std::iter::once(&self.main).chain(self.other.values())
    }

    /// The names of the fields the template names, each once.
    pub fn placeholders(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .all()
            .flat_map(|t| {
                let mut names = placeholders(&t.subject);
                names.extend(placeholders(&t.text));
                names.extend(t.html.as_deref().map(placeholders).unwrap_or_default());
                names
            })
            .collect();
        out.sort();
        out.dedup();
        out
    }

    /// What is wrong with the template, as problems of its `subject` and
    /// `text`: empty or too long, a line break in a subject.
    pub fn problems(&self) -> Vec<FieldError> {
        let (mut subject, mut text) = (false, false);
        for texts in self.all() {
            let s = texts.subject.trim();
            subject |= s.is_empty() || s.chars().count() > SUBJECT_MAX || s.contains(['\r', '\n']);
            text |= texts.text.trim().is_empty()
                || texts.text.chars().count() > TEXT_MAX
                || texts
                    .html
                    .as_deref()
                    .is_some_and(|h| h.chars().count() > TEXT_MAX);
        }
        let mut out = Vec::new();
        if subject {
            out.push(FieldError::new("subject", "mail.subject_not_valid"));
        }
        if text {
            out.push(FieldError::new("text", "mail.text_not_valid"));
        }
        out
    }

    /// The mail in the language `code` (the main texts if the template has
    /// none of its own for it), with each `{name}` as `value` says.
    pub fn render(&self, code: &str, mut value: impl FnMut(&str) -> String) -> Rendered {
        let texts = self.other.get(code).unwrap_or(&self.main);
        let subject = fill(&texts.subject, &mut value)
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect::<String>()
            .trim()
            .to_string();
        let text = fill(&texts.text, &mut value);
        let html = texts
            .html
            .as_deref()
            .map(|html| crate::rich::clean(&fill(html, |name| escape(&value(name)))));
        Rendered {
            subject,
            text,
            html,
        }
    }
}

/// A text as HTML that shows it as it is.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn template() -> Template {
        Template {
            main: Texts {
                subject: "Low stock: {name}".into(),
                text: "{name} has {stock} left.".into(),
                html: Some(
                    "<p><strong>{name}</strong> has {stock} left.</p><script>x()</script>".into(),
                ),
            },
            other: BTreeMap::from([(
                "de".into(),
                Texts {
                    subject: "Wenig Bestand: {name}".into(),
                    text: "{name} hat noch {stock}.".into(),
                    html: None,
                },
            )]),
        }
    }

    #[test]
    fn a_template_is_filled_in_the_recipients_language() {
        let value = |name: &str| match name {
            "name" => "Bolt <M8> & \"nut\"\r\nBcc: x@example.org".to_string(),
            "stock" => "1,5".to_string(),
            _ => String::new(),
        };
        let en = template().render("en", value);
        // Nothing of a value makes a subject of two lines.
        assert_eq!(
            en.subject,
            "Low stock: Bolt <M8> & \"nut\"  Bcc: x@example.org"
        );
        assert!(en.text.starts_with("Bolt <M8> & \"nut\""));
        let html = en.html.unwrap();
        // The value is text in the HTML, and the HTML is cleaned.
        assert!(html.contains("<strong>Bolt &lt;M8&gt; &amp;"), "{html}");
        assert!(!html.contains("<script"), "{html}");
        let de = template().render("de", value);
        assert_eq!(
            de.text,
            "Bolt <M8> & \"nut\"\r\nBcc: x@example.org hat noch 1,5."
        );
        assert_eq!(de.html, None);
        // A language the template does not have: the main one.
        assert_eq!(template().render("fr", value).subject, en.subject);
        assert_eq!(template().placeholders(), ["name", "stock"]);
    }

    #[test]
    fn a_template_without_subject_or_text_is_refused() {
        assert!(template().problems().is_empty());
        let mut empty = template();
        empty.main.subject = " ".into();
        empty.other.get_mut("de").unwrap().text = String::new();
        let codes = |t: &Template| t.problems().iter().map(|p| p.code).collect::<Vec<_>>();
        assert_eq!(
            codes(&empty),
            ["mail.subject_not_valid", "mail.text_not_valid"]
        );
        let mut two_lines = template();
        two_lines.main.subject = "a\nb".into();
        assert_eq!(codes(&two_lines), ["mail.subject_not_valid"]);
    }
}

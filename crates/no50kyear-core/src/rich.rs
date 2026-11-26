// SPDX-License-Identifier: MIT OR Apache-2.0

//! Rich text (plan 3.4): HTML from an allow-list, sanitised by `ammonia` on
//! every write — whatever a browser, an import or the REST API sends is
//! cleaned before it is a value (`value::Value::from_text`, `from_json`), and
//! a value built in code that is not clean is refused (`Value::check`).
//!
//! The allow-list (documented in the user guide, "Rich text"):
//!
//! - blocks: `p`, `h2`, `h3`, `ul`, `ol`, `li`, `blockquote`, `pre`, `br`
//! - inline: `strong`, `b`, `em`, `i`, `u`, `s`, `code`
//! - links: `a` with `href` only, to `http`, `https` and `mailto`; every link
//!   gets `rel="noopener noreferrer nofollow"`
//!
//! No other element, no other attribute (no `style`, no `class`, no event
//! handler); the content of `script` and `style` is dropped, that of other
//! elements kept as text.

use std::collections::HashSet;
use std::sync::OnceLock;

const TAGS: &[&str] = &[
    "p",
    "h2",
    "h3",
    "ul",
    "ol",
    "li",
    "blockquote",
    "pre",
    "br",
    "strong",
    "b",
    "em",
    "i",
    "u",
    "s",
    "code",
    "a",
];

/// Elements after which the plain text has a line break.
const BLOCKS: &[&str] = &["p", "h2", "h3", "li", "blockquote", "pre", "br", "ul", "ol"];

fn builder() -> &'static ammonia::Builder<'static> {
    static BUILDER: OnceLock<ammonia::Builder<'static>> = OnceLock::new();
    BUILDER.get_or_init(|| {
        let mut b = ammonia::Builder::empty();
        b.tags(TAGS.iter().copied().collect::<HashSet<_>>())
            .tag_attributes(
                [("a", ["href"].into_iter().collect::<HashSet<_>>())]
                    .into_iter()
                    .collect(),
            )
            .url_schemes(["http", "https", "mailto"].into_iter().collect())
            .link_rel(Some("noopener noreferrer nofollow"))
            .clean_content_tags(["script", "style"].into_iter().collect())
            .strip_comments(true);
        b
    })
}

/// The HTML as it may be stored and shown.
pub fn clean(html: &str) -> String {
    builder().clean(html).to_string()
}

/// Whether the HTML is as `clean` leaves it.
pub fn is_clean(html: &str) -> bool {
    clean(html) == html
}

/// The text of clean HTML, for a grid cell, a title and an export that
/// wants words: tags gone, a line break after a block, the entities that
/// `clean` writes read back. Not for HTML that was not cleaned.
pub fn plain(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(at) = rest.find(['<', '&']) {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        if rest.starts_with('<') {
            let end = rest.find('>').map_or(rest.len(), |e| e + 1);
            let tag = rest[1..end.saturating_sub(1)].trim_start_matches('/');
            let name: String = tag
                .chars()
                .take_while(char::is_ascii_alphanumeric)
                .collect();
            if BLOCKS.contains(&name.as_str()) && !out.ends_with('\n') && !out.is_empty() {
                out.push('\n');
            }
            rest = &rest[end..];
        } else {
            let end = rest.find(';').filter(|e| *e <= 10);
            let (sign, len) = match end.map(|e| &rest[..=e]) {
                Some("&amp;") => ('&', 5),
                Some("&lt;") => ('<', 4),
                Some("&gt;") => ('>', 4),
                Some("&quot;") => ('"', 6),
                Some("&nbsp;") => (' ', 6),
                Some("&#39;") => ('\'', 5),
                _ => ('&', 1),
            };
            out.push(sign);
            rest = &rest[len..];
        }
    }
    out.push_str(rest);
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_not_on_the_list_is_taken_out() {
        assert_eq!(
            clean(
                "<p onclick=\"x()\" style=\"color:red\">Hi <b>there</b></p><script>alert(1)</script>"
            ),
            "<p>Hi <b>there</b></p>"
        );
        assert_eq!(
            clean("<a href=\"javascript:alert(1)\">x</a>"),
            "<a rel=\"noopener noreferrer nofollow\">x</a>"
        );
        assert_eq!(
            clean("<a href=\"https://example.org\" target=\"_blank\">x</a>"),
            "<a href=\"https://example.org\" rel=\"noopener noreferrer nofollow\">x</a>"
        );
        assert_eq!(clean("<div><img src=x onerror=y>text</div>"), "text");
        assert_eq!(clean("<h1>Big</h1><h2>Small</h2>"), "Big<h2>Small</h2>");
        assert_eq!(clean("a < b & c"), "a &lt; b &amp; c");
        assert!(is_clean("<ul><li>one</li><li>two</li></ul>"));
        assert!(!is_clean("<p style=\"x\">a</p>"));
    }

    #[test]
    fn the_plain_text_has_a_line_per_block_and_the_signs_back() {
        assert_eq!(
            plain(&clean(
                "<h2>Title</h2><p>a &lt; b &amp; c</p><ul><li>one</li><li>two</li></ul>"
            )),
            "Title\na < b & c\none\ntwo"
        );
        assert_eq!(plain("<p>x<br>y</p>"), "x\ny");
        assert_eq!(plain("<p></p><p><br></p>"), "");
        assert_eq!(plain("Tom &amp; Jerry"), "Tom & Jerry");
    }
}

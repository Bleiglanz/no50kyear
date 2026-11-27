// SPDX-License-Identifier: MIT OR Apache-2.0

//! The icons an icon field can hold (plan 5.1): a fixed set, drawn here as
//! the path of a 24 × 24 line drawing (stroked with the colour of the text,
//! round ends). A value is the name of one of them; the names never change
//! their meaning, new ones may be added. Drawn for this project, so there
//! is no third-party file and no licence to carry.

use crate::i18n::{self, Locale};

/// (name, path) in the order the picker shows them.
pub const ICONS: &[(&str, &str)] = &[
    (
        "star",
        "M12 3l2.8 5.7 6.2.9-4.5 4.4 1.1 6.2L12 17.3 6.4 20.2l1.1-6.2L3 9.6l6.2-.9z",
    ),
    (
        "heart",
        "M12 20s-7-4.4-9-8.5C1.6 8.4 3.5 5 7 5c2 0 3.3 1.1 5 3 1.7-1.9 3-3 5-3 3.5 0 5.4 3.4 4 6.5-2 4.1-9 8.5-9 8.5z",
    ),
    ("flag", "M5 21V4M5 4h11l-2 4 2 4H5"),
    ("check", "M4 12l5 5L20 6"),
    ("cross", "M6 6l12 12M18 6L6 18"),
    ("plus", "M12 5v14M5 12h14"),
    ("minus", "M5 12h14"),
    ("warning", "M12 3L2 20h20L12 3zM12 10v4M12 17v.01"),
    (
        "info",
        "M12 3a9 9 0 1 0 0 18a9 9 0 1 0 0-18zM12 11v6M12 7.5v.01",
    ),
    (
        "question",
        "M12 3a9 9 0 1 0 0 18a9 9 0 1 0 0-18zM9.5 9.5a2.5 2.5 0 1 1 3.5 2.3c-.7.3-1 .9-1 1.7M12 17v.01",
    ),
    ("clock", "M12 3a9 9 0 1 0 0 18a9 9 0 1 0 0-18zM12 7v5l3 2"),
    ("calendar", "M4 6h16v14H4zM4 10h16M8 3v5M16 3v5"),
    (
        "person",
        "M12 4a4 4 0 1 0 0 8a4 4 0 1 0 0-8zM4 21c0-4 3.6-7 8-7s8 3 8 7",
    ),
    (
        "people",
        "M9 5a3.5 3.5 0 1 0 0 7a3.5 3.5 0 1 0 0-7zM2 20c0-3.5 3-6 7-6s7 2.5 7 6M16 5.5a3 3 0 0 1 0 6M18 14c2.4.6 4 2.8 4 6",
    ),
    ("home", "M3 11l9-7 9 7M5 10v10h14V10M10 20v-6h4v6"),
    (
        "phone",
        "M5 4h4l2 5-2.5 1.5a11 11 0 0 0 5 5L15 13l5 2v4a1 1 0 0 1-1 1A16 16 0 0 1 4 5a1 1 0 0 1 1-1z",
    ),
    ("mail", "M3 6h18v12H3zM3 6l9 7 9-7"),
    ("box", "M3 7l9-4 9 4v10l-9 4-9-4zM3 7l9 4 9-4M12 11v10"),
    (
        "truck",
        "M2 6h12v10H2zM14 10h4l3 3v3h-7M6 19a2 2 0 1 0 0-4a2 2 0 1 0 0 4zM17 19a2 2 0 1 0 0-4a2 2 0 1 0 0 4z",
    ),
    ("tag", "M3 3h8l10 10-8 8L3 11zM7.5 7.5v.01"),
    ("cart", "M3 4h2l2.5 11h11L21 7H6.5M9 20v.01M18 20v.01"),
    (
        "wrench",
        "M14.7 6.3a4 4 0 0 0-5.4 5.4L3 18l3 3 6.3-6.3a4 4 0 0 0 5.4-5.4l-2.5 2.5-2.5-.5-.5-2.5z",
    ),
    ("bolt", "M13 2L4 14h7l-1 8 9-12h-7z"),
    ("lock", "M5 11h14v10H5zM8 11V7a4 4 0 0 1 8 0v4"),
    (
        "bell",
        "M6 16v-5a6 6 0 0 1 12 0v5l2 2H4zM10 20a2 2 0 0 0 4 0",
    ),
    (
        "pin",
        "M12 21s-7-6.5-7-12a7 7 0 0 1 14 0c0 5.5-7 12-7 12zM12 6.5a2.5 2.5 0 1 0 0 5a2.5 2.5 0 1 0 0-5z",
    ),
    ("document", "M6 3h8l4 4v14H6zM14 3v4h4M9 12h6M9 16h6"),
    ("folder", "M3 6h6l2 2h10v11H3z"),
    ("euro", "M17 6a7 7 0 1 0 0 12M4 10h9M4 14h9"),
    ("chart", "M4 20V4M4 20h16M8 16v-4M12 16V8M16 16v-6"),
    (
        "gear",
        "M12 9a3 3 0 1 0 0 6a3 3 0 1 0 0-6zM12 2v3M12 19v3M2 12h3M19 12h3M4.9 4.9L7 7M17 17l2.1 2.1M4.9 19.1L7 17M17 7l2.1-2.1",
    ),
    (
        "sun",
        "M12 8a4 4 0 1 0 0 8a4 4 0 1 0 0-8zM12 2v2M12 20v2M2 12h2M20 12h2M5 5l1.5 1.5M17.5 17.5L19 19M5 19l1.5-1.5M17.5 6.5L19 5",
    ),
    ("moon", "M20 14.5A8 8 0 1 1 9.5 4a6.5 6.5 0 0 0 10.5 10.5z"),
    (
        "bulb",
        "M9 18h6M10 21h4M12 3a6 6 0 0 0-4 10.5c.8.8 1 1.5 1 2.5h6c0-1 .2-1.7 1-2.5A6 6 0 0 0 12 3z",
    ),
    (
        "trophy",
        "M8 4h8v5a4 4 0 0 1-8 0zM8 6H5a3 3 0 0 0 3 4M16 6h3a3 3 0 0 1-3 4M12 13v4M8 21h8M9 17h6v4",
    ),
    ("circle", "M12 3a9 9 0 1 0 0 18a9 9 0 1 0 0-18z"),
    ("square", "M5 5h14v14H5z"),
];

/// The drawing of an icon, if there is one of that name.
pub fn path(name: &str) -> Option<&'static str> {
    ICONS.iter().find(|(n, _)| *n == name).map(|(_, p)| *p)
}

/// What an icon is called in a language, for the picker and the text of
/// a cell.
pub fn label(locale: Locale, name: &str) -> String {
    match name {
        "star" => i18n::t(locale, "icon.star"),
        "heart" => i18n::t(locale, "icon.heart"),
        "flag" => i18n::t(locale, "icon.flag"),
        "check" => i18n::t(locale, "icon.check"),
        "cross" => i18n::t(locale, "icon.cross"),
        "plus" => i18n::t(locale, "icon.plus"),
        "minus" => i18n::t(locale, "icon.minus"),
        "warning" => i18n::t(locale, "icon.warning"),
        "info" => i18n::t(locale, "icon.info"),
        "question" => i18n::t(locale, "icon.question"),
        "clock" => i18n::t(locale, "icon.clock"),
        "calendar" => i18n::t(locale, "icon.calendar"),
        "person" => i18n::t(locale, "icon.person"),
        "people" => i18n::t(locale, "icon.people"),
        "home" => i18n::t(locale, "icon.home"),
        "phone" => i18n::t(locale, "icon.phone"),
        "mail" => i18n::t(locale, "icon.mail"),
        "box" => i18n::t(locale, "icon.box"),
        "truck" => i18n::t(locale, "icon.truck"),
        "tag" => i18n::t(locale, "icon.tag"),
        "cart" => i18n::t(locale, "icon.cart"),
        "wrench" => i18n::t(locale, "icon.wrench"),
        "bolt" => i18n::t(locale, "icon.bolt"),
        "lock" => i18n::t(locale, "icon.lock"),
        "bell" => i18n::t(locale, "icon.bell"),
        "pin" => i18n::t(locale, "icon.pin"),
        "document" => i18n::t(locale, "icon.document"),
        "folder" => i18n::t(locale, "icon.folder"),
        "euro" => i18n::t(locale, "icon.euro"),
        "chart" => i18n::t(locale, "icon.chart"),
        "gear" => i18n::t(locale, "icon.gear"),
        "sun" => i18n::t(locale, "icon.sun"),
        "moon" => i18n::t(locale, "icon.moon"),
        "bulb" => i18n::t(locale, "icon.bulb"),
        "trophy" => i18n::t(locale, "icon.trophy"),
        "circle" => i18n::t(locale, "icon.circle"),
        "square" => i18n::t(locale, "icon.square"),
        other => other.to_string(),
    }
}

/// The icon a person means: its name, or what it is called in either
/// language, in any case.
pub fn by_text(text: &str) -> Option<&'static str> {
    let folded = text.trim().to_lowercase();
    ICONS.iter().map(|(n, _)| *n).find(|name| {
        *name == folded
            || [Locale::De, Locale::En]
                .iter()
                .any(|l| label(*l, name).to_lowercase() == folded)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_has_a_name_in_both_languages_and_is_found_by_it() {
        for (name, path) in ICONS {
            assert!(path.starts_with('M'), "{name}");
            for locale in [Locale::De, Locale::En] {
                let label = label(locale, name);
                assert_ne!(label, *name, "{name} has no label in {locale:?}");
                assert_eq!(by_text(&label), Some(*name));
            }
            assert_eq!(by_text(&name.to_uppercase()), Some(*name));
        }
        assert_eq!(by_text("unicorn"), None);
        let mut names: Vec<_> = ICONS.iter().map(|(n, _)| *n).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), ICONS.len());
    }
}

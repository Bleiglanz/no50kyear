// SPDX-License-Identifier: MIT OR Apache-2.0

//! Pages of an app (plan 5.4): a 12-column grid of components, some of
//! which hold others (a container, the tabs of a tab set, the sections of
//! an accordion). A page is a row of `meta.page`, a component a row of
//! `meta.component` (migration 19) whose settings are [`ComponentDef`].
//!
//! Settings name tables, views, fields, scripts and page parameters by
//! internal name, never by number, so that a backup restores as it is. A
//! component whose table or view is gone, or which the visitor may not
//! read, shows that it has nothing to show; it never fails the page.
//!
//! A page parameter is a value in the address of the page (`?name=…`).
//! An input component sets one; a view or metric component that has a
//! [`ParamFilter`] for it shows only the records whose field passes the
//! test with that value. A parameter that is empty filters nothing.

use crate::catalog::Measure;
use crate::document::Document;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The columns of the grid of a page and of every container.
pub const COLUMNS: i32 = 12;
/// Most components a page can have, all levels together.
pub const COMPONENTS_MAX: i64 = 200;
/// Most pages an app can have.
pub const PAGES_MAX: i64 = 100;
/// How deep components can be held in one another.
pub const DEPTH_MAX: usize = 4;
/// Longest text of a text component, in characters.
pub const TEXT_MAX: usize = 4000;
/// Longest title, label or name of a tab, in characters.
pub const LABEL_MAX: usize = 200;
/// Most tabs or sections.
pub const SECTIONS_MAX: usize = 12;
/// Most parameter filters of one component.
pub const FILTERS_MAX: usize = 6;
/// Rows a view component shows when its settings say nothing, and at most.
pub const ROWS_DEFAULT: u32 = 10;
pub const ROWS_MAX: u32 = 200;

/// What a component is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// A heading, a paragraph or a note.
    Text,
    /// Runs a button script of the app.
    Button,
    /// A saved view, as its kind shows it: rows, a board, a calendar, a
    /// gallery, a chart or a pivot table.
    View,
    /// One number: how many records, or an aggregate of a field.
    Metric,
    /// Sets a page parameter.
    Input,
    /// Holds components on a grid of its own.
    Container,
    /// Holds components on tabs, one grid per tab.
    Tabs,
    /// Holds components in sections that open and close.
    Accordion,
    /// A custom component of the app (plan 7.3).
    Custom,
}

impl Kind {
    /// In the order of the palette.
    pub const ALL: [Kind; 9] = [
        Kind::Text,
        Kind::View,
        Kind::Metric,
        Kind::Button,
        Kind::Custom,
        Kind::Input,
        Kind::Container,
        Kind::Tabs,
        Kind::Accordion,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Text => "text",
            Kind::Button => "button",
            Kind::View => "view",
            Kind::Metric => "metric",
            Kind::Input => "input",
            Kind::Container => "container",
            Kind::Tabs => "tabs",
            Kind::Accordion => "accordion",
            Kind::Custom => "custom",
        }
    }

    pub fn parse(text: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.as_str() == text)
    }

    /// Whether components can be put into it.
    pub fn holds(self) -> bool {
        matches!(self, Kind::Container | Kind::Tabs | Kind::Accordion)
    }

    /// Whether it reads records, and so is fetched as a fragment of its own
    /// and follows the changes of its table.
    pub fn reads(self) -> bool {
        matches!(self, Kind::View | Kind::Metric)
    }

    /// What a new one starts with.
    pub fn starting(self) -> ComponentDef {
        let mut def = ComponentDef::default();
        match self {
            Kind::Tabs | Kind::Accordion => def.sections = vec![String::new()],
            Kind::View => def.rows = Some(ROWS_DEFAULT),
            _ => {}
        }
        def
    }

    /// How many slots a component of this kind has for others.
    pub fn slots(self, def: &ComponentDef) -> usize {
        match self {
            Kind::Container => 1,
            Kind::Tabs | Kind::Accordion => def.sections.len().max(1),
            _ => 0,
        }
    }
}

/// How a text component looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextStyle {
    #[default]
    Text,
    Heading,
    Note,
}

impl TextStyle {
    pub const ALL: [TextStyle; 3] = [TextStyle::Text, TextStyle::Heading, TextStyle::Note];

    pub fn as_str(self) -> &'static str {
        match self {
            TextStyle::Text => "text",
            TextStyle::Heading => "heading",
            TextStyle::Note => "note",
        }
    }

    pub fn parse(text: &str) -> Option<TextStyle> {
        TextStyle::ALL.into_iter().find(|s| s.as_str() == text)
    }
}

/// A filter of a view or metric component by a page parameter: the records
/// whose `field` passes `test` (a test of the filter forms: `eq`,
/// `contains`, `ge` …) with the value of `param`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParamFilter {
    pub field: String,
    #[serde(default = "eq")]
    pub test: String,
    pub param: String,
}

fn eq() -> String {
    "eq".into()
}

/// The settings of a component. One document for every kind: each kind
/// reads the keys it has and the others stay empty.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComponentDef {
    /// Shown above the component; for a container its heading.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// A text component: what it says, lines kept.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(default, skip_serializing_if = "is_default")]
    pub style: TextStyle,
    /// A button or an input: what it is labelled.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    /// A button: the internal name of a button script of the app; a custom
    /// component: the internal name of the component.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub script: String,
    /// A view, a metric or an input with choices: a table of the app.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub table: String,
    /// A view: the saved view shown; a metric: the view whose filter
    /// applies (empty: every record of the table).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub view: String,
    /// A view shown as rows: how many.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rows: Option<u32>,
    /// A view or a metric: what the page parameters filter.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub filters: Vec<ParamFilter>,
    /// A metric: an aggregate of a field; none, the number of records.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measure: Option<Measure>,
    /// An input: the internal name of the parameter it sets.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub param: String,
    /// An input: a field of `table` whose values it offers (its options,
    /// or the records it links to); empty: typed.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub field: String,
    /// Tabs and accordion: the names of the tabs or sections, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sections: Vec<String>,
    /// A custom component: the values of the props it declares, as text.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub props: BTreeMap<String, String>,
}

fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

impl Document for ComponentDef {
    const KIND: &'static str = "page component";
    const VERSION: u32 = 1;
    const KEYS: &'static [&'static str] = &[
        "title", "text", "style", "label", "script", "table", "view", "rows", "filters", "measure",
        "param", "field", "sections", "props",
    ];
}

/// Whether a text is short enough and has no control characters but line
/// breaks where `lines` allows them.
pub fn text_ok(text: &str, most: usize, lines: bool) -> bool {
    text.chars().count() <= most
        && !text
            .chars()
            .any(|c| c.is_control() && !(lines && (c == '\n' || c == '\r')))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{decode, encode, validate_for_write};

    #[test]
    fn a_component_definition_goes_through_its_stored_form() {
        let def = ComponentDef {
            title: "Low stock".into(),
            table: "items".into(),
            view: "all".into(),
            rows: Some(5),
            filters: vec![ParamFilter {
                field: "category".into(),
                test: "eq".into(),
                param: "category".into(),
            }],
            ..ComponentDef::default()
        };
        let stored = encode(&def);
        assert_eq!(stored["v"], 1);
        assert!(stored.get("text").is_none(), "{stored}");
        assert_eq!(decode::<ComponentDef>(&stored).unwrap(), def);
        assert!(validate_for_write::<ComponentDef>(&stored).is_ok());
        let unknown = serde_json::json!({ "v": 1, "colour": "red" });
        assert!(validate_for_write::<ComponentDef>(&unknown).is_err());
        let short = serde_json::json!({ "v": 1, "filters": [{ "field": "a", "param": "b" }] });
        assert_eq!(
            decode::<ComponentDef>(&short).unwrap().filters[0].test,
            "eq"
        );
    }

    #[test]
    fn holders_have_slots() {
        assert!(Kind::Tabs.holds() && !Kind::View.holds());
        let tabs = Kind::Tabs.starting();
        assert_eq!(Kind::Tabs.slots(&tabs), 1);
        assert_eq!(Kind::Text.slots(&ComponentDef::default()), 0);
        assert_eq!(Kind::parse("metric"), Some(Kind::Metric));
        assert!(text_ok("a\nb", 10, true) && !text_ok("a\nb", 10, false));
    }
}

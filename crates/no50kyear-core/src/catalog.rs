// SPDX-License-Identifier: MIT OR Apache-2.0

//! The structure of one workspace as the rest of the code sees it: the typed
//! form of the `meta` catalog v1 (ADR 6).
//!
//! A [`WorkspaceCatalog`] is built from rows by [`WorkspaceCatalog::build`],
//! which checks every reference and every name that will end up in SQL. After
//! that it is immutable and shared.

use crate::document::{self, Document, DocumentError, Opaque};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::fmt;

// ---------------------------------------------------------------- names

/// `^[a-z][a-z0-9_]{0,62}$` — the catalog's `internal_name` domain.
pub fn is_internal_name(s: &str) -> bool {
    let mut chars = s.chars();
    s.len() <= 63
        && chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

fn numbered(s: &str, prefix: &str) -> bool {
    s.strip_prefix(prefix)
        .is_some_and(|n| !n.is_empty() && n.len() <= 18 && n.bytes().all(|b| b.is_ascii_digit()))
}

/// `t_<n>`, or `_trash_t_<n>` for a trashed table.
pub fn is_physical_table(s: &str) -> bool {
    numbered(s.strip_prefix("_trash_").unwrap_or(s), "t_")
}

/// `f_<n>`, or `_trash_f_<n>` for a trashed column.
pub fn is_physical_column(s: &str) -> bool {
    numbered(s.strip_prefix("_trash_").unwrap_or(s), "f_")
}

/// `ws_<n>`.
pub fn is_schema_name(s: &str) -> bool {
    numbered(s, "ws_")
}

/// An internal name made from a label: lower case, `ä` as `ae`, everything
/// else that is not a letter or digit as `_`. `fallback` (itself an internal
/// name) is used when nothing of the label is left.
pub fn internal_name_from(label: &str, fallback: &str) -> String {
    let mut out = String::new();
    for c in label.trim().chars().flat_map(char::to_lowercase) {
        match c {
            'a'..='z' | '0'..='9' => out.push(c),
            'ä' => out.push_str("ae"),
            'ö' => out.push_str("oe"),
            'ü' => out.push_str("ue"),
            'ß' => out.push_str("ss"),
            _ if !out.is_empty() && !out.ends_with('_') => out.push('_'),
            _ => {}
        }
    }
    if out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert_str(0, "n_");
    }
    out.truncate(63);
    let out = out.trim_end_matches('_');
    if out.is_empty() {
        fallback.to_string()
    } else {
        out.to_string()
    }
}

/// The colours an app or a workspace can have. The style sheet gives each a
/// value for the light and for the dark theme.
pub const COLORS: [&str; 9] = [
    "gray", "red", "orange", "yellow", "green", "teal", "blue", "purple", "pink",
];

/// An icon is a short piece of text, usually one emoji.
pub fn is_icon(s: &str) -> bool {
    !s.is_empty() && s.len() <= 32 && s.chars().count() <= 8 && !s.chars().any(char::is_control)
}

/// `admin`, `editor`, `viewer` or `r<id>`.
pub fn is_role_token(s: &str) -> bool {
    matches!(s, "admin" | "editor" | "viewer") || numbered(s, "r")
}

// ---------------------------------------------------------------- enums

macro_rules! text_enum {
    ($(#[$meta:meta])* $name:ident { $($variant:ident => $text:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name { $($variant),+ }

        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$variant),+];

            pub fn as_str(self) -> &'static str {
                match self { $($name::$variant => $text),+ }
            }

            pub fn parse(s: &str) -> Option<$name> {
                match s { $($text => Some($name::$variant),)+ _ => None }
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }
    };
}

text_enum!(
    /// `field.type` of the catalog.
    FieldType {
        Text => "text", Multiline => "multiline", Number => "number", Bool => "bool", Date => "date",
        Time => "time", Datetime => "datetime", Choice => "choice", MultiChoice => "multi_choice",
        Email => "email", Phone => "phone", Url => "url", User => "user", LinkOne => "link_one",
        LinkMany => "link_many", File => "file", Files => "files", RichText => "rich_text", Location => "location",
        Duration => "duration", Color => "color", Icon => "icon", Appointment => "appointment",
        Signature => "signature", DynamicChoice => "dynamic_choice", DynamicMultiChoice => "dynamic_multi_choice",
    }
);
text_enum!(WorkspaceState { Active => "active", Restoring => "restoring", Archived => "archived" });
text_enum!(TableState { Active => "active", Trash => "trash" });
text_enum!(
    /// `Pending` is the new column of a running type change: not shown, not addressable.
    FieldState { Active => "active", Pending => "pending", Trash => "trash" }
);
text_enum!(RelationKind { One => "one", ManyToMany => "many_to_many" });
text_enum!(OnDelete { Restrict => "restrict", SetNull => "set_null", Cascade => "cascade" });
text_enum!(RelationSide { A => "a", B => "b" });
text_enum!(Action { Read => "read", Create => "create", Edit => "edit", Delete => "delete" });
text_enum!(ViewKind {
    Table => "table", Kanban => "kanban", Calendar => "calendar", Gallery => "gallery", Chart => "chart",
    Pivot => "pivot", Gantt => "gantt", Map => "map",
});
text_enum!(Locale { De => "de", En => "en" });
text_enum!(
    /// What a member of a workspace may do before any rule of a table says
    /// more (Q24). Admin: everything, including structure, settings and
    /// members. Editor: read and change records. Viewer: read records.
    /// A membership with `none` is no membership.
    BaseRole { Admin => "admin", Editor => "editor", Viewer => "viewer" }
);

impl BaseRole {
    /// The base role among the role tokens of a session (`meta.ctx_roles`).
    pub fn among(tokens: &[String]) -> Option<BaseRole> {
        tokens.iter().find_map(|t| BaseRole::parse(t))
    }

    pub fn can_change_structure(self) -> bool {
        self == BaseRole::Admin
    }

    pub fn can_change_records(self) -> bool {
        matches!(self, BaseRole::Admin | BaseRole::Editor)
    }
}

impl From<crate::i18n::Locale> for Locale {
    fn from(locale: crate::i18n::Locale) -> Locale {
        match locale {
            crate::i18n::Locale::De => Locale::De,
            crate::i18n::Locale::En => Locale::En,
        }
    }
}
text_enum!(
    /// What a translation row belongs to.
    Labelled {
        App => "app", Table => "tbl", Field => "field", ChoiceOption => "choice_option", View => "view",
        FormLayout => "form_layout",
    }
);

impl FieldType {
    pub fn is_link(self) -> bool {
        matches!(self, FieldType::LinkOne | FieldType::LinkMany)
    }

    /// Text of any kind: one line, long, or with a form (e-mail, phone, URL).
    pub fn is_text(self) -> bool {
        matches!(
            self,
            FieldType::Text
                | FieldType::Multiline
                | FieldType::Email
                | FieldType::Phone
                | FieldType::Url
        )
    }

    /// A choice of records from a table (plan 5.1).
    pub fn is_dynamic_choice(self) -> bool {
        matches!(
            self,
            FieldType::DynamicChoice | FieldType::DynamicMultiChoice
        )
    }

    /// The value is the id of one document (`meta.document`): a file, or a
    /// signature, which is a picture drawn in the form (plan 5.1).
    pub fn holds_document(self) -> bool {
        matches!(self, FieldType::File | FieldType::Signature)
    }

    /// The value is one document or several.
    pub fn holds_documents(self) -> bool {
        matches!(
            self,
            FieldType::File | FieldType::Files | FieldType::Signature
        )
    }

    /// The value is one or several of the field's own options.
    pub fn has_options(self) -> bool {
        matches!(self, FieldType::Choice | FieldType::MultiChoice)
    }
}

// ---------------------------------------------------------------- documents

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceSettings {
    /// Language the objects' own names are written in (ADR 8 §4).
    #[serde(default = "default_locale")]
    pub main_locale: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// One of [`COLORS`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// The name mails of the workspace are sent under, beside the
    /// instance's address (plan 6.5a, step6-goal.md Q10).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mail_sender_name: Option<String>,
    /// Where answers to its mails go.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mail_reply_to: Option<String>,
    /// The AI module in this workspace (plan 5.9); off unless an
    /// administrator switches it on.
    #[serde(default, skip_serializing_if = "AiSettings::is_off")]
    pub ai: AiSettings,
}

/// What a workspace says about the AI module (PROGRESS Q164).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiSettings {
    /// Whether its people may ask the language model of the instance.
    #[serde(default)]
    pub on: bool,
    /// Requests in an hour, fewer than the instance allows; None: as many.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub per_hour: Option<u32>,
    /// Whether a structure proposal is applied without being reviewed.
    #[serde(default)]
    pub auto_apply: bool,
}

impl AiSettings {
    fn is_off(&self) -> bool {
        *self == AiSettings::default()
    }
}

fn default_locale() -> String {
    "en".into()
}

impl Default for WorkspaceSettings {
    fn default() -> Self {
        WorkspaceSettings {
            main_locale: default_locale(),
            icon: None,
            color: None,
            mail_sender_name: None,
            mail_reply_to: None,
            ai: AiSettings::default(),
        }
    }
}

impl Document for WorkspaceSettings {
    const KIND: &'static str = "workspace settings";
    const VERSION: u32 = 1;
    const KEYS: &'static [&'static str] = &[
        "main_locale",
        "icon",
        "color",
        "mail_sender_name",
        "mail_reply_to",
        "ai",
    ];
}

/// What a table says beyond its name; the packages that add table options
/// add keys.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableSettings {
    /// Where the table stands in the data-model graph of its app (plan
    /// 7.6); None: placed by the graph itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagram: Option<Spot>,
    /// Not listed among the tables of its app for members who do not build
    /// (release 1.2); still reachable by its address, as its rules allow.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub nav_hidden: bool,
    /// No history of changes is kept for its records: the history trigger
    /// writes nothing for it (migration 46), and nothing can be restored.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_history: bool,
    /// The table has no file fields (file, several files): the engine
    /// refuses to add one, and to switch this on while it has one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_files: bool,
}

/// A point of the data-model graph, in its own units.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Spot {
    pub x: i32,
    pub y: i32,
}

impl Document for TableSettings {
    const KIND: &'static str = "table settings";
    const VERSION: u32 = 1;
    const KEYS: &'static [&'static str] = &["diagram", "nav_hidden", "no_history", "no_files"];
}

/// What a field of some types says beyond its type (plan 5.1).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldSettings {
    /// An appointment: no two records' appointments overlap.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_overlap: Option<NoOverlap>,
    /// A choice from a table: where its records come from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<ChoiceSource>,
    /// A calculated field (plan 5.3): the expression (AST, formula nodes)
    /// its generated column is made of, from the record's own fields.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub formula: Option<Value>,
    /// A rollup (plan 5.3): its value is worked out from the records of a
    /// list of links of its table, as the reader sees them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rollup: Option<Rollup>,
}

text_enum!(
    /// What a rollup makes of the linked records.
    RollupAggregate {
        Count => "count", Sum => "sum", Avg => "avg", Min => "min", Max => "max", First => "first",
        Concat => "concat",
    }
);

impl Serialize for RollupAggregate {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for RollupAggregate {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<RollupAggregate, D::Error> {
        let text = String::deserialize(d)?;
        RollupAggregate::parse(&text).ok_or_else(|| serde::de::Error::custom("no such rollup"))
    }
}

impl RollupAggregate {
    /// The type of the result for a field of type `of` (none for a count),
    /// or None where the aggregate does not fit.
    pub fn result(self, of: Option<FieldType>) -> Option<FieldType> {
        match (self, of) {
            (RollupAggregate::Count, _) => Some(FieldType::Number),
            (RollupAggregate::Sum | RollupAggregate::Avg, Some(FieldType::Number)) => {
                Some(FieldType::Number)
            }
            (
                RollupAggregate::Min | RollupAggregate::Max | RollupAggregate::First,
                Some(
                    ty @ (FieldType::Number
                    | FieldType::Date
                    | FieldType::Datetime
                    | FieldType::Text),
                ),
            ) => Some(ty),
            (RollupAggregate::Concat, Some(FieldType::Text)) => Some(FieldType::Text),
            _ => None,
        }
    }
}

/// The settings of a rollup, by internal names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rollup {
    /// A list of links of the field's table.
    pub via: String,
    /// The field of the linked records it is made of; none for a count.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    pub aggregate: RollupAggregate,
}

/// A rollup with the physical names a statement needs: from the catalog,
/// never from a request.
#[derive(Debug, Clone, PartialEq)]
pub struct RollupPlan {
    /// The table of the linked records.
    pub table: String,
    /// How a linked record is found from the record (`id`).
    pub link: RollupLink,
    /// The column it is made of; none for a count.
    pub column: Option<String>,
    pub aggregate: RollupAggregate,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RollupLink {
    /// The linked records hold the record's id in this column.
    Column(String),
    /// A junction: (its table, the column with the record's id, the column with theirs).
    Junction(String, &'static str, &'static str),
}

/// The records a choice from a table offers (plan 5.1): those of a table,
/// as one of its views filters them, and of those the ones that match the
/// record the choice is made for. Everything by internal name; a name that
/// no longer leads anywhere offers nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChoiceSource {
    /// Internal name of the table.
    pub table: String,
    /// Internal name of a view of it, whose filter the records meet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view: Option<String>,
    /// Only the records whose field `there` equals this record's field `here`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matching: Option<Matching>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Matching {
    /// Internal name of a field of the source table.
    pub there: String,
    /// Internal name of a field of this table.
    pub here: String,
}

/// "No two appointments overlap", held by an exclusion constraint.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoOverlap {
    /// Only among records with the same value of this field (its internal
    /// name): the same room, the same person. Records without a value of
    /// it are not held to anything. None: among all records.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub within: Option<String>,
}

impl Document for FieldSettings {
    const KIND: &'static str = "field settings";
    const VERSION: u32 = 1;
    const KEYS: &'static [&'static str] = &["no_overlap", "source", "formula", "rollup"];
}

/// A stored condition, `{"v": 1, "expr": …}`. The expression stays JSON until
/// the AST types arrive with package 2.4.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredExpr {
    pub expr: Value,
}

impl Document for StoredExpr {
    const KIND: &'static str = "condition";
    const VERSION: u32 = 1;
    const KEYS: &'static [&'static str] = &["expr"];
}

// ---------------------------------------------------------------- objects

#[derive(Debug, Clone, PartialEq)]
pub struct Workspace {
    pub id: i64,
    pub organization_id: i64,
    pub name: String,
    pub internal_name: String,
    pub schema_name: String,
    pub state: WorkspaceState,
    pub structure_rev: i64,
    pub settings: WorkspaceSettings,
}

#[derive(Debug, Clone, PartialEq)]
pub struct App {
    pub id: i64,
    pub name: String,
    pub internal_name: String,
    pub icon: Option<String>,
    pub color: Option<String>,
    pub position: i32,
    pub hidden: bool,
    /// None: every member sees the app.
    pub access_roles: Option<Vec<String>>,
    /// Members who do not build see the app's pages only: no list of its
    /// tables, no app navigation of the workspace (release 1.2).
    pub nav_hidden: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Table {
    pub id: i64,
    pub app_id: i64,
    pub name: String,
    pub internal_name: String,
    pub physical_name: String,
    pub icon: Option<String>,
    pub position: i32,
    pub state: TableState,
    pub display_field_id: Option<i64>,
    pub settings: TableSettings,
    /// All fields of the table, by position; includes pending and trashed ones.
    pub fields: Vec<Field>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Link {
    pub relation_id: i64,
    pub side: RelationSide,
    pub target_tbl_id: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    pub id: i64,
    pub tbl_id: i64,
    pub name: String,
    pub internal_name: String,
    /// None for `link_many`, which has no column of its own.
    pub physical_column: Option<String>,
    pub ty: FieldType,
    pub position: i32,
    pub state: FieldState,
    pub required: bool,
    pub unique_values: bool,
    pub indexed: bool,
    pub searchable: bool,
    pub default_value: Option<Value>,
    pub settings: FieldSettings,
    /// None: as the table rule allows.
    pub readable_roles: Option<Vec<String>>,
    pub writable_roles: Option<Vec<String>>,
    pub link: Option<Link>,
    /// Set while `state` is pending: the field this column will replace.
    pub replaces_field_id: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Relation {
    pub id: i64,
    pub kind: RelationKind,
    pub on_delete: OnDelete,
    /// `many_to_many` only: physical name of the junction table.
    pub junction_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChoiceOption {
    pub id: i32,
    pub field_id: i64,
    pub label: String,
    pub color: Option<String>,
    /// Shown before the label; see [`is_icon`].
    pub icon: Option<String>,
    pub position: i32,
    pub archived: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PermissionRule {
    pub tbl_id: i64,
    pub action: Action,
    pub roles: Vec<String>,
    pub condition: Option<StoredExpr>,
    pub after_condition: Option<StoredExpr>,
}

/// One column of a table view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "ViewColumnForm", into = "ViewColumnForm")]
pub struct ViewColumn {
    /// Internal name of the field.
    pub field: String,
    /// Width in pixels; None: as wide as the content asks.
    pub width: Option<u32>,
}

/// A column as it is stored: only the name of the field (the form of the
/// first release), or with its width.
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum ViewColumnForm {
    Name(String),
    Full {
        field: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width: Option<u32>,
    },
}

impl From<ViewColumnForm> for ViewColumn {
    fn from(form: ViewColumnForm) -> ViewColumn {
        match form {
            ViewColumnForm::Name(field) => ViewColumn { field, width: None },
            ViewColumnForm::Full { field, width } => ViewColumn { field, width },
        }
    }
}

impl From<ViewColumn> for ViewColumnForm {
    fn from(column: ViewColumn) -> ViewColumnForm {
        match column.width {
            None => ViewColumnForm::Name(column.field),
            width => ViewColumnForm::Full {
                field: column.field,
                width,
            },
        }
    }
}

/// One key of the order of a view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewSort {
    /// Internal name of the field.
    pub field: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub desc: bool,
}

/// What the footer of a view says about a column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Aggregate {
    Count,
    Sum,
    Avg,
    Min,
    Max,
}

impl Aggregate {
    pub const ALL: [Aggregate; 5] = [
        Aggregate::Count,
        Aggregate::Sum,
        Aggregate::Avg,
        Aggregate::Min,
        Aggregate::Max,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Aggregate::Count => "count",
            Aggregate::Sum => "sum",
            Aggregate::Avg => "avg",
            Aggregate::Min => "min",
            Aggregate::Max => "max",
        }
    }

    pub fn parse(s: &str) -> Option<Aggregate> {
        Aggregate::ALL.into_iter().find(|a| a.as_str() == s)
    }
}

impl Aggregate {
    /// Whether the aggregate exists for fields of this type: every field
    /// can be counted, numbers summed and averaged, and what has an order
    /// has a smallest and a largest value.
    pub fn fits(self, ty: FieldType) -> bool {
        match self {
            Aggregate::Count => !ty.is_link() || ty == FieldType::LinkOne,
            Aggregate::Sum | Aggregate::Avg => ty == FieldType::Number,
            Aggregate::Min | Aggregate::Max => matches!(
                ty,
                FieldType::Number | FieldType::Date | FieldType::Time | FieldType::Datetime
            ),
        }
    }
}

/// Most keys an order can have, and most fields a view groups by.
pub const VIEW_SORT_MAX: usize = 3;
/// Most columns a grid keeps in place when it is scrolled sideways.
pub const VIEW_FREEZE_MAX: u32 = 3;
pub const VIEW_GROUP_MAX: usize = 2;

/// The definition of a table view (`meta.view.def`, package 2.4).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ViewDef {
    /// The columns in their order. None listed: every field of the table.
    #[serde(default)]
    pub columns: Vec<ViewColumn>,
    /// The condition a record has to meet: an expression of the AST v1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<Value>,
    /// The order, first key first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sort: Vec<ViewSort>,
    /// Internal names of the fields the records are grouped by.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub group: Vec<String>,
    /// Field → what the footer says about it.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub aggregates: std::collections::BTreeMap<String, Aggregate>,
    /// Shown as a board (kanban, plan 3.2) instead of a grid: the view's
    /// kind follows from whether this is there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub board: Option<Board>,
    /// Shown as a calendar (plan 3.3) instead of a grid; not together with
    /// a board.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calendar: Option<Calendar>,
    /// How many columns, from the left, stay in place when the grid is
    /// scrolled sideways (plan 3.6). None: one, the first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub freeze: Option<u32>,
    /// Shown as cards with a picture (plan 5.2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gallery: Option<Gallery>,
    /// Shown as a chart of its records' groups (plan 5.2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chart: Option<Chart>,
    /// Shown as a pivot table (plan 5.2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pivot: Option<Pivot>,
    /// Shown as a Gantt chart (plan 7.1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gantt: Option<Gantt>,
    /// Shown as a map (plan 7.2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub map: Option<MapView>,
    /// Rows or cells coloured where a condition holds (plan 5.3), the
    /// first rule that holds first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub formats: Vec<Highlight>,
    /// Buttons on every row of the grid that run a button script of the
    /// app with that record (plan 5.5).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<RowAction>,
    /// Columns of this view only, worked out from each record's fields by a
    /// formula (release 1.3): shown after the fields, never stored, sorted
    /// or filtered by.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub computed: Vec<ComputedColumn>,
}

/// Most calculated columns a view has.
pub const COMPUTED_MAX: usize = 5;

/// A column of a view worked out by a formula (`ViewDef::computed`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComputedColumn {
    pub label: String,
    /// An expression of formula nodes (AST v1), as a calculated field has.
    pub formula: Value,
}

/// Most buttons a row of a view has.
pub const ROW_ACTIONS_MAX: usize = 3;

/// A button on the rows of a view (plan 5.5): its label and the internal
/// name of the button script it runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RowAction {
    pub label: String,
    pub script: String,
}

/// A view as a calendar: every record on the days from its start to its
/// end, in a month or a week.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Calendar {
    /// Internal name of the date or date-time field where a record begins.
    pub start: String,
    /// Internal name of a field of the same type where it ends; none: it
    /// lasts one day.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<String>,
    /// Internal name of a single-choice field whose options' colours the
    /// entries have.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

/// A view as a Gantt chart (plan 7.1): a bar for every record from its
/// start to its end on a time line, one row each, the arrows of its
/// dependencies between them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Gantt {
    /// Internal name of the date, date-time or appointment field where a
    /// record begins (an appointment is its end too).
    pub start: String,
    /// Internal name of a field of the start's type where it ends; none:
    /// it lasts one day, or as long as its appointment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<String>,
    /// Internal name of a number field, 0 to 100: how much of it is done.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<String>,
    /// Internal name of a link field of the table to itself: the records
    /// a record waits for (a link to one, or a list of many to many).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub depends: Option<String>,
    /// Internal name of a field whose values are groups of rows: a single
    /// choice, a user or a link to one record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// Internal name of a single-choice field whose options' colours the
    /// bars have.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Internal name of a yes / no field: a record with yes is a milestone,
    /// drawn as a diamond on its start (release 1.2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub milestone: Option<String>,
    /// Internal names of the fields of the start's type that hold the
    /// planned start and end, drawn as a thin bar under the bar (release
    /// 1.2). An end without a start is not drawn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline_start: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline_end: Option<String>,
    /// Marks the critical path: the records, linked by dependencies, that
    /// no day of slack separates from the last end (release 1.2).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub critical: bool,
}

/// A view as a map (plan 7.2): a point for every record that has one in
/// a location field, in groups where they lie close together; a point
/// shows the columns of the view, the first as its title.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MapView {
    /// Internal name of the location field.
    pub location: String,
    /// Internal name of a single-choice field whose options' colours the
    /// points have.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

/// Most highlight rules a view has.
pub const HIGHLIGHTS_MAX: usize = 5;

/// A rule of conditional formatting (plan 5.3): where `when` holds for a
/// record, its row — or only the cell of `field` — has the colour.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Highlight {
    /// A condition of the AST on the view's table.
    pub when: Value,
    /// One of `COLORS`.
    pub color: String,
    /// Internal name of the field whose cell is coloured; none: the row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
}

/// A view as cards in rows (plan 5.2): the columns of the view on each
/// card, the first as its title, and a picture on top.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Gallery {
    /// Internal name of a file, several-files or signature field whose
    /// first picture is the card's cover. None: no picture.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover: Option<String>,
}

/// What a chart or a pivot shows of each group: how many records it has,
/// or an aggregate of a field.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Measure {
    pub field: String,
    pub aggregate: Aggregate,
}

text_enum!(
    /// How a chart draws its groups.
    ChartKind {
        Bar => "bar", Line => "line", Pie => "pie",
        // Release 1.2.
        Area => "area", Stacked => "stacked", Scatter => "scatter", Gauge => "gauge",
        Funnel => "funnel", Heatmap => "heatmap",
    }
);

// `text_enum!` makes the enum: no `#[default]` can go on its variant.
#[allow(clippy::derivable_impls)]
impl Default for ChartKind {
    fn default() -> ChartKind {
        ChartKind::Bar
    }
}

impl Serialize for ChartKind {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for ChartKind {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<ChartKind, D::Error> {
        let text = String::deserialize(d)?;
        ChartKind::parse(&text).ok_or_else(|| serde::de::Error::custom("no such chart"))
    }
}

/// A view as a chart (plan 5.2): one bar, point or slice for each value of
/// a field, as big as its count or measure. Drawn on the server as SVG.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Chart {
    #[serde(default)]
    pub kind: ChartKind,
    /// Internal name of the field whose values are the groups.
    pub by: String,
    /// None: the number of records.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measure: Option<Measure>,
    /// Internal name of a second field whose values split each group: the
    /// parts of a stacked bar, the columns of a heat map (release 1.2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub across: Option<String>,
    /// What a point of a scatter chart stands at upwards; `measure` is
    /// across. None: the number of records (release 1.2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub second: Option<Measure>,
    /// The goal of a gauge, a decimal number: the total of the view is
    /// drawn against it (release 1.2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<String>,
}

/// A view as a pivot table (plan 5.2): the values of one field down, of
/// another across, and in each cell the count or measure of the records
/// that have both, with the totals of each row, column and of all.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Pivot {
    pub rows: String,
    pub columns: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measure: Option<Measure>,
}

/// A view as a board: a column of cards for every value of one field. The
/// cards show the columns of the view, the first as their title.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Board {
    /// Internal name of the field whose values are the columns: a single
    /// choice, a user or a link to one record.
    pub by: String,
    /// Internal name of a number field that is summed up per column.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sum: Option<String>,
}

impl ViewDef {
    /// How many columns stay in place when the grid is scrolled sideways.
    pub fn frozen(&self) -> u32 {
        self.freeze.unwrap_or(1)
    }

    /// The kind of a view with this definition.
    pub fn kind(&self) -> ViewKind {
        if self.board.is_some() {
            ViewKind::Kanban
        } else if self.calendar.is_some() {
            ViewKind::Calendar
        } else if self.gallery.is_some() {
            ViewKind::Gallery
        } else if self.chart.is_some() {
            ViewKind::Chart
        } else if self.pivot.is_some() {
            ViewKind::Pivot
        } else if self.gantt.is_some() {
            ViewKind::Gantt
        } else if self.map.is_some() {
            ViewKind::Map
        } else {
            ViewKind::Table
        }
    }
}

impl Document for ViewDef {
    const KIND: &'static str = "view definition";
    const VERSION: u32 = 1;
    const KEYS: &'static [&'static str] = &[
        "columns",
        "filter",
        "sort",
        "group",
        "aggregates",
        "board",
        "calendar",
        "freeze",
        "gallery",
        "chart",
        "pivot",
        "formats",
        "actions",
        "gantt",
        "map",
        "computed",
    ];
}

#[derive(Debug, Clone, PartialEq)]
pub struct View {
    pub id: i64,
    pub tbl_id: i64,
    pub name: String,
    pub internal_name: String,
    pub kind: ViewKind,
    pub position: i32,
    pub is_default: bool,
    pub def: Opaque,
    pub rev: i64,
}

impl View {
    /// The definition, read. One that this release cannot read (a newer
    /// version, a broken document) shows every field in the order of the table.
    pub fn definition(&self) -> ViewDef {
        let mut body = self.def.body.clone();
        body.insert("v".into(), Value::from(self.def.v));
        crate::document::decode(&Value::Object(body)).unwrap_or_default()
    }
}

/// Most tabs of a form, sections of a tab and things in a section.
pub const FORM_TABS_MAX: usize = 10;
pub const FORM_SECTIONS_MAX: usize = 20;
pub const FORM_ITEMS_MAX: usize = 100;
/// Most columns a section has.
pub const FORM_COLUMNS_MAX: u8 = 4;

fn one() -> u8 {
    1
}

/// One thing in a section of a form.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum FormItem {
    /// A field of the table with a column, by its internal name.
    Field {
        field: String,
        /// Shown instead of the name of the field.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        /// How many columns of the section it spans.
        #[serde(default = "one")]
        width: u8,
        /// Shown, not changed, in this form — whoever may write the field
        /// still may elsewhere: this is layout, not permission.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        read_only: bool,
        /// Shown only where this condition (AST) holds for the record as it
        /// is being edited (plan 5.3); a hidden field keeps its value.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        visible_if: Option<Value>,
        /// Changed only where this condition holds; the server checks it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        editable_if: Option<Value>,
    },
    /// A line of text over what follows.
    Heading { text: String },
    /// A line across the section.
    Separator,
    /// The records of a list of links (a `link_many` field), across the
    /// whole section.
    Links { field: String },
    /// The record a link to one record (a `link_one` field) leads to, its
    /// fields shown in the form as its reader sees them, with a way to
    /// open it (release 1.2); across the whole section.
    Embedded { field: String },
    /// A button that runs a button script of the app, by its internal name
    /// (plan 5.5), with the record of the form.
    Button { label: String, script: String },
    /// A custom component of the app (plan 7.3), by its internal name, with
    /// the record of the form and the values of its props; across the
    /// whole section.
    Component {
        script: String,
        #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
        props: std::collections::BTreeMap<String, String>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FormSection {
    /// Its heading; empty: none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    /// 1 to 4.
    #[serde(default = "one")]
    pub columns: u8,
    #[serde(default)]
    pub items: Vec<FormItem>,
    /// Shown only where this condition (AST) holds for the record as it is
    /// being edited (release 1.2); its fields are then as hidden ones.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible_if: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FormTab {
    /// What the tab is called. A form with one tab shows no tabs.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    #[serde(default)]
    pub sections: Vec<FormSection>,
}

/// The layout of the form of a record (`meta.form_layout.def`, package
/// 2.10): tabs, in them sections of one to four columns, in them fields,
/// headings, separators and lists of links.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FormDef {
    #[serde(default)]
    pub tabs: Vec<FormTab>,
    /// A layout other than the default one is for the members who hold one
    /// of these roles (release 1.2): the first such layout by name. Layout,
    /// not permission.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub roles: Vec<String>,
}

impl Document for FormDef {
    const KIND: &'static str = "form layout";
    const VERSION: u32 = 1;
    const KEYS: &'static [&'static str] = &["tabs", "roles"];
}

/// A saved layout of the form of a table.
#[derive(Debug, Clone, PartialEq)]
pub struct FormLayout {
    pub id: i64,
    pub tbl_id: i64,
    pub name: String,
    pub is_default: bool,
    pub def: Opaque,
    pub rev: i64,
}

impl FormLayout {
    /// The layout, read. None for one this release cannot read (a newer
    /// version, a broken document): the form is then the automatic one.
    pub fn definition(&self) -> Option<FormDef> {
        let mut body = self.def.body.clone();
        body.insert("v".into(), Value::from(self.def.v));
        crate::document::decode(&Value::Object(body)).ok()
    }
}

/// A browser script of an app (`meta.js_module`, plan 5.5), as pages need
/// to know it: what it is and which version of it runs. Its source is read
/// when the browser asks for it.
#[derive(Debug, Clone, PartialEq)]
pub struct Script {
    pub id: i64,
    pub app_id: i64,
    /// `globals`, `on_open`, `button`, `server` or `component`.
    pub kind: String,
    pub name: String,
    pub internal_name: String,
    /// The number of the version that runs; 0: none published.
    pub published: i32,
    /// A component: the props the version that runs declares.
    pub props: Vec<String>,
    /// A component: whether the version that runs is sandboxed.
    pub sandboxed: bool,
}

/// A page of an app (`meta.page`, plan 5.4), as the navigation and the
/// access check need it. Its components are read when it is shown.
#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    pub id: i64,
    pub app_id: i64,
    pub name: String,
    pub internal_name: String,
    pub position: i32,
    /// Not listed in the navigation; it opens by its address.
    pub hidden: bool,
    /// Who may open it: none, everyone of the app; empty, administrators.
    pub roles: Option<Vec<String>>,
    pub rev: i64,
}

impl Page {
    /// Whether a member with these role tokens may open the page.
    /// Administrators open every page.
    pub fn visible_to(&self, tokens: &[String]) -> bool {
        match &self.roles {
            None => true,
            Some(allowed) => tokens.iter().any(|t| t == "admin" || allowed.contains(t)),
        }
    }
}

/// As whom an automation acts (plan 6.1, PROGRESS amendment 7, Q5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunAs {
    /// As whoever made the write that triggered it, under their rules.
    Writer,
    /// As the automation principal of the workspace.
    Automation,
}

impl RunAs {
    pub fn as_str(self) -> &'static str {
        match self {
            RunAs::Writer => "writer",
            RunAs::Automation => "automation",
        }
    }

    pub fn parse(s: &str) -> Option<RunAs> {
        match s {
            "writer" => Some(RunAs::Writer),
            "automation" => Some(RunAs::Automation),
            _ => None,
        }
    }
}

/// An automation of a table (`meta.automation`, plan 6.1): what runs when
/// a record of it is made, changed or deleted.
#[derive(Debug, Clone, PartialEq)]
pub struct Automation {
    pub id: i64,
    pub tbl_id: i64,
    pub name: String,
    pub internal_name: String,
    pub position: i32,
    pub enabled: bool,
    pub run_as: RunAs,
    pub def: Opaque,
    /// The number of the saved version that runs.
    pub version: i32,
    pub rev: i64,
}

impl Automation {
    /// The definition, read. None for one this release cannot read.
    pub fn definition(&self) -> Option<crate::automation::AutomationDef> {
        let mut body = self.def.body.clone();
        body.insert("v".into(), Value::from(self.def.v));
        crate::document::decode(&Value::Object(body)).ok()
    }
}

/// A saved print layout of a table (`meta.print_layout`, plan 3.7).
#[derive(Debug, Clone, PartialEq)]
pub struct PrintLayout {
    pub id: i64,
    pub tbl_id: i64,
    pub name: String,
    pub internal_name: String,
    pub position: i32,
    /// Who may print with it: none, whoever reads the table; an empty
    /// list, administrators only.
    pub roles: Option<Vec<String>>,
    pub def: Opaque,
    pub rev: i64,
}

impl PrintLayout {
    /// The layout, read. None for one this release cannot read.
    pub fn definition(&self) -> Option<crate::print::PrintDef> {
        let mut body = self.def.body.clone();
        body.insert("v".into(), Value::from(self.def.v));
        crate::document::decode(&Value::Object(body)).ok()
    }

    /// Whether a member with these role tokens may print with it.
    /// Administrators may print with every layout.
    pub fn usable_by(&self, tokens: &[String]) -> bool {
        match &self.roles {
            None => true,
            Some(allowed) => tokens.iter().any(|t| t == "admin" || allowed.contains(t)),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Translation {
    pub object: Labelled,
    pub object_id: i64,
    pub locale: Locale,
    pub label: String,
}

/// Rows of one workspace as they come from the database, documents still JSON
/// where a row may fail on its own.
#[derive(Debug, Clone, Default)]
pub struct Parts {
    pub apps: Vec<App>,
    pub tables: Vec<Table>,
    pub fields: Vec<Field>,
    pub relations: Vec<Relation>,
    pub choice_options: Vec<ChoiceOption>,
    pub rules: Vec<PermissionRule>,
    pub views: Vec<View>,
    pub forms: Vec<FormLayout>,
    pub prints: Vec<PrintLayout>,
    pub automations: Vec<Automation>,
    pub webhooks: Vec<Webhook>,
    pub connections: Vec<Connection>,
    pub syncs: Vec<Sync>,
    pub scripts: Vec<Script>,
    pub pages: Vec<Page>,
    pub translations: Vec<Translation>,
}

/// An outbound webhook of the workspace (plan 6.4b), as automations name
/// it; its secret is never in the catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Webhook {
    pub id: i64,
    pub name: String,
    pub internal_name: String,
    pub url: String,
}

/// A connection of the workspace to another system (plan 8.1), as
/// automations and scripts name it; its credentials are never in the
/// catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Connection {
    pub id: i64,
    pub name: String,
    pub internal_name: String,
    pub def: crate::connection::ConnectionDef,
    /// Who may call it from a page script: None every member, empty
    /// administrators only.
    pub roles: Option<Vec<String>>,
}

/// The sync of a table (plan 8.3): where its records come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sync {
    pub id: i64,
    pub tbl_id: i64,
    pub def: crate::sync::SyncDef,
    pub enabled: bool,
}

// ---------------------------------------------------------------- errors

/// The catalog rows do not fit together. This is a defect in whatever wrote
/// them, never a user error; it is reported with the object it concerns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogError {
    pub object: String,
    pub problem: String,
}

impl fmt::Display for CatalogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "catalog: {}: {}", self.object, self.problem)
    }
}

impl std::error::Error for CatalogError {}

fn bad(object: impl Into<String>, problem: impl Into<String>) -> CatalogError {
    CatalogError {
        object: object.into(),
        problem: problem.into(),
    }
}

/// Reads a stored document of a catalog row; the error names the row.
pub fn read_document<T: Document>(object: &str, value: &Value) -> Result<T, CatalogError> {
    document::decode(value).map_err(|e: DocumentError| bad(object, e.to_string()))
}

// ---------------------------------------------------------------- the catalog

#[derive(Debug, Clone, PartialEq)]
pub struct WorkspaceCatalog {
    pub workspace: Workspace,
    apps: Vec<App>,
    tables: Vec<Table>,
    relations: HashMap<i64, Relation>,
    choice_options: HashMap<i64, Vec<ChoiceOption>>,
    rules: HashMap<(i64, Action), PermissionRule>,
    views: Vec<View>,
    forms: Vec<FormLayout>,
    prints: Vec<PrintLayout>,
    automations: Vec<Automation>,
    webhooks: Vec<Webhook>,
    connections: Vec<Connection>,
    syncs: Vec<Sync>,
    scripts: Vec<Script>,
    pages: Vec<Page>,
    translations: HashMap<(Labelled, i64, Locale), String>,
    app_by_name: HashMap<String, usize>,
    table_by_name: HashMap<String, usize>,
    table_by_id: HashMap<i64, usize>,
    /// field id → (index of its table, index within the table)
    field_by_id: HashMap<i64, (usize, usize)>,
}

impl WorkspaceCatalog {
    /// Puts the rows together and checks them. Fields are attached to their
    /// tables; everything is ordered by position, then id.
    pub fn build(workspace: Workspace, mut parts: Parts) -> Result<WorkspaceCatalog, CatalogError> {
        if !is_schema_name(&workspace.schema_name) {
            return Err(bad(
                format!("workspace {}", workspace.id),
                "schema name is not ws_<n>",
            ));
        }
        parts.apps.sort_by_key(|a| (a.position, a.id));
        parts.tables.sort_by_key(|t| (t.position, t.id));
        parts.fields.sort_by_key(|f| (f.position, f.id));
        parts.views.sort_by_key(|v| (v.position, v.id));
        parts.prints.sort_by_key(|p| (p.position, p.id));
        for p in &parts.prints {
            let what = format!("print layout {}", p.id);
            if !is_internal_name(&p.internal_name) {
                return Err(bad(what, "bad internal name"));
            }
            check_roles(&what, p.roles.as_deref())?;
        }
        parts.automations.sort_by_key(|a| (a.position, a.id));
        if let Some(a) = parts
            .automations
            .iter()
            .find(|a| !is_internal_name(&a.internal_name))
        {
            return Err(bad(format!("automation {}", a.id), "bad internal name"));
        }
        parts.choice_options.sort_by_key(|o| (o.position, o.id));

        let mut app_by_name = HashMap::new();
        let mut app_ids = HashMap::new();
        for (i, a) in parts.apps.iter().enumerate() {
            let what = format!("app {}", a.id);
            if !is_internal_name(&a.internal_name) {
                return Err(bad(what, "bad internal name"));
            }
            check_roles(&what, a.access_roles.as_deref())?;
            if app_by_name.insert(a.internal_name.clone(), i).is_some() {
                return Err(bad(what, format!("second app named {}", a.internal_name)));
            }
            app_ids.insert(a.id, i);
        }

        let relations: HashMap<i64, Relation> =
            parts.relations.into_iter().map(|r| (r.id, r)).collect();
        for r in relations.values() {
            let what = format!("relation {}", r.id);
            match (r.kind, &r.junction_name) {
                (RelationKind::One, None) => {}
                (RelationKind::ManyToMany, Some(j)) if numbered(j, "t_") => {}
                _ => return Err(bad(what, "junction table does not fit the kind")),
            }
        }

        let (mut table_by_name, mut table_by_id) = (HashMap::new(), HashMap::new());
        let mut physical = HashMap::new();
        for (i, t) in parts.tables.iter().enumerate() {
            let what = format!("table {}", t.id);
            if !is_internal_name(&t.internal_name) {
                return Err(bad(what, "bad internal name"));
            }
            if !is_physical_table(&t.physical_name) {
                return Err(bad(what, "physical name is not t_<n>"));
            }
            if !app_ids.contains_key(&t.app_id) {
                return Err(bad(
                    what,
                    format!("app {} is not in this workspace", t.app_id),
                ));
            }
            if table_by_name.insert(t.internal_name.clone(), i).is_some() {
                return Err(bad(what, format!("second table named {}", t.internal_name)));
            }
            if physical.insert(t.physical_name.clone(), t.id).is_some() {
                return Err(bad(
                    what,
                    format!("second table stored as {}", t.physical_name),
                ));
            }
            table_by_id.insert(t.id, i);
        }

        let mut field_by_id = HashMap::new();
        let mut sides: HashMap<(i64, RelationSide), i64> = HashMap::new();
        for f in parts.fields {
            let what = format!("field {}", f.id);
            let Some(&ti) = table_by_id.get(&f.tbl_id) else {
                return Err(bad(
                    what,
                    format!("table {} is not in this workspace", f.tbl_id),
                ));
            };
            if !is_internal_name(&f.internal_name) {
                return Err(bad(what, "bad internal name"));
            }
            match (&f.physical_column, f.ty) {
                (None, FieldType::LinkMany) => {}
                (Some(c), ty) if ty != FieldType::LinkMany && is_physical_column(c) => {}
                _ => return Err(bad(what, "physical column does not fit the type")),
            }
            check_roles(&what, f.readable_roles.as_deref())?;
            check_roles(&what, f.writable_roles.as_deref())?;
            match (&f.link, f.ty.is_link()) {
                (None, false) => {}
                (Some(link), true) => {
                    let Some(rel) = relations.get(&link.relation_id) else {
                        return Err(bad(
                            what,
                            format!("relation {} is not in this workspace", link.relation_id),
                        ));
                    };
                    if !table_by_id.contains_key(&link.target_tbl_id) {
                        return Err(bad(
                            what,
                            format!(
                                "target table {} is not in this workspace",
                                link.target_tbl_id
                            ),
                        ));
                    }
                    // Only side a of a 'one' relation holds the foreign key.
                    let holds_key = rel.kind == RelationKind::One && link.side == RelationSide::A;
                    if holds_key != (f.ty == FieldType::LinkOne) {
                        return Err(bad(
                            what,
                            "field type does not fit its side of the relation",
                        ));
                    }
                    if sides.insert((link.relation_id, link.side), f.id).is_some() {
                        return Err(bad(what, "second field on the same side of a relation"));
                    }
                }
                _ => return Err(bad(what, "link data does not fit the type")),
            }
            if (f.state == FieldState::Pending) != f.replaces_field_id.is_some() {
                return Err(bad(what, "pending state and replaced field do not fit"));
            }
            let table = &mut parts.tables[ti];
            if f.state != FieldState::Pending
                && table
                    .fields
                    .iter()
                    .any(|o| o.state != FieldState::Pending && o.internal_name == f.internal_name)
            {
                return Err(bad(what, format!("second field named {}", f.internal_name)));
            }
            if f.physical_column.is_some()
                && table
                    .fields
                    .iter()
                    .any(|o| o.physical_column == f.physical_column)
            {
                return Err(bad(what, "second field in the same column"));
            }
            field_by_id.insert(f.id, (ti, table.fields.len()));
            table.fields.push(f);
        }
        for t in &parts.tables {
            if let Some(d) = t.display_field_id
                && field_by_id.get(&d).map(|(ti, _)| parts.tables[*ti].id) != Some(t.id)
            {
                return Err(bad(
                    format!("table {}", t.id),
                    format!("display field {d} is not a field of this table"),
                ));
            }
            for f in &t.fields {
                if let Some(r) = f.replaces_field_id
                    && field_by_id.get(&r).map(|(ti, _)| parts.tables[*ti].id) != Some(t.id)
                {
                    return Err(bad(
                        format!("field {}", f.id),
                        format!("replaced field {r} is not in the same table"),
                    ));
                }
            }
        }

        let mut choice_options: HashMap<i64, Vec<ChoiceOption>> = HashMap::new();
        for o in parts.choice_options {
            let ok = field_by_id.get(&o.field_id).is_some_and(|(ti, fi)| {
                matches!(
                    parts.tables[*ti].fields[*fi].ty,
                    FieldType::Choice | FieldType::MultiChoice
                )
            });
            if !ok {
                return Err(bad(
                    format!("choice option {}", o.id),
                    format!("field {} is not a choice field here", o.field_id),
                ));
            }
            choice_options.entry(o.field_id).or_default().push(o);
        }

        let mut rules = HashMap::new();
        for r in parts.rules {
            let what = format!("rule {} of table {}", r.action, r.tbl_id);
            if !table_by_id.contains_key(&r.tbl_id) {
                return Err(bad(what, "table is not in this workspace"));
            }
            check_roles(&what, Some(&r.roles))?;
            if r.after_condition.is_some() && r.action != Action::Edit {
                return Err(bad(
                    what,
                    "only edit rules have a condition for after the change",
                ));
            }
            if rules.insert((r.tbl_id, r.action), r).is_some() {
                return Err(bad(what, "second rule for the same action"));
            }
        }

        for v in &parts.views {
            let what = format!("view {}", v.id);
            if !table_by_id.contains_key(&v.tbl_id) {
                return Err(bad(
                    what,
                    format!("table {} is not in this workspace", v.tbl_id),
                ));
            }
            if !is_internal_name(&v.internal_name) {
                return Err(bad(what, "bad internal name"));
            }
        }

        let translations = parts
            .translations
            .into_iter()
            .map(|t| ((t.object, t.object_id, t.locale), t.label))
            .collect();

        Ok(WorkspaceCatalog {
            workspace,
            apps: parts.apps,
            tables: parts.tables,
            relations,
            choice_options,
            rules,
            views: parts.views,
            forms: parts.forms,
            prints: parts.prints,
            automations: parts.automations,
            webhooks: parts.webhooks,
            connections: parts.connections,
            syncs: parts.syncs,
            scripts: parts.scripts,
            pages: parts.pages,
            translations,
            app_by_name,
            table_by_name,
            table_by_id,
            field_by_id,
        })
    }

    pub fn apps(&self) -> &[App] {
        &self.apps
    }

    pub fn app(&self, internal_name: &str) -> Option<&App> {
        self.app_by_name.get(internal_name).map(|i| &self.apps[*i])
    }

    /// All tables, trashed ones included.
    pub fn tables(&self) -> &[Table] {
        &self.tables
    }

    /// An active table by its internal name. This is the only way from a name
    /// in a URL or an expression to something that may appear in SQL.
    pub fn table(&self, internal_name: &str) -> Option<&Table> {
        self.table_by_name
            .get(internal_name)
            .map(|i| &self.tables[*i])
            .filter(|t| t.state == TableState::Active)
    }

    pub fn table_by_id(&self, id: i64) -> Option<&Table> {
        self.table_by_id.get(&id).map(|i| &self.tables[*i])
    }

    pub fn field_by_id(&self, id: i64) -> Option<&Field> {
        self.field_by_id
            .get(&id)
            .map(|(t, f)| &self.tables[*t].fields[*f])
    }

    pub fn relation(&self, id: i64) -> Option<&Relation> {
        self.relations.get(&id)
    }

    /// The table a table is a subtable of (release 1.3): the one its first
    /// active link to one record leads to by a relation whose deletion
    /// cascades — its records belong to a record there and go with it. An
    /// active table of the same app, not itself.
    pub fn parent_of(&self, table: &Table) -> Option<&Table> {
        table.active_fields().find_map(|f| {
            let link = f.link.as_ref()?;
            if f.ty != FieldType::LinkOne || link.side != RelationSide::A {
                return None;
            }
            let relation = self.relation(link.relation_id)?;
            if relation.kind != RelationKind::One || relation.on_delete != OnDelete::Cascade {
                return None;
            }
            self.table_by_id(link.target_tbl_id).filter(|p| {
                p.id != table.id && p.app_id == table.app_id && p.state == TableState::Active
            })
        })
    }

    /// The rollup of a field with its physical names; None for a field that
    /// is no rollup, or whose list or field is not there (any more).
    pub fn rollup(&self, field: &Field) -> Option<RollupPlan> {
        let rollup = field.settings.rollup.as_ref()?;
        let table = self.table_by_id(field.tbl_id)?;
        let via = table
            .active_fields()
            .find(|f| f.internal_name == rollup.via && f.ty == FieldType::LinkMany)?;
        let link = via.link.as_ref()?;
        let target = self.table_by_id(link.target_tbl_id)?;
        if target.state != TableState::Active {
            return None;
        }
        let relation = self.relation(link.relation_id)?;
        let how = match relation.kind {
            RelationKind::ManyToMany => {
                let (own, theirs) = match link.side {
                    RelationSide::A => ("a_id", "b_id"),
                    RelationSide::B => ("b_id", "a_id"),
                };
                RollupLink::Junction(relation.junction_name.clone()?, own, theirs)
            }
            // The other side holds the key.
            RelationKind::One => RollupLink::Column(self.other_side(via)?.physical_column.clone()?),
        };
        let column = match &rollup.field {
            None => None,
            Some(name) => Some(
                target
                    .active_fields()
                    .find(|f| &f.internal_name == name && f.settings.rollup.is_none())?
                    .physical_column
                    .clone()?,
            ),
        };
        Some(RollupPlan {
            table: target.physical_name.clone(),
            link: how,
            column,
            aggregate: rollup.aggregate,
        })
    }

    /// The field on the other side of a link field's relation, if that side has one.
    pub fn other_side(&self, field: &Field) -> Option<&Field> {
        let link = field.link.as_ref()?;
        self.tables.iter().flat_map(|t| &t.fields).find(|f| {
            f.link
                .as_ref()
                .is_some_and(|l| l.relation_id == link.relation_id && l.side != link.side)
        })
    }

    /// Options of a choice field in display order, archived ones included.
    pub fn choice_options(&self, field_id: i64) -> &[ChoiceOption] {
        self.choice_options
            .get(&field_id)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// The rule of a table for an action. None: workspace admins only.
    pub fn rule(&self, tbl_id: i64, action: Action) -> Option<&PermissionRule> {
        self.rules.get(&(tbl_id, action))
    }

    pub fn views(&self, tbl_id: i64) -> impl Iterator<Item = &View> {
        self.views.iter().filter(move |v| v.tbl_id == tbl_id)
    }

    /// The layout the form of a table is shown in, if one is saved.
    pub fn form(&self, tbl_id: i64) -> Option<&FormLayout> {
        self.forms
            .iter()
            .find(|f| f.tbl_id == tbl_id && f.is_default)
    }

    /// The layouts of a table, the default one first, the others by name.
    pub fn forms(&self, tbl_id: i64) -> Vec<&FormLayout> {
        let mut all: Vec<&FormLayout> = self.forms.iter().filter(|f| f.tbl_id == tbl_id).collect();
        all.sort_by(|a, b| b.is_default.cmp(&a.is_default).then(a.name.cmp(&b.name)));
        all
    }

    /// The layout of a table's form for a member with these role tokens:
    /// the first other layout (by name) for one of their roles, else the
    /// default one (release 1.2).
    pub fn form_for(&self, tbl_id: i64, tokens: &[String]) -> Option<(&FormLayout, FormDef)> {
        let mut found = None;
        for layout in self.forms(tbl_id) {
            let Some(def) = layout.definition() else {
                continue;
            };
            if layout.is_default {
                found = Some((layout, def));
            } else if def.roles.iter().any(|r| tokens.contains(r)) {
                return Some((layout, def));
            }
        }
        found
    }

    /// The print layouts of a table, in their order.
    /// The automations of a table, in their order.
    pub fn automations(&self, tbl_id: i64) -> impl Iterator<Item = &Automation> {
        self.automations.iter().filter(move |a| a.tbl_id == tbl_id)
    }

    /// The outbound webhooks of the workspace, by name.
    pub fn webhooks(&self) -> &[Webhook] {
        &self.webhooks
    }

    /// An outbound webhook by internal name.
    pub fn webhook(&self, internal_name: &str) -> Option<&Webhook> {
        self.webhooks
            .iter()
            .find(|w| w.internal_name == internal_name)
    }

    /// The connections of the workspace, by name.
    pub fn connections(&self) -> &[Connection] {
        &self.connections
    }

    /// A connection by internal name.
    pub fn connection(&self, internal_name: &str) -> Option<&Connection> {
        self.connections
            .iter()
            .find(|c| c.internal_name == internal_name)
    }

    /// The sync of a table, if it has one.
    pub fn sync(&self, tbl_id: i64) -> Option<&Sync> {
        self.syncs.iter().find(|s| s.tbl_id == tbl_id)
    }

    /// The syncs of the workspace.
    pub fn syncs(&self) -> &[Sync] {
        &self.syncs
    }

    /// An automation of a table by internal name.
    pub fn automation(&self, tbl_id: i64, internal_name: &str) -> Option<&Automation> {
        self.automations(tbl_id)
            .find(|a| a.internal_name == internal_name)
    }

    pub fn prints(&self, tbl_id: i64) -> impl Iterator<Item = &PrintLayout> {
        self.prints.iter().filter(move |p| p.tbl_id == tbl_id)
    }

    /// The scripts of an app.
    pub fn scripts(&self, app_id: i64) -> impl Iterator<Item = &Script> {
        self.scripts.iter().filter(move |s| s.app_id == app_id)
    }

    /// Every page of the workspace.
    pub fn pages_all(&self) -> impl Iterator<Item = &Page> {
        self.pages.iter()
    }

    /// The pages of an app, in their order.
    pub fn pages(&self, app_id: i64) -> impl Iterator<Item = &Page> {
        self.pages.iter().filter(move |p| p.app_id == app_id)
    }

    pub fn page(&self, app_id: i64, internal_name: &str) -> Option<&Page> {
        self.pages(app_id)
            .find(|p| p.internal_name == internal_name)
    }

    pub fn script(&self, app_id: i64, internal_name: &str) -> Option<&Script> {
        self.scripts(app_id)
            .find(|s| s.internal_name == internal_name)
    }

    pub fn print(&self, tbl_id: i64, internal_name: &str) -> Option<&PrintLayout> {
        self.prints(tbl_id)
            .find(|p| p.internal_name == internal_name)
    }

    pub fn view(&self, tbl_id: i64, internal_name: &str) -> Option<&View> {
        self.views(tbl_id)
            .find(|v| v.internal_name == internal_name)
    }

    /// The label of an object in a language: its translation, or `name` as the fallback (ADR 8 §4).
    pub fn label<'a>(
        &'a self,
        object: Labelled,
        id: i64,
        locale: Locale,
        name: &'a str,
    ) -> &'a str {
        self.translations
            .get(&(object, id, locale))
            .map(String::as_str)
            .unwrap_or(name)
    }

    /// The translation of an object in a language, if it has one.
    pub fn translation(&self, object: Labelled, id: i64, locale: Locale) -> Option<&str> {
        self.translations
            .get(&(object, id, locale))
            .map(String::as_str)
    }

    /// Whether a table, a field or a view has a name in this language.
    pub fn has_names_in(&self, locale: Locale) -> bool {
        self.translations.keys().any(|(object, _, l)| {
            *l == locale && matches!(object, Labelled::Table | Labelled::Field | Labelled::View)
        })
    }

    /// This catalog for a reader of a language: tables, fields and views
    /// carry their translation as `name`, where they have one (ADR 8 §4).
    /// For pages and what they hand out. Whatever edits a name, and
    /// whatever must answer the same to everyone (the REST API), works on
    /// the catalog as it was loaded.
    pub fn in_language(&self, locale: Locale) -> WorkspaceCatalog {
        let mut shown = self.clone();
        let label = |object, id, name: &mut String| {
            if let Some(label) = self.translations.get(&(object, id, locale)) {
                name.clone_from(label);
            }
        };
        for table in &mut shown.tables {
            label(Labelled::Table, table.id, &mut table.name);
            for field in &mut table.fields {
                label(Labelled::Field, field.id, &mut field.name);
            }
        }
        for view in &mut shown.views {
            label(Labelled::View, view.id, &mut view.name);
        }
        shown
    }
}

impl App {
    /// Whether a member with these role tokens sees the app. Admins see every app.
    pub fn visible_to(&self, tokens: &[String]) -> bool {
        match &self.access_roles {
            None => true,
            Some(allowed) => tokens.iter().any(|t| t == "admin" || allowed.contains(t)),
        }
    }
}

impl Table {
    /// The fields a user can address: active ones, in display order.
    pub fn active_fields(&self) -> impl Iterator<Item = &Field> {
        self.fields.iter().filter(|f| f.state == FieldState::Active)
    }

    /// An active field by its internal name.
    pub fn field(&self, internal_name: &str) -> Option<&Field> {
        self.active_fields()
            .find(|f| f.internal_name == internal_name)
    }

    /// The field that stands for a record of this table where it is linked
    /// or listed: the one the builder chose, else the first one-line text.
    pub fn display_field(&self) -> Option<&Field> {
        self.display_field_id
            .and_then(|id| self.active_fields().find(|f| f.id == id))
            .or_else(|| self.active_fields().find(|f| f.ty == FieldType::Text))
    }
}

fn check_roles(what: &str, roles: Option<&[String]>) -> Result<(), CatalogError> {
    match roles.into_iter().flatten().find(|r| !is_role_token(r)) {
        Some(r) => Err(bad(what, format!("\"{r}\" is not a role token"))),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn workspace() -> Workspace {
        Workspace {
            id: 1,
            organization_id: 1,
            name: "Inventory".into(),
            internal_name: "inventory".into(),
            schema_name: "ws_1".into(),
            state: WorkspaceState::Active,
            structure_rev: 1,
            settings: WorkspaceSettings::default(),
        }
    }

    fn app(id: i64, name: &str) -> App {
        App {
            id,
            name: name.into(),
            internal_name: name.into(),
            icon: None,
            color: None,
            position: 0,
            hidden: false,
            access_roles: None,
            nav_hidden: false,
        }
    }

    fn table(id: i64, name: &str, physical: &str) -> Table {
        Table {
            id,
            app_id: 1,
            name: name.into(),
            internal_name: name.into(),
            physical_name: physical.into(),
            icon: None,
            position: id as i32,
            state: TableState::Active,
            display_field_id: None,
            settings: TableSettings::default(),
            fields: Vec::new(),
        }
    }

    fn field(id: i64, tbl: i64, name: &str, column: Option<&str>, ty: FieldType) -> Field {
        Field {
            id,
            tbl_id: tbl,
            name: name.into(),
            internal_name: name.into(),
            physical_column: column.map(Into::into),
            ty,
            position: id as i32,
            state: FieldState::Active,
            required: false,
            unique_values: false,
            indexed: false,
            searchable: false,
            default_value: None,
            settings: FieldSettings::default(),
            readable_roles: None,
            writable_roles: None,
            link: None,
            replaces_field_id: None,
        }
    }

    fn link(mut f: Field, relation: i64, side: RelationSide, target: i64) -> Field {
        f.link = Some(Link {
            relation_id: relation,
            side,
            target_tbl_id: target,
        });
        f
    }

    /// Items with a category (link one) and suppliers (many to many).
    fn inventory() -> Parts {
        Parts {
            apps: vec![app(1, "inventory")],
            tables: vec![
                table(1, "items", "t_1"),
                table(2, "categories", "t_2"),
                table(3, "suppliers", "t_3"),
            ],
            fields: vec![
                field(1, 1, "name", Some("f_10"), FieldType::Text),
                field(2, 1, "stock", Some("f_11"), FieldType::Number),
                field(3, 1, "status", Some("f_12"), FieldType::Choice),
                link(
                    field(4, 1, "category", Some("f_13"), FieldType::LinkOne),
                    1,
                    RelationSide::A,
                    2,
                ),
                link(
                    field(5, 2, "items", None, FieldType::LinkMany),
                    1,
                    RelationSide::B,
                    1,
                ),
                field(6, 2, "name", Some("f_20"), FieldType::Text),
                link(
                    field(7, 1, "suppliers", None, FieldType::LinkMany),
                    2,
                    RelationSide::A,
                    3,
                ),
                link(
                    field(8, 3, "items", None, FieldType::LinkMany),
                    2,
                    RelationSide::B,
                    1,
                ),
            ],
            relations: vec![
                Relation {
                    id: 1,
                    kind: RelationKind::One,
                    on_delete: OnDelete::Restrict,
                    junction_name: None,
                },
                Relation {
                    id: 2,
                    kind: RelationKind::ManyToMany,
                    on_delete: OnDelete::Cascade,
                    junction_name: Some("t_9".into()),
                },
            ],
            choice_options: vec![
                ChoiceOption {
                    id: 2,
                    field_id: 3,
                    label: "gesperrt".into(),
                    color: None,
                    icon: None,
                    position: 2,
                    archived: false,
                },
                ChoiceOption {
                    id: 1,
                    field_id: 3,
                    label: "aktiv".into(),
                    color: None,
                    icon: None,
                    position: 1,
                    archived: false,
                },
            ],
            rules: vec![PermissionRule {
                tbl_id: 1,
                action: Action::Read,
                roles: vec!["editor".into(), "r1".into()],
                condition: Some(StoredExpr {
                    expr: json!({"op": "const", "value": true}),
                }),
                after_condition: None,
            }],
            views: vec![View {
                id: 1,
                tbl_id: 1,
                name: "Alle".into(),
                internal_name: "all".into(),
                kind: ViewKind::Table,
                position: 0,
                is_default: true,
                def: Opaque::read("view definition", &json!({"v": 1})).unwrap(),
                rev: 1,
            }],
            forms: Vec::new(),
            prints: Vec::new(),
            automations: Vec::new(),
            webhooks: Vec::new(),
            connections: Vec::new(),
            syncs: Vec::new(),
            scripts: Vec::new(),
            pages: Vec::new(),
            translations: vec![Translation {
                object: Labelled::Table,
                object_id: 1,
                locale: Locale::En,
                label: "Items".into(),
            }],
        }
    }

    fn build(parts: Parts) -> Result<WorkspaceCatalog, CatalogError> {
        WorkspaceCatalog::build(workspace(), parts)
    }

    fn problem(parts: Parts) -> String {
        build(parts).unwrap_err().to_string()
    }

    #[test]
    fn names_are_checked_as_the_database_checks_them() {
        for ok in ["a", "items", "order_line2", &"a".repeat(63)] {
            assert!(is_internal_name(ok), "{ok}");
        }
        for bad in [
            "",
            "Items",
            "2items",
            "_x",
            "order line",
            "items;drop",
            "ä",
            &"a".repeat(64),
        ] {
            assert!(!is_internal_name(bad), "{bad}");
        }
        assert!(is_physical_table("t_17") && is_physical_table("_trash_t_17"));
        assert!(is_physical_column("f_203") && is_physical_column("_trash_f_203"));
        for bad in [
            "t_",
            "t_1x",
            "T_1",
            "t_1; drop table x",
            "f_1",
            "ws_1",
            " t_1",
            "t_1 ",
            "_trash__trash_t_1",
        ] {
            assert!(!is_physical_table(bad), "{bad}");
        }
        assert!(is_schema_name("ws_12") && !is_schema_name("ws_12_v") && !is_schema_name("public"));
        assert!(
            is_role_token("admin")
                && is_role_token("r12")
                && !is_role_token("r")
                && !is_role_token("owner")
        );
    }

    #[test]
    fn text_enums_round_trip_and_refuse_unknown_values() {
        for ty in FieldType::ALL {
            assert_eq!(FieldType::parse(ty.as_str()), Some(*ty));
        }
        assert_eq!(FieldType::ALL.len(), 26);
        assert_eq!(FieldType::parse("formula"), None);
        assert_eq!(Action::Edit.to_string(), "edit");
    }

    #[test]
    fn the_inventory_fits_together() {
        let c = build(inventory()).unwrap();
        let items = c.table("items").unwrap();
        assert_eq!(items.physical_name, "t_1");
        let names: Vec<&str> = items
            .active_fields()
            .map(|f| f.internal_name.as_str())
            .collect();
        assert_eq!(names, ["name", "stock", "status", "category", "suppliers"]);
        assert_eq!(
            items.field("stock").unwrap().physical_column.as_deref(),
            Some("f_11")
        );
        assert!(items.field("nope").is_none() && c.table("nope").is_none());
        assert_eq!(c.app("inventory").unwrap().id, 1);
        assert_eq!(c.field_by_id(6).unwrap().internal_name, "name");
        assert_eq!(c.table_by_id(2).unwrap().internal_name, "categories");
    }

    #[test]
    fn both_sides_of_a_relation_find_each_other() {
        let c = build(inventory()).unwrap();
        let category = c.table("items").unwrap().field("category").unwrap();
        let reverse = c.other_side(category).unwrap();
        assert_eq!(
            (reverse.tbl_id, reverse.internal_name.as_str(), reverse.ty),
            (2, "items", FieldType::LinkMany)
        );
        assert_eq!(c.other_side(reverse).unwrap().id, category.id);
        let suppliers = c.table("items").unwrap().field("suppliers").unwrap();
        assert_eq!(
            c.relation(suppliers.link.as_ref().unwrap().relation_id)
                .unwrap()
                .junction_name
                .as_deref(),
            Some("t_9")
        );
        assert_eq!(c.other_side(suppliers).unwrap().tbl_id, 3);
    }

    #[test]
    fn options_come_in_display_order() {
        let c = build(inventory()).unwrap();
        let labels: Vec<&str> = c
            .choice_options(3)
            .iter()
            .map(|o| o.label.as_str())
            .collect();
        assert_eq!(labels, ["aktiv", "gesperrt"]);
        assert!(c.choice_options(1).is_empty());
    }

    #[test]
    fn a_missing_rule_means_admins_only() {
        let c = build(inventory()).unwrap();
        assert_eq!(c.rule(1, Action::Read).unwrap().roles, ["editor", "r1"]);
        assert!(c.rule(1, Action::Delete).is_none());
    }

    #[test]
    fn labels_fall_back_to_the_name() {
        let c = build(inventory()).unwrap();
        assert_eq!(c.label(Labelled::Table, 1, Locale::En, "Artikel"), "Items");
        assert_eq!(
            c.label(Labelled::Table, 1, Locale::De, "Artikel"),
            "Artikel"
        );
        assert_eq!(c.label(Labelled::Field, 1, Locale::En, "Name"), "Name");
    }

    #[test]
    fn a_catalog_in_a_language_names_things_in_it() {
        let c = build(inventory()).unwrap();
        assert!(c.has_names_in(Locale::En));
        assert!(!c.has_names_in(Locale::De));
        let plain = c.table_by_id(1).unwrap().name.clone();
        let en = c.in_language(Locale::En);
        assert_eq!(en.table_by_id(1).unwrap().name, "Items");
        // Found as before: internal names do not change.
        let internal = &c.table_by_id(1).unwrap().internal_name;
        assert_eq!(en.table(internal).unwrap().id, 1);
        // No translation: the name it has.
        assert_eq!(en.view(1, "all").unwrap().name, "Alle");
        assert_eq!(
            c.in_language(Locale::De).table_by_id(1).unwrap().name,
            plain
        );
        assert_eq!(c.table_by_id(1).unwrap().name, plain);
    }

    #[test]
    fn views_are_found_by_table_and_name() {
        let c = build(inventory()).unwrap();
        assert_eq!(c.view(1, "all").unwrap().name, "Alle");
        assert!(c.view(2, "all").is_none());
    }

    #[test]
    fn a_trashed_table_and_a_pending_field_cannot_be_addressed() {
        let mut p = inventory();
        p.tables[2].state = TableState::Trash;
        p.tables[2].physical_name = "_trash_t_3".into();
        let mut pending = field(20, 1, "stock", Some("f_99"), FieldType::Text);
        pending.state = FieldState::Pending;
        pending.replaces_field_id = Some(2);
        p.fields.push(pending);
        let c = build(p).unwrap();
        assert!(c.table("suppliers").is_none());
        assert_eq!(c.table_by_id(3).unwrap().state, TableState::Trash);
        let items = c.table("items").unwrap();
        assert_eq!(items.field("stock").unwrap().id, 2);
        assert_eq!(items.fields.len(), 6);
    }

    #[test]
    fn rows_that_do_not_fit_are_refused_with_the_object_named() {
        let mut p = inventory();
        p.tables[0].physical_name = "items; DROP TABLE x".into();
        assert_eq!(problem(p), "catalog: table 1: physical name is not t_<n>");

        let mut p = inventory();
        p.fields[1].physical_column = Some("stock".into());
        assert_eq!(
            problem(p),
            "catalog: field 2: physical column does not fit the type"
        );

        let mut p = inventory();
        p.fields[0].tbl_id = 77;
        assert_eq!(
            problem(p),
            "catalog: field 1: table 77 is not in this workspace"
        );

        let mut p = inventory();
        p.fields[3].link.as_mut().unwrap().target_tbl_id = 77;
        assert_eq!(
            problem(p),
            "catalog: field 4: target table 77 is not in this workspace"
        );

        let mut p = inventory();
        p.fields[3].link = None;
        assert_eq!(
            problem(p),
            "catalog: field 4: link data does not fit the type"
        );

        let mut p = inventory();
        p.fields[4].ty = FieldType::LinkOne;
        p.fields[4].physical_column = Some("f_50".into());
        assert_eq!(
            problem(p),
            "catalog: field 5: field type does not fit its side of the relation"
        );

        let mut p = inventory();
        p.fields[5].internal_name = "items".into();
        assert_eq!(problem(p), "catalog: field 6: second field named items");

        let mut p = inventory();
        p.fields[1].physical_column = Some("f_10".into());
        assert_eq!(
            problem(p),
            "catalog: field 2: second field in the same column"
        );

        let mut p = inventory();
        p.tables[1].internal_name = "items".into();
        assert_eq!(problem(p), "catalog: table 2: second table named items");

        let mut p = inventory();
        p.tables[0].display_field_id = Some(6);
        assert_eq!(
            problem(p),
            "catalog: table 1: display field 6 is not a field of this table"
        );

        let mut p = inventory();
        p.choice_options[0].field_id = 1;
        assert_eq!(
            problem(p),
            "catalog: choice option 2: field 1 is not a choice field here"
        );

        let mut p = inventory();
        p.rules[0].roles.push("owner".into());
        assert_eq!(
            problem(p),
            "catalog: rule read of table 1: \"owner\" is not a role token"
        );

        let mut p = inventory();
        p.rules[0].after_condition = p.rules[0].condition.clone();
        assert_eq!(
            problem(p),
            "catalog: rule read of table 1: only edit rules have a condition for after the change"
        );

        let mut p = inventory();
        p.relations[1].junction_name = None;
        assert_eq!(
            problem(p),
            "catalog: relation 2: junction table does not fit the kind"
        );

        let mut ws = workspace();
        ws.schema_name = "public".into();
        assert_eq!(
            WorkspaceCatalog::build(ws, inventory())
                .unwrap_err()
                .to_string(),
            "catalog: workspace 1: schema name is not ws_<n>"
        );
    }

    #[test]
    fn stored_documents_of_rows_are_read_with_the_row_named() {
        let settings: WorkspaceSettings =
            read_document("workspace 1", &json!({"v": 1, "main_locale": "de"})).unwrap();
        assert_eq!(settings.main_locale, "de");
        let default: WorkspaceSettings = read_document("workspace 1", &json!({"v": 1})).unwrap();
        assert_eq!(default.main_locale, "en");
        let err = read_document::<FieldSettings>("field 7", &json!({"v": 2})).unwrap_err();
        assert_eq!(
            err.to_string(),
            "catalog: field 7: field settings: version 2 is newer than this release understands (1)"
        );
        let expr: StoredExpr = read_document(
            "rule",
            &json!({"v": 1, "expr": {"op": "const", "value": true}}),
        )
        .unwrap();
        assert_eq!(expr.expr["op"], "const");
        assert!(read_document::<StoredExpr>("rule", &json!({"v": 1})).is_err());
    }

    #[test]
    fn internal_names_are_made_from_labels() {
        for (label, name) in [
            ("Inventory", "inventory"),
            ("  Lager & Bestände  ", "lager_bestaende"),
            ("Größe (cm)", "groesse_cm"),
            ("ÄÖÜ", "aeoeue"),
            ("2026 Plan", "n_2026_plan"),
            ("___", "app"),
            ("", "app"),
            ("日本語", "app"),
            ("a--b__c", "a_b_c"),
        ] {
            let made = internal_name_from(label, "app");
            assert_eq!(made, name, "{label}");
            assert!(is_internal_name(&made));
        }
        let long = internal_name_from(&"ab ".repeat(40), "app");
        assert!(long.len() <= 63 && is_internal_name(&long), "{long}");
    }

    #[test]
    fn base_roles_and_app_visibility() {
        let tokens = |t: &[&str]| t.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            BaseRole::among(&tokens(&["editor", "r7"])),
            Some(BaseRole::Editor)
        );
        assert_eq!(BaseRole::among(&tokens(&["r7"])), None);
        assert!(BaseRole::Admin.can_change_structure() && BaseRole::Admin.can_change_records());
        assert!(!BaseRole::Editor.can_change_structure() && BaseRole::Editor.can_change_records());
        assert!(!BaseRole::Viewer.can_change_structure() && !BaseRole::Viewer.can_change_records());

        let mut a = app(1, "inventory");
        assert!(a.visible_to(&tokens(&["viewer"])));
        a.access_roles = Some(tokens(&["editor", "r7"]));
        assert!(!a.visible_to(&tokens(&["viewer"])));
        assert!(a.visible_to(&tokens(&["viewer", "r7"])));
        assert!(a.visible_to(&tokens(&["admin"])));

        assert!(is_icon("📦") && is_icon("Inv") && !is_icon("") && !is_icon("a\nb"));
        assert!(!is_icon("123456789"));
    }
}

/// Something that names a field or a table, and so is touched when that
/// goes: for the list a builder sees before removing it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reference {
    /// A saved view shows, orders, groups, sums or filters by the field.
    View { table: String, view: String },
    /// The layout of the form of the table places the field.
    Form { table: String },
    /// A print layout prints the field, of its table or in a list.
    Print { table: String, print: String },
    /// A permission rule of a table has the field in a condition.
    Rule { table: String, action: Action },
    /// The table shows its records by this field where they are linked.
    Label { table: String },
    /// A link field of another table: it leads to the table, or it is the
    /// other side of the link that goes.
    Link { table: String, field: String },
}

/// Whether an expression (AST v1, as JSON) names a field of this name.
fn names_field(expr: &Value, name: &str) -> bool {
    match expr {
        Value::Object(map) => {
            (map.get("op").and_then(Value::as_str) == Some("field")
                && map.get("name").and_then(Value::as_str) == Some(name))
                || map.values().any(|inner| names_field(inner, name))
        }
        Value::Array(items) => items.iter().any(|inner| names_field(inner, name)),
        _ => false,
    }
}

impl WorkspaceCatalog {
    /// What names a field of a table: its views, its form, the rules of
    /// the workspace, the label of the table, and the other side of a link.
    ///
    /// A condition is searched for the name of the field wherever it
    /// stands, so a rule of another table that names a field of the same
    /// name is listed too: better one line too many than one too few.
    pub fn references_to_field(&self, tbl_id: i64, field: &str) -> Vec<Reference> {
        let mut found = Vec::new();
        let Some(table) = self.table_by_id(tbl_id) else {
            return found;
        };
        let own = table.fields.iter().find(|f| f.internal_name == field);
        for view in self.views(tbl_id) {
            let def = view.definition();
            let named = def.columns.iter().any(|c| c.field == field)
                || def.sort.iter().any(|s| s.field == field)
                || def.group.iter().any(|g| g == field)
                || def.aggregates.contains_key(field)
                || def.filter.as_ref().is_some_and(|f| names_field(f, field));
            if named {
                found.push(Reference::View {
                    table: table.name.clone(),
                    view: view.name.clone(),
                });
            }
        }
        let placed = self.form(tbl_id).and_then(|f| f.definition()).is_some_and(|def| {
            def.tabs.iter().flat_map(|t| &t.sections).flat_map(|s| &s.items).any(|item| {
                matches!(item, FormItem::Field { field: f, .. } | FormItem::Links { field: f } if f == field)
            })
        });
        if placed {
            found.push(Reference::Form {
                table: table.name.clone(),
            });
        }
        // Print layouts: of the table itself, and lists of this table's
        // records in layouts of others.
        for other in self.tables() {
            for print in self.prints(other.id) {
                let Some(def) = print.definition() else {
                    continue;
                };
                let uses = if other.id == tbl_id {
                    def.fields().iter().any(|f| f == field)
                } else {
                    def.blocks().any(|b| match b {
                        crate::print::PrintBlock::List {
                            field: list,
                            columns,
                            filter,
                            sort,
                        } => {
                            other
                                .field(list)
                                .and_then(|f| f.link.as_ref())
                                .is_some_and(|l| l.target_tbl_id == tbl_id)
                                && (columns.iter().any(|c| c.field == field)
                                    || sort.iter().any(|k| k.field == field)
                                    || filter.as_ref().is_some_and(|e| names_field(e, field)))
                        }
                        _ => false,
                    })
                };
                if uses {
                    found.push(Reference::Print {
                        table: other.name.clone(),
                        print: print.name.clone(),
                    });
                }
            }
        }
        for other in self.tables() {
            for action in [Action::Read, Action::Create, Action::Edit, Action::Delete] {
                let Some(rule) = self.rule(other.id, action) else {
                    continue;
                };
                // Of the table itself, or of one whose condition can reach it through a link.
                let reaches = other.id == tbl_id
                    || other
                        .fields
                        .iter()
                        .any(|f| f.link.as_ref().is_some_and(|l| l.target_tbl_id == tbl_id));
                let named = [&rule.condition, &rule.after_condition]
                    .into_iter()
                    .flatten()
                    .any(|stored| names_field(&stored.expr, field));
                if reaches && named {
                    found.push(Reference::Rule {
                        table: other.name.clone(),
                        action,
                    });
                }
            }
        }
        if own.is_some_and(|f| table.display_field_id == Some(f.id)) {
            found.push(Reference::Label {
                table: table.name.clone(),
            });
        }
        // The other side of a link goes with it.
        if let Some(link) = own.and_then(|f| f.link.as_ref()) {
            for other in self.tables() {
                for side in other.fields.iter().filter(|f| {
                    f.state == FieldState::Active
                        && !(other.id == tbl_id && f.internal_name == field)
                        && f.link
                            .as_ref()
                            .is_some_and(|l| l.relation_id == link.relation_id)
                }) {
                    found.push(Reference::Link {
                        table: other.name.clone(),
                        field: side.name.clone(),
                    });
                }
            }
        }
        found
    }

    /// What names a table from outside: the link fields of other tables
    /// that lead to it. Its own views, form and rules go with it and are
    /// not listed.
    pub fn references_to_table(&self, tbl_id: i64) -> Vec<Reference> {
        let mut found = Vec::new();
        for other in self
            .tables()
            .iter()
            .filter(|t| t.id != tbl_id && t.state == TableState::Active)
        {
            for field in other.fields.iter().filter(|f| {
                f.state == FieldState::Active
                    && f.link.as_ref().is_some_and(|l| l.target_tbl_id == tbl_id)
            }) {
                found.push(Reference::Link {
                    table: other.name.clone(),
                    field: field.name.clone(),
                });
            }
        }
        found
    }
}

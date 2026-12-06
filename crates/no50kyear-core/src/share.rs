// SPDX-License-Identifier: MIT OR Apache-2.0

//! Read-only public links to a view (plan 5.7, PROGRESS Q128): what a link
//! shows, copied from its view when it is made.
//!
//! A link shows the records of one table that its filter lets through, in
//! its order, with its columns — nothing else of the workspace. Its rows
//! are decided by a policy of its own (`no50kyear-ddl::engine::links`), its
//! columns by [`shown_by_link`] and the record service.

use crate::catalog::{Field, FieldState, FieldType, Table};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The version of [`LinkDef`] written now.
pub const LINK_DEF_VERSION: u32 = 1;
/// Most links one table has: each is a policy every read of it weighs.
pub const LINKS_MAX: usize = 20;
/// Longest name of a link, in characters.
pub const LABEL_MAX: usize = 100;
/// Records on one page of a link.
pub const PAGE_SIZE: u32 = 50;

/// What a link shows: `meta.public_link.def`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinkDef {
    pub v: u32,
    /// Ids of the fields shown, in their order.
    pub columns: Vec<i64>,
    /// The order: (field id, descending), first key first; fields shown only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sort: Vec<(i64, bool)>,
    /// The condition its records meet: an expression of the AST v1 on the
    /// table's own fields.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<Value>,
    /// Whether the link also gives its records as CSV and JSON
    /// (`/p/{token}/data/records.csv`, `.json`; release 1.2).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub data: bool,
}

/// Whether a link may show a field: one in use with a column whose value
/// is in the row itself and that no role list keeps from anyone. Not a
/// link to other records, a choice from another table, a rollup or a user
/// (their text is read elsewhere, which a link may not), and files only if
/// the link shows files.
pub fn shown_by_link(field: &Field, files: bool) -> bool {
    field.state == FieldState::Active
        && field.physical_column.is_some()
        && field.readable_roles.is_none()
        && field.settings.rollup.is_none()
        && !field.ty.is_link()
        && !field.ty.is_dynamic_choice()
        && field.ty != FieldType::User
        && (files || !field.ty.holds_documents())
}

impl LinkDef {
    /// The fields of `table` the link shows that are still there and may
    /// still be shown, in its order.
    pub fn fields<'a>(&self, table: &'a Table, files: bool) -> Vec<&'a Field> {
        self.columns
            .iter()
            .filter_map(|id| table.fields.iter().find(|f| f.id == *id))
            .filter(|f| shown_by_link(f, files))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_definition_reads_back_as_written() {
        let def = LinkDef {
            v: LINK_DEF_VERSION,
            columns: vec![3, 1],
            sort: vec![(1, true)],
            filter: Some(
                serde_json::json!({"op": "is_empty", "arg": {"op": "field", "name": "x"}}),
            ),
            data: false,
        };
        let text = serde_json::to_value(&def).unwrap();
        assert_eq!(serde_json::from_value::<LinkDef>(text).unwrap(), def);
        assert!(
            serde_json::from_value::<LinkDef>(
                serde_json::json!({"v": 1, "columns": [], "more": 1})
            )
            .is_err()
        );
    }
}

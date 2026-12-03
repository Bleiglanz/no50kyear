// SPDX-License-Identifier: MIT OR Apache-2.0

//! What the sync of a table names (plan 8.3b, PROGRESS Q156): a field the
//! sync fills keeps its name and type and stays in use until the sync no
//! longer names it — else its next run would fail, or fill the wrong field.

use super::{Work, internal};
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_core::sync::SyncDef;
use serde_json::Value;

/// Whether the sync of the field's table fills the field.
pub(super) async fn names_field(work: &mut Work, field: i64) -> Result<bool, Error> {
    let rows: Vec<(String, Value)> = sqlx::query_as(
        "SELECT f.internal_name, s.def FROM meta.field f \
         JOIN meta.sync s ON s.tbl_id = f.tbl_id AND s.workspace_id = f.workspace_id \
         WHERE f.id = $1 AND f.workspace_id = $2",
    )
    .bind(field)
    .bind(work.workspace)
    .fetch_all(&mut *work.tx)
    .await
    .map_err(internal)?;
    Ok(rows.into_iter().any(|(name, def)| {
        serde_json::from_value::<SyncDef>(def).is_ok_and(|def| def.fills(&name))
    }))
}

pub(super) fn field_used() -> Error {
    Error::new(ErrorKind::Conflict, "field.used_in_sync")
}

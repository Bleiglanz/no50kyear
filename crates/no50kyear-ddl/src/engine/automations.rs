// SPDX-License-Identifier: MIT OR Apache-2.0

//! What the automations of a workspace name (plan 6.1): a field or a table
//! one of them names keeps its name and type and stays in use until the
//! automation no longer names it — else every write to its table would
//! run an automation that no longer fits.

use super::{Work, internal, rules};
use no50kyear_core::automation::{AutomationDef, Owner};
use no50kyear_core::catalog::{Table, WorkspaceCatalog};
use no50kyear_core::document::decode;
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_query::expr::names_field;
use serde_json::Value;

/// The automations of the workspace: (their table, their name, their definition).
async fn all(work: &mut Work) -> Result<Vec<(i64, String, AutomationDef)>, Error> {
    let rows: Vec<(i64, String, Value)> = sqlx::query_as(
        "SELECT tbl_id, name, def FROM meta.automation WHERE workspace_id = $1 ORDER BY id",
    )
    .bind(work.workspace)
    .fetch_all(&mut *work.tx)
    .await
    .map_err(internal)?;
    Ok(rows
        .into_iter()
        .filter_map(|(table, name, def)| Some((table, name, decode(&def).ok()?)))
        .collect())
}

/// Whether an automation of `own` names the field `field` of `table`.
fn names(
    def: &AutomationDef,
    own: &Table,
    catalog: &WorkspaceCatalog,
    table: &Table,
    field: i64,
    name: &str,
) -> bool {
    if own.id == table.id
        && def
            .expressions()
            .iter()
            .flatten()
            .any(|e| names_field(e, own, catalog, field))
    {
        return true;
    }
    def.named().iter().any(|n| {
        n.field == name
            && match &n.owner {
                Owner::Own => own.id == table.id,
                Owner::Table(t) => *t == table.internal_name,
                Owner::Through(link) => own
                    .fields
                    .iter()
                    .find(|f| f.internal_name == *link)
                    .and_then(|f| f.link.as_ref())
                    .is_some_and(|l| l.target_tbl_id == table.id),
            }
    })
}

/// The name of an automation that names the field, if one does.
pub(super) async fn naming_field(work: &mut Work, field: i64) -> Result<Option<String>, Error> {
    let catalog = rules::catalog(work).await?;
    let Some((table, name)) = catalog
        .tables()
        .iter()
        .find_map(|t| t.fields.iter().find(|f| f.id == field).map(|f| (t, f)))
        .map(|(t, f)| (t, f.internal_name.clone()))
    else {
        return Ok(None);
    };
    for (own, automation, def) in all(work).await? {
        let Some(own) = catalog.table_by_id(own) else {
            continue;
        };
        if names(&def, own, &catalog, table, field, &name) {
            return Ok(Some(automation));
        }
    }
    Ok(None)
}

/// The name of an automation of another table that names this table, if
/// one does.
pub(super) async fn naming_table(
    work: &mut Work,
    table: i64,
    internal_name: &str,
) -> Result<Option<String>, Error> {
    Ok(all(work)
        .await?
        .into_iter()
        .find(|(own, _, def)| *own != table && def.tables().contains(&internal_name))
        .map(|(_, name, _)| name))
}

pub(super) fn field_used(automation: &str) -> Error {
    Error::new(ErrorKind::Conflict, "field.used_in_automation").param("automation", automation)
}

pub(super) fn table_used(automation: &str) -> Error {
    Error::new(ErrorKind::Conflict, "table.used_in_automation").param("automation", automation)
}

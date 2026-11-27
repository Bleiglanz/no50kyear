// SPDX-License-Identifier: MIT OR Apache-2.0

//! A view as a pivot table (plan 5.2): the values of one field down, of
//! another across, and in each cell the number of records with both, or an
//! aggregate of a field; with the totals of each row and column and of
//! all. Three statements of `Records::groups` — by both fields, by the
//! rows' field, by the columns' field — give the cells and the totals, each
//! counted by the database as it should be (an average of a row is not the
//! average of its cells), with the view's filter and the rules of the table.

use super::chart::{group_value, measure_name, shown, wanted};
use super::*;
use no50kyear_core::catalog::Pivot;

/// The most columns a pivot shows; the rows are limited by the groups.
const COLUMNS_MAX: usize = 40;

/// The pivot of a view that is one, for the page and for the fragment.
pub(super) async fn read(
    grid: &mut Grid<'_>,
    tx: &mut sqlx::PgConnection,
    query: &ViewQuery,
) -> Result<Markup, Error> {
    let pivot: Pivot = grid.def.pivot.clone().unwrap_or_default();
    let readable = grid.records.readable();
    let find = |name: &str| readable.iter().copied().find(|f| f.internal_name == name);
    // A field that is gone, or that this visitor may not read: no pivot for them.
    let (Some(down), Some(across)) = (find(&pivot.rows), find(&pivot.columns)) else {
        return Err(Error::new(ErrorKind::NotFound, "view.not_found"));
    };
    let filter = query.request(&grid.def)?.filter;
    let measure = pivot.measure.as_ref();
    let asked = wanted(measure);
    let by = |fields: &[&Field]| -> Vec<String> {
        fields.iter().map(|f| f.internal_name.clone()).collect()
    };
    let cells = grid
        .records
        .groups(tx, filter.as_ref(), &by(&[down, across]), &asked)
        .await?;
    let rows = grid
        .records
        .groups(tx, filter.as_ref(), &by(&[down]), &asked)
        .await?;
    let columns = grid
        .records
        .groups(tx, filter.as_ref(), &by(&[across]), &asked)
        .await?;
    grid.name_group_links(tx, &[down, across], &cells).await?;
    let l = grid.l();
    let label = |field: &Field, key: &Value| {
        if key.is_null() {
            i18n::t(l, "view.no_value")
        } else {
            grid.text(field, key)
        }
    };
    let row_keys: Vec<&GroupRow> = rows.iter().filter(|g| !g.total).collect();
    let column_keys: Vec<&GroupRow> = columns.iter().filter(|g| !g.total).collect();
    let shown_columns = &column_keys[..column_keys.len().min(COLUMNS_MAX)];
    let cell = |row: &Value, column: &Value| -> String {
        cells
            .iter()
            .find(|g| !g.total && g.keys.first() == Some(row) && g.keys.get(1) == Some(column))
            .map(|g| shown(grid, measure, &group_value(measure, g)).0)
            .unwrap_or_default()
    };
    let total = rows
        .iter()
        .find(|g| g.total)
        .map(|g| shown(grid, measure, &group_value(measure, g)).0)
        .unwrap_or_default();
    let title = format!(
        "{} · {} × {}",
        measure_name(grid, measure),
        down.name,
        across.name
    );
    let empty = Value::Null;
    Ok(html! {
        div #nx-pivot {
            h2.nx-chart-title { (title) }
            @if column_keys.len() > COLUMNS_MAX {
                p.nx-note { (i18n::t_with(l, "pivot.more_columns", &[("count", COLUMNS_MAX.to_string())])) }
            }
            @if row_keys.len() as u64 > no50kyear_records::GROUPS_MAX {
                p.nx-note { (i18n::t_with(l, "pivot.more_rows", &[("count", no50kyear_records::GROUPS_MAX.to_string())])) }
            }
            table.nx-pivot {
                thead {
                    tr {
                        th scope="col" { (down.name) " \\ " (across.name) }
                        @for column in shown_columns {
                            th scope="col" { (label(across, column.keys.first().unwrap_or(&empty))) }
                        }
                        th.nx-pivot-total scope="col" { (i18n::t(l, "pivot.total")) }
                    }
                }
                tbody {
                    @for row in &row_keys {
                        @let key = row.keys.first().unwrap_or(&empty);
                        tr {
                            th scope="row" { (label(down, key)) }
                            @for column in shown_columns {
                                td.nx-num { (cell(key, column.keys.first().unwrap_or(&empty))) }
                            }
                            td.nx-num.nx-pivot-total { (shown(grid, measure, &group_value(measure, row)).0) }
                        }
                    }
                }
                tfoot {
                    tr {
                        th scope="row" { (i18n::t(l, "pivot.total")) }
                        @for column in shown_columns {
                            td.nx-num { (shown(grid, measure, &group_value(measure, column)).0) }
                        }
                        td.nx-num.nx-pivot-total { (total) }
                    }
                }
            }
        }
    })
}

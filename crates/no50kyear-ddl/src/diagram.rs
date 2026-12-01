// SPDX-License-Identifier: MIT OR Apache-2.0

//! The data-model graph of an app (plan 7.6, PROGRESS Q149): where its
//! tables stand, kept as `diagram` in the settings of each table
//! (`meta.tbl.settings`, no migration). Moving a table is no change of
//! structure: it writes no entry in the structure log, only tells the
//! caches that the catalog changed. Tables, fields and relations are made
//! from the graph through the engine like anywhere else.

use no50kyear_auth::Principal;
use no50kyear_catalog::Db;
use no50kyear_catalog::cache::announce_change;
use no50kyear_core::catalog::Spot;
use no50kyear_core::error::{Error, ErrorKind};

use crate::structure::{self, internal};

/// The largest coordinate of the graph; a table placed beyond it is put on
/// the edge.
pub const EDGE: i32 = 20_000;

/// The most tables moved at once.
pub const PLACED_MAX: usize = 500;

/// Puts tables of the app `app` where the graph shows them: (internal name
/// of the table, spot). A table that is not an active table of the app is
/// passed over. Workspace administrators only.
pub async fn place(
    db: &Db,
    who: &Principal,
    workspace: i64,
    app: &str,
    placed: &[(String, Spot)],
) -> Result<(), Error> {
    if placed.len() > PLACED_MAX {
        return Err(Error::new(ErrorKind::TooLarge, "diagram.too_many"));
    }
    let (mut tx, actor) = structure::begin(db, who).await?;
    structure::for_apps(&mut tx, &actor, workspace).await?;
    let app = structure::app_id(&mut tx, workspace, app).await?;
    for (table, spot) in placed {
        let spot = Spot {
            x: spot.x.clamp(0, EDGE),
            y: spot.y.clamp(0, EDGE),
        };
        sqlx::query(
            "UPDATE meta.tbl SET settings = settings || jsonb_build_object('diagram', $4::jsonb) \
             WHERE workspace_id = $1 AND app_id = $2 AND internal_name = $3 AND state = 'active'",
        )
        .bind(workspace)
        .bind(app)
        .bind(table)
        .bind(serde_json::to_value(spot).map_err(Error::internal)?)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    }
    announce_change(&mut tx, workspace)
        .await
        .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(())
}

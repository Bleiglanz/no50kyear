// SPDX-License-Identifier: MIT OR Apache-2.0

//! Per-workspace catalog cache.
//!
//! Correctness does not depend on notifications: every `get` reads the
//! workspace's `structure_rev` in the caller's transaction and reloads when
//! the cached catalog is older. That one row is also the access check — under
//! row-level security a session that is not a member does not see it, so it
//! cannot be handed a catalog that another session cached.
//!
//! `NOTIFY` only drops entries early, so that a process does not keep
//! catalogs of workspaces nobody asks for any more.

use crate::load::{self, LoadError};
use no50kyear_core::catalog::{Locale, WorkspaceCatalog};
use no50kyear_core::{Error, ErrorKind};
use sqlx::postgres::PgListener;
use sqlx::{PgConnection, PgPool};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

/// The channel structure changes are announced on. The payload is a workspace id.
pub const CHANNEL: &str = "no50kyear_catalog";

/// A catalog for a reader of a language, and the same as it was loaded.
pub struct Shown {
    /// Names of tables, fields and views in the reader's language.
    pub shown: Arc<WorkspaceCatalog>,
    /// Names in the workspace's main language: what a form that edits them shows.
    pub plain: Arc<WorkspaceCatalog>,
}

#[derive(Default)]
pub struct CatalogCache {
    entries: RwLock<HashMap<i64, Arc<WorkspaceCatalog>>>,
    /// The catalogs as readers of a language see them, made from `entries`.
    shown: RwLock<HashMap<(i64, Locale), Arc<WorkspaceCatalog>>>,
    loads: AtomicU64,
}

impl CatalogCache {
    pub fn new() -> Arc<CatalogCache> {
        Arc::new(CatalogCache::default())
    }

    /// The catalog of a workspace as the caller's transaction sees it.
    ///
    /// `workspace.not_found` if it does not exist or the session is not a member.
    pub async fn get(
        &self,
        conn: &mut PgConnection,
        workspace_id: i64,
    ) -> Result<Arc<WorkspaceCatalog>, Error> {
        let rev: Option<i64> =
            sqlx::query_scalar("SELECT structure_rev FROM meta.workspace WHERE id = $1")
                .bind(workspace_id)
                .fetch_optional(&mut *conn)
                .await
                .map_err(Error::internal)?;
        let Some(rev) = rev else {
            return Err(not_found(workspace_id));
        };
        if let Some(hit) = self.entries.read().expect("cache lock").get(&workspace_id)
            && hit.workspace.structure_rev == rev
        {
            return Ok(hit.clone());
        }
        let catalog = match load::load(conn, workspace_id).await {
            Ok(Some(c)) => Arc::new(c),
            Ok(None) => return Err(not_found(workspace_id)),
            Err(LoadError::Database(e)) => return Err(Error::internal(e)),
            Err(LoadError::Catalog(e)) => return Err(Error::internal(e)),
        };
        self.loads.fetch_add(1, Ordering::Relaxed);
        let mut entries = self.entries.write().expect("cache lock");
        // A concurrent load may have stored a newer one meanwhile; keep the newer.
        match entries.get(&workspace_id) {
            Some(existing)
                if existing.workspace.structure_rev > catalog.workspace.structure_rev => {}
            _ => {
                entries.insert(workspace_id, catalog.clone());
            }
        }
        Ok(catalog)
    }

    /// The catalog of a workspace for a reader of a language: the names of
    /// tables, fields and views are their translations. The same check as
    /// [`CatalogCache::get`]; for pages, never for what edits names.
    pub async fn get_in(
        &self,
        conn: &mut PgConnection,
        workspace_id: i64,
        locale: Locale,
    ) -> Result<Shown, Error> {
        let catalog = self.get(conn, workspace_id).await?;
        if !catalog.has_names_in(locale) {
            return Ok(Shown {
                shown: catalog.clone(),
                plain: catalog,
            });
        }
        let key = (workspace_id, locale);
        if let Some(hit) = self.shown.read().expect("cache lock").get(&key)
            && hit.workspace.structure_rev == catalog.workspace.structure_rev
        {
            return Ok(Shown {
                shown: hit.clone(),
                plain: catalog,
            });
        }
        let shown = Arc::new(catalog.in_language(locale));
        self.shown
            .write()
            .expect("cache lock")
            .insert(key, shown.clone());
        Ok(Shown {
            shown,
            plain: catalog,
        })
    }

    pub fn evict(&self, workspace_id: i64) {
        self.entries
            .write()
            .expect("cache lock")
            .remove(&workspace_id);
        self.shown
            .write()
            .expect("cache lock")
            .retain(|(workspace, _), _| *workspace != workspace_id);
    }

    pub fn clear(&self) {
        self.entries.write().expect("cache lock").clear();
        self.shown.write().expect("cache lock").clear();
    }

    pub fn contains(&self, workspace_id: i64) -> bool {
        self.entries
            .read()
            .expect("cache lock")
            .contains_key(&workspace_id)
    }

    /// How often a catalog was read from the database since start.
    pub fn loads(&self) -> u64 {
        self.loads.load(Ordering::Relaxed)
    }
}

fn not_found(workspace_id: i64) -> Error {
    Error::new(ErrorKind::NotFound, "workspace.not_found").param("workspace", workspace_id)
}

/// Marks the structure of a workspace as changed, inside the structure-change
/// transaction of the owner: bumps the revision and announces it. The
/// notification is delivered when the transaction commits.
pub async fn announce_change(
    conn: &mut PgConnection,
    workspace_id: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE meta.workspace SET structure_rev = structure_rev + 1 WHERE id = $1")
        .bind(workspace_id)
        .execute(&mut *conn)
        .await?;
    sqlx::query("SELECT pg_notify($1, $2::text)")
        .bind(CHANNEL)
        .bind(workspace_id)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// Starts listening on a connection of its own and evicts what is announced.
/// Returns once `LISTEN` is active; the task runs until it is aborted.
pub async fn listen(
    cache: Arc<CatalogCache>,
    pool: &PgPool,
) -> Result<tokio::task::JoinHandle<()>, sqlx::Error> {
    let mut listener = PgListener::connect_with(pool).await?;
    listener.listen(CHANNEL).await?;
    Ok(tokio::spawn(async move {
        loop {
            match listener.try_recv().await {
                Ok(Some(notification)) => match notification.payload().parse::<i64>() {
                    Ok(id) => cache.evict(id),
                    Err(_) => tracing::warn!(
                        payload = notification.payload(),
                        "unreadable catalog notification"
                    ),
                },
                // The connection was lost and notifications with it; the listener
                // reconnects on the next call. Nothing cached can be trusted to be announced.
                Ok(None) => cache.clear(),
                Err(e) => {
                    tracing::warn!(error = %e, "catalog listener");
                    cache.clear();
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
        }
    }))
}

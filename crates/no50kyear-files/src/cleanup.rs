// SPDX-License-Identifier: MIT OR Apache-2.0

//! Removing files that no record holds.
//!
//! The job `files.cleanup` runs once a night for the whole instance: it
//! has the documents marked that nothing holds (`no50kyear-ddl::documents`),
//! removes their objects and thumbnails from the store, and then their
//! rows. A run that dies in between leaves marked rows, which the next run
//! finishes; nothing a record holds is ever touched.

use std::sync::Arc;

use no50kyear_catalog::Db;
use no50kyear_core::error::Error;
use no50kyear_ddl::documents;
use no50kyear_jobs::{Context, Failure, Job, Outcome};
use object_store::ObjectStoreExt;
use object_store::path::Path;

use crate::{Files, internal};

/// The kind of the cleanup job. No payload, no workspace.
pub const CLEANUP_JOB: &str = "files.cleanup";

impl Files {
    /// Marks what nothing has held for `hours`, and removes from the store
    /// and from the catalog what is marked. Returns how many documents went.
    pub async fn sweep(&self, db: &Db, hours: i32) -> Result<u64, Error> {
        let store = self.store()?;
        documents::mark_unheld(db, hours).await?;
        let mut gone = Vec::new();
        for (id, key) in documents::deleted(db).await? {
            let mut removed = true;
            for object in [key.clone(), format!("{key}.thumb")] {
                match store.delete(&Path::from(object.as_str())).await {
                    Ok(()) | Err(object_store::Error::NotFound { .. }) => {}
                    Err(e) => {
                        // The row stays, so that the next run tries again.
                        tracing::warn!(document = id, error = %e, "a deleted file could not be removed from the store");
                        removed = false;
                    }
                }
            }
            if removed {
                gone.push(id);
            }
        }
        documents::forget(db, &gone).await?;
        Ok(gone.len() as u64)
    }
}

/// The handler of [`CLEANUP_JOB`]. Safe to run any number of times.
pub fn cleanup_job(
    files: Arc<Files>,
) -> impl Fn(Job, Context) -> std::pin::Pin<Box<dyn Future<Output = Outcome> + Send>>
+ Send
+ Sync
+ 'static {
    move |_job, ctx| {
        let files = files.clone();
        Box::pin(async move {
            // Without a store there is nothing that could have been uploaded.
            if !files.available() {
                return Ok(());
            }
            let gone = files
                .sweep(&ctx.db, documents::UNHELD_HOURS)
                .await
                .map_err(|e| {
                    Failure::retry(format!("{} ({:?})", e.code, std::error::Error::source(&e)))
                })?;
            tracing::info!(documents = gone, "files that no record holds removed");
            Ok(())
        })
    }
}

/// Makes sure the nightly schedule of the cleanup exists.
pub async fn ensure_schedule(db: &Db) -> Result<(), Error> {
    documents::ensure_schedule(db.owner(), CLEANUP_JOB)
        .await
        .map_err(internal)
}

// SPDX-License-Identifier: MIT OR Apache-2.0

//! The backup of a workspace as one file: what `no50kyear-ddl::backup`
//! writes of the database, and the content of the workspace's files from
//! the store.

use std::io::Write;

use futures_util::StreamExt;
use no50kyear_catalog::Db;
use no50kyear_core::error::Error;
use no50kyear_ddl::backup::{Scope, StoredDocument, dump_scoped};
use object_store::ObjectStoreExt;
use object_store::path::Path;
use zip::write::SimpleFileOptions;

use crate::{Files, internal};

/// What a backup holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Written {
    /// Documents of the workspace, and how many of them had their content
    /// in the store. A document whose object is gone is in the catalog of
    /// the backup without a file.
    pub documents: usize,
    pub files: usize,
    pub bytes: u64,
}

impl Files {
    /// Writes the backup of a workspace to `path`, which is made new. The
    /// file is complete or it is not there: it is written beside its place
    /// and moved there at the end.
    pub async fn backup(
        &self,
        db: &Db,
        workspace: i64,
        path: &std::path::Path,
    ) -> Result<Written, Error> {
        let partial = path.with_extension("zip.partial");
        let done = self.write_backup(db, workspace, &partial).await;
        match done {
            Ok(written) => {
                std::fs::rename(&partial, path).map_err(internal)?;
                Ok(written)
            }
            Err(e) => {
                let _ = std::fs::remove_file(&partial);
                Err(e)
            }
        }
    }

    async fn write_backup(
        &self,
        db: &Db,
        workspace: i64,
        path: &std::path::Path,
    ) -> Result<Written, Error> {
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir).map_err(internal)?;
        }
        let file = std::fs::File::create(path).map_err(internal)?;
        let mut archive = zip::ZipWriter::new(file);
        let documents: Vec<StoredDocument> =
            dump_scoped(db, workspace, Scope::Workspace, &mut archive).await?;
        let files = self.add_files(&mut archive, &documents).await?;
        let file = archive.finish().map_err(internal)?;
        let bytes = file.metadata().map_err(internal)?.len();
        file.sync_all().map_err(internal)?;
        Ok(Written {
            documents: documents.len(),
            files,
            bytes,
        })
    }

    /// The bundle of an app (plan 7.5) in memory: its definitions and, with
    /// `data`, its records and their files. For an administrator of the
    /// workspace (`no50kyear_ddl::backup::app_scope`).
    pub async fn export_app(
        &self,
        db: &Db,
        who: &no50kyear_auth::Principal,
        workspace: i64,
        app: &str,
        data: bool,
    ) -> Result<Vec<u8>, Error> {
        let scope = no50kyear_ddl::backup::app_scope(db, who, workspace, app, data).await?;
        let mut archive = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let documents = dump_scoped(db, workspace, scope, &mut archive).await?;
        self.add_files(&mut archive, &documents).await?;
        Ok(archive.finish().map_err(internal)?.into_inner())
    }

    /// Adds the content of documents as `files/<id>`; returns how many were in the store.
    async fn add_files<W: Write + std::io::Seek>(
        &self,
        archive: &mut zip::ZipWriter<W>,
        documents: &[StoredDocument],
    ) -> Result<usize, Error> {
        let mut files = 0;
        if let Some(store) = &self.store {
            for document in documents {
                let found = match store.get(&Path::from(document.storage_key.as_str())).await {
                    Ok(found) => found,
                    Err(object_store::Error::NotFound { .. }) => {
                        tracing::warn!(
                            document = document.id,
                            "a file of the workspace is not in the store; the backup has its row only"
                        );
                        continue;
                    }
                    Err(e) => return Err(internal(e)),
                };
                // Pictures and archives do not get smaller; they are stored as they are.
                archive
                    .start_file(
                        format!("files/{}", document.id),
                        SimpleFileOptions::default()
                            .compression_method(zip::CompressionMethod::Stored),
                    )
                    .map_err(internal)?;
                let mut content = found.into_stream();
                while let Some(chunk) = content.next().await {
                    archive
                        .write_all(&chunk.map_err(internal)?)
                        .map_err(internal)?;
                }
                files += 1;
            }
        }
        Ok(files)
    }
}

/// The kind of the job that backs up every workspace. No payload.
pub const BACKUP_JOB: &str = "backup.nightly";

/// Where the backup of a workspace made now goes in a directory:
/// `ws_<id>-<UTC time>.zip`. The names of one workspace sort by time.
pub fn backup_path(dir: &std::path::Path, workspace: i64) -> std::path::PathBuf {
    let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ");
    dir.join(format!("ws_{workspace}-{stamp}.zip"))
}

/// When the backup of a workspace with this file name was made, if the
/// name is one [`backup_path`] gives for that workspace.
fn made_at(name: &str, workspace: i64) -> Option<chrono::DateTime<chrono::Utc>> {
    let stamp = name
        .strip_prefix(&format!("ws_{workspace}-"))?
        .strip_suffix(".zip")?;
    chrono::NaiveDateTime::parse_from_str(stamp, "%Y%m%dT%H%M%SZ")
        .ok()
        .map(|t| t.and_utc())
}

/// A backup of a workspace in the backup directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Backup {
    pub name: String,
    pub made_at: chrono::DateTime<chrono::Utc>,
    pub bytes: u64,
}

/// The backups of a workspace in a directory, the newest first. Only files
/// this module names are listed; a directory that is not there has none.
pub fn backups_of(dir: &std::path::Path, workspace: i64) -> Vec<Backup> {
    let mut found: Vec<Backup> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let name = entry.file_name().into_string().ok()?;
            let made_at = made_at(&name, workspace)?;
            let meta = entry.metadata().ok().filter(|m| m.is_file())?;
            Some(Backup {
                name,
                made_at,
                bytes: meta.len(),
            })
        })
        .collect();
    found.sort_by(|a, b| b.name.cmp(&a.name));
    found
}

/// The path of the backup of a workspace with this name, if the name is
/// one of its backups and the file is there. Nothing else in the
/// directory, and nothing outside it, is ever answered.
pub fn backup_named(
    dir: &std::path::Path,
    workspace: i64,
    name: &str,
) -> Option<std::path::PathBuf> {
    made_at(name, workspace)?;
    let path = dir.join(name);
    path.is_file().then_some(path)
}

/// Removes the backups of a workspace in a directory beyond the newest
/// `keep`. Only files this module names are looked at.
fn prune(dir: &std::path::Path, workspace: i64, keep: usize) -> std::io::Result<usize> {
    let mut found: Vec<std::path::PathBuf> = std::fs::read_dir(dir)?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| {
            path.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|name| made_at(name, workspace).is_some())
        })
        .collect();
    found.sort();
    let surplus = found.len().saturating_sub(keep.max(1));
    for old in &found[..surplus] {
        std::fs::remove_file(old)?;
    }
    Ok(surplus)
}

impl Files {
    /// Backs up every active workspace into `dir` and keeps the newest
    /// `keep` backups of each. A workspace that fails does not stop the
    /// others; the first failure is returned at the end. Returns how many
    /// backups were written.
    pub async fn backup_all(
        &self,
        db: &Db,
        dir: &std::path::Path,
        keep: usize,
    ) -> Result<usize, Error> {
        let workspaces: Vec<i64> =
            sqlx::query_scalar("SELECT id FROM meta.workspace WHERE state = 'active' ORDER BY id")
                .fetch_all(db.owner())
                .await
                .map_err(internal)?;
        let mut written = 0;
        let mut failed = None;
        for workspace in workspaces {
            match self
                .backup(db, workspace, &backup_path(dir, workspace))
                .await
            {
                Ok(_) => {
                    written += 1;
                    if let Err(e) = prune(dir, workspace, keep) {
                        tracing::warn!(workspace, error = %e, "old backups could not be removed");
                    }
                }
                Err(e) => {
                    tracing::error!(workspace, error = ?e, "the backup of a workspace failed");
                    failed.get_or_insert(e);
                }
            }
        }
        match failed {
            Some(e) => Err(e),
            None => Ok(written),
        }
    }
}

/// The handler of [`BACKUP_JOB`]: every workspace into `dir`, the newest
/// `keep` of each kept. Without a directory there is nothing to do, which
/// is said once a night in the log.
pub fn backup_job(
    files: std::sync::Arc<Files>,
    dir: Option<std::path::PathBuf>,
    keep: usize,
) -> impl Fn(
    no50kyear_jobs::Job,
    no50kyear_jobs::Context,
) -> std::pin::Pin<Box<dyn Future<Output = no50kyear_jobs::Outcome> + Send>>
+ Send
+ Sync
+ 'static {
    move |_job, ctx| {
        let (files, dir) = (files.clone(), dir.clone());
        Box::pin(async move {
            let Some(dir) = dir else {
                tracing::warn!(
                    "no backup directory is configured (backup.dir, or server.data_dir): no nightly backup"
                );
                return Ok(());
            };
            let written = files.backup_all(&ctx.db, &dir, keep).await.map_err(|e| {
                no50kyear_jobs::Failure::retry(format!(
                    "{} ({:?})",
                    e.code,
                    std::error::Error::source(&e)
                ))
            })?;
            tracing::info!(workspaces = written, dir = %dir.display(), "nightly backup written");
            Ok(())
        })
    }
}

/// Makes sure the nightly schedule of the backup exists.
pub async fn ensure_backup_schedule(db: &Db) -> Result<(), Error> {
    sqlx::query(
        "INSERT INTO meta.job_schedule (workspace_id, kind, cron, time_zone) VALUES (NULL, $1, '53 2 * * *', 'UTC') \
         ON CONFLICT (kind) WHERE workspace_id IS NULL DO NOTHING",
    )
    .bind(BACKUP_JOB)
    .execute(db.owner())
    .await
    .map_err(internal)?;
    Ok(())
}

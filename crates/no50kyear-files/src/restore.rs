// SPDX-License-Identifier: MIT OR Apache-2.0

//! Restoring a backup as a new workspace: `no50kyear-ddl::restore` builds
//! the workspace and loads its rows; in between, the files of the backup
//! go into the store and get their rows here.

use std::io::Read;

use no50kyear_auth::Principal;
use no50kyear_catalog::Db;
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_ddl::engine::Batch;
use no50kyear_ddl::restore::{
    Loaded, Prepared, imported_app, load, prepare, prepare_app, prepare_replace,
};
use no50kyear_ddl::structure;
use object_store::ObjectStoreExt;
use object_store::path::Path;
use serde_json::Value;
use sqlx::Row;
use uuid::Uuid;

use crate::{Files, internal};

/// What a restore made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Restored {
    pub loaded: Loaded,
    /// Files of the backup that are in the new workspace.
    pub files: usize,
    /// What could not be carried over: `role:<name>` for a custom role
    /// this organization does not have, `file:<name>` for a file whose
    /// content was not in the backup.
    pub notes: Vec<String>,
}

fn hex(text: &str) -> Vec<u8> {
    let digits = text.trim_start_matches("\\x");
    (0..digits.len() / 2)
        .filter_map(|i| u8::from_str_radix(&digits[2 * i..2 * i + 2], 16).ok())
        .collect()
}

impl Files {
    /// Restores the backup at `path` as a new workspace of an
    /// organization that `who` administers; `name` instead of the name the
    /// workspace had. If anything fails, the half-made workspace and its
    /// files are removed again.
    pub async fn restore(
        &self,
        db: &Db,
        who: &Principal,
        path: &std::path::Path,
        organization: i64,
        name: Option<&str>,
    ) -> Result<Restored, Error> {
        let file = std::fs::File::open(path)
            .map_err(|_| Error::new(ErrorKind::NotFound, "restore.no_such_file"))?;
        self.restore_from(db, who, file, organization, name, false)
            .await
    }

    /// Restores an archive that is read from anywhere — a file, or the
    /// bytes of a sample that came with the binary. With `adopt`,
    /// everything in it becomes `who`'s (see `no50kyear-ddl::restore::prepare`).
    pub async fn restore_from<R: Read + std::io::Seek>(
        &self,
        db: &Db,
        who: &Principal,
        content: R,
        organization: i64,
        name: Option<&str>,
        adopt: bool,
    ) -> Result<Restored, Error> {
        let mut archive = zip::ZipArchive::new(content)
            .map_err(|_| Error::new(ErrorKind::BadRequest, "restore.not_a_backup"))?;
        let (prepared, mut batch) =
            prepare(db, who, &mut archive, organization, name, adopt).await?;
        let mut written = Vec::new();
        // Structure, files and rows are one transaction: it is committed
        // here, or dropped with everything in it.
        let done = match self
            .fill(&mut batch, &prepared, &mut archive, &mut written)
            .await
        {
            Ok(restored) => batch.commit().await.map(|()| restored),
            Err(e) => {
                drop(batch);
                Err(e)
            }
        };
        if done.is_err() {
            self.undo(db, who, &prepared, &written).await;
        }
        done
    }

    async fn fill<R: Read + std::io::Seek>(
        &self,
        batch: &mut Batch,
        prepared: &Prepared,
        archive: &mut zip::ZipArchive<R>,
        written: &mut Vec<String>,
    ) -> Result<Restored, Error> {
        let mut notes = prepared.notes.clone();
        let mut documents = Vec::new();
        let folders = no50kyear_ddl::restore::folders(batch.conn(), prepared).await?;
        for row in &prepared.documents {
            let old = row.get("id").and_then(Value::as_i64).unwrap_or(0);
            let name = row
                .get("file_name")
                .and_then(Value::as_str)
                .unwrap_or("file");
            // The content, if the backup has it and there is a store to put it in.
            let mut content = Vec::new();
            let found = match archive.by_name(&format!("files/{old}")) {
                Ok(mut entry) => entry.read_to_end(&mut content).is_ok(),
                Err(_) => false,
            };
            let (true, Some(store)) = (found, &self.store) else {
                notes.push(format!("file:{name}"));
                continue;
            };
            let mut random = [0u8; 32];
            rand::fill(&mut random);
            let key = format!(
                "ws_{}/{}",
                prepared.workspace,
                random
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>()
            );
            store
                .put(
                    &Path::from(key.as_str()),
                    bytes::Bytes::from(content).into(),
                )
                .await
                .map_err(internal)?;
            written.push(key.clone());
            let author = row
                .get("created_by")
                .and_then(Value::as_str)
                .and_then(|id| id.parse::<Uuid>().ok())
                .and_then(|old| {
                    prepared
                        .users
                        .iter()
                        .find(|(o, _)| *o == old)
                        .map(|(_, new)| *new)
                });
            let made = sqlx::query(
                "INSERT INTO meta.document (workspace_id, sha256, size_bytes, content_type, file_name, storage_key, state, created_by, created_at, \
                                            folder_id, text_content) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, coalesce($9::timestamptz, now()), $10, $11) RETURNING id",
            )
            .bind(prepared.workspace)
            .bind(hex(row.get("sha256").and_then(Value::as_str).unwrap_or("")))
            .bind(row.get("size_bytes").and_then(Value::as_i64).unwrap_or(0))
            .bind(row.get("content_type").and_then(Value::as_str).unwrap_or("application/octet-stream"))
            .bind(name)
            .bind(&key)
            .bind(row.get("state").and_then(Value::as_str).unwrap_or("attached"))
            .bind(author)
            .bind(row.get("created_at").and_then(Value::as_str))
            .bind(
                row.get("folder_id")
                    .and_then(Value::as_i64)
                    .and_then(|old| folders.iter().find(|(o, _)| *o == old).map(|(_, n)| *n)),
            )
            .bind(row.get("text_content").and_then(Value::as_str))
            .fetch_one(&mut *batch.conn())
            .await
            .map_err(internal)?;
            let id: i64 = made.get("id");
            // A file whose text was never read (a backup made before the job
            // ran, or before 0.7) gets it read now, as its uploader.
            let kind = row
                .get("content_type")
                .and_then(Value::as_str)
                .unwrap_or("");
            let unread = row.get("text_content").is_none_or(Value::is_null);
            if unread && crate::text::readable(kind) {
                let job = no50kyear_jobs::NewJob::new(
                    Some(prepared.workspace),
                    crate::TEXT_JOB,
                    serde_json::json!({ "document": id }),
                )
                .key(format!("text-{id}"));
                no50kyear_jobs::enqueue(&mut *batch.conn(), &job)
                    .await
                    .map_err(internal)?;
            }
            documents.push((old, id));
        }
        let loaded = load(batch, prepared, archive, &documents).await?;
        Ok(Restored {
            loaded,
            files: documents.len(),
            notes,
        })
    }

    /// Puts the backup at `path` in the place of what a workspace holds
    /// (see `no50kyear-ddl::restore::prepare_replace`): the workspace keeps
    /// its number, members and keys. All of it or nothing — if anything
    /// fails the workspace is what it was.
    pub async fn restore_over(
        &self,
        db: &Db,
        who: &Principal,
        path: &std::path::Path,
        workspace: i64,
    ) -> Result<Restored, Error> {
        let file = std::fs::File::open(path)
            .map_err(|_| Error::new(ErrorKind::NotFound, "restore.no_such_file"))?;
        let mut archive = zip::ZipArchive::new(file)
            .map_err(|_| Error::new(ErrorKind::BadRequest, "restore.not_a_backup"))?;
        let (prepared, mut batch) = prepare_replace(db, who, &mut archive, workspace).await?;
        let mut written = Vec::new();
        let done = match self
            .fill(&mut batch, &prepared, &mut archive, &mut written)
            .await
        {
            Ok(restored) => batch.commit().await.map(|()| restored),
            Err(e) => {
                drop(batch);
                Err(e)
            }
        };
        if let Some(store) = &self.store {
            // What was written for a restore that did not happen, or what
            // the workspace held before one that did. A file that stays is
            // only space: no row names it.
            let gone = if done.is_ok() {
                &prepared.replaced
            } else {
                &written
            };
            for key in gone {
                let _ = store.delete(&Path::from(key.as_str())).await;
            }
        }
        done
    }

    /// Imports the bundle of an app (plan 7.5) into a workspace that `who`
    /// administers, as a new app (see `no50kyear-ddl::restore::prepare_app`);
    /// `name` instead of the bundle's; without `records`, the definitions
    /// alone. Returns what was made and the
    /// internal name of the new app. All of it or nothing.
    pub async fn import_app<R: Read + std::io::Seek>(
        &self,
        db: &Db,
        who: &Principal,
        content: R,
        workspace: i64,
        name: Option<&str>,
        records: bool,
    ) -> Result<(Restored, String), Error> {
        let mut archive = zip::ZipArchive::new(content)
            .map_err(|_| Error::new(ErrorKind::BadRequest, "bundle.not_an_app"))?;
        let (prepared, mut batch) =
            prepare_app(db, who, &mut archive, workspace, name, records).await?;
        let app = imported_app(&prepared).to_string();
        let mut written = Vec::new();
        let done = match self
            .fill(&mut batch, &prepared, &mut archive, &mut written)
            .await
        {
            Ok(restored) => batch.commit().await.map(|()| (restored, app)),
            Err(e) => {
                drop(batch);
                Err(e)
            }
        };
        if done.is_err()
            && let Some(store) = &self.store
        {
            for key in &written {
                let _ = store.delete(&Path::from(key.as_str())).await;
            }
        }
        done
    }

    /// Takes a workspace that could not be filled away again. What cannot
    /// be removed is said in the log: an empty workspace someone has to
    /// delete is better than an error that hides the first one.
    async fn undo(&self, db: &Db, who: &Principal, prepared: &Prepared, written: &[String]) {
        if let Some(store) = &self.store {
            for key in written {
                let _ = store.delete(&Path::from(key.as_str())).await;
            }
        }
        let removed = async {
            let name: String =
                sqlx::query_scalar("SELECT internal_name::text FROM meta.workspace WHERE id = $1")
                    .bind(prepared.workspace)
                    .fetch_one(db.owner())
                    .await
                    .map_err(internal)?;
            structure::archive_workspace(db, who, prepared.workspace, true).await?;
            structure::delete_workspace(db, who, prepared.workspace, &name).await
        }
        .await;
        if let Err(e) = removed {
            tracing::error!(workspace = prepared.workspace, error = ?e, "a workspace that a failed restore left behind could not be removed");
        }
    }
}

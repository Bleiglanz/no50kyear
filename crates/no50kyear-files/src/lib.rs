// SPDX-License-Identifier: MIT OR Apache-2.0

//! Blob store and thumbnails.
//!
//! A file is one row of `meta.document` and one object in the store. The
//! row is written and read on the caller's request transaction, so
//! row-level security decides who sees it at all (the members of the
//! workspace); who may download it is checked here on top of that. The
//! bytes are never in PostgreSQL.
//!
//! The object's key is random (`ws_<n>/<64 hex digits>`): nothing of the
//! name a user gave reaches the store, and two uploads never meet. The
//! SHA-256 of the content is in the row.

pub mod backup;
mod cleanup;
pub mod restore;
mod text;
mod thumbnail;

pub use cleanup::{CLEANUP_JOB, cleanup_job, ensure_schedule};
pub use text::{TEXT_JOB, text_job};
pub use thumbnail::{THUMBNAIL_JOB, thumbnail_job};

use std::sync::Arc;

use bytes::Bytes;
use chrono::{DateTime, Utc};
use futures_util::stream::BoxStream;
use futures_util::{Stream, StreamExt};
use no50kyear_core::error::{Error, ErrorKind};
use object_store::path::Path;
use object_store::{ObjectStore, ObjectStoreExt, WriteMultipart};
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, Row};
use uuid::Uuid;

/// The longest name a file keeps, in characters.
const NAME_MAX: usize = 200;
/// How much of a file is looked at to tell what it is.
const SNIFFED: usize = 8192;
/// An upload is read while its request holds a database connection: a
/// body that stops coming for this long, or takes longer than
/// [`UPLOAD_TIME_MAX`] in all, ends the upload, so slow senders cannot keep
/// the connections of the pool (PROGRESS Q159 c).
pub const UPLOAD_IDLE: std::time::Duration = std::time::Duration::from_secs(30);
pub const UPLOAD_TIME_MAX: std::time::Duration = std::time::Duration::from_secs(15 * 60);

/// Whether this build can keep files in an S3 bucket (the cargo feature `s3`).
pub const S3: bool = cfg!(feature = "s3");

/// The store, and how large a file may be.
pub struct Files {
    store: Option<Arc<dyn ObjectStore>>,
    max_bytes: u64,
    /// [`UPLOAD_IDLE`]; shorter in tests.
    idle: std::time::Duration,
    /// `files.scan_command`, split at spaces: checks every upload.
    scan: Option<Arc<Vec<String>>>,
}

/// One stored file as its row describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Document {
    pub id: i64,
    pub workspace_id: i64,
    pub sha256: Vec<u8>,
    pub size_bytes: i64,
    /// What the content is, as found by looking at it — never what the
    /// upload said it is.
    pub content_type: String,
    pub file_name: String,
    /// `uploaded` (not attached to a record yet) or `attached`.
    pub state: String,
    pub created_by: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    /// Whether a small picture of the file is in the store.
    pub thumbnail: bool,
    storage_key: String,
}

impl Document {
    /// Whether a browser may show the file in place. Everything else is
    /// offered for saving: a page or a script someone uploaded must never
    /// run with the address of this instance.
    pub fn shown_inline(&self) -> bool {
        matches!(
            self.content_type.as_str(),
            "image/png" | "image/jpeg" | "image/gif" | "image/webp" | "application/pdf"
        )
    }
}

/// What [`Files::find`] found.
pub enum Found {
    /// The caller may have the file whatever holds it: they uploaded it,
    /// or they administer the workspace.
    Granted(Document),
    /// The caller is a member of the workspace and nothing more is known:
    /// they may have the file if a record they can read holds it. Only
    /// the record service can say (`no50kyear_records::files::held`).
    IfHeld(Pending),
}

/// A document that is not given out yet.
pub struct Pending(Document);

impl Pending {
    /// The number of the document, to ask the records about.
    pub fn id(&self) -> i64 {
        self.0.id
    }

    /// The document, if a record the caller can read holds it; else the
    /// answer every other caller gets.
    pub fn grant(self, held: bool) -> Result<Document, Error> {
        if held { Ok(self.0) } else { Err(not_found()) }
    }
}

fn internal(e: impl std::error::Error + Send + Sync + 'static) -> Error {
    Error::internal(e)
}

fn not_found() -> Error {
    Error::new(ErrorKind::NotFound, "file.not_found")
}

/// The name a file keeps: its last path component without control
/// characters, not longer than [`NAME_MAX`] (the extension survives).
pub fn clean_name(given: &str) -> String {
    let last = given.rsplit(['/', '\\']).next().unwrap_or("");
    let name: String = last.chars().filter(|c| !c.is_control()).collect();
    let name = name.trim().trim_matches('.').trim();
    if name.is_empty() {
        return "file".to_string();
    }
    if name.chars().count() <= NAME_MAX {
        return name.to_string();
    }
    match name.rsplit_once('.') {
        Some((stem, extension)) if extension.chars().count() <= 10 && !stem.is_empty() => {
            let keep = NAME_MAX - extension.chars().count() - 1;
            format!(
                "{}.{extension}",
                stem.chars().take(keep).collect::<String>()
            )
        }
        _ => name.chars().take(NAME_MAX).collect(),
    }
}

/// What a file is: by its first bytes where they tell, else by the
/// extension of its name, else unknown.
pub fn content_type(head: &[u8], name: &str) -> String {
    if let Some(kind) = infer::get(head) {
        return kind.mime_type().to_string();
    }
    mime_guess::from_path(name)
        .first_raw()
        .unwrap_or("application/octet-stream")
        .to_string()
}

/// How long the scanner of an upload may take.
const SCAN_TIME_MAX: std::time::Duration = std::time::Duration::from_secs(120);

/// Hands a stored upload to the scanner on its standard input. Exit 0 is
/// clean, 1 is refused (`file.refused_by_scan`); anything else — another
/// code, no such program, too long — refuses the file as well
/// (`file.scan_failed`): an upload is never let through unchecked.
async fn scan(store: &dyn ObjectStore, path: &Path, command: &[String]) -> Result<(), Error> {
    use tokio::io::AsyncWriteExt;
    let failed = || Error::new(ErrorKind::Busy, "file.scan_failed");
    let mut child = tokio::process::Command::new(&command[0])
        .args(&command[1..])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| {
            tracing::error!(error = %e, program = %command[0], "the scanner of uploads cannot be started");
            failed()
        })?;
    let checked = async {
        let mut input = child.stdin.take().ok_or_else(failed)?;
        let mut content = store.get(path).await.map_err(internal)?.into_stream();
        while let Some(part) = content.next().await {
            // A scanner may stop reading once it has decided.
            if input.write_all(&part.map_err(internal)?).await.is_err() {
                break;
            }
        }
        drop(input);
        child.wait().await.map_err(|_| failed())
    };
    match tokio::time::timeout(SCAN_TIME_MAX, checked).await {
        Ok(Ok(status)) if status.success() => Ok(()),
        Ok(Ok(status)) if status.code() == Some(1) => {
            tracing::warn!(path = %path, "an upload was refused by the scanner");
            Err(Error::new(ErrorKind::NotValid, "file.refused_by_scan"))
        }
        Ok(Ok(status)) => {
            tracing::error!(status = %status, "the scanner of uploads failed");
            Err(failed())
        }
        Ok(Err(e)) => Err(e),
        Err(_) => {
            tracing::error!("the scanner of uploads took too long");
            Err(failed())
        }
    }
}

impl Files {
    /// No store: uploads are refused, nothing can be read.
    pub fn none(max_bytes: u64) -> Files {
        Files {
            store: None,
            max_bytes,
            idle: UPLOAD_IDLE,
            scan: None,
        }
    }

    /// Files in a directory of this machine, which is made if it is not
    /// there. The error is for the operator, in English.
    pub fn directory(dir: &str, max_bytes: u64) -> Result<Files, String> {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("files.dir: {dir} cannot be created: {e}"))?;
        let store = object_store::local::LocalFileSystem::new_with_prefix(dir)
            .map_err(|e| format!("files.dir: {dir}: {e}"))?;
        Ok(Files {
            store: Some(Arc::new(store)),
            max_bytes,
            idle: UPLOAD_IDLE,
            scan: None,
        })
    }

    /// Files in a bucket of an S3-compatible service. Nothing is asked of
    /// the service here; a wrong address or key shows at the first upload
    /// (and in `no50kyear doctor`, which calls [`Files::check`]).
    #[cfg(feature = "s3")]
    pub fn s3(config: &no50kyear_core::config::S3, max_bytes: u64) -> Result<Files, String> {
        // TLS as for the database: rustls with ring. Whoever came first has
        // named the provider of the process already; that is fine.
        let _ = rustls::crypto::ring::default_provider().install_default();
        let mut builder = object_store::aws::AmazonS3Builder::new()
            .with_bucket_name(&config.bucket)
            .with_region(&config.region)
            .with_access_key_id(&config.access_key)
            .with_secret_access_key(config.secret_key.expose());
        if let Some(endpoint) = &config.endpoint {
            builder = builder
                .with_endpoint(endpoint)
                .with_virtual_hosted_style_request(false)
                .with_allow_http(endpoint.starts_with("http://"));
        }
        let store = builder.build().map_err(|e| format!("files.s3_*: {e}"))?;
        Ok(Files {
            store: Some(Arc::new(store)),
            max_bytes,
            idle: UPLOAD_IDLE,
            scan: None,
        })
    }

    /// A build without the feature `s3` has no S3 client: a configuration
    /// that names a bucket is refused, in words for the operator.
    #[cfg(not(feature = "s3"))]
    pub fn s3(_config: &no50kyear_core::config::S3, _max_bytes: u64) -> Result<Files, String> {
        Err(
            "a bucket is configured (files.s3_bucket, NO50KYEAR_S3_BUCKET), but this build has no S3 support: \
             build with `--features s3`, or keep the files in a directory (files.dir)"
                .into(),
        )
    }

    /// Whether the store can be written to and read from: puts a small
    /// object there and takes it away again. The error is for the operator.
    pub async fn check(&self) -> Result<(), String> {
        let Some(store) = &self.store else {
            return Err("no file store is configured".into());
        };
        let mut random = [0u8; 8];
        rand::fill(&mut random);
        let path = Path::from(format!(
            "check-{}",
            random
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        ));
        store
            .put(&path, Bytes::from_static(b"no50kyear").into())
            .await
            .map_err(|e| format!("cannot write: {e}"))?;
        let read = store
            .get(&path)
            .await
            .map_err(|e| format!("cannot read: {e}"))?
            .bytes()
            .await
            .map_err(|e| format!("cannot read: {e}"))?;
        store
            .delete(&path)
            .await
            .map_err(|e| format!("cannot delete: {e}"))?;
        if read.as_ref() == b"no50kyear" {
            Ok(())
        } else {
            Err("what was read is not what was written".into())
        }
    }

    /// The same store, with every upload checked by `command`
    /// (`files.scan_command`).
    pub fn with_scan(mut self, command: Option<&str>) -> Files {
        self.scan = command
            .map(|c| c.split_whitespace().map(str::to_string).collect::<Vec<_>>())
            .filter(|parts| !parts.is_empty())
            .map(Arc::new);
        self
    }

    /// The same store, ending uploads that stop coming for `idle`.
    pub fn with_upload_idle(mut self, idle: std::time::Duration) -> Files {
        self.idle = idle;
        self
    }

    /// Files in memory, gone with the process: for tests.
    pub fn memory(max_bytes: u64) -> Files {
        Files {
            store: Some(Arc::new(object_store::memory::InMemory::new())),
            max_bytes,
            idle: UPLOAD_IDLE,
            scan: None,
        }
    }

    pub fn max_bytes(&self) -> u64 {
        self.max_bytes
    }

    /// Whether there is a store at all.
    pub fn available(&self) -> bool {
        self.store.is_some()
    }

    fn store(&self) -> Result<&Arc<dyn ObjectStore>, Error> {
        self.store
            .as_ref()
            .ok_or_else(|| Error::new(ErrorKind::Conflict, "file.no_store"))
    }

    /// Stores a file of a workspace the caller is a member of. `conn` is
    /// the caller's request transaction; the row is theirs
    /// (`created_by`), in the state `uploaded` until a record holds it.
    ///
    /// The body is read as it comes and never held as a whole; one byte
    /// over the limit ends the upload and leaves nothing behind.
    pub async fn upload<S, E>(
        &self,
        conn: &mut PgConnection,
        workspace: i64,
        file_name: &str,
        mut body: S,
    ) -> Result<Document, Error>
    where
        S: Stream<Item = Result<Bytes, E>> + Unpin,
    {
        let store = self.store()?;
        let member: bool = sqlx::query_scalar("SELECT $1 = ANY (meta.ctx_workspaces())")
            .bind(workspace)
            .fetch_one(&mut *conn)
            .await
            .map_err(internal)?;
        if !member {
            return Err(Error::new(ErrorKind::NotFound, "workspace.not_found")
                .param("workspace", workspace));
        }
        let name = clean_name(file_name);
        let mut random = [0u8; 32];
        rand::fill(&mut random);
        let key = format!(
            "ws_{workspace}/{}",
            random
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        );
        let path = Path::from(key.as_str());

        let upload = store.put_multipart(&path).await.map_err(internal)?;
        let mut writer = WriteMultipart::new(upload);
        let mut hasher = Sha256::new();
        let mut head: Vec<u8> = Vec::new();
        let mut size: u64 = 0;
        let mut problem = None;
        let started = std::time::Instant::now();
        loop {
            let chunk = match tokio::time::timeout(self.idle, body.next()).await {
                Ok(Some(chunk)) if started.elapsed() <= UPLOAD_TIME_MAX => chunk,
                Ok(None) => break,
                _ => {
                    problem = Some(Error::new(ErrorKind::BadRequest, "file.incomplete"));
                    break;
                }
            };
            let Ok(chunk) = chunk else {
                // The connection ended before the file did.
                problem = Some(Error::new(ErrorKind::BadRequest, "file.incomplete"));
                break;
            };
            size += chunk.len() as u64;
            if size > self.max_bytes {
                problem = Some(
                    Error::new(ErrorKind::TooLarge, "file.too_large")
                        .param("max", self.max_bytes / (1024 * 1024)),
                );
                break;
            }
            if head.len() < SNIFFED {
                let take = (SNIFFED - head.len()).min(chunk.len());
                head.extend_from_slice(&chunk[..take]);
            }
            hasher.update(&chunk);
            if let Err(e) = writer.wait_for_capacity(4).await {
                problem = Some(internal(e));
                break;
            }
            writer.put(chunk);
        }
        if problem.is_none() && size == 0 {
            problem = Some(Error::new(ErrorKind::BadRequest, "file.empty"));
        }
        if let Some(problem) = problem {
            if let Err(e) = writer.abort().await {
                tracing::warn!(error = %e, "an abandoned upload could not be removed from the store");
            }
            return Err(problem);
        }
        writer.finish().await.map_err(internal)?;
        if let Some(command) = &self.scan
            && let Err(refused) = scan(store.as_ref(), &path, command).await
        {
            if let Err(e) = store.delete(&path).await {
                tracing::warn!(error = %e, "a refused upload could not be removed from the store");
            }
            return Err(refused);
        }

        let kind = content_type(&head, &name);
        let sha256 = hasher.finalize().to_vec();
        let row = sqlx::query(
            "INSERT INTO meta.document (workspace_id, sha256, size_bytes, content_type, file_name, storage_key, created_by) \
             VALUES ($1, $2, $3, $4, $5, $6, meta.ctx_user()) \
             RETURNING id, state, created_by, created_at",
        )
        .bind(workspace)
        .bind(&sha256)
        .bind(size as i64)
        .bind(&kind)
        .bind(&name)
        .bind(&key)
        .fetch_one(&mut *conn)
        .await;
        let row = match row {
            Ok(row) => row,
            Err(e) => {
                // No row, so nothing would ever find the object again.
                if let Err(e) = store.delete(&path).await {
                    tracing::warn!(error = %e, "a file without a row could not be removed from the store");
                }
                return Err(internal(e));
            }
        };
        let document = Document {
            id: row.get("id"),
            workspace_id: workspace,
            sha256,
            size_bytes: size as i64,
            content_type: kind,
            file_name: name,
            state: row.get("state"),
            created_by: row.get("created_by"),
            created_at: row.get("created_at"),
            thumbnail: false,
            storage_key: key,
        };
        // A picture gets a small one made of it, by a job that runs as the
        // uploader once this transaction is through.
        if thumbnail::wanted(&document) {
            let job = no50kyear_jobs::NewJob::new(
                Some(workspace),
                THUMBNAIL_JOB,
                serde_json::json!({ "document": document.id }),
            )
            .key(format!("document-{}", document.id));
            no50kyear_jobs::enqueue(conn, &job)
                .await
                .map_err(internal)?;
        }
        // Text to find, for the search of the documents area (plan 7.4).
        if text::wanted(&document) {
            let job = no50kyear_jobs::NewJob::new(
                Some(workspace),
                TEXT_JOB,
                serde_json::json!({ "document": document.id }),
            )
            .key(format!("text-{}", document.id));
            no50kyear_jobs::enqueue(conn, &job)
                .await
                .map_err(internal)?;
        }
        Ok(document)
    }

    /// A file the caller may download, or might: `file.not_found` for
    /// every other, whether it exists or not.
    ///
    /// Row-level security shows the row to the members of the workspace.
    /// On top of that, a file is for whoever uploaded it, for the
    /// administrators of the workspace, and for those who can read a
    /// record that holds it — which is left to the caller of this
    /// function to find out ([`Found::IfHeld`]).
    pub async fn find(
        &self,
        conn: &mut PgConnection,
        workspace: i64,
        id: i64,
    ) -> Result<Found, Error> {
        let row = sqlx::query(
            "SELECT d.id, d.workspace_id, d.sha256, d.size_bytes, d.content_type, d.file_name, d.state, \
                    d.created_by, d.created_at, d.storage_key, d.thumbnail, \
                    coalesce(d.created_by = meta.ctx_user(), false) AS own, \
                    d.workspace_id = ANY (meta.ctx_admin_workspaces()) AS admin \
             FROM meta.document d WHERE d.workspace_id = $1 AND d.id = $2 AND d.state <> 'deleted'",
        )
        .bind(workspace)
        .bind(id)
        .fetch_optional(&mut *conn)
        .await
        .map_err(internal)?
        .ok_or_else(not_found)?;
        let direct = row.get::<bool, _>("own") || row.get::<bool, _>("admin");
        let document = Document {
            id: row.get("id"),
            workspace_id: row.get("workspace_id"),
            sha256: row.get("sha256"),
            size_bytes: row.get("size_bytes"),
            content_type: row.get("content_type"),
            file_name: row.get("file_name"),
            state: row.get("state"),
            created_by: row.get("created_by"),
            created_at: row.get("created_at"),
            thumbnail: row.get("thumbnail"),
            storage_key: row.get("storage_key"),
        };
        Ok(if direct {
            Found::Granted(document)
        } else {
            Found::IfHeld(Pending(document))
        })
    }

    /// The file of a link of the documents area (plan 7.4), by its token,
    /// while the link is valid — asked of `meta.shared_document`, which
    /// needs no session; `file.not_found` for any other token.
    pub async fn shared(&self, conn: &mut PgConnection, token: &str) -> Result<Document, Error> {
        let sha = no50kyear_auth::token::hash(token);
        let row = sqlx::query(
            "SELECT workspace_id, id, sha256, size_bytes, content_type, file_name, storage_key, created_at \
             FROM meta.shared_document($1)",
        )
        .bind(sha.as_slice())
        .fetch_optional(conn)
        .await
        .map_err(internal)?
        .ok_or_else(not_found)?;
        Ok(Document {
            id: row.get("id"),
            workspace_id: row.get("workspace_id"),
            sha256: row.get("sha256"),
            size_bytes: row.get("size_bytes"),
            content_type: row.get("content_type"),
            file_name: row.get("file_name"),
            state: "attached".into(),
            created_by: None,
            created_at: row.get("created_at"),
            thumbnail: false,
            storage_key: row.get("storage_key"),
        })
    }

    /// The keys of everything in the store, in no order. For the sweep
    /// that removes what no row knows, and for tests.
    pub async fn keys(&self) -> Result<Vec<String>, Error> {
        let store = self.store()?;
        let mut listed = store.list(None);
        let mut keys = Vec::new();
        while let Some(object) = listed.next().await {
            keys.push(object.map_err(internal)?.location.to_string());
        }
        Ok(keys)
    }

    /// The content of a file, as it comes from the store. Only for a
    /// document that [`Files::find`] granted to this caller.
    pub async fn read(
        &self,
        document: &Document,
    ) -> Result<BoxStream<'static, Result<Bytes, std::io::Error>>, Error> {
        let store = self.store()?;
        let found = store
            .get(&Path::from(document.storage_key.as_str()))
            .await
            .map_err(internal)?;
        Ok(found
            .into_stream()
            .map(|chunk| chunk.map_err(std::io::Error::other))
            .boxed())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_loses_its_path_and_keeps_its_extension() {
        assert_eq!(
            clean_name("C:\\Users\\a\\Bericht 2026.pdf"),
            "Bericht 2026.pdf"
        );
        assert_eq!(clean_name("../../etc/passwd"), "passwd");
        assert_eq!(clean_name("a\r\nb\u{0}.txt"), "ab.txt");
        assert_eq!(clean_name(""), "file");
        assert_eq!(clean_name(".."), "file");
        assert_eq!(clean_name("dir/"), "file");
        let long = format!("{}.jpeg", "ä".repeat(300));
        let kept = clean_name(&long);
        assert_eq!(kept.chars().count(), NAME_MAX);
        assert!(kept.ends_with(".jpeg"));
    }

    #[test]
    fn the_content_says_what_a_file_is_before_its_name_does() {
        let png = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0];
        assert_eq!(content_type(&png, "holiday.txt"), "image/png");
        assert_eq!(content_type(b"%PDF-1.7\n", "x"), "application/pdf");
        assert_eq!(content_type(b"a,b\n1,2\n", "list.csv"), "text/csv");
        assert_eq!(content_type(b"<html>", "page.html"), "text/html");
        assert_eq!(
            content_type(b"\x01\x02", "thing"),
            "application/octet-stream"
        );
    }
}

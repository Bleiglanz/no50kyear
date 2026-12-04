// SPDX-License-Identifier: MIT OR Apache-2.0

//! The text in a file, for the search of the documents area (plan 7.4):
//! the job `file.text`, put in the queue when a file is uploaded, reads
//! plain text and the text of a PDF (lopdf) and keeps up to [`TEXT_MAX`]
//! bytes of it in `meta.document.text_content`. Nothing else reads that
//! column but the search, which shows only files the visitor may have.

use crate::{Document, Files, Found};
use futures_util::StreamExt;
use no50kyear_core::error::ErrorKind;
use no50kyear_jobs::{Context, Failure, Job, Outcome};
use std::sync::Arc;

/// The kind of job that finds the text of a file.
pub const TEXT_JOB: &str = "file.text";
/// The most text kept of one file, in bytes.
pub const TEXT_MAX: usize = 1024 * 1024;
/// The largest PDF read for its text, in bytes; a larger one is searched
/// by its name only.
const PDF_MAX: i64 = 20 * 1024 * 1024;

/// Whether a file may have text to find.
pub(crate) fn wanted(document: &Document) -> bool {
    plain(&document.content_type) || pdf(document)
}

/// Whether a file of this kind may have text to find, whatever its size.
pub(crate) fn readable(kind: &str) -> bool {
    plain(kind) || kind == "application/pdf"
}

/// Most a PDF may unpack while it is loaded, and per page while its text is
/// read.
const PDF_UNPACKED_MAX: usize = 64 * 1024 * 1024;
const PDF_PAGE_MAX: usize = 16 * 1024 * 1024;

fn plain(kind: &str) -> bool {
    kind.starts_with("text/") || matches!(kind, "application/json" | "application/xml")
}

fn pdf(document: &Document) -> bool {
    document.content_type == "application/pdf" && document.size_bytes <= PDF_MAX
}

/// At most `most` bytes of `text`, cut where a character ends.
fn cut(mut text: String, most: usize) -> String {
    if text.len() > most {
        let mut end = most;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    text
}

/// The text of a file's content; empty if there is none to find.
pub fn extract(content_type: &str, content: &[u8]) -> String {
    let text = if plain(content_type) {
        String::from_utf8_lossy(&content[..content.len().min(TEXT_MAX)]).into_owned()
    } else if content_type == "application/pdf" {
        // A small stream can inflate to gigabytes: loading and every page
        // have a limit of what they unpack (PROGRESS Q159 c). A page beyond
        // it gives no text, the others still do.
        let options = lopdf::LoadOptions::with_max_decompressed_size(PDF_UNPACKED_MAX);
        match lopdf::Document::load_mem_with_options(content, options) {
            Ok(doc) => {
                let mut text = String::new();
                for page in doc.get_pages().keys() {
                    if let Ok(found) = doc.extract_text_with_limit(&[*page], PDF_PAGE_MAX) {
                        text.push_str(&found);
                    }
                    if text.len() >= TEXT_MAX {
                        break;
                    }
                }
                text
            }
            Err(_) => String::new(),
        }
    } else {
        String::new()
    };
    // NUL cannot be stored in a text column.
    cut(text.replace('\0', ""), TEXT_MAX)
}

/// The handler of [`TEXT_JOB`]. It can run twice: the text is written
/// again.
pub fn text_job(
    files: Arc<Files>,
) -> impl Fn(Job, Context) -> std::pin::Pin<Box<dyn Future<Output = Outcome> + Send>>
+ Send
+ Sync
+ 'static {
    move |job, ctx| {
        let files = files.clone();
        Box::pin(async move { run(&files, job, ctx).await })
    }
}

async fn run(files: &Files, job: Job, ctx: Context) -> Outcome {
    let (Some(workspace), Some(id)) = (job.workspace_id, job.payload["document"].as_i64()) else {
        return Err(Failure::permanent(
            "a text job needs a workspace and a document",
        ));
    };
    if !files.available() {
        return Err(Failure::permanent(
            "this process has no file store (files.dir); it cannot read files",
        ));
    }
    // As the uploader, like the thumbnail.
    let mut tx = ctx.begin().await?;
    let document = match files.find(&mut tx, workspace, id).await {
        Ok(Found::Granted(document)) => document,
        Ok(Found::IfHeld(_)) => return Ok(()),
        Err(e) if e.kind == ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(Failure::retry(format!("{e:?}"))),
    };
    drop(tx);
    let mut stream = files
        .read(&document)
        .await
        .map_err(|e| Failure::retry(format!("{e:?}")))?;
    let mut content = Vec::new();
    while let Some(part) = stream.next().await {
        content.extend_from_slice(&part.map_err(|e| Failure::retry(format!("{e:?}")))?);
        if content.len() as i64 > PDF_MAX {
            break;
        }
    }
    let kind = document.content_type.clone();
    // A PDF is taken apart outside the runtime's threads.
    let text = tokio::task::spawn_blocking(move || extract(&kind, &content))
        .await
        .map_err(Failure::retry)?;
    let mut tx = ctx.begin().await?;
    sqlx::query("UPDATE meta.document SET text_content = $3 WHERE workspace_id = $1 AND id = $2")
        .bind(workspace)
        .bind(id)
        .bind(&text)
        .execute(&mut *tx)
        .await
        .map_err(Failure::retry)?;
    tx.commit().await.map_err(Failure::retry)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_found_in_plain_files_and_cut_where_a_character_ends() {
        assert_eq!(extract("text/plain", b"Hex bolt\0 M8"), "Hex bolt M8");
        assert_eq!(extract("image/png", b"\x89PNG"), "");
        assert_eq!(extract("application/pdf", b"not a pdf"), "");
        assert_eq!(cut("äöü".into(), 3), "ä");
    }

    /// A page whose content unpacks to more than a page may is left out;
    /// the other pages give their text (PROGRESS Q159 c).
    #[test]
    fn a_page_that_unpacks_to_too_much_gives_no_text() {
        use lopdf::{Document, Object, Stream, dictionary};
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let font = doc.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
        });
        let resources = doc.add_object(dictionary! { "Font" => dictionary! { "F1" => font } });
        let mut kids = Vec::new();
        for content in [
            b"BT /F1 12 Tf 72 712 Td (Hex bolt) Tj ET".to_vec(),
            vec![b' '; PDF_PAGE_MAX + PDF_PAGE_MAX / 2],
        ] {
            let mut stream = Stream::new(dictionary! {}, content);
            stream.compress().unwrap();
            let content = doc.add_object(stream);
            kids.push(Object::from(doc.add_object(dictionary! {
                "Type" => "Page", "Parent" => pages_id, "Contents" => content,
            })));
        }
        doc.objects.insert(
            pages_id,
            Object::Dictionary(dictionary! {
                "Type" => "Pages", "Kids" => kids, "Count" => 2,
                "Resources" => resources, "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            }),
        );
        let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        doc.trailer.set("Root", catalog);
        let mut bytes = Vec::new();
        doc.save_to(&mut bytes).unwrap();
        assert!(bytes.len() < 1 << 20, "{}", bytes.len());
        let text = extract("application/pdf", &bytes);
        assert!(text.contains("Hex bolt"), "{text:?}");
        assert!(text.len() < 1000, "{}", text.len());
    }
}

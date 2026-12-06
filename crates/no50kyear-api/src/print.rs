// SPDX-License-Identifier: MIT OR Apache-2.0

//! A record through a print layout as a PDF (plan 3.7), for the pages and
//! the REST API alike: the data read as the caller by `no50kyear-records`,
//! the pictures through `Files::find` as for a download, the document made
//! by `no50kyear-pdf` in a blocking thread.

use chrono_tz::Tz;
use futures_util::StreamExt;
use no50kyear_core::catalog::WorkspaceCatalog;
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_core::i18n::{self, Locale};
use no50kyear_core::print::PrintDef;
use no50kyear_core::value::Value;
use no50kyear_files::{Files, Found};
use no50kyear_pdf::Printed;
use no50kyear_records::Records;
use no50kyear_records::prints::Picture;
use sqlx::PgConnection;

/// The largest picture or attached PDF that is read into a document.
const READ_MAX: i64 = 20 * 1024 * 1024;

/// "Page {page} of {pages}" in a language, its two numbers left open.
fn page_template(l: Locale) -> String {
    i18n::t_with(
        l,
        "print.page",
        &[("page", "{page}".into()), ("pages", "{pages}".into())],
    )
}

/// The content of a document the caller may have, if it is not too large.
pub async fn content(
    files: &Files,
    conn: &mut PgConnection,
    catalog: &WorkspaceCatalog,
    workspace: i64,
    id: i64,
) -> Result<Option<(String, Vec<u8>)>, Error> {
    let document = match files.find(conn, workspace, id).await {
        Ok(Found::Granted(document)) => document,
        Ok(Found::IfHeld(pending)) => {
            let held = no50kyear_records::files::held(conn, catalog, pending.id()).await?;
            match pending.grant(held) {
                Ok(document) => document,
                Err(_) => return Ok(None),
            }
        }
        Err(e) if e.kind == ErrorKind::NotFound || e.kind == ErrorKind::Forbidden => {
            return Ok(None);
        }
        Err(e) => return Err(e),
    };
    if document.size_bytes > READ_MAX {
        return Ok(None);
    }
    let mut stream = files.read(&document).await?;
    let mut bytes = Vec::with_capacity(document.size_bytes.clamp(0, 1 << 26) as usize);
    while let Some(chunk) = stream.next().await {
        bytes.extend_from_slice(&chunk.map_err(Error::internal)?);
    }
    Ok(Some((document.content_type, bytes)))
}

/// A record through a layout, as a PDF: read as the caller, pictures
/// fetched as for a download, the PDFs the record holds appended if asked.
#[allow(clippy::too_many_arguments)]
pub async fn printed(
    files: &Files,
    conn: &mut PgConnection,
    catalog: &WorkspaceCatalog,
    records: &Records<'_>,
    def: &PrintDef,
    id: i64,
    locale: Locale,
    zone: Tz,
    attach: bool,
) -> Result<(Printed, String), Error> {
    let today = chrono::Utc::now().with_timezone(&zone).date_naive();
    let workspace = catalog.workspace.id;
    let (mut data, pictures) = records
        .print_data(conn, def, id, locale, zone, today, &page_template(locale))
        .await?;
    for Picture { field, document } in pictures {
        if let Some((_, bytes)) = content(files, conn, catalog, workspace, document).await? {
            data.images.insert(field, bytes);
        }
    }
    // The PDFs in the record's file fields the caller reads, in field order.
    let mut attached = Vec::new();
    if attach {
        let record = records.get(conn, id).await?;
        for field in records
            .readable()
            .into_iter()
            .filter(|f| f.ty.holds_documents())
        {
            let ids: Vec<i64> = match record.value(field.id) {
                Value::File(id) => vec![*id],
                Value::Files(ids) => ids.clone(),
                _ => Vec::new(),
            };
            for doc in ids {
                if let Some((kind, bytes)) = content(files, conn, catalog, workspace, doc).await?
                    && kind == "application/pdf"
                {
                    attached.push(bytes);
                }
            }
        }
    }
    let title = data.title.clone();
    let def = def.clone();
    let made = tokio::task::spawn_blocking(move || {
        let mut printed = no50kyear_pdf::render(&def, &data)?;
        if !attached.is_empty() {
            let mut parts = vec![printed.pdf];
            // An attachment that is no readable PDF is left out, not fatal.
            parts.extend(
                attached
                    .into_iter()
                    .filter(|a| no50kyear_pdf::pages(a).is_some()),
            );
            printed.pdf = no50kyear_pdf::join(&parts)?;
            printed.pages = no50kyear_pdf::pages(&printed.pdf).unwrap_or(printed.pages);
        }
        Ok::<_, Error>(printed)
    })
    .await
    .map_err(Error::internal)??;
    Ok((made, title))
}

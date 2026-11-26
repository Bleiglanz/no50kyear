// SPDX-License-Identifier: MIT OR Apache-2.0

//! Small pictures of uploaded pictures.
//!
//! A thumbnail is an object of its own in the store, beside the file
//! (`<key>.thumb`), made by the job `file.thumbnail` after the upload. The
//! job runs as the user who uploaded the file. The row of the document
//! says when the thumbnail is there.
//!
//! A picture is something a stranger sent: it is decoded with limits on
//! its size and on the memory it may take, off the async threads, and one
//! that cannot be read simply has no thumbnail.

use std::io::Cursor;
use std::sync::Arc;

use bytes::Bytes;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader};
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_jobs::{Context, Failure, Job, Outcome};
use object_store::ObjectStoreExt;
use object_store::path::Path;

use crate::{Document, Files, Found, internal};

/// The kind of the job that makes a thumbnail. Payload: `{"document": id}`.
pub const THUMBNAIL_JOB: &str = "file.thumbnail";

/// The longer side of a thumbnail, in pixels.
const EDGE: u32 = 320;
/// Larger files get no thumbnail: they are read into memory to make one.
const SOURCE_MAX: i64 = 30 * 1024 * 1024;
/// Wider or higher pictures get none.
const SIDE_MAX: u32 = 12_000;
/// What decoding one picture may allocate.
const ALLOC_MAX: u64 = 256 * 1024 * 1024;

/// Whether a thumbnail is made of this file at all.
pub(crate) fn wanted(document: &Document) -> bool {
    document.size_bytes <= SOURCE_MAX
        && matches!(
            document.content_type.as_str(),
            "image/png" | "image/jpeg" | "image/gif" | "image/webp"
        )
}

fn key(document: &Document) -> Path {
    Path::from(format!("{}.thumb", document.storage_key))
}

/// The thumbnail of a picture, encoded: JPEG of a JPEG, PNG of everything
/// else (which may be transparent). None for what cannot be read as a
/// picture within the limits.
fn small(source: &[u8]) -> Option<Vec<u8>> {
    let mut reader = ImageReader::new(Cursor::new(source))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(SIDE_MAX);
    limits.max_image_height = Some(SIDE_MAX);
    limits.max_alloc = Some(ALLOC_MAX);
    reader.limits(limits);
    let format = reader.format()?;
    let mut decoder = reader.into_decoder().ok()?;
    // A photo says which way is up; the thumbnail is upright.
    let orientation = decoder.orientation().ok()?;
    let mut picture = DynamicImage::from_decoder(decoder).ok()?;
    picture.apply_orientation(orientation);
    // Made smaller, never larger.
    if picture.width() > EDGE || picture.height() > EDGE {
        picture = picture.thumbnail(EDGE, EDGE);
    }
    let mut out = Cursor::new(Vec::new());
    if format == ImageFormat::Jpeg {
        DynamicImage::ImageRgb8(picture.to_rgb8())
            .write_to(&mut out, ImageFormat::Jpeg)
            .ok()?;
    } else {
        picture.write_to(&mut out, ImageFormat::Png).ok()?;
    }
    Some(out.into_inner())
}

impl Files {
    /// Makes the thumbnail of a document and puts it into the store.
    /// False if there is none to be had: no picture, too large, not
    /// readable. Does not touch the row.
    pub async fn make_thumbnail(&self, document: &Document) -> Result<bool, Error> {
        if !wanted(document) {
            return Ok(false);
        }
        let store = self.store()?;
        let source = store
            .get(&Path::from(document.storage_key.as_str()))
            .await
            .map_err(internal)?
            .bytes()
            .await
            .map_err(internal)?;
        let made = tokio::task::spawn_blocking(move || small(&source))
            .await
            .map_err(internal)?;
        let Some(made) = made else {
            return Ok(false);
        };
        store
            .put(&key(document), Bytes::from(made).into())
            .await
            .map_err(internal)?;
        Ok(true)
    }

    /// The thumbnail of a document that [`Files::find`] granted to this
    /// caller, with its content type; `file.not_found` if there is none.
    pub async fn thumbnail(&self, document: &Document) -> Result<(&'static str, Bytes), Error> {
        let none = || Error::new(ErrorKind::NotFound, "file.not_found");
        if !document.thumbnail {
            return Err(none());
        }
        let found = match self.store()?.get(&key(document)).await {
            Ok(found) => found,
            Err(object_store::Error::NotFound { .. }) => return Err(none()),
            Err(e) => return Err(internal(e)),
        };
        let content = found.bytes().await.map_err(internal)?;
        let kind = if content.starts_with(&[0xff, 0xd8]) {
            "image/jpeg"
        } else {
            "image/png"
        };
        Ok((kind, content))
    }
}

/// The handler of [`THUMBNAIL_JOB`]. It can run twice: the thumbnail is
/// written again and the row says the same.
pub fn thumbnail_job(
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
            "a thumbnail job needs a workspace and a document",
        ));
    };
    if !files.available() {
        return Err(Failure::permanent(
            "this process has no file store (files.dir); it cannot make thumbnails",
        ));
    }
    let mut tx = ctx.begin().await?;
    let document = match files.find(&mut tx, workspace, id).await {
        Ok(Found::Granted(document)) => document,
        // Deleted in the meantime, or the uploader left the workspace: nothing to do.
        Ok(Found::IfHeld(_)) => return Ok(()),
        Err(e) if e.kind == ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(Failure::retry(format!("{e:?}"))),
    };
    // The picture is not made inside a transaction.
    drop(tx);
    let made = files
        .make_thumbnail(&document)
        .await
        .map_err(|e| Failure::retry(format!("{e:?}")))?;
    if !made {
        return Ok(());
    }
    let mut tx = ctx.begin().await?;
    sqlx::query("UPDATE meta.document SET thumbnail = true WHERE workspace_id = $1 AND id = $2")
        .bind(workspace)
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(Failure::retry)?;
    tx.commit().await.map_err(Failure::retry)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(width: u32, height: u32, format: ImageFormat) -> Vec<u8> {
        let image = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            width,
            height,
            image::Rgba([200, 30, 30, 255]),
        ));
        let mut out = Cursor::new(Vec::new());
        match format {
            ImageFormat::Jpeg => DynamicImage::ImageRgb8(image.to_rgb8())
                .write_to(&mut out, format)
                .unwrap(),
            _ => image.write_to(&mut out, format).unwrap(),
        }
        out.into_inner()
    }

    #[test]
    fn a_thumbnail_fits_the_edge_and_keeps_the_shape() {
        let made = small(&picture(1600, 800, ImageFormat::Png)).unwrap();
        let read = image::load_from_memory(&made).unwrap();
        assert_eq!((read.width(), read.height()), (EDGE, EDGE / 2));
        assert_eq!(image::guess_format(&made).unwrap(), ImageFormat::Png);
        // A JPEG stays one; a small picture is not blown up.
        let made = small(&picture(100, 40, ImageFormat::Jpeg)).unwrap();
        assert_eq!(image::guess_format(&made).unwrap(), ImageFormat::Jpeg);
        let read = image::load_from_memory(&made).unwrap();
        assert_eq!((read.width(), read.height()), (100, 40));
    }

    #[test]
    fn what_is_no_picture_or_too_large_a_one_has_no_thumbnail() {
        assert!(small(b"not a picture at all").is_none());
        // The head of a PNG and nothing behind it.
        let cut = &picture(64, 64, ImageFormat::Png)[..40];
        assert!(small(cut).is_none());
        // A picture that claims to be wider than the limit is not decoded.
        let mut wide = picture(8, 8, ImageFormat::Png);
        wide[16..20].copy_from_slice(&(SIDE_MAX + 1).to_be_bytes());
        assert!(small(&wide).is_none());
    }
}

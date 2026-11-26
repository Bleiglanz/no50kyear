// SPDX-License-Identifier: MIT OR Apache-2.0

//! The Typst world of one document. It knows three kinds of file — the
//! markup (`/main.typ`), the data it reads (`/data.json`) and pictures
//! (`/img/<n>`) — and nothing else: no disk, no network, no packages. The
//! fonts are compiled into the binary (`assets/fonts`).
//!
//! Typst interns file ids for the life of the process (at most 65 535), so
//! the paths are always the same few, never one per document.

use std::sync::LazyLock;

use typst::diag::{FileError, FileResult};
use typst::foundations::{Bytes, Datetime, Duration};
use typst::syntax::{FileId, RootedPath, Source, VirtualPath, VirtualRoot};
use typst::text::{Font, FontBook};
use typst::utils::LazyHash;
use typst::{Library, LibraryExt, World};

/// Most pictures in one document.
pub const IMAGES_MAX: usize = 64;

const FONTS: [&[u8]; 8] = [
    include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf"),
    include_bytes!("../../../assets/fonts/NotoSans-Bold.ttf"),
    include_bytes!("../../../assets/fonts/NotoSans-Italic.ttf"),
    include_bytes!("../../../assets/fonts/NotoSans-BoldItalic.ttf"),
    include_bytes!("../../../assets/fonts/LibertinusSerif-Regular.otf"),
    include_bytes!("../../../assets/fonts/LibertinusSerif-Bold.otf"),
    include_bytes!("../../../assets/fonts/LibertinusSerif-Italic.otf"),
    include_bytes!("../../../assets/fonts/LibertinusSerif-BoldItalic.otf"),
];

/// Fonts and the standard library, made once per process.
struct Shared {
    library: LazyHash<Library>,
    book: LazyHash<FontBook>,
    fonts: Vec<Font>,
}

static SHARED: LazyLock<Shared> = LazyLock::new(|| {
    let fonts: Vec<Font> = FONTS
        .iter()
        .flat_map(|data| Font::iter(Bytes::new(*data)))
        .collect();
    Shared {
        library: LazyHash::new(Library::default()),
        book: LazyHash::new(FontBook::from_fonts(&fonts)),
        fonts,
    }
});

fn id(path: &str) -> FileId {
    RootedPath::new(
        VirtualRoot::Project,
        VirtualPath::new(path).expect("a fixed path"),
    )
    .intern()
}

static MAIN: LazyLock<FileId> = LazyLock::new(|| id("/main.typ"));
static DATA: LazyLock<FileId> = LazyLock::new(|| id("/data.json"));
static IMAGES: LazyLock<Vec<FileId>> =
    LazyLock::new(|| (0..IMAGES_MAX).map(|n| id(&format!("/img/{n}"))).collect());

/// The path under which the `n`th picture is read.
pub fn image_path(n: usize) -> String {
    format!("/img/{n}")
}

pub struct Doc {
    main: Source,
    data: Bytes,
    images: Vec<Bytes>,
    today: Datetime,
}

impl Doc {
    pub fn new(markup: String, data: Vec<u8>, images: Vec<Vec<u8>>, today: Datetime) -> Self {
        Self {
            main: Source::new(*MAIN, markup),
            data: Bytes::new(data),
            images: images.into_iter().map(Bytes::new).collect(),
            today,
        }
    }
}

impl World for Doc {
    fn library(&self) -> &LazyHash<Library> {
        &SHARED.library
    }

    fn book(&self) -> &LazyHash<FontBook> {
        &SHARED.book
    }

    fn main(&self) -> FileId {
        *MAIN
    }

    fn source(&self, id: FileId) -> FileResult<Source> {
        if id == *MAIN {
            Ok(self.main.clone())
        } else {
            Err(FileError::AccessDenied)
        }
    }

    fn file(&self, id: FileId) -> FileResult<Bytes> {
        if id == *DATA {
            return Ok(self.data.clone());
        }
        IMAGES
            .iter()
            .position(|i| *i == id)
            .and_then(|n| self.images.get(n))
            .cloned()
            .ok_or(FileError::AccessDenied)
    }

    fn font(&self, index: usize) -> Option<Font> {
        SHARED.fonts.get(index).cloned()
    }

    fn today(&self, _offset: Option<Duration>) -> Option<Datetime> {
        Some(self.today)
    }
}

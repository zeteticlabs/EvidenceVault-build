//! A minimal Typst `World`: one fixed template, one JSON data file, the images the blob
//! loader supplied, bundled fonts only, and a fixed "today".

use std::collections::HashMap;
use std::sync::LazyLock;

use chrono::{DateTime, Datelike, Duration as ChronoDuration, Utc};
use chrono_tz::Tz;
use typst::diag::{FileError, FileResult};
use typst::foundations::{Bytes, Datetime, Duration};
use typst::syntax::{FileId, RootedPath, Source, VirtualPath, VirtualRoot};
use typst::text::{Font, FontBook};
use typst::utils::LazyHash;
use typst::{Library, LibraryExt, World};

use crate::{ExportError, Result};

/// The fixed transcript template.
const TEMPLATE: &str = include_str!("template.typ");

/// Virtual path of the data file the template reads with `json()`.
pub(crate) const DATA_PATH: &str = "/data.json";

/// The monochrome Noto Emoji font (variable weight, SIL Open Font License 1.1), embedded
/// unmodified. Provenance and license: `fonts/SOURCE.txt` and `fonts/OFL.txt` in this crate.
pub(crate) const EMOJI_FONT: &[u8] = include_bytes!("../fonts/NotoEmoji[wght].ttf");

/// Family name of [`EMOJI_FONT`], as the template names it.
pub(crate) const EMOJI_FAMILY: &str = "Noto Emoji";

/// Fonts bundled with `typst-assets`, parsed once per process.
static ASSET_FONTS: LazyLock<Vec<Font>> = LazyLock::new(|| {
    typst_assets::fonts()
        .flat_map(|data| Font::iter(Bytes::new(data)))
        .collect()
});

/// The emoji font, parsed once per process.
static EMOJI_FONTS: LazyLock<Vec<Font>> =
    LazyLock::new(|| Font::iter(Bytes::new(EMOJI_FONT)).collect());

/// True when a font from `typst-assets` (text, mono and math fonts, no emoji) has `c`.
pub(crate) fn asset_fonts_cover(c: char) -> bool {
    any_font_covers(&ASSET_FONTS, c)
}

/// True when the bundled emoji font has `c`.
pub(crate) fn emoji_font_covers(c: char) -> bool {
    any_font_covers(&EMOJI_FONTS, c)
}

/// The standard library, built once per process.
static LIBRARY: LazyLock<LazyHash<Library>> =
    LazyLock::new(|| LazyHash::new(Library::builder().build()));

/// Builds a project-rooted file id for a virtual path.
pub(crate) fn file_id(path: &str) -> Result<FileId> {
    let vpath = VirtualPath::new(path)
        .map_err(|e| ExportError::Layout(format!("bad virtual path {path}: {e:?}")))?;
    Ok(RootedPath::new(VirtualRoot::Project, vpath).intern())
}

/// The bundled fonts (`typst-assets`, then Noto Emoji) followed by the caller's extra font
/// files.
pub(crate) fn fonts_with(extra_fonts: &[Vec<u8>]) -> Vec<Font> {
    let mut fonts = ASSET_FONTS.clone();
    fonts.extend(EMOJI_FONTS.iter().cloned());
    for data in extra_fonts {
        fonts.extend(Font::iter(Bytes::new(data.clone())));
    }
    fonts
}

/// True when at least one font has a glyph for `c` (Typst falls back across every font).
pub(crate) fn any_font_covers(fonts: &[Font], c: char) -> bool {
    fonts.iter().any(|f| f.info().coverage.contains(c as u32))
}

/// The compile environment for one export.
pub(crate) struct EvidenceWorld {
    book: LazyHash<FontBook>,
    fonts: Vec<Font>,
    main: Source,
    files: HashMap<FileId, Bytes>,
    today_utc: DateTime<Utc>,
    timezone: Tz,
}

impl EvidenceWorld {
    /// `data` is the JSON document; `images` maps virtual paths to image bytes; `fonts` come
    /// from [`fonts_with`].
    pub(crate) fn new(
        data: Vec<u8>,
        images: Vec<(String, Vec<u8>)>,
        fonts: Vec<Font>,
        today_utc: DateTime<Utc>,
        timezone: Tz,
    ) -> Result<Self> {
        Self::with_template(TEMPLATE, data, images, fonts, today_utc, timezone)
    }

    /// [`EvidenceWorld::new`] with another of this crate's fixed templates.
    pub(crate) fn with_template(
        template: &str,
        data: Vec<u8>,
        images: Vec<(String, Vec<u8>)>,
        fonts: Vec<Font>,
        today_utc: DateTime<Utc>,
        timezone: Tz,
    ) -> Result<Self> {
        let main_id = file_id("/main.typ")?;
        let mut files = HashMap::new();
        files.insert(file_id(DATA_PATH)?, Bytes::new(data));
        for (path, bytes) in images {
            files.insert(file_id(&path)?, Bytes::new(bytes));
        }
        let book = LazyHash::new(FontBook::from_fonts(&fonts));
        Ok(Self {
            book,
            fonts,
            main: Source::new(main_id, template.to_string()),
            files,
            today_utc,
            timezone,
        })
    }
}

impl World for EvidenceWorld {
    fn library(&self) -> &LazyHash<Library> {
        &LIBRARY
    }

    fn book(&self) -> &LazyHash<FontBook> {
        &self.book
    }

    fn main(&self) -> FileId {
        self.main.id()
    }

    fn source(&self, id: FileId) -> FileResult<Source> {
        if id == self.main.id() {
            Ok(self.main.clone())
        } else {
            Err(FileError::NotSource)
        }
    }

    fn file(&self, id: FileId) -> FileResult<Bytes> {
        if id == self.main.id() {
            return Ok(Bytes::from_string(self.main.clone()));
        }
        self.files
            .get(&id)
            .cloned()
            .ok_or_else(|| FileError::NotFound(id.vpath().get_without_slash().into()))
    }

    fn font(&self, index: usize) -> Option<Font> {
        self.fonts.get(index).cloned()
    }

    fn today(&self, offset: Option<Duration>) -> Option<Datetime> {
        let date = match offset {
            Some(offset) => {
                let shifted =
                    self.today_utc + ChronoDuration::seconds(offset.seconds().round() as i64);
                shifted.date_naive()
            }
            None => self.today_utc.with_timezone(&self.timezone).date_naive(),
        };
        Datetime::from_ymd(
            date.year(),
            u8::try_from(date.month()).ok()?,
            u8::try_from(date.day()).ok()?,
        )
    }
}

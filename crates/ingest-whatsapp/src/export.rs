//! WhatsApp's own "Export chat" files: a `.txt`, or a `.zip` holding the `.txt` and media.
//!
//! Two layouts exist:
//! - iPhone: `[1/2/25, 9:15:03 AM] Name: text`, media as `<attached: 00000012-PHOTO-....jpg>`,
//!   system lines and media markers start with an invisible left-to-right mark (U+200E).
//! - Android: `1/2/25, 9:15 AM - Name: text`, media as `IMG-...jpg (file attached)`, system
//!   lines have no `Name:` part.
//!
//! Dates are written in the phone's locale: day/month or month/day, 2- or 4-digit years,
//! 12- or 24-hour times. The order is decided once for the whole file (a number above 12 in
//! either place settles it; otherwise the order that keeps the messages in time order wins;
//! otherwise month/day), and the record says how it was decided. Times carry no time zone; the
//! caller says which zone the phone was in.
//!
//! These files are text the user could have edited after export: the record and the PDF say
//! they are weaker evidence than a phone backup.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use chrono::{DateTime, LocalResult, NaiveDate, NaiveDateTime, TimeZone, Utc};
use chrono_tz::Tz;
use regex::Regex;
use serde::{Deserialize, Serialize};
use vault_core::hash::{hash_file, sha256_bytes};
use vault_core::{
    Attachment, Chat, ExtractionRecord, Handle, HashedFile, Message, MessageExtraction, Service,
    SourceKind,
};

use crate::common::{NoteLog, add_source_files, base_name, mime_for, short_hash};
use crate::error::{Result, WhatsAppError};
use crate::ingest::{CHAT_GUID_PREFIX, SYSTEM_SENDER_KEY, looks_like_phone};

/// Words the record and the PDF cover use for this kind of source.
pub const CHAT_EXPORT_WARNING: &str = "WhatsApp chat export file (text written by WhatsApp; it \
     can be edited after export, so it is weaker than a phone backup)";

/// Prefix of handle keys made from names in a chat export.
pub const EXPORT_HANDLE_PREFIX: &str = "whatsapp-export:";

/// Largest chat text read (bytes).
const MAX_TEXT_BYTES: u64 = 512 * 1024 * 1024;
/// Largest single media file copied out of a `.zip` (bytes).
const MAX_MEDIA_BYTES: u64 = 4 * 1024 * 1024 * 1024;

/// Which phone wrote the export.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExportLayout {
    /// `[date, time] Name: text`.
    Iphone,
    /// `date, time - Name: text`.
    Android,
}

/// How the numbers of a date are ordered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DateOrder {
    /// `1/2/25` is January 2.
    MonthFirst,
    /// `1/2/25` is 1 February.
    DayFirst,
    /// `2025-01-02`.
    YearFirst,
}

/// A name that appears as a sender, with how many messages it sent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportName {
    /// The name exactly as the export writes it.
    pub name: String,
    pub message_count: u64,
}

/// What a chat export holds, for the screen that asks which name is hers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatExportPreview {
    pub layout: ExportLayout,
    pub date_order: DateOrder,
    /// How the date order was decided, in words.
    pub date_order_note: String,
    /// Sender names, most messages first (WhatsApp's own notices are not listed).
    pub names: Vec<ExportName>,
    /// Messages found, notices included.
    pub message_count: u64,
    /// First and last message time as written (no time zone).
    pub first_local: Option<NaiveDateTime>,
    pub last_local: Option<NaiveDateTime>,
    /// The chat's name from the file name (`WhatsApp Chat with Alex.txt`), if any.
    pub chat_name: Option<String>,
    /// Files other than the chat text inside a `.zip` (0 for a `.txt`).
    pub media_files: u64,
    /// True when no date in the file settles day/month against month/day, so the order is a
    /// guess the user should confirm.
    pub date_order_guessed: bool,
    /// For a guessed order: the first date as written and both ways of reading it.
    pub date_example: Option<DateExample>,
    /// Lines WhatsApp marked as special (photo, deleted, call...) in words this app does not
    /// know. They are kept as text from their sender, and the record lists them.
    pub unrecognized_lines: u64,
}

/// One date read both ways, so the user can say which is right.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DateExample {
    /// The date and time exactly as written in the file.
    pub written: String,
    pub month_first: NaiveDate,
    pub day_first: NaiveDate,
}

/// Choices for [`ingest_chat_export`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatExportOptions {
    /// The name the device owner appears under (asked of the user from
    /// [`ChatExportPreview::names`]). `None`: nobody is marked as the owner.
    pub owner_name: Option<String>,
    /// The time zone the phone was in; export times carry none.
    pub time_zone: Tz,
    /// Overrides the detected date order.
    pub date_order: Option<DateOrder>,
    /// Keep messages sent at or after this instant.
    pub since: Option<DateTime<Utc>>,
    /// Keep messages sent strictly before this instant.
    pub until: Option<DateTime<Utc>>,
}

/// The chat text and where it came from.
struct Loaded {
    text: String,
    /// Hash of the file itself, and for a `.zip` of the chat text inside it.
    hashes: Vec<HashedFile>,
    /// For a `.zip`: every entry name.
    zip_entries: Option<Vec<String>>,
    chat_name: Option<String>,
}

fn chat_name_from(file_name: &str) -> Option<String> {
    let stem = file_name
        .strip_suffix(".zip")
        .or_else(|| file_name.strip_suffix(".txt"))
        .unwrap_or(file_name);
    let name = stem
        .strip_prefix("WhatsApp Chat with ")
        .or_else(|| stem.strip_prefix("WhatsApp Chat - "))?
        .trim();
    // A second download of the same file gets " (1)" (Windows, browsers) or " - Copy".
    let name = COPY_SUFFIX
        .as_ref()
        .map_or(name, |re| {
            re.find(name).map_or(name, |m| &name[..m.start()])
        })
        .trim();
    (!name.is_empty()).then(|| name.to_string())
}

static COPY_SUFFIX: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?:\s*-\s*Copy)?(?:\s*\(\d{1,3}\))?$").ok());

fn decode(bytes: &[u8]) -> String {
    let utf16 = |be: bool| -> String {
        let (pairs, _) = bytes.get(2..).unwrap_or_default().as_chunks::<2>();
        let units: Vec<u16> = pairs
            .iter()
            .map(|pair| {
                if be {
                    u16::from_be_bytes(*pair)
                } else {
                    u16::from_le_bytes(*pair)
                }
            })
            .collect();
        String::from_utf16_lossy(&units)
    };
    match bytes {
        [0xff, 0xfe, ..] => utf16(false),
        [0xfe, 0xff, ..] => utf16(true),
        [0xef, 0xbb, 0xbf, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

fn is_zip(path: &Path) -> Result<bool> {
    let mut magic = [0u8; 4];
    let mut file = File::open(path).map_err(|e| WhatsAppError::io(path, e))?;
    let n = file
        .read(&mut magic)
        .map_err(|e| WhatsAppError::io(path, e))?;
    Ok(n == 4 && magic == *b"PK\x03\x04")
}

fn open_zip(path: &Path) -> Result<zip::ZipArchive<File>> {
    let file = File::open(path).map_err(|e| WhatsAppError::io(path, e))?;
    zip::ZipArchive::new(file).map_err(|e| WhatsAppError::export(path, e))
}

fn load(path: &Path) -> Result<Loaded> {
    let shown = path.display().to_string();
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut hashes = vec![hash_file(path, shown.clone()).map_err(|e| WhatsAppError::io(path, e))?];
    if !is_zip(path)? {
        let size = hashes[0].size_bytes;
        if size > MAX_TEXT_BYTES {
            return Err(WhatsAppError::export(
                path,
                "the file is too large to be a chat",
            ));
        }
        let bytes = fs::read(path).map_err(|e| WhatsAppError::io(path, e))?;
        if sha256_bytes(&bytes) != hashes[0].sha256 {
            return Err(WhatsAppError::export(
                path,
                "the file changed while it was being read; try again",
            ));
        }
        return Ok(Loaded {
            text: decode(&bytes),
            hashes,
            zip_entries: None,
            chat_name: chat_name_from(&file_name),
        });
    }

    let mut archive = open_zip(path)?;
    let entries: Vec<String> = archive
        .file_names()
        .filter_map(|name| name.ok().map(|n| n.into_owned()))
        .collect();
    let mut texts: Vec<(&String, u64)> = Vec::new();
    for name in &entries {
        if name.to_ascii_lowercase().ends_with(".txt") && !name.ends_with('/') {
            let size = archive
                .by_name(name)
                .map(|f| f.size())
                .map_err(|e| WhatsAppError::export(path, e))?;
            texts.push((name, size));
        }
    }
    let chosen = texts
        .iter()
        .find(|(n, _)| base_name(n) == Some("_chat.txt"))
        .or_else(|| texts.iter().max_by_key(|(_, size)| *size))
        .map(|(n, _)| (*n).clone())
        .ok_or_else(|| WhatsAppError::export(path, "the .zip holds no chat .txt file"))?;
    let mut bytes = Vec::new();
    archive
        .by_name(&chosen)
        .map_err(|e| WhatsAppError::export(path, e))?
        .take(MAX_TEXT_BYTES)
        .read_to_end(&mut bytes)
        .map_err(|e| WhatsAppError::io(path, e))?;
    hashes.push(HashedFile {
        logical_path: format!("{shown}!/{chosen}"),
        sha256: sha256_bytes(&bytes),
        size_bytes: bytes.len() as u64,
    });
    let chat_name =
        chat_name_from(&file_name).or_else(|| base_name(&chosen).and_then(chat_name_from));
    Ok(Loaded {
        text: decode(&bytes),
        hashes,
        zip_entries: Some(entries),
        chat_name,
    })
}

const DATE_TIME: &str = r"(\d{1,4})[./-](\d{1,2})[./-](\d{1,4}),?\s+(\d{1,2})[:.](\d{2})(?:[:.](\d{2}))?(?:\s?([AaPp])\.?\s?[Mm]\.?)?";

static IPHONE_LINE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(&format!(r"^\[{DATE_TIME}\]\s(.*)$")).ok());
static ANDROID_LINE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(&format!(r"^{DATE_TIME}\s[-–]\s(.*)$")).ok());
/// `<attached: name.jpg>` and the same in other languages (`<Anhang: ...>`, `<adjunto: ...>`).
static IPHONE_ATTACHED: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"(?s)^<([^:<>\n]{1,40}):\s*([^<>\n]+?\.\w{1,6})\s*>\s*(.*)$").ok()
});
/// `name.jpg (file attached)` and the same in other languages (`(Datei angehängt)`).
static ANDROID_ATTACHED: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?s)^([^\n]+?\.\w{1,6}) \(([^()\n]{1,40})\)\s*(.*)$").ok());
/// Android's `<Media omitted>` and the same in other languages.
static ANDROID_OMITTED: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^<([^<>\n]{3,40})>$").ok());

/// Invisible direction and byte-order marks WhatsApp puts around names and notices.
fn is_mark(c: char) -> bool {
    matches!(
        c,
        '\u{200e}' | '\u{200f}' | '\u{feff}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
    )
}

fn strip_marks(s: &str) -> &str {
    s.trim_start_matches(is_mark)
}

fn clean_name(s: &str) -> String {
    s.chars()
        .filter(|c| !is_mark(*c))
        .collect::<String>()
        .trim()
        .to_string()
}

/// The numbers of one header line.
#[derive(Clone, Copy, Debug)]
struct Stamp {
    a: u32,
    b: u32,
    c: u32,
    a_digits: usize,
    hour: u32,
    minute: u32,
    second: u32,
    /// `Some(true)` for PM, `Some(false)` for AM, `None` for a 24-hour time.
    pm: Option<bool>,
}

impl Stamp {
    fn date(&self, order: DateOrder) -> Option<NaiveDate> {
        // Two-digit years are 20xx (WhatsApp did not exist before 2009).
        let year = |y: u32| -> i32 { if y < 100 { 2000 + y as i32 } else { y as i32 } };
        let (y, m, d) = match order {
            DateOrder::YearFirst => (year(self.a), self.b, self.c),
            DateOrder::MonthFirst => (year(self.c), self.a, self.b),
            DateOrder::DayFirst => (year(self.c), self.b, self.a),
        };
        NaiveDate::from_ymd_opt(y, m, d)
    }

    fn local(&self, order: DateOrder) -> Option<NaiveDateTime> {
        let hour = match self.pm {
            Some(pm) if (1..=12).contains(&self.hour) => self.hour % 12 + if pm { 12 } else { 0 },
            Some(_) => return None,
            None => self.hour,
        };
        self.date(order)?
            .and_hms_opt(hour, self.minute, self.second)
    }
}

/// One message as written, before interpretation.
#[derive(Clone, Debug)]
struct RawMessage {
    /// 1-based line number of the header line.
    line: usize,
    stamp: Stamp,
    /// The date and time exactly as written.
    stamp_text: String,
    /// `None` for an Android system line.
    sender: Option<String>,
    /// True when the body started with an invisible mark (iPhone notices and media markers).
    marked: bool,
    body: String,
}

struct Parsed {
    layout: ExportLayout,
    messages: Vec<RawMessage>,
    /// Lines before the first message that could not be placed.
    stray_lines: usize,
}

fn captures_u32(caps: &regex::Captures<'_>, i: usize) -> Option<u32> {
    caps.get(i)?.as_str().parse().ok()
}

fn parse(text: &str) -> Parsed {
    let lines: Vec<&str> = text.lines().collect();
    let count = |re: &LazyLock<Option<Regex>>| -> usize {
        let Some(re) = re.as_ref() else { return 0 };
        lines
            .iter()
            .take(2000)
            .filter(|l| re.is_match(strip_marks(l)))
            .count()
    };
    let (layout, re) = if count(&ANDROID_LINE) > count(&IPHONE_LINE) {
        (ExportLayout::Android, &ANDROID_LINE)
    } else {
        (ExportLayout::Iphone, &IPHONE_LINE)
    };
    let mut messages: Vec<RawMessage> = Vec::new();
    let mut stray_lines = 0;
    for (index, raw_line) in lines.iter().enumerate() {
        let line = strip_marks(raw_line);
        let header = re.as_ref().and_then(|re| re.captures(line));
        let parsed = header.as_ref().and_then(|caps| {
            let stamp = Stamp {
                a: captures_u32(caps, 1)?,
                b: captures_u32(caps, 2)?,
                c: captures_u32(caps, 3)?,
                a_digits: caps.get(1)?.as_str().len(),
                hour: captures_u32(caps, 4)?,
                minute: captures_u32(caps, 5)?,
                second: captures_u32(caps, 6).unwrap_or(0),
                pm: caps.get(7).map(|m| m.as_str().eq_ignore_ascii_case("p")),
            };
            let content = caps.get(8)?.as_str();
            let stamp_end = caps.get(8)?.start();
            let stamp_text = line[..stamp_end]
                .trim_end_matches([' ', '-', '\u{2013}'])
                .trim()
                .to_string();
            Some((stamp, stamp_text, content))
        });
        let Some((stamp, stamp_text, content)) = parsed else {
            match messages.last_mut() {
                Some(last) => {
                    last.body.push('\n');
                    last.body.push_str(raw_line);
                }
                None if raw_line.trim().is_empty() => {}
                None => stray_lines += 1,
            }
            continue;
        };
        let (sender, body) = match content.split_once(": ") {
            Some((name, body))
                if !(layout == ExportLayout::Android
                    && (name.contains('"') || name.chars().count() > 80)) =>
            {
                (Some(clean_name(name)), body)
            }
            _ if layout == ExportLayout::Android => (None, content),
            // iPhone: a header without "Name: " (rare) is a notice.
            _ => (None, content),
        };
        let marked = body.starts_with(is_mark) || content.starts_with(is_mark);
        messages.push(RawMessage {
            line: index + 1,
            stamp,
            stamp_text,
            sender: sender.filter(|s| !s.is_empty()),
            marked,
            body: strip_marks(body).to_string(),
        });
    }
    Parsed {
        layout,
        messages,
        stray_lines,
    }
}

/// Decides the date order for the whole file and says why.
fn detect_order(messages: &[RawMessage]) -> (DateOrder, String) {
    if let Some(m) = messages.iter().find(|m| m.stamp.a_digits == 4) {
        return (
            DateOrder::YearFirst,
            format!(
                "Dates are written year first (line {}: \"{}\").",
                m.line, m.stamp_text
            ),
        );
    }
    let day_first_line = messages.iter().find(|m| m.stamp.a > 12);
    let month_first_line = messages.iter().find(|m| m.stamp.b > 12);
    match (day_first_line, month_first_line) {
        (Some(m), None) => {
            return (
                DateOrder::DayFirst,
                format!(
                    "Dates were read as day/month because line {} has \"{}\", where the first \
                     number is above 12.",
                    m.line, m.stamp_text
                ),
            );
        }
        (None, Some(m)) => {
            return (
                DateOrder::MonthFirst,
                format!(
                    "Dates were read as month/day because line {} has \"{}\", where the second \
                     number is above 12.",
                    m.line, m.stamp_text
                ),
            );
        }
        _ => {}
    }
    let backwards = |order: DateOrder| -> usize {
        let times: Vec<NaiveDateTime> = messages
            .iter()
            .filter_map(|m| m.stamp.local(order))
            .collect();
        let invalid = messages.len() - times.len();
        invalid * 1000 + times.windows(2).filter(|w| w[1] < w[0]).count()
    };
    let (month, day) = (
        backwards(DateOrder::MonthFirst),
        backwards(DateOrder::DayFirst),
    );
    if day < month {
        (
            DateOrder::DayFirst,
            "No date settles the order on its own; day/month keeps the messages in time order \
             and month/day does not, so dates were read as day/month."
                .into(),
        )
    } else if month < day {
        (
            DateOrder::MonthFirst,
            "No date settles the order on its own; month/day keeps the messages in time order \
             and day/month does not, so dates were read as month/day."
                .into(),
        )
    } else {
        (
            DateOrder::MonthFirst,
            "No date in the file tells day/month from month/day (every day is 12 or less); \
             dates were read as month/day (US style). Check a date you remember."
                .into(),
        )
    }
}

/// What a message body is.
#[derive(Debug, PartialEq, Eq)]
enum Body {
    Text(String),
    Attached {
        name: String,
        caption: Option<String>,
    },
    Omitted(String),
    Deleted,
    Call(String),
    Notice(String),
    /// An iPhone line WhatsApp marked as special, in words this app does not know: kept as
    /// text from its sender, and listed in the record.
    Unrecognized(String),
}

/// "This message was deleted" in the languages people most often use WhatsApp in (lower case,
/// no final full stop): English, German, Spanish, French, Portuguese, Italian, Farsi, Arabic.
const DELETED_PHRASES: &[&str] = &[
    "this message was deleted",
    "you deleted this message",
    "diese nachricht wurde gelöscht",
    "du hast diese nachricht gelöscht",
    "se eliminó este mensaje",
    "eliminaste este mensaje",
    "este mensaje fue eliminado",
    "ce message a été supprimé",
    "vous avez supprimé ce message",
    "esta mensagem foi apagada",
    "você apagou esta mensagem",
    "apagou esta mensagem",
    "mensagem apagada",
    "questo messaggio è stato eliminato",
    "hai eliminato questo messaggio",
    "این پیام حذف شد",
    "شما این پیام را حذف کردید",
    "این پیام را حذف کردید",
    "تم حذف هذه الرسالة",
    "لقد حذفت هذه الرسالة",
    "حذفت هذه الرسالة",
];

/// The last word of "image omitted" and the like, and words inside Android's `<Media omitted>`.
const OMITTED_WORDS: &[&str] = &[
    "omitted",
    "weggelassen",
    "ausgeschlossen",
    "omitido",
    "omitida",
    "omitidos",
    "omis",
    "omise",
    "omises",
    "absente",
    "absent",
    "ocultado",
    "ocultada",
    "oculta",
    "ocultos",
    "omesso",
    "omessa",
    "omessi",
];

/// How call lines start ("Missed voice call", "Voice call, 12 min"), in the same languages.
const CALL_PHRASES: &[&str] = &[
    "missed voice call",
    "missed video call",
    "missed group voice call",
    "missed group video call",
    "silenced voice call",
    "silenced video call",
    "voice call",
    "video call",
    "verpasster sprachanruf",
    "verpasster videoanruf",
    "sprachanruf",
    "videoanruf",
    "llamada perdida",
    "videollamada perdida",
    "llamada de voz",
    "videollamada",
    "appel vocal manqué",
    "appel vidéo manqué",
    "appel vocal",
    "appel vidéo",
    "chamada de voz perdida",
    "chamada de vídeo perdida",
    "chamada de voz",
    "chamada de vídeo",
    "chiamata vocale persa",
    "videochiamata persa",
    "chiamata vocale",
    "videochiamata",
    "تماس صوتی",
    "تماس تصویری",
    "مکالمه صوتی",
    "مکالمه تصویری",
    "مكالمة صوتية",
    "مكالمة فيديو",
];

/// Words of WhatsApp's own notices in a one-to-one chat (encryption, security code, timer,
/// blocking), which iPhone exports write under the other person's name.
const NOTICE_WORDS: &[&str] = &[
    "end-to-end",
    "ende-zu-ende",
    "extremo a extremo",
    "de bout en bout",
    "ponta a ponta",
    "security code",
    "sicherheitsnummer",
    "código de seguridad",
    "code de sécurité",
    "código de segurança",
    "codice di sicurezza",
    "disappearing messages",
    "selbstlöschende nachrichten",
    "mensajes temporales",
    "messages éphémères",
    "mensagens temporárias",
    "messaggi effimeri",
    "blocked this contact",
    "unblocked this contact",
    "business account",
    "is a contact",
    "tap to learn more",
    "tap to change",
    "سرتاسری",
    "بين الطرفين",
];

/// What [`classify`] needs to know about the whole export.
struct Context {
    layout: ExportLayout,
    /// Which media files the export holds, to recognise attachment lines in any language.
    media: MediaIndex,
    /// iPhone: the chat's own name when it only ever heads marked lines (a group's notices are
    /// written under the group's name).
    chat_senders: HashSet<String>,
}

/// Which media file names an export holds.
enum MediaIndex {
    /// Base names of the entries of a `.zip`.
    Zip(HashSet<String>),
    /// The folder a `.txt` sits in.
    Folder(PathBuf),
    None,
}

impl MediaIndex {
    fn new(path: &Path, loaded: &Loaded) -> Self {
        match (&loaded.zip_entries, path.parent()) {
            (Some(entries), _) => Self::Zip(
                entries
                    .iter()
                    .filter_map(|e| base_name(e))
                    .map(str::to_string)
                    .collect(),
            ),
            (None, Some(folder)) => Self::Folder(folder.to_path_buf()),
            (None, None) => Self::None,
        }
    }

    fn has(&self, name: &str) -> bool {
        let Some(base) = base_name(name).filter(|b| *b == name.trim()) else {
            return false;
        };
        match self {
            Self::Zip(names) => names.contains(base),
            Self::Folder(folder) => folder.join(base).is_file(),
            Self::None => false,
        }
    }
}

impl Context {
    fn new(path: &Path, loaded: &Loaded, parsed: &Parsed) -> Self {
        let mut ctx = Self {
            layout: parsed.layout,
            media: MediaIndex::new(path, loaded),
            chat_senders: HashSet::new(),
        };
        // In an iPhone group export, WhatsApp's notices ("Alex added Sam") are written under the
        // group's name, which never sends a photo, a call or a plain message. A real person
        // whose lines are all marked (photos only, say) is not taken for the group.
        if parsed.layout == ExportLayout::Iphone
            && let Some(chat) = loaded.chat_name.as_deref()
        {
            let mut lines = parsed
                .messages
                .iter()
                .filter(|m| m.sender.as_deref() == Some(chat))
                .peekable();
            if lines.peek().is_some() && lines.all(|m| m.marked && special(&ctx, m).is_none()) {
                ctx.chat_senders.insert(chat.to_string());
            }
        }
        ctx
    }
}

/// Lower case, without invisible marks or a final full stop, for phrase matching.
fn normalized(s: &str) -> String {
    s.chars()
        .filter(|c| !is_mark(*c))
        .collect::<String>()
        .trim()
        .trim_end_matches(['.', '\u{3002}', '\u{6d4}'])
        .trim()
        .to_lowercase()
}

/// Attachments, deletions, missing media and calls.
fn special(ctx: &Context, m: &RawMessage) -> Option<Body> {
    let plain = m.body.trim();
    let lower = normalized(plain);
    let one_line = !plain.contains('\n');
    let iphone = ctx.layout == ExportLayout::Iphone;
    let caption = |s: &str| {
        let s = s.trim();
        (!s.is_empty()).then(|| s.to_string())
    };
    // Attachments: WhatsApp's English words, or any words when the named file is in the export.
    if let Some(caps) = IPHONE_ATTACHED.as_ref().and_then(|re| re.captures(plain))
        && let (Some(label), Some(name)) = (caps.get(1), caps.get(2))
        && (normalized(label.as_str()) == "attached" || ctx.media.has(name.as_str()))
    {
        return Some(Body::Attached {
            name: name.as_str().trim().to_string(),
            caption: caps.get(3).and_then(|c| caption(c.as_str())),
        });
    }
    if let Some(caps) = ANDROID_ATTACHED.as_ref().and_then(|re| re.captures(plain))
        && let (Some(name), Some(label)) = (caps.get(1), caps.get(2))
        && (normalized(label.as_str()) == "file attached" || ctx.media.has(name.as_str()))
    {
        return Some(Body::Attached {
            name: name.as_str().trim().to_string(),
            caption: caps.get(3).and_then(|c| caption(c.as_str())),
        });
    }
    // iPhone writes its own lines with an invisible mark first and a typed message never has
    // one, so "Video call with the kids at 7" stays a message. Android lines must match whole.
    if (!iphone || m.marked) && one_line && DELETED_PHRASES.contains(&lower.as_str()) {
        return Some(Body::Deleted);
    }
    if one_line {
        let omitted = if iphone {
            m.marked
                && plain.chars().count() <= 60
                && lower
                    .split_whitespace()
                    .last()
                    .is_some_and(|w| OMITTED_WORDS.contains(&w))
        } else {
            ANDROID_OMITTED
                .as_ref()
                .and_then(|re| re.captures(&lower))
                .and_then(|caps| caps.get(1))
                .is_some_and(|inner| {
                    inner
                        .as_str()
                        .split_whitespace()
                        .any(|w| OMITTED_WORDS.contains(&w))
                })
        };
        if omitted {
            return Some(Body::Omitted(plain.to_string()));
        }
        let call = if iphone {
            m.marked && CALL_PHRASES.iter().any(|w| lower.starts_with(w))
        } else {
            CALL_PHRASES.contains(&lower.as_str())
        };
        if call {
            return Some(Body::Call(plain.to_string()));
        }
    }
    None
}

fn classify(ctx: &Context, m: &RawMessage) -> Body {
    if let Some(body) = special(ctx, m) {
        return body;
    }
    let body = m.body.trim_end();
    let plain = body.trim();
    let lower = normalized(plain);
    let Some(sender) = m.sender.as_deref() else {
        return Body::Notice(plain.to_string());
    };
    if ctx.layout == ExportLayout::Iphone && m.marked {
        if ctx.chat_senders.contains(sender) || NOTICE_WORDS.iter().any(|w| lower.contains(w)) {
            return Body::Notice(plain.to_string());
        }
        return Body::Unrecognized(body.to_string());
    }
    Body::Text(body.to_string())
}

/// Lists what a chat export holds without importing it: the names (so the user can say which
/// is hers), the date order and how it was decided, and the time span.
pub fn preview_chat_export(path: &Path) -> Result<ChatExportPreview> {
    let loaded = load(path)?;
    let parsed = parse(&loaded.text);
    if parsed.messages.is_empty() {
        return Err(WhatsAppError::export(
            path,
            "no WhatsApp messages were found in this file",
        ));
    }
    let (date_order, date_order_note) = detect_order(&parsed.messages);
    let ctx = Context::new(path, &loaded, &parsed);
    let mut counts: BTreeMap<String, u64> = BTreeMap::new();
    let mut first_seen: HashMap<String, usize> = HashMap::new();
    let mut unrecognized_lines = 0;
    for (i, m) in parsed.messages.iter().enumerate() {
        match classify(&ctx, m) {
            Body::Notice(_) => continue,
            Body::Unrecognized(_) => unrecognized_lines += 1,
            _ => {}
        }
        if let Some(name) = &m.sender {
            *counts.entry(name.clone()).or_default() += 1;
            first_seen.entry(name.clone()).or_insert(i);
        }
    }
    let mut names: Vec<ExportName> = counts
        .into_iter()
        .map(|(name, message_count)| ExportName {
            name,
            message_count,
        })
        .collect();
    names.sort_by(|a, b| {
        b.message_count
            .cmp(&a.message_count)
            .then(first_seen.get(&a.name).cmp(&first_seen.get(&b.name)))
    });
    let times: Vec<NaiveDateTime> = parsed
        .messages
        .iter()
        .filter_map(|m| m.stamp.local(date_order))
        .collect();
    let media_files = loaded.zip_entries.as_ref().map_or(0, |entries| {
        entries
            .iter()
            .filter(|e| !e.ends_with('/') && !e.to_ascii_lowercase().ends_with(".txt"))
            .count() as u64
    });
    Ok(ChatExportPreview {
        layout: parsed.layout,
        date_order,
        date_order_note,
        names,
        message_count: parsed.messages.len() as u64,
        first_local: times.iter().min().copied(),
        last_local: times.iter().max().copied(),
        chat_name: loaded.chat_name,
        media_files,
        date_order_guessed: order_is_guess(&parsed.messages),
        date_example: date_example(&parsed.messages),
        unrecognized_lines,
    })
}

/// True when no date has a 4-digit year first or a number above 12 in the first two places.
fn order_is_guess(messages: &[RawMessage]) -> bool {
    !messages
        .iter()
        .any(|m| m.stamp.a_digits == 4 || m.stamp.a > 12 || m.stamp.b > 12)
}

/// For a guessed order: the first date that reads differently the two ways.
fn date_example(messages: &[RawMessage]) -> Option<DateExample> {
    if !order_is_guess(messages) {
        return None;
    }
    messages.iter().find_map(|m| {
        let month_first = m.stamp.date(DateOrder::MonthFirst)?;
        let day_first = m.stamp.date(DateOrder::DayFirst)?;
        (month_first != day_first).then(|| DateExample {
            written: m.stamp_text.clone(),
            month_first,
            day_first,
        })
    })
}

/// Finds media named in the chat: inside the `.zip`, or next to the `.txt`.
struct MediaFinder<'a> {
    path: &'a Path,
    archive: Option<zip::ZipArchive<File>>,
    /// Entry name by base name, for a `.zip`.
    by_name: HashMap<String, String>,
}

impl MediaFinder<'_> {
    /// Copies the file into `dest_dir` and hashes it; `Ok(None)` when it is not there.
    fn fetch(&mut self, name: &str, dest_dir: &Path) -> io::Result<Option<(PathBuf, HashedFile)>> {
        let Some(base) = base_name(name).filter(|b| *b == name.trim()) else {
            return Ok(None);
        };
        let dest = dest_dir.join(base);
        if let Some(archive) = self.archive.as_mut() {
            let Some(entry) = self.by_name.get(base) else {
                return Ok(None);
            };
            let mut file = archive
                .by_name(entry)
                .map_err(|e| io::Error::other(e.to_string()))?;
            fs::create_dir_all(dest_dir)?;
            let mut out = File::create(&dest)?;
            io::copy(&mut (&mut file).take(MAX_MEDIA_BYTES), &mut out)?;
            drop(out);
            let logical = format!("{}!/{entry}", self.path.display());
            return hash_file(&dest, logical).map(|h| Some((dest, h)));
        }
        let Some(folder) = self.path.parent() else {
            return Ok(None);
        };
        let candidate = folder.join(base);
        if !candidate.is_file() {
            return Ok(None);
        }
        fs::create_dir_all(dest_dir)?;
        fs::copy(&candidate, &dest)?;
        hash_file(&dest, candidate.display().to_string()).map(|h| Some((dest, h)))
    }
}

/// Converts local wall time to UTC in `tz`, noting gaps and repeats around clock changes.
fn to_utc(local: NaiveDateTime, tz: Tz, line: usize, log: &mut NoteLog) -> Option<DateTime<Utc>> {
    match tz.from_local_datetime(&local) {
        LocalResult::Single(t) => Some(t.with_timezone(&Utc)),
        LocalResult::Ambiguous(first, _) => {
            log.warn(
                "time repeated at a clock change",
                format!(
                    "Line {line}: {local} happened twice in {tz} (clocks went back); the first \
                     was used."
                ),
            );
            Some(first.with_timezone(&Utc))
        }
        LocalResult::None => {
            let shifted = local + chrono::Duration::hours(1);
            log.warn(
                "time skipped by a clock change",
                format!(
                    "Line {line}: {local} does not exist in {tz} (clocks went forward); it was \
                     read as one hour later."
                ),
            );
            tz.from_local_datetime(&shifted)
                .earliest()
                .map(|t| t.with_timezone(&Utc))
        }
    }
}

fn export_handle(name: &str) -> Handle {
    Handle {
        key: format!("{EXPORT_HANDLE_PREFIX}{name}"),
        raw: name.to_string(),
        display_name: (!looks_like_phone(name)).then(|| name.to_string()),
        service: Some(Service::WhatsApp),
    }
}

/// Reads a WhatsApp chat export (`.txt`, or `.zip` with media) into a [`MessageExtraction`].
///
/// - `options.owner_name`: messages under this name are the device owner's. It must be one of
///   [`preview_chat_export`]'s names (else [`WhatsAppError::UnknownOwner`]).
/// - `work_dir`: media are copied to `work_dir/whatsapp-export-media/<n>/`.
/// - `record`: its `source_kind` is set to [`SourceKind::WhatsAppChatExport`]; the hash of the
///   file (and, for a `.zip`, of the chat text inside it as `<zip>!/<entry>`) is added; notes
///   say the source is weaker than a backup, which time zone and date order were used, and who
///   was taken as the owner.
///
/// Senders are keyed `whatsapp-export:<name as written>`; the chat GUID is
/// `whatsapp:export:<hash>` of the chat's name from the file name (copy suffixes such as
/// " (1)" removed), or of the sender names when the file name has none. Message GUIDs hash the
/// chat, time as written, sender and text, so importing a later export of the same chat, or the
/// same file under a new name, does not duplicate messages.
/// `source_rowid` is the message's line number in the chat text.
pub fn ingest_chat_export(
    path: &Path,
    options: &ChatExportOptions,
    work_dir: &Path,
    mut record: ExtractionRecord,
) -> Result<MessageExtraction> {
    let mut log = NoteLog::default();
    let loaded = load(path)?;
    let parsed = parse(&loaded.text);
    if parsed.messages.is_empty() {
        return Err(WhatsAppError::export(
            path,
            "no WhatsApp messages were found in this file",
        ));
    }
    record.source_kind = SourceKind::WhatsAppChatExport;
    add_source_files(&mut record, &loaded.hashes);
    log.note(format!(
        "Source: {CHAT_EXPORT_WARNING}. Each message is only as reliable as this file."
    ));
    log.note(format!(
        "{} layout. Times in the file have no time zone; they were read as {} time.",
        match parsed.layout {
            ExportLayout::Iphone => "iPhone",
            ExportLayout::Android => "Android",
        },
        options.time_zone
    ));
    let (detected, why) = detect_order(&parsed.messages);
    let order = match options.date_order {
        Some(chosen) if chosen != detected => {
            log.note(format!(
                "Date order set by the user to {chosen:?} (the tool would have used {detected:?}: \
                 {why})"
            ));
            chosen
        }
        _ => {
            log.note(why);
            detected
        }
    };
    if parsed.stray_lines > 0 {
        log.note(format!(
            "{} line(s) before the first message were not part of any message and were left out.",
            parsed.stray_lines
        ));
    }

    let ctx = Context::new(path, &loaded, &parsed);
    let bodies: Vec<Body> = parsed.messages.iter().map(|m| classify(&ctx, m)).collect();
    let mut names: Vec<String> = Vec::new();
    for (m, body) in parsed.messages.iter().zip(&bodies) {
        if let (Some(name), false) = (&m.sender, matches!(body, Body::Notice(_)))
            && !names.contains(name)
        {
            names.push(name.clone());
        }
    }
    let owner = match options.owner_name.as_deref().map(clean_name) {
        Some(owner) if names.contains(&owner) => {
            log.note(format!(
                "Messages under the name \"{owner}\" were taken as the device owner's (chosen \
                 by the user)."
            ));
            Some(owner)
        }
        Some(owner) => {
            return Err(WhatsAppError::UnknownOwner {
                owner,
                found: names.join(", "),
            });
        }
        None => {
            log.note("No name was chosen as the device owner's; every message is shown under its sender's name.");
            None
        }
    };

    // The chat's name from the file name when there is one (a later export of the same chat,
    // or a second download named "... (1)", keeps it even when new people have spoken);
    // otherwise the names in it.
    let chat_key = match loaded.chat_name.as_deref() {
        Some(chat) => short_hash(&format!("name\u{1f}{chat}")),
        None => {
            let mut sorted_names = names.clone();
            sorted_names.sort();
            short_hash(&sorted_names.join("\u{1f}"))
        }
    };
    let chat_guid = format!("{CHAT_GUID_PREFIX}export:{chat_key}");

    let mut finder = MediaFinder {
        path,
        by_name: HashMap::new(),
        archive: None,
    };
    if let Some(entries) = &loaded.zip_entries {
        for entry in entries {
            if let Some(base) = base_name(entry) {
                finder
                    .by_name
                    .entry(base.to_string())
                    .or_insert(entry.clone());
            }
        }
        finder.archive = Some(open_zip(path)?);
    }
    let media_root = work_dir.join("whatsapp-export-media");

    let mut handles: BTreeMap<String, Handle> = BTreeMap::new();
    let mut participants: Vec<String> = Vec::new();
    let mut messages = Vec::new();
    let mut attachments: Vec<Attachment> = Vec::new();
    let mut seen_guids: HashMap<String, usize> = HashMap::new();

    for (m, body) in parsed.messages.iter().zip(bodies) {
        let Some(local) = m.stamp.local(order) else {
            log.warn(
                "unreadable date",
                format!(
                    "Line {}: \"{}\" is not a valid date and time; the message was left out.",
                    m.line, m.stamp_text
                ),
            );
            continue;
        };
        let Some(sent_utc) = to_utc(local, options.time_zone, m.line, &mut log) else {
            continue;
        };
        if options.since.is_some_and(|s| sent_utc < s)
            || options.until.is_some_and(|u| sent_utc >= u)
        {
            continue;
        }
        let is_notice = matches!(body, Body::Notice(_));
        let is_from_me = !is_notice && owner.is_some() && m.sender == owner;
        let sender = if is_from_me {
            None
        } else if is_notice || m.sender.is_none() {
            handles.entry(SYSTEM_SENDER_KEY.into()).or_insert(Handle {
                key: SYSTEM_SENDER_KEY.into(),
                raw: String::new(),
                display_name: Some("WhatsApp (system notice)".into()),
                service: Some(Service::WhatsApp),
            });
            Some(SYSTEM_SENDER_KEY.to_string())
        } else {
            let name = m.sender.clone().unwrap_or_default();
            let handle = export_handle(&name);
            let key = handle.key.clone();
            if !participants.contains(&key) {
                participants.push(key.clone());
            }
            handles.entry(key.clone()).or_insert(handle);
            Some(key)
        };

        let identity = format!(
            "{chat_guid}\u{1f}{}\u{1f}{}\u{1f}{}",
            m.stamp_text,
            m.sender.as_deref().unwrap_or(""),
            m.body
        );
        let occurrence = seen_guids.entry(identity.clone()).or_default();
        *occurrence += 1;
        let guid = format!(
            "{chat_guid}:{}",
            short_hash(&format!("{identity}\u{1f}{occurrence}"))
        );

        let (mut text, mut subject, mut unsent, mut media_name) = (None, None, false, None);
        match body {
            Body::Text(t) => text = Some(t),
            Body::Attached { name, caption } => {
                subject = Some(
                    mime_for(&name)
                        .map(|m| match m.split('/').next() {
                            Some("image") => "Photo",
                            Some("video") => "Video",
                            Some("audio") => "Audio or voice note",
                            _ => "File",
                        })
                        .unwrap_or("File")
                        .to_string(),
                );
                text = caption;
                media_name = Some(name);
            }
            Body::Omitted(words) => {
                subject = Some(format!("Media not included in the export ({words})"));
            }
            Body::Deleted => unsent = true,
            Body::Call(words) => subject = Some(format!("Call: {words}")),
            Body::Notice(words) => {
                subject = Some("WhatsApp notice".into());
                text = Some(words);
            }
            Body::Unrecognized(words) => {
                log.warn(
                    "special line not recognised",
                    format!(
                        "Line {}: WhatsApp marked this line as its own (a photo, call or                          deleted message, for example) in words this app does not know; it is                          kept as text from its sender, exactly as written.",
                        m.line
                    ),
                );
                text = Some(words);
            }
        }
        if let Some(t) = text.as_mut()
            && let Some(stripped) = t.trim_end().strip_suffix("<This message was edited>")
        {
            *t = stripped
                .trim_end_matches(|c: char| is_mark(c) || c.is_whitespace())
                .to_string();
            subject = Some(match subject {
                Some(s) => format!("{s}; edited (the export does not say when or how)"),
                None => "Edited (the export does not say when or how)".into(),
            });
        }

        let mut attachment_guids = Vec::new();
        if let Some(name) = media_name {
            let att_guid = format!("{guid}/media");
            let mut att = Attachment {
                guid: att_guid.clone(),
                message_guid: guid.clone(),
                device_path: Some(name.clone()),
                transfer_name: base_name(&name).map(str::to_string),
                mime_type: mime_for(&name),
                uti: None,
                size_bytes: None,
                sha256: None,
                local_path: None,
                rendition: None,
                missing: true,
            };
            let dest = media_root.join(attachments.len().to_string());
            match finder.fetch(&name, &dest) {
                Ok(Some((local, hashed))) => {
                    att.size_bytes = Some(hashed.size_bytes);
                    att.sha256 = Some(hashed.sha256);
                    att.local_path = Some(local);
                    att.missing = false;
                }
                Ok(None) => log.warn(
                    "media file missing",
                    format!(
                        "Line {}: {name} is named in the chat but is not in the export.",
                        m.line
                    ),
                ),
                Err(e) => log.warn(
                    "media file unreadable",
                    format!("Line {}: cannot read {name}: {e}", m.line),
                ),
            }
            attachment_guids.push(att_guid);
            attachments.push(att);
        }

        messages.push(Message {
            guid,
            source_rowid: m.line as i64,
            chat_guid: Some(chat_guid.clone()),
            sender,
            is_from_me,
            service: Service::WhatsApp,
            sent_utc,
            delivered_utc: None,
            read_utc: None,
            edited_utc: None,
            text,
            subject,
            edit_history: Vec::new(),
            unsent,
            unsent_parts: 0,
            unsent_utc: None,
            recently_deleted: false,
            deleted_utc: None,
            reply_to_guid: None,
            tapbacks: Vec::new(),
            attachment_guids,
        });
    }
    messages.sort_by(|a, b| {
        a.sent_utc
            .cmp(&b.sent_utc)
            .then(a.source_rowid.cmp(&b.source_rowid))
    });

    if record.selection.is_none() {
        record.selection = Some(format!(
            "WhatsApp chat export {}{}",
            loaded
                .chat_name
                .as_deref()
                .map(|n| format!("\"{n}\" "))
                .unwrap_or_default(),
            match (options.since, options.until) {
                (None, None) => "(all dates)".to_string(),
                (s, u) => format!(
                    "(from {} to {})",
                    s.map_or("the start".into(), |t| t.to_rfc3339()),
                    u.map_or("the end".into(), |t| t.to_rfc3339())
                ),
            }
        ));
    }
    log.note(
        "Not in WhatsApp chat exports: reactions, replies (which message was answered), read \
         receipts, and exact seconds on Android.",
    );
    record.notes.extend(log.finish());

    let chats = if messages.is_empty() {
        Vec::new()
    } else {
        let is_group = participants.len() > 1;
        vec![Chat {
            guid: chat_guid,
            display_name: if is_group {
                loaded.chat_name.clone()
            } else {
                None
            },
            is_group,
            participants,
            service: Service::WhatsApp,
        }]
    };
    Ok(MessageExtraction {
        record,
        handles: handles.into_values().collect(),
        chats,
        messages,
        attachments,
    })
}

//! WhatsApp's iPhone database (`ChatStorage.sqlite`) into the shared evidence model.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::Path;

use chrono::{DateTime, Utc};
use ingest_imessage::{
    AttachmentSource, ContactBook, IngestOptions, ThreadSummary, handle_matches,
};
use rusqlite::Connection;
use vault_core::{
    Attachment, Chat, ExtractionRecord, Handle, HashedFile, Message, MessageExtraction, Service,
};

use crate::common::{NoteLog, add_source_files, base_name, describe, in_range, mime_for};
use crate::error::{Result, WhatsAppError};
use crate::store::{Media, Row, Session, Store};

/// Every chat and message GUID this crate makes starts with this, so WhatsApp items never
/// collide with iMessage ones.
pub const CHAT_GUID_PREFIX: &str = "whatsapp:";

/// Handle key of WhatsApp's own notices (group changes and the like) that no member sent.
pub const SYSTEM_SENDER_KEY: &str = "whatsapp:system";

/// Handle key of a received message whose sender the database does not record.
pub const UNKNOWN_SENDER_KEY: &str = "whatsapp:unknown-sender";

/// Seconds between the Unix epoch and the Apple epoch (2001-01-01 00:00:00 UTC).
const APPLE_EPOCH_UNIX_SECS: f64 = 978_307_200.0;

// `ZWAMESSAGE.ZMESSAGETYPE` values (iPhone WhatsApp).
const TYPE_TEXT: i64 = 0;
const TYPE_IMAGE: i64 = 1;
const TYPE_VIDEO: i64 = 2;
const TYPE_AUDIO: i64 = 3;
const TYPE_CONTACT: i64 = 4;
const TYPE_LOCATION: i64 = 5;
const TYPE_SYSTEM: i64 = 6;
const TYPE_LINK: i64 = 7;
const TYPE_DOCUMENT: i64 = 8;
const TYPE_GIF: i64 = 11;
const TYPE_DELETED: i64 = 14;
const TYPE_STICKER: i64 = 15;

/// Apple-epoch seconds (`ZMESSAGEDATE`) to UTC, to the millisecond.
pub(crate) fn apple_seconds(secs: f64) -> Option<DateTime<Utc>> {
    if !secs.is_finite() {
        return None;
    }
    let millis = ((secs + APPLE_EPOCH_UNIX_SECS) * 1000.0).round();
    if millis.abs() > 1.0e16 {
        return None;
    }
    DateTime::from_timestamp_millis(millis as i64)
}

/// `+15551234567` for a phone JID (`15551234567@s.whatsapp.net`, also with a `:device`
/// suffix), `None` for groups, broadcast lists and privacy ids (`...@lid`), whose digits are
/// not a phone number.
pub fn jid_phone(jid: &str) -> Option<String> {
    let (user, server) = jid.split_once('@')?;
    if server != "s.whatsapp.net" && server != "c.us" {
        return None;
    }
    let user = user.split(':').next().unwrap_or(user);
    let digits: String = user.chars().filter(char::is_ascii_digit).collect();
    (!digits.is_empty() && digits.len() == user.len()).then(|| format!("+{digits}"))
}

/// True when the user's `filter` (a phone number in any format, or a JID) names `jid`.
fn jid_matches(filter: &str, jid: &str) -> bool {
    let filter = filter.trim();
    if filter.eq_ignore_ascii_case(jid) {
        return true;
    }
    jid_phone(jid).is_some_and(|phone| handle_matches(filter, &phone))
}

/// True for a name that is only a phone number (digits, spaces, `+-()`).
pub(crate) fn looks_like_phone(name: &str) -> bool {
    let name = name.trim();
    name.chars().any(|c| c.is_ascii_digit())
        && name
            .chars()
            .all(|c| c.is_ascii_digit() || " +-().\u{a0}\u{202f}".contains(c))
}

/// Opens a private copy of `db` (and its `-wal`), returning the store and the copy's hashes.
fn open_store(db: &Path, work_dir: &Path) -> Result<(Store, Vec<HashedFile>)> {
    fs::create_dir_all(work_dir).map_err(|e| WhatsAppError::io(work_dir, e))?;
    let scratch = tempfile::Builder::new()
        .prefix("whatsapp-db-")
        .tempdir_in(work_dir)
        .map_err(|e| WhatsAppError::io(work_dir, e))?;
    let (copy, hashes) =
        vault_core::snapshot_sqlite(db, scratch.path()).map_err(|e| WhatsAppError::io(db, e))?;
    // The copy is ours: SQLite may write its `-shm` next to it while replaying the WAL.
    let conn = Connection::open(&copy).map_err(|e| WhatsAppError::db(db, e))?;
    let store = Store::load(&conn, db)?;
    drop(conn);
    drop(scratch);
    Ok((store, hashes))
}

/// Who people are: address book first, then WhatsApp's names, never made up.
struct Names<'a> {
    book: Option<&'a ContactBook>,
    store: &'a Store,
    /// `ZPARTNERNAME` of 1:1 chats, by JID.
    partner: HashMap<&'a str, &'a str>,
    /// `ZWAGROUPMEMBER.ZCONTACTNAME`, by JID.
    member: HashMap<&'a str, &'a str>,
}

impl<'a> Names<'a> {
    fn new(store: &'a Store, book: Option<&'a ContactBook>) -> Self {
        let partner = store
            .sessions
            .iter()
            .filter(|s| !s.is_group)
            .filter_map(|s| Some((s.jid.as_str(), s.partner_name.as_deref()?)))
            .collect();
        let mut member = HashMap::new();
        for m in store.members.values() {
            if let Some(name) = m.contact_name.as_deref() {
                member.entry(m.jid.as_str()).or_insert(name);
            }
        }
        Names {
            book,
            store,
            partner,
            member,
        }
    }

    fn name(&self, jid: &str) -> Option<String> {
        let clean = |s: &str| {
            let s = s.trim();
            (!s.is_empty() && !looks_like_phone(s)).then(|| s.to_string())
        };
        if let (Some(book), Some(phone)) = (self.book, jid_phone(jid))
            && let Some(name) = book.name_for(&phone)
        {
            return Some(name.to_string());
        }
        self.store
            .push_names
            .get(jid)
            .and_then(|n| clean(n))
            .or_else(|| self.partner.get(jid).and_then(|n| clean(n)))
            .or_else(|| self.member.get(jid).and_then(|n| clean(n)))
    }

    fn handle(&self, jid: &str) -> Handle {
        Handle {
            key: jid.to_string(),
            raw: jid.to_string(),
            display_name: self.name(jid),
            service: Some(Service::WhatsApp),
        }
    }
}

fn chat_guid(session: &Session) -> String {
    format!("{CHAT_GUID_PREFIX}{}", session.jid)
}

/// Everyone in a chat except the device owner, as JIDs, in a stable order.
fn session_participants(store: &Store, session: &Session) -> Vec<String> {
    if !session.is_group {
        return vec![session.jid.clone()];
    }
    let mut members: Vec<(i64, &str)> = store
        .members
        .iter()
        .filter(|(_, m)| m.session == Some(session.pk))
        .map(|(pk, m)| (*pk, m.jid.as_str()))
        .collect();
    members.sort();
    let mut out: Vec<String> = Vec::new();
    for (_, jid) in members {
        if !out.iter().any(|j| j == jid) {
            out.push(jid.to_string());
        }
    }
    out
}

fn open_book(address_book: Option<&Path>) -> Result<(Option<ContactBook>, Vec<HashedFile>)> {
    let Some(path) = address_book else {
        return Ok((None, Vec::new()));
    };
    let book = ContactBook::open(path)?;
    let hashed = vault_core::hash::hash_file(path, path.display().to_string())
        .map_err(|e| WhatsAppError::io(path, e))?;
    Ok((Some(book), vec![hashed]))
}

/// Per chat: message count, first and last time.
type ChatStats = (u64, Option<DateTime<Utc>>, Option<DateTime<Utc>>);

/// Lists every chat in a WhatsApp `ChatStorage.sqlite`, most messages first (ties: most
/// recent first, then GUID).
///
/// `address_book` (iOS `AddressBook.sqlitedb`) names people by phone number. Private copies of
/// the database are made inside `work_dir` and removed before returning.
pub fn list_threads(
    db: &Path,
    address_book: Option<&Path>,
    work_dir: &Path,
) -> Result<Vec<ThreadSummary>> {
    let (book, _) = open_book(address_book)?;
    let (store, _) = open_store(db, work_dir)?;
    let names = Names::new(&store, book.as_ref());
    let mut stats: HashMap<i64, ChatStats> = HashMap::new();
    for row in &store.messages {
        let Some(session) = row.session else { continue };
        let at = row.date.and_then(apple_seconds);
        let entry = stats.entry(session).or_insert((0, None, None));
        entry.0 += 1;
        if let Some(at) = at {
            entry.1 = Some(entry.1.map_or(at, |f| f.min(at)));
            entry.2 = Some(entry.2.map_or(at, |l| l.max(at)));
        }
    }
    let mut out: Vec<ThreadSummary> = store
        .sessions
        .iter()
        .map(|s| {
            let (count, first, last) = stats.get(&s.pk).copied().unwrap_or((0, None, None));
            ThreadSummary {
                chat_guid: chat_guid(s),
                chat_identifier: Some(s.jid.clone()),
                display_name: if s.is_group {
                    s.partner_name.clone()
                } else {
                    None
                },
                is_group: s.is_group,
                service: Service::WhatsApp,
                participants: session_participants(&store, s)
                    .iter()
                    .map(|jid| names.handle(jid))
                    .collect(),
                message_count: count,
                first_utc: first,
                last_utc: last,
            }
        })
        .collect();
    out.sort_by(|a, b| {
        b.message_count
            .cmp(&a.message_count)
            .then(b.last_utc.cmp(&a.last_utc))
            .then(a.chat_guid.cmp(&b.chat_guid))
    });
    Ok(out)
}

/// The quoted message's stanza id from `ZMETADATA` (a protobuf whose field 5 holds it).
fn quoted_stanza(metadata: &[u8]) -> Option<String> {
    fn varint(bytes: &[u8], pos: &mut usize) -> Option<u64> {
        let mut value = 0u64;
        for shift in (0..64).step_by(7) {
            let byte = *bytes.get(*pos)?;
            *pos += 1;
            value |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Some(value);
            }
        }
        None
    }
    let mut pos = 0;
    while pos < metadata.len() {
        let tag = varint(metadata, &mut pos)?;
        match tag & 7 {
            0 => {
                varint(metadata, &mut pos)?;
            }
            1 => pos = pos.checked_add(8)?,
            5 => pos = pos.checked_add(4)?,
            2 => {
                let len = usize::try_from(varint(metadata, &mut pos)?).ok()?;
                let end = pos.checked_add(len)?;
                let field = metadata.get(pos..end)?;
                if tag >> 3 == 5 {
                    let id = std::str::from_utf8(field).ok()?.trim();
                    return (!id.is_empty()).then(|| id.to_string());
                }
                pos = end;
            }
            _ => return None,
        }
    }
    None
}

/// `"0:42"` for 42 seconds.
fn duration_words(secs: i64) -> String {
    let secs = secs.max(0);
    if secs >= 3600 {
        format!("{}:{:02}:{:02}", secs / 3600, (secs / 60) % 60, secs % 60)
    } else {
        format!("{}:{:02}", secs / 60, secs % 60)
    }
}

/// `Name (+1 555 ...)` from a contact card.
fn contact_card_words(media: &Media) -> String {
    let card = media.vcard_string.as_deref().unwrap_or("");
    let field = |prefix: &str| -> Vec<String> {
        card.lines()
            .filter(|l| l.to_ascii_uppercase().starts_with(prefix))
            .filter_map(|l| l.rsplit_once(':').map(|(_, v)| v.trim().to_string()))
            .filter(|v| !v.is_empty())
            .collect()
    };
    let name = media
        .vcard_name
        .clone()
        .or_else(|| media.title.clone())
        .or_else(|| field("FN").into_iter().next());
    let phones = field("TEL");
    match (name, phones.is_empty()) {
        (Some(n), true) => n,
        (Some(n), false) => format!("{n} ({})", phones.join(", ")),
        (None, false) => phones.join(", "),
        (None, true) => "no details recorded".to_string(),
    }
}

/// What the PDF shows above the text for anything that is not plain text.
fn kind_label(row: &Row, media: Option<&Media>) -> Option<String> {
    let kind = row.kind.unwrap_or(TYPE_TEXT);
    let file_ext = media
        .and_then(|m| m.local_path.as_deref())
        .and_then(|p| p.rsplit('.').next())
        .map(str::to_ascii_lowercase);
    Some(match kind {
        TYPE_TEXT | TYPE_LINK | TYPE_DELETED => return None,
        TYPE_IMAGE => "Photo".to_string(),
        TYPE_VIDEO => "Video".to_string(),
        TYPE_AUDIO => {
            let what = if file_ext.as_deref() == Some("opus") {
                "Voice note"
            } else {
                "Audio"
            };
            match media.and_then(|m| m.duration).filter(|d| *d > 0) {
                Some(d) => format!("{what} ({})", duration_words(d)),
                None => what.to_string(),
            }
        }
        TYPE_CONTACT => format!(
            "Contact card: {}",
            media.map_or_else(|| "no details recorded".into(), contact_card_words)
        ),
        TYPE_LOCATION => match media.and_then(|m| Some((m.latitude?, m.longitude?))) {
            Some((lat, lon)) => format!("Location: {lat:.6}, {lon:.6}"),
            None => "Location (no coordinates recorded)".to_string(),
        },
        TYPE_SYSTEM => "WhatsApp notice".to_string(),
        TYPE_DOCUMENT => match media.and_then(|m| m.title.as_deref()) {
            Some(title) => format!("Document: {title}"),
            None => "Document".to_string(),
        },
        TYPE_GIF => "GIF".to_string(),
        TYPE_STICKER => "Sticker".to_string(),
        other => format!("WhatsApp item of type {other} (not decoded by this tool)"),
    })
}

/// True for message types that carry a file.
fn has_file(kind: i64) -> bool {
    matches!(
        kind,
        TYPE_IMAGE | TYPE_VIDEO | TYPE_AUDIO | TYPE_DOCUMENT | TYPE_GIF | TYPE_STICKER
    )
}

/// Reads a WhatsApp `ChatStorage.sqlite` into a [`MessageExtraction`].
///
/// - `address_book`: optional iOS `AddressBook.sqlitedb`; people are named from it first (by
///   phone number), else by the name they set in WhatsApp, else shown by number only.
/// - `source`: where media files come from. Device paths are `ZMEDIALOCALPATH` as stored
///   (`Media/<jid>/a/b/<id>.jpg`, relative to the app group's `Message/` folder).
/// - `work_dir`: media are copied to `work_dir/whatsapp-attachments/<n>/`; the private
///   database copy is made there too and removed before returning.
/// - `record`: the chain-of-custody record started by the caller; the database and address
///   book hashes are added (unless the same digest is listed), `selection` is filled when
///   empty, and warnings are appended to `notes`.
///
/// Chat GUIDs are `whatsapp:<chat JID>`; message GUIDs are
/// `whatsapp:<chat JID>:<0|1 from me>:<stanza id>`. Handle keys are JIDs exactly as stored.
/// Deleted-for-everyone messages are marked `unsent`. Messages are sorted by `sent_utc`,
/// then `source_rowid` (`ZWAMESSAGE.Z_PK`).
pub fn ingest(
    db: &Path,
    address_book: Option<&Path>,
    options: &IngestOptions,
    source: &dyn AttachmentSource,
    work_dir: &Path,
    mut record: ExtractionRecord,
) -> Result<MessageExtraction> {
    let mut log = NoteLog::default();
    let (book, book_hashes) = open_book(address_book)?;
    let (store, db_hashes) = open_store(db, work_dir)?;
    add_source_files(&mut record, &db_hashes);
    add_source_files(&mut record, &book_hashes);
    if record.selection.is_none() {
        record.selection = Some(format!("WhatsApp: {}", describe(options)));
    }
    let names = Names::new(&store, book.as_ref());

    // Which chats are selected.
    let selecting = !options.chat_guids.is_empty() || !options.handles.is_empty();
    let mut selected: BTreeSet<i64> = BTreeSet::new();
    for guid in &options.chat_guids {
        let session = store
            .sessions
            .iter()
            .find(|s| &chat_guid(s) == guid)
            .ok_or_else(|| WhatsAppError::UnknownChat(guid.clone()))?;
        selected.insert(session.pk);
    }
    for filter in &options.handles {
        let mut any = false;
        for s in &store.sessions {
            if session_participants(&store, s)
                .iter()
                .any(|jid| jid_matches(filter, jid))
            {
                selected.insert(s.pk);
                any = true;
            }
        }
        if !any {
            log.warn(
                "unmatched person filter",
                format!("No WhatsApp chat includes \"{filter}\"."),
            );
        }
    }
    let sessions: HashMap<i64, &Session> = store.sessions.iter().map(|s| (s.pk, s)).collect();

    // GUIDs of every row first, so replies can point at messages outside the selection.
    let mut guids: HashMap<i64, String> = HashMap::new();
    let mut by_stanza: HashMap<&str, String> = HashMap::new();
    let mut by_stanza_prefix: HashMap<String, Option<String>> = HashMap::new();
    let mut used: HashSet<String> = HashSet::new();
    for row in &store.messages {
        let chat_jid = row
            .session
            .and_then(|pk| sessions.get(&pk))
            .map_or("unknown-chat", |s| s.jid.as_str());
        let mut guid = match &row.stanza {
            Some(stanza) => format!(
                "{CHAT_GUID_PREFIX}{chat_jid}:{}:{stanza}",
                u8::from(row.from_me)
            ),
            None => format!("{CHAT_GUID_PREFIX}{chat_jid}:pk{}", row.pk),
        };
        if !used.insert(guid.clone()) {
            guid = format!("{guid}:pk{}", row.pk);
            used.insert(guid.clone());
        }
        if let Some(stanza) = &row.stanza {
            by_stanza.entry(stanza.as_str()).or_insert(guid.clone());
            if stanza.len() >= 17
                && let Some(prefix) = stanza.get(..17)
            {
                by_stanza_prefix
                    .entry(prefix.to_string())
                    .and_modify(|g| {
                        // Two rows share the prefix: never guess between them.
                        if g.as_deref() != Some(guid.as_str()) {
                            *g = None;
                        }
                    })
                    .or_insert(Some(guid.clone()));
            }
        }
        guids.insert(row.pk, guid);
    }

    let mut handles: BTreeMap<String, Handle> = BTreeMap::new();
    let mut chat_participants: BTreeMap<i64, Vec<String>> = BTreeMap::new();
    let mut messages: Vec<Message> = Vec::new();
    let mut attachments: Vec<Attachment> = Vec::new();
    let mut counts: BTreeMap<&'static str, usize> = BTreeMap::new();
    let attach_root = work_dir.join("whatsapp-attachments");

    for row in &store.messages {
        let Some(session) = row.session.and_then(|pk| sessions.get(&pk).copied()) else {
            log.warn(
                "message without a chat",
                format!("Skipped ZWAMESSAGE row {}: it belongs to no chat.", row.pk),
            );
            continue;
        };
        if selecting && !selected.contains(&session.pk) {
            continue;
        }
        let Some(sent_utc) = row.date.and_then(apple_seconds) else {
            log.warn(
                "message without a time",
                format!(
                    "Skipped ZWAMESSAGE row {}: it has no readable date.",
                    row.pk
                ),
            );
            continue;
        };
        if !in_range(options, sent_utc) {
            continue;
        }
        let Some(guid) = guids.get(&row.pk).cloned() else {
            continue;
        };
        let kind = row.kind.unwrap_or(TYPE_TEXT);
        let media = store.media.get(&row.pk);

        // Sender.
        let sender = if row.from_me {
            None
        } else if session.is_group {
            let member = row
                .group_member
                .and_then(|pk| store.members.get(&pk))
                .map(|m| m.jid.clone())
                .or_else(|| row.from_jid.clone().filter(|j| *j != session.jid));
            Some(match member {
                Some(jid) => jid,
                None if kind == TYPE_SYSTEM => SYSTEM_SENDER_KEY.to_string(),
                None => UNKNOWN_SENDER_KEY.to_string(),
            })
        } else if kind == TYPE_SYSTEM {
            Some(SYSTEM_SENDER_KEY.to_string())
        } else {
            Some(session.jid.clone())
        };
        if let Some(key) = &sender {
            let handle = match key.as_str() {
                SYSTEM_SENDER_KEY => Handle {
                    key: key.clone(),
                    raw: String::new(),
                    display_name: Some("WhatsApp (system notice)".into()),
                    service: Some(Service::WhatsApp),
                },
                UNKNOWN_SENDER_KEY => Handle {
                    key: key.clone(),
                    raw: String::new(),
                    display_name: None,
                    service: Some(Service::WhatsApp),
                },
                jid => names.handle(jid),
            };
            handles.entry(key.clone()).or_insert(handle);
            if key != SYSTEM_SENDER_KEY && key != UNKNOWN_SENDER_KEY {
                let list = chat_participants.entry(session.pk).or_default();
                if !list.contains(key) {
                    list.push(key.clone());
                }
            }
        }

        // Text and label.
        let mut subject = kind_label(row, media);
        let mut text = row.text.clone();
        if kind == TYPE_SYSTEM {
            // A bare number is an event code, not words anyone wrote.
            if let Some(code) = text.as_deref().and_then(|t| t.trim().parse::<i64>().ok()) {
                text = None;
                subject = Some(format!("WhatsApp notice (event code {code})"));
            }
            *counts.entry("notices").or_default() += 1;
        }
        if text.is_none()
            && !matches!(kind, TYPE_DOCUMENT | TYPE_CONTACT | TYPE_LOCATION)
            && let Some(title) = media.and_then(|m| m.title.clone())
        {
            // A photo's or video's caption.
            text = Some(title);
        }
        if kind == TYPE_LOCATION
            && let Some(place) = media.and_then(|m| m.title.clone())
        {
            text = text.or(Some(place));
        }
        let unsent = kind == TYPE_DELETED;
        if unsent {
            *counts.entry("deleted").or_default() += 1;
        }
        if !matches!(
            kind,
            TYPE_TEXT
                | TYPE_IMAGE
                | TYPE_VIDEO
                | TYPE_AUDIO
                | TYPE_CONTACT
                | TYPE_LOCATION
                | TYPE_SYSTEM
                | TYPE_LINK
                | TYPE_DOCUMENT
                | TYPE_GIF
                | TYPE_DELETED
                | TYPE_STICKER
        ) {
            log.warn(
                "unknown message type",
                format!(
                    "ZWAMESSAGE row {} has type {kind}, which this tool does not decode; it is \
                     kept with its text, if any.",
                    row.pk
                ),
            );
        }

        // Reply target.
        // Replies keep the quoted message's id in `ZMETADATA`, on the media item in current
        // versions and on the message in some older ones.
        let quoted = row
            .metadata
            .as_deref()
            .or_else(|| media.and_then(|m| m.metadata.as_deref()))
            .and_then(quoted_stanza);
        let reply_to_guid = match &quoted {
            Some(id) => by_stanza.get(id.as_str()).cloned().or_else(|| {
                id.get(..17)
                    .and_then(|p| by_stanza_prefix.get(p).cloned().flatten())
            }),
            None => None,
        }
        .or_else(|| row.parent.and_then(|pk| guids.get(&pk).cloned()));
        if let (Some(id), None) = (&quoted, &reply_to_guid) {
            log.warn(
                "reply to a message not in the database",
                format!(
                    "ZWAMESSAGE row {} replies to message {id}, which is not in this database.",
                    row.pk
                ),
            );
        }

        // Media file.
        let mut attachment_guids = Vec::new();
        if let Some(media) = media.filter(|m| has_file(kind) || m.local_path.is_some()) {
            let att_guid = format!("{guid}/media");
            let device_path = media.local_path.clone();
            let transfer_name = device_path
                .as_deref()
                .and_then(base_name)
                .map(str::to_string)
                .or_else(|| {
                    (kind == TYPE_DOCUMENT)
                        .then(|| media.title.clone())
                        .flatten()
                });
            let mut att = Attachment {
                guid: att_guid.clone(),
                message_guid: guid.clone(),
                device_path: device_path.clone(),
                mime_type: transfer_name.as_deref().and_then(mime_for),
                transfer_name,
                uti: None,
                size_bytes: media.file_size,
                sha256: None,
                local_path: None,
                rendition: None,
                missing: true,
            };
            match device_path {
                None => log.warn(
                    "media not on the phone",
                    format!(
                        "ZWAMESSAGE row {} ({}): the file was never downloaded to the phone, \
                         so it is not in the backup.",
                        row.pk,
                        subject.as_deref().unwrap_or("media")
                    ),
                ),
                Some(path) => {
                    let dest = attach_root.join(attachments.len().to_string());
                    match source.fetch(&path, &dest) {
                        Ok(Some((local, hashed))) => {
                            att.size_bytes = Some(hashed.size_bytes);
                            att.sha256 = Some(hashed.sha256);
                            att.local_path = Some(local);
                            att.missing = false;
                        }
                        Ok(None) => log.warn(
                            "media file missing",
                            format!(
                                "ZWAMESSAGE row {}: {path} is listed but not in the source.",
                                row.pk
                            ),
                        ),
                        Err(e) => log.warn(
                            "media file unreadable",
                            format!("ZWAMESSAGE row {}: cannot read {path}: {e}", row.pk),
                        ),
                    }
                }
            }
            attachment_guids.push(att_guid);
            attachments.push(att);
        }

        messages.push(Message {
            guid,
            source_rowid: row.pk,
            chat_guid: Some(chat_guid(session)),
            sender,
            is_from_me: row.from_me,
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
            reply_to_guid,
            tapbacks: Vec::new(),
            attachment_guids,
        });
        chat_participants.entry(session.pk).or_default();
    }

    // Chats that kept at least one message, with every known member.
    let mut chats = Vec::new();
    for (pk, seen) in &chat_participants {
        let Some(session) = sessions.get(pk) else {
            continue;
        };
        let mut participants = session_participants(&store, session);
        for jid in seen {
            if !participants.contains(jid) {
                participants.push(jid.clone());
            }
        }
        for jid in &participants {
            handles
                .entry(jid.clone())
                .or_insert_with(|| names.handle(jid));
        }
        chats.push(Chat {
            guid: chat_guid(session),
            display_name: if session.is_group {
                session.partner_name.clone()
            } else {
                None
            },
            participants,
            is_group: session.is_group,
            service: Service::WhatsApp,
        });
    }

    messages.sort_by(|a, b| {
        a.sent_utc
            .cmp(&b.sent_utc)
            .then(a.source_rowid.cmp(&b.source_rowid))
    });

    log.note(
        "WhatsApp names: from the phone's contacts when the number matches, otherwise the name \
         the person set in WhatsApp, otherwise the number only. Privacy ids (@lid) have no \
         number and are never matched to contacts.",
    );
    if let Some(n) = counts.get("deleted") {
        log.note(format!(
            "{n} message(s) were deleted for everyone by their sender; WhatsApp keeps only the \
             fact that they existed, not their words."
        ));
    }
    log.note(
        "Not read from WhatsApp: reactions, edit history, delivered/read receipts and calls \
         (calls are kept in a separate CallHistory database).",
    );
    record.notes.extend(log.finish());

    Ok(MessageExtraction {
        record,
        handles: handles.into_values().collect(),
        chats,
        messages,
        attachments,
    })
}

#[cfg(test)]
mod unit {
    use super::*;

    #[test]
    fn phone_jids_only() {
        assert_eq!(
            jid_phone("15550100123@s.whatsapp.net").as_deref(),
            Some("+15550100123")
        );
        assert_eq!(
            jid_phone("15550100123:4@s.whatsapp.net").as_deref(),
            Some("+15550100123")
        );
        assert_eq!(jid_phone("120363000000000001@g.us"), None);
        assert_eq!(jid_phone("123456789012345@lid"), None);
        assert!(jid_matches("(555) 010-0123", "15550100123@s.whatsapp.net"));
        assert!(!jid_matches("5550100123", "15550100123@lid"));
    }

    #[test]
    fn quoted_id_from_metadata() {
        let mut meta = vec![0x08, 0x01, 0x2a, 20];
        meta.extend_from_slice(b"3EB0AAAAAAAAAAAAAAAA");
        meta.extend_from_slice(&[0x10, 0x02]);
        assert_eq!(
            quoted_stanza(&meta).as_deref(),
            Some("3EB0AAAAAAAAAAAAAAAA")
        );
        assert_eq!(quoted_stanza(&[0x2a, 200, 1]), None);
        assert_eq!(quoted_stanza(&[0xff; 12]), None);
        assert_eq!(quoted_stanza(&[]), None);
    }

    #[test]
    fn apple_time_bounds() {
        assert_eq!(apple_seconds(0.0).map(|t| t.timestamp()), Some(978_307_200));
        assert_eq!(apple_seconds(f64::NAN), None);
        assert_eq!(apple_seconds(1.0e300), None);
    }
}

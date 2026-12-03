//! Fixture writers for tests (feature `testkit`).
//!
//! [`write_sms_db`] writes an `sms.db` with the iOS 17/18 table layout that
//! `imessage-database` reads, filled with clearly fictional people ("Alex Example",
//! `+1 555 01xx` numbers, `example.com` emails). [`write_address_book`] and
//! [`write_mac_address_book`] write matching contacts, and [`write_attachment_files`] writes the
//! attachment files the database names.
//!
//! The `attributedBody` blobs are real typedstream archives (the `NSMutableAttributedString`
//! layout Messages writes, with one `__kIMMessagePartAttributeName` run), built by
//! [`attributed_body`]; edit history and unsent markers are binary plists in
//! `message_summary_info`, as on a device.

use std::error::Error;
use std::path::{Path, PathBuf};

use chrono::{DateTime, TimeZone, Utc};
use imessage_database::plist::{Dictionary, Value};
use rusqlite::{Connection, params};

/// Error type of the fixture writers.
pub type TestkitResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

/// Which database to write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Scenario {
    /// Everything: a 1:1 chat with Alex, a group chat, an SMS notice chat, plain text,
    /// an `attributedBody`-only row, tapbacks (added, removed, `bp:` and emoji), an edited
    /// message with history, a fully unsent message, an inline reply, attachments (PNG present,
    /// HEIC present when `sips` exists, audio missing) and a Recently Deleted message (delete
    /// date in seconds). [`add_received_recently_deleted`] adds a second one (received,
    /// delete date in nanoseconds).
    Standard,
    /// Only the 1:1 chat with Alex and two plain text messages.
    Minimal,
}

/// Handle ids (as stored on the device).
pub mod handles {
    /// Alex Example (iMessage and SMS handles share this id).
    pub const ALEX: &str = "+15550100";
    /// Jordan Sample; the address book stores the number as `(202) 555-0101`.
    pub const JORDAN: &str = "+12025550101";
    /// Sam Placeholder; the address book stores `Sam.Placeholder@Example.com`.
    pub const SAM: &str = "sam.placeholder@example.com";
    /// An SMS sender whose contact card has only an organization name.
    pub const CLINIC: &str = "+12025550199";
}

/// Contact names written by [`write_address_book`].
pub mod names {
    /// Name for [`handles::ALEX`](super::handles::ALEX).
    pub const ALEX: &str = "Alex Example";
    /// Name for [`handles::JORDAN`](super::handles::JORDAN).
    pub const JORDAN: &str = "Jordan Sample";
    /// Name for [`handles::SAM`](super::handles::SAM).
    pub const SAM: &str = "Sam Placeholder";
    /// Organization-only card for [`handles::CLINIC`](super::handles::CLINIC).
    pub const CLINIC: &str = "Example Pediatrics";
}

/// Chat GUIDs.
pub mod chats {
    /// 1:1 chat with Alex.
    pub const ALEX: &str = "iMessage;-;+15550100";
    /// Group chat "Family Logistics" with Alex, Jordan and Sam.
    pub const GROUP: &str = "iMessage;+;chat100000000000000001";
    /// SMS chat with the clinic.
    pub const CLINIC: &str = "SMS;-;+12025550199";
    /// Display name of [`GROUP`].
    pub const GROUP_NAME: &str = "Family Logistics";
}

/// Message GUIDs.
pub mod guids {
    /// Alex: plain text question.
    pub const ALEX_ASKS: &str = "E1000000-0000-4000-8000-000000000001";
    /// Me: plain text answer (target of the like / removed like and of the inline reply).
    pub const ME_CONFIRMS: &str = "E1000000-0000-4000-8000-000000000002";
    /// Alex: text only in `attributedBody`.
    pub const ATTRIBUTED_ONLY: &str = "E1000000-0000-4000-8000-000000000003";
    /// Me: Love tapback on [`ATTRIBUTED_ONLY`].
    pub const TAPBACK_LOVE: &str = "E1000000-0000-4000-8000-000000000004";
    /// Alex: Like tapback on [`ME_CONFIRMS`].
    pub const TAPBACK_LIKE: &str = "E1000000-0000-4000-8000-000000000005";
    /// Alex: removed Like on [`ME_CONFIRMS`].
    pub const TAPBACK_LIKE_REMOVED: &str = "E1000000-0000-4000-8000-000000000006";
    /// Me: edited message ("See you at 6." then "See you at 6:30.").
    pub const EDITED: &str = "E1000000-0000-4000-8000-000000000007";
    /// Alex: fully unsent message.
    pub const UNSENT: &str = "E1000000-0000-4000-8000-000000000008";
    /// Alex: inline reply to [`ME_CONFIRMS`].
    pub const INLINE_REPLY: &str = "E1000000-0000-4000-8000-000000000009";
    /// Alex: PNG image.
    pub const IMAGE: &str = "E1000000-0000-4000-8000-000000000010";
    /// Me: HEIC photo and a voice message whose file is missing.
    pub const HEIC_AND_AUDIO: &str = "E1000000-0000-4000-8000-000000000011";
    /// Alex: sent as SMS, one day later.
    pub const SMS_FALLBACK: &str = "E1000000-0000-4000-8000-000000000012";
    /// Me: Emphasize tapback on [`IMAGE`] with a `bp:` prefix.
    pub const TAPBACK_EMPHASIZE: &str = "E1000000-0000-4000-8000-000000000013";
    /// Alex: emoji tapback on [`EDITED`].
    pub const TAPBACK_EMOJI: &str = "E1000000-0000-4000-8000-000000000014";
    /// Me: message in Recently Deleted (no `chat_message_join` row); its `delete_date` is
    /// stored in seconds ([`RECENTLY_DELETED_AT`](super::RECENTLY_DELETED_AT)).
    pub const RECENTLY_DELETED: &str = "E1000000-0000-4000-8000-000000000015";
    /// Alex: received message the owner deleted, in Recently Deleted; only written by
    /// [`add_received_recently_deleted`](super::add_received_recently_deleted). Its
    /// `delete_date` is stored in nanoseconds ([`RECEIVED_DELETED_AT`](super::RECEIVED_DELETED_AT)).
    pub const RECENTLY_DELETED_RECEIVED: &str = "E1000000-0000-4000-8000-000000000016";
    /// Group: Alex asks.
    pub const GROUP_ALEX: &str = "E2000000-0000-4000-8000-000000000001";
    /// Group: Jordan answers.
    pub const GROUP_JORDAN: &str = "E2000000-0000-4000-8000-000000000002";
    /// Group: Sam answers.
    pub const GROUP_SAM: &str = "E2000000-0000-4000-8000-000000000003";
    /// Group: me.
    pub const GROUP_ME: &str = "E2000000-0000-4000-8000-000000000004";
    /// Group: Jordan's Laugh tapback on [`GROUP_ME`].
    pub const GROUP_TAPBACK: &str = "E2000000-0000-4000-8000-000000000005";
    /// Clinic SMS notice.
    pub const CLINIC_NOTICE: &str = "E3000000-0000-4000-8000-000000000001";
}

/// Attachment GUIDs and device paths.
pub mod attachments {
    /// PNG on [`guids::IMAGE`](super::guids::IMAGE).
    pub const PNG_GUID: &str = "at_0_E1000000-0000-4000-8000-000000000101";
    /// Device path of the PNG.
    pub const PNG_PATH: &str =
        "~/Library/SMS/Attachments/3a/10/E1000000-0000-4000-8000-000000000101/IMG_0001.PNG";
    /// HEIC on [`guids::HEIC_AND_AUDIO`](super::guids::HEIC_AND_AUDIO).
    pub const HEIC_GUID: &str = "at_0_E1000000-0000-4000-8000-000000000102";
    /// Device path of the HEIC.
    pub const HEIC_PATH: &str =
        "~/Library/SMS/Attachments/3b/11/E1000000-0000-4000-8000-000000000102/IMG_0002.HEIC";
    /// Voice message on [`guids::HEIC_AND_AUDIO`](super::guids::HEIC_AND_AUDIO); never written.
    pub const AUDIO_GUID: &str = "at_1_E1000000-0000-4000-8000-000000000103";
    /// Device path of the voice message.
    pub const AUDIO_PATH: &str =
        "~/Library/SMS/Attachments/3c/12/E1000000-0000-4000-8000-000000000103/Audio Message.caf";
}

/// A valid 1x1 RGBA PNG.
pub const PNG_1X1: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

/// When [`guids::UNSENT`] was unsent (its `date_edited`).
pub fn unsent_at() -> DateTime<Utc> {
    at(31)
}

/// `delete_date` of [`guids::RECENTLY_DELETED`] (stored as whole seconds).
pub const RECENTLY_DELETED_AT: i64 = 46;

/// `delete_date` of [`guids::RECENTLY_DELETED_RECEIVED`] (stored as nanoseconds, with a
/// sub-second part): `at(RECEIVED_DELETED_AT)` plus 250 ms.
pub const RECEIVED_DELETED_AT: i64 = 48;

/// First message time of the Standard scenario: 2024-03-01 15:00:00 UTC.
pub fn base_time() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2024, 3, 1, 15, 0, 0)
        .single()
        .unwrap_or_default()
}

/// `base_time()` plus `minutes`.
pub fn at(minutes: i64) -> DateTime<Utc> {
    base_time() + chrono::Duration::minutes(minutes)
}

const APPLE_EPOCH_UNIX_SECS: i64 = 978_307_200;

/// Seconds since 2001-01-01 UTC.
pub fn apple_secs(t: DateTime<Utc>) -> i64 {
    t.timestamp() - APPLE_EPOCH_UNIX_SECS
}

/// Nanoseconds since 2001-01-01 UTC (how modern rows store dates).
pub fn apple_nanos(t: DateTime<Utc>) -> i64 {
    apple_secs(t) * 1_000_000_000 + i64::from(t.timestamp_subsec_nanos())
}

// Typedstream template of a one-run NSMutableAttributedString as Messages writes it:
// header, class chain, NSString text, one range (index 1, UTF-16 length), and the attribute
// dictionary {__kIMMessagePartAttributeName: 0}.
const TS_PREFIX: &[u8] = b"\x04\x0bstreamtyped\x81\xe8\x03\x84\x01\x40\x84\x84\x84\x19\
NSMutableAttributedString\x00\x84\x84\x12NSAttributedString\x00\x84\x84\x08NSObject\x00\
\x85\x92\x84\x84\x84\x0fNSMutableString\x01\x84\x84\x08NSString\x01\x95\x84\x01\x2b";
const TS_MID: &[u8] = b"\x86\x84\x02\x69\x49\x01";
const TS_SUFFIX: &[u8] = b"\x92\x84\x84\x84\x0cNSDictionary\x00\x95\x84\x01\x69\x01\x92\x84\
\x98\x98\x1d__kIMMessagePartAttributeName\x86\x92\x84\x84\x84\x08NSNumber\x00\x84\x84\x07\
NSValue\x00\x95\x84\x01\x2a\x84\x9b\x9b\x00\x86\x86\x86";

/// Typedstream integer: one byte below 0x80, else a tagged 16- or 32-bit little-endian value.
fn ts_int(out: &mut Vec<u8>, value: usize) {
    if value < 0x80 {
        out.push(value as u8);
    } else if let Ok(v) = u16::try_from(value)
        && v <= 0x7FFF
    {
        out.push(0x81);
        out.extend_from_slice(&v.to_le_bytes());
    } else {
        out.push(0x82);
        out.extend_from_slice(&(value as u32).to_le_bytes());
    }
}

/// A real typedstream `attributedBody` blob holding `text` as one message part.
pub fn attributed_body(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(TS_PREFIX.len() + text.len() + 128);
    out.extend_from_slice(TS_PREFIX);
    ts_int(&mut out, text.len());
    out.extend_from_slice(text.as_bytes());
    out.extend_from_slice(TS_MID);
    ts_int(&mut out, text.encode_utf16().count());
    out.extend_from_slice(TS_SUFFIX);
    out
}

fn binary_plist(value: Value) -> TestkitResult<Vec<u8>> {
    let mut out = Vec::new();
    value.to_writer_binary(&mut out)?;
    Ok(out)
}

fn original_parts(text_len: usize) -> Value {
    let mut part = Dictionary::new();
    part.insert("le".into(), Value::Integer((text_len as i64).into()));
    part.insert("lo".into(), Value::Integer(0.into()));
    let mut otr = Dictionary::new();
    otr.insert("0".into(), Value::Dictionary(part));
    Value::Dictionary(otr)
}

/// `message_summary_info` for a one-part message edited through `versions` (oldest first,
/// the last one being the current text).
pub fn edit_summary(versions: &[(DateTime<Utc>, &str)]) -> TestkitResult<Vec<u8>> {
    let events: Vec<Value> = versions
        .iter()
        .map(|(when, text)| {
            let mut event = Dictionary::new();
            event.insert("d".into(), Value::Real(apple_secs(*when) as f64));
            event.insert("t".into(), Value::Data(attributed_body(text)));
            Value::Dictionary(event)
        })
        .collect();
    let mut ec = Dictionary::new();
    ec.insert("0".into(), Value::Array(events));
    let mut root = Dictionary::new();
    let first_len = versions.first().map(|(_, t)| t.len()).unwrap_or(0);
    root.insert("otr".into(), original_parts(first_len));
    root.insert("ec".into(), Value::Dictionary(ec));
    root.insert("ep".into(), Value::Array(vec![Value::Integer(0.into())]));
    binary_plist(Value::Dictionary(root))
}

/// `message_summary_info` for a one-part message that was unsent.
pub fn unsent_summary(original_len: usize) -> TestkitResult<Vec<u8>> {
    let mut root = Dictionary::new();
    root.insert("otr".into(), original_parts(original_len));
    root.insert("rp".into(), Value::Array(vec![Value::Integer(0.into())]));
    binary_plist(Value::Dictionary(root))
}

const SMS_SCHEMA: &str = "
CREATE TABLE _SqliteDatabaseProperties (key TEXT, value TEXT, UNIQUE(key));
CREATE TABLE handle (
    ROWID INTEGER PRIMARY KEY AUTOINCREMENT UNIQUE, id TEXT NOT NULL, country TEXT,
    service TEXT NOT NULL, uncanonicalized_id TEXT, person_centric_id TEXT,
    UNIQUE (id, service));
CREATE TABLE chat (
    ROWID INTEGER PRIMARY KEY AUTOINCREMENT, guid TEXT UNIQUE NOT NULL, style INTEGER,
    state INTEGER, account_id TEXT, properties BLOB, chat_identifier TEXT, service_name TEXT,
    room_name TEXT, account_login TEXT, is_archived INTEGER DEFAULT 0,
    last_addressed_handle TEXT, display_name TEXT, group_id TEXT, is_filtered INTEGER DEFAULT 0,
    successful_query INTEGER, engram_id TEXT, server_change_token TEXT,
    ck_sync_state INTEGER DEFAULT 0, original_group_id TEXT,
    last_read_message_timestamp INTEGER DEFAULT 0, cloudkit_record_id TEXT,
    last_addressed_sim_id TEXT, is_blackholed INTEGER DEFAULT 0,
    syndication_date INTEGER DEFAULT 0, syndication_type INTEGER DEFAULT 0,
    is_recovered INTEGER DEFAULT 0, is_deleting_incoming_messages INTEGER DEFAULT 0,
    is_pending_review INTEGER DEFAULT 0);
CREATE TABLE message (
    ROWID INTEGER PRIMARY KEY AUTOINCREMENT, guid TEXT UNIQUE NOT NULL, text TEXT,
    replace INTEGER DEFAULT 0, service_center TEXT, handle_id INTEGER DEFAULT 0, subject TEXT,
    country TEXT, attributedBody BLOB, version INTEGER DEFAULT 0, type INTEGER DEFAULT 0,
    service TEXT, account TEXT, account_guid TEXT, error INTEGER DEFAULT 0, date INTEGER,
    date_read INTEGER, date_delivered INTEGER, is_delivered INTEGER DEFAULT 0,
    is_finished INTEGER DEFAULT 0, is_emote INTEGER DEFAULT 0, is_from_me INTEGER DEFAULT 0,
    is_empty INTEGER DEFAULT 0, is_delayed INTEGER DEFAULT 0, is_auto_reply INTEGER DEFAULT 0,
    is_prepared INTEGER DEFAULT 0, is_read INTEGER DEFAULT 0,
    is_system_message INTEGER DEFAULT 0, is_sent INTEGER DEFAULT 0,
    has_dd_results INTEGER DEFAULT 0, is_service_message INTEGER DEFAULT 0,
    is_forward INTEGER DEFAULT 0, was_downgraded INTEGER DEFAULT 0, is_archive INTEGER DEFAULT 0,
    cache_has_attachments INTEGER DEFAULT 0, cache_roomnames TEXT,
    was_data_detected INTEGER DEFAULT 0, was_deduplicated INTEGER DEFAULT 0,
    is_audio_message INTEGER DEFAULT 0, is_played INTEGER DEFAULT 0, date_played INTEGER,
    item_type INTEGER DEFAULT 0, other_handle INTEGER DEFAULT 0, group_title TEXT,
    group_action_type INTEGER DEFAULT 0, share_status INTEGER DEFAULT 0,
    share_direction INTEGER DEFAULT 0, is_expirable INTEGER DEFAULT 0,
    expire_state INTEGER DEFAULT 0, message_action_type INTEGER DEFAULT 0,
    message_source INTEGER DEFAULT 0, associated_message_guid TEXT,
    associated_message_type INTEGER DEFAULT 0, balloon_bundle_id TEXT, payload_data BLOB,
    expressive_send_style_id TEXT, associated_message_range_location INTEGER DEFAULT 0,
    associated_message_range_length INTEGER DEFAULT 0,
    time_expressive_send_played INTEGER DEFAULT 0, message_summary_info BLOB,
    ck_sync_state INTEGER DEFAULT 0, ck_record_id TEXT, ck_record_change_tag TEXT,
    destination_caller_id TEXT, is_corrupt INTEGER DEFAULT 0, reply_to_guid TEXT,
    sort_id INTEGER, is_spam INTEGER DEFAULT 0, has_unseen_mention INTEGER DEFAULT 0,
    thread_originator_guid TEXT, thread_originator_part TEXT, syndication_ranges TEXT,
    synced_syndication_ranges TEXT, was_delivered_quietly INTEGER DEFAULT 0,
    did_notify_recipient INTEGER DEFAULT 0, date_retracted INTEGER DEFAULT 0,
    date_edited INTEGER DEFAULT 0, was_detonated INTEGER DEFAULT 0, part_count INTEGER,
    is_stewie INTEGER DEFAULT 0, is_sos INTEGER DEFAULT 0, is_critical INTEGER DEFAULT 0,
    bia_reference_id TEXT, is_kt_verified INTEGER DEFAULT 0, fallback_hash TEXT,
    associated_message_emoji TEXT, is_pending_satellite_send INTEGER DEFAULT 0,
    needs_relay INTEGER DEFAULT 0, schedule_type INTEGER DEFAULT 0,
    schedule_state INTEGER DEFAULT 0, sent_or_received_off_grid INTEGER DEFAULT 0);
CREATE TABLE attachment (
    ROWID INTEGER PRIMARY KEY AUTOINCREMENT, guid TEXT UNIQUE NOT NULL,
    created_date INTEGER DEFAULT 0, start_date INTEGER DEFAULT 0, filename TEXT, uti TEXT,
    mime_type TEXT, transfer_state INTEGER DEFAULT 0, is_outgoing INTEGER DEFAULT 0,
    user_info BLOB, transfer_name TEXT, total_bytes INTEGER DEFAULT 0,
    is_sticker INTEGER DEFAULT 0, sticker_user_info BLOB, attribution_info BLOB,
    hide_attachment INTEGER DEFAULT 0, ck_sync_state INTEGER DEFAULT 0,
    ck_server_change_token_blob BLOB, ck_record_id TEXT, original_guid TEXT UNIQUE NOT NULL,
    is_commsafety_sensitive INTEGER DEFAULT 0, emoji_image_content_identifier TEXT,
    emoji_image_short_description TEXT, preview_generation_state INTEGER DEFAULT 0);
CREATE TABLE chat_handle_join (
    chat_id INTEGER REFERENCES chat (ROWID) ON DELETE CASCADE,
    handle_id INTEGER REFERENCES handle (ROWID) ON DELETE CASCADE,
    UNIQUE(chat_id, handle_id));
CREATE TABLE chat_message_join (
    chat_id INTEGER REFERENCES chat (ROWID) ON DELETE CASCADE,
    message_id INTEGER REFERENCES message (ROWID) ON DELETE CASCADE,
    message_date INTEGER DEFAULT 0, PRIMARY KEY (chat_id, message_id));
CREATE TABLE message_attachment_join (
    message_id INTEGER REFERENCES message (ROWID) ON DELETE CASCADE,
    attachment_id INTEGER REFERENCES attachment (ROWID) ON DELETE CASCADE,
    UNIQUE(message_id, attachment_id));
CREATE TABLE chat_recoverable_message_join (
    chat_id INTEGER REFERENCES chat (ROWID) ON DELETE CASCADE,
    message_id INTEGER REFERENCES message (ROWID) ON DELETE CASCADE,
    delete_date INTEGER, ck_sync_state INTEGER DEFAULT 0, PRIMARY KEY (chat_id, message_id));
CREATE INDEX message_idx_handle ON message(handle_id, date);
CREATE INDEX chat_message_join_idx_message_date_id_chat_id
    ON chat_message_join(chat_id, message_date, message_id);
INSERT INTO _SqliteDatabaseProperties VALUES ('_ClientVersion', '18001');
";

/// One `message` row; unset fields take the device defaults.
#[derive(Default)]
struct Row {
    rowid: i64,
    guid: &'static str,
    text: Option<&'static str>,
    body: Option<Vec<u8>>,
    handle_id: i64,
    service: &'static str,
    date: DateTime<Utc>,
    delivered: Option<DateTime<Utc>>,
    read: Option<DateTime<Utc>>,
    from_me: bool,
    assoc_guid: Option<String>,
    assoc_type: i64,
    assoc_emoji: Option<&'static str>,
    thread_guid: Option<&'static str>,
    thread_part: Option<&'static str>,
    edited: Option<DateTime<Utc>>,
    summary: Option<Vec<u8>>,
    /// Chat ROWID for `chat_message_join`; `None` writes no join row.
    chat: Option<i64>,
    has_attachments: bool,
}

fn insert(conn: &Connection, r: &Row) -> TestkitResult<()> {
    let nanos = |t: Option<DateTime<Utc>>| t.map(apple_nanos).unwrap_or(0);
    let date = apple_nanos(r.date);
    conn.execute(
        "INSERT INTO message (ROWID, guid, text, attributedBody, handle_id, service, account, \
         date, date_read, date_delivered, is_delivered, is_finished, is_from_me, is_read, \
         is_sent, associated_message_guid, associated_message_type, associated_message_emoji, \
         thread_originator_guid, thread_originator_part, date_edited, message_summary_info, \
         cache_has_attachments, part_count) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 1, ?12, ?13, ?14, ?15, ?16, ?17, \
         ?18, ?19, ?20, ?21, ?22, 1)",
        params![
            r.rowid,
            r.guid,
            r.text,
            r.body,
            r.handle_id,
            r.service,
            if r.service == "SMS" {
                "P:+15550111"
            } else {
                "E:owner@example.com"
            },
            date,
            nanos(r.read),
            nanos(r.delivered),
            i64::from(r.delivered.is_some()),
            i64::from(r.from_me),
            i64::from(r.read.is_some() || !r.from_me),
            i64::from(r.from_me),
            r.assoc_guid,
            r.assoc_type,
            r.assoc_emoji,
            r.thread_guid,
            r.thread_part,
            nanos(r.edited),
            r.summary,
            i64::from(r.has_attachments),
        ],
    )?;
    if let Some(chat) = r.chat {
        conn.execute(
            "INSERT INTO chat_message_join (chat_id, message_id, message_date) VALUES (?1, ?2, ?3)",
            params![chat, r.rowid, date],
        )?;
    }
    Ok(())
}

/// One `chat` row and its `chat_handle_join` rows.
struct ChatSpec<'a> {
    rowid: i64,
    guid: &'a str,
    /// 43 for groups, 45 for 1:1.
    style: i64,
    identifier: &'a str,
    service: &'a str,
    display_name: &'a str,
    participants: &'a [i64],
}

fn insert_chat(conn: &Connection, chat: &ChatSpec<'_>) -> TestkitResult<()> {
    let ChatSpec {
        rowid,
        guid,
        style,
        identifier,
        service,
        display_name,
        participants,
    } = *chat;
    conn.execute(
        "INSERT INTO chat (ROWID, guid, style, state, chat_identifier, service_name, room_name, \
         display_name, group_id, successful_query) VALUES (?1, ?2, ?3, 3, ?4, ?5, ?6, ?7, ?8, 1)",
        params![
            rowid,
            guid,
            style,
            identifier,
            service,
            (style == 43).then_some(identifier),
            display_name,
            format!("A0000000-0000-4000-8000-00000000000{rowid}"),
        ],
    )?;
    for handle in participants {
        conn.execute(
            "INSERT INTO chat_handle_join (chat_id, handle_id) VALUES (?1, ?2)",
            params![rowid, handle],
        )?;
    }
    Ok(())
}

/// One `attachment` row and its `message_attachment_join` row.
struct AttachmentSpec<'a> {
    rowid: i64,
    message_rowid: i64,
    guid: &'a str,
    path: &'a str,
    uti: &'a str,
    mime: Option<&'a str>,
    total_bytes: i64,
    when: DateTime<Utc>,
}

fn insert_attachment(conn: &Connection, a: &AttachmentSpec<'_>) -> TestkitResult<()> {
    let AttachmentSpec {
        rowid,
        message_rowid,
        guid,
        path,
        uti,
        mime,
        total_bytes,
        when,
    } = *a;
    let transfer_name = path.rsplit('/').next().unwrap_or(path);
    conn.execute(
        "INSERT INTO attachment (ROWID, guid, created_date, start_date, filename, uti, mime_type, \
         transfer_state, is_outgoing, transfer_name, total_bytes, original_guid) \
         VALUES (?1, ?2, ?3, ?3, ?4, ?5, ?6, 5, 0, ?7, ?8, ?2)",
        params![
            rowid,
            guid,
            apple_secs(when),
            path,
            uti,
            mime,
            transfer_name,
            total_bytes
        ],
    )?;
    conn.execute(
        "INSERT INTO message_attachment_join (message_id, attachment_id) VALUES (?1, ?2)",
        params![message_rowid, rowid],
    )?;
    Ok(())
}

/// Adds [`guids::RECENTLY_DELETED_RECEIVED`] to a [`Scenario::Standard`] database: a message
/// Alex sent at minute 47 that the owner deleted, now only in Recently Deleted
/// (`chat_recoverable_message_join`, no `chat_message_join` row), with its `delete_date`
/// stored in nanoseconds at [`RECEIVED_DELETED_AT`] plus 250 ms. Kept out of the scenario
/// itself so other crates' message counts stay as they were.
pub fn add_received_recently_deleted(path: &Path) -> TestkitResult<()> {
    let conn = Connection::open(path)?;
    insert(
        &conn,
        &Row {
            rowid: 16,
            guid: guids::RECENTLY_DELETED_RECEIVED,
            text: Some("Forget what I said about Saturday."),
            handle_id: 1,
            service: "iMessage",
            date: at(47),
            chat: None,
            ..Row::default()
        },
    )?;
    conn.execute(
        "INSERT INTO chat_recoverable_message_join (chat_id, message_id, delete_date) \
         VALUES (1, 16, ?1)",
        params![apple_nanos(at(RECEIVED_DELETED_AT)) + 250_000_000],
    )?;
    Ok(())
}

/// Writes a fictional `sms.db` at `path` (replacing any file there). The database is left in
/// WAL journal mode, like a real one, but closed cleanly so no `-wal` / `-shm` remain.
pub fn write_sms_db(path: &Path, scenario: Scenario) -> TestkitResult<()> {
    if path.exists() {
        std::fs::remove_file(path)?;
    }
    let conn = Connection::open(path)?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.execute_batch(SMS_SCHEMA)?;

    // Handles: Alex has an iMessage and an SMS row, as on a real phone.
    for (rowid, id, service) in [
        (1, handles::ALEX, "iMessage"),
        (2, handles::ALEX, "SMS"),
        (3, handles::JORDAN, "iMessage"),
        (4, handles::SAM, "iMessage"),
        (5, handles::CLINIC, "SMS"),
    ] {
        conn.execute(
            "INSERT INTO handle (ROWID, id, country, service, uncanonicalized_id) \
             VALUES (?1, ?2, 'us', ?3, ?2)",
            params![rowid, id, service],
        )?;
    }

    insert_chat(
        &conn,
        &ChatSpec {
            rowid: 1,
            guid: chats::ALEX,
            style: 45,
            identifier: handles::ALEX,
            service: "iMessage",
            display_name: "",
            participants: &[1, 2],
        },
    )?;
    let ab = |text: &'static str| Some(attributed_body(text));
    let alex = |rowid, guid, text, minutes| Row {
        rowid,
        guid,
        text: Some(text),
        handle_id: 1,
        service: "iMessage",
        date: at(minutes),
        chat: Some(1),
        ..Row::default()
    };
    let me = |rowid, guid, text, minutes| Row {
        rowid,
        guid,
        text: Some(text),
        service: "iMessage",
        date: at(minutes),
        delivered: Some(at(minutes) + chrono::Duration::seconds(2)),
        read: Some(at(minutes) + chrono::Duration::minutes(1)),
        from_me: true,
        chat: Some(1),
        ..Row::default()
    };

    insert(
        &conn,
        &alex(1, guids::ALEX_ASKS, "Can you pick up the kids at 5?", 0),
    )?;
    insert(
        &conn,
        &me(2, guids::ME_CONFIRMS, "Yes, I'll be there at 5.", 2),
    )?;
    if scenario == Scenario::Minimal {
        drop(conn);
        return Ok(());
    }

    insert(
        &conn,
        &Row {
            text: None,
            body: ab("Running late, traffic on the bridge."),
            ..alex(3, guids::ATTRIBUTED_ONLY, "", 10)
        },
    )?;
    insert(
        &conn,
        &Row {
            text: Some("Loved \u{201c}Running late, traffic on the bridge.\u{201d}"),
            assoc_guid: Some(format!("p:0/{}", guids::ATTRIBUTED_ONLY)),
            assoc_type: 2000,
            ..me(4, guids::TAPBACK_LOVE, "", 11)
        },
    )?;
    insert(
        &conn,
        &Row {
            text: Some("Liked \u{201c}Yes, I'll be there at 5.\u{201d}"),
            assoc_guid: Some(format!("p:0/{}", guids::ME_CONFIRMS)),
            assoc_type: 2001,
            ..alex(5, guids::TAPBACK_LIKE, "", 12)
        },
    )?;
    insert(
        &conn,
        &Row {
            text: Some("Removed a like from \u{201c}Yes, I'll be there at 5.\u{201d}"),
            assoc_guid: Some(format!("p:0/{}", guids::ME_CONFIRMS)),
            assoc_type: 3001,
            ..alex(6, guids::TAPBACK_LIKE_REMOVED, "", 13)
        },
    )?;
    insert(
        &conn,
        &Row {
            body: ab("See you at 6:30."),
            edited: Some(at(21)),
            summary: Some(edit_summary(&[
                (at(20), "See you at 6."),
                (at(21), "See you at 6:30."),
            ])?),
            ..me(7, guids::EDITED, "See you at 6:30.", 20)
        },
    )?;
    insert(
        &conn,
        &Row {
            text: None,
            edited: Some(unsent_at()),
            summary: Some(unsent_summary(24)?),
            ..alex(8, guids::UNSENT, "", 30)
        },
    )?;
    insert(
        &conn,
        &Row {
            thread_guid: Some(guids::ME_CONFIRMS),
            thread_part: Some("0:0:24"),
            ..alex(
                9,
                guids::INLINE_REPLY,
                "Thanks. Bring the soccer bag too.",
                40,
            )
        },
    )?;
    insert(
        &conn,
        &Row {
            has_attachments: true,
            ..alex(10, guids::IMAGE, "\u{FFFC}", 50)
        },
    )?;
    insert(
        &conn,
        &Row {
            has_attachments: true,
            ..me(11, guids::HEIC_AND_AUDIO, "\u{FFFC}\u{FFFC}", 55)
        },
    )?;
    insert(
        &conn,
        &Row {
            handle_id: 2,
            service: "SMS",
            ..alex(
                12,
                guids::SMS_FALLBACK,
                "Sent as text: phone battery low.",
                24 * 60,
            )
        },
    )?;
    insert(
        &conn,
        &Row {
            text: Some("Emphasized an image"),
            assoc_guid: Some(format!("bp:{}", guids::IMAGE)),
            assoc_type: 2004,
            ..me(13, guids::TAPBACK_EMPHASIZE, "", 51)
        },
    )?;
    insert(
        &conn,
        &Row {
            text: Some("Reacted \u{1f642} to \u{201c}See you at 6:30.\u{201d}"),
            assoc_guid: Some(format!("p:0/{}", guids::EDITED)),
            assoc_type: 2006,
            assoc_emoji: Some("\u{1f642}"),
            ..alex(14, guids::TAPBACK_EMOJI, "", 22)
        },
    )?;
    insert(
        &conn,
        &Row {
            chat: None,
            ..me(15, guids::RECENTLY_DELETED, "Draft about pickup times.", 45)
        },
    )?;
    conn.execute(
        "INSERT INTO chat_recoverable_message_join (chat_id, message_id, delete_date) \
         VALUES (1, 15, ?1)",
        params![apple_secs(at(RECENTLY_DELETED_AT))],
    )?;

    insert_attachment(
        &conn,
        &AttachmentSpec {
            rowid: 1,
            message_rowid: 10,
            guid: attachments::PNG_GUID,
            path: attachments::PNG_PATH,
            uti: "public.png",
            mime: Some("image/png"),
            total_bytes: PNG_1X1.len() as i64,
            when: at(50),
        },
    )?;
    insert_attachment(
        &conn,
        &AttachmentSpec {
            rowid: 2,
            message_rowid: 11,
            guid: attachments::HEIC_GUID,
            path: attachments::HEIC_PATH,
            uti: "public.heic",
            mime: Some("image/heic"),
            total_bytes: 804,
            when: at(55),
        },
    )?;
    insert_attachment(
        &conn,
        &AttachmentSpec {
            rowid: 3,
            message_rowid: 11,
            guid: attachments::AUDIO_GUID,
            path: attachments::AUDIO_PATH,
            uti: "com.apple.coreaudio-format",
            mime: None,
            total_bytes: 21_000,
            when: at(55),
        },
    )?;

    // Group chat.
    insert_chat(
        &conn,
        &ChatSpec {
            rowid: 2,
            guid: chats::GROUP,
            style: 43,
            identifier: "chat100000000000000001",
            service: "iMessage",
            display_name: chats::GROUP_NAME,
            participants: &[1, 3, 4],
        },
    )?;
    let group = |rowid, guid, handle_id, text, minutes: i64| Row {
        rowid,
        guid,
        text: Some(text),
        handle_id,
        service: "iMessage",
        date: at(2 * 24 * 60 + minutes),
        from_me: handle_id == 0,
        chat: Some(2),
        ..Row::default()
    };
    insert(
        &conn,
        &group(
            20,
            guids::GROUP_ALEX,
            1,
            "Who's bringing snacks Saturday?",
            0,
        ),
    )?;
    insert(
        &conn,
        &group(21, guids::GROUP_JORDAN, 3, "I can bring fruit.", 3),
    )?;
    insert(
        &conn,
        &group(22, guids::GROUP_SAM, 4, "I'll bring water bottles.", 4),
    )?;
    insert(&conn, &group(23, guids::GROUP_ME, 0, "Thanks everyone.", 6))?;
    insert(
        &conn,
        &Row {
            assoc_guid: Some(format!("p:0/{}", guids::GROUP_ME)),
            assoc_type: 2003,
            ..group(
                24,
                guids::GROUP_TAPBACK,
                3,
                "Laughed at \u{201c}Thanks everyone.\u{201d}",
                7,
            )
        },
    )?;

    // SMS notice chat.
    insert_chat(
        &conn,
        &ChatSpec {
            rowid: 3,
            guid: chats::CLINIC,
            style: 45,
            identifier: handles::CLINIC,
            service: "SMS",
            display_name: "",
            participants: &[5],
        },
    )?;
    insert(
        &conn,
        &Row {
            rowid: 30,
            guid: guids::CLINIC_NOTICE,
            text: Some("Your appointment is confirmed for Monday at 9:00."),
            handle_id: 5,
            service: "SMS",
            date: at(3 * 24 * 60),
            chat: Some(3),
            ..Row::default()
        },
    )?;

    drop(conn);
    Ok(())
}

/// The attachment files written by [`write_attachment_files`].
#[derive(Clone, Debug)]
pub struct AttachmentFiles {
    /// The PNG for [`attachments::PNG_PATH`].
    pub png: PathBuf,
    /// The HEIC for [`attachments::HEIC_PATH`]; `None` when `sips` is not available to make one.
    pub heic: Option<PathBuf>,
}

/// Writes the Standard scenario's attachment files under `root` as a home-like tree
/// (`root/Library/SMS/Attachments/...`), for use with
/// [`FsAttachmentSource`](crate::FsAttachmentSource). The voice message is deliberately not
/// written. The HEIC is made from the PNG with macOS `sips` when available.
pub fn write_attachment_files(root: &Path) -> TestkitResult<AttachmentFiles> {
    let under_root = |device_path: &str| root.join(device_path.trim_start_matches("~/"));
    let png = under_root(attachments::PNG_PATH);
    if let Some(parent) = png.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&png, PNG_1X1)?;

    let heic_path = under_root(attachments::HEIC_PATH);
    let mut heic = None;
    let sips = Path::new("/usr/bin/sips");
    if cfg!(target_os = "macos") && sips.is_file() {
        if let Some(parent) = heic_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let status = std::process::Command::new(sips)
            .args(["-s", "format", "heic"])
            .arg(&png)
            .arg("--out")
            .arg(&heic_path)
            .output()?
            .status;
        if status.success() && heic_path.is_file() {
            heic = Some(heic_path);
        }
    }
    Ok(AttachmentFiles { png, heic })
}

/// Contact cards shared by both address book writers: (first, last, organization, phones,
/// emails).
type Card = (
    Option<&'static str>,
    Option<&'static str>,
    Option<&'static str>,
    &'static [&'static str],
    &'static [&'static str],
);

const CARDS: &[Card] = &[
    (Some("Alex"), Some("Example"), None, &["+1 555-0100"], &[]),
    (
        Some("Jordan"),
        Some("Sample"),
        None,
        &["(202) 555-0101"],
        &[],
    ),
    (
        Some("Sam"),
        Some("Placeholder"),
        None,
        &[],
        &["Sam.Placeholder@Example.com"],
    ),
    (
        Some("Taylor"),
        Some("Unrelated"),
        None,
        &["(202) 555-0150"],
        &["taylor@example.com"],
    ),
    (
        None,
        None,
        Some("Example Pediatrics"),
        &["+1 202 555 0199"],
        &[],
    ),
];

/// Writes an iOS `AddressBook.sqlitedb` (`ABPerson` + `ABMultiValue`) with fictional contacts
/// for the Standard scenario's handles (phone formats differ on purpose).
pub fn write_address_book(path: &Path) -> TestkitResult<()> {
    if path.exists() {
        std::fs::remove_file(path)?;
    }
    let conn = Connection::open(path)?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.execute_batch(
        "CREATE TABLE ABPerson (ROWID INTEGER PRIMARY KEY AUTOINCREMENT, First TEXT, Last TEXT,
             Middle TEXT, FirstPhonetic TEXT, MiddlePhonetic TEXT, LastPhonetic TEXT,
             Organization TEXT, Department TEXT, Note TEXT, Kind INTEGER, Birthday TEXT,
             JobTitle TEXT, Nickname TEXT, Prefix TEXT, Suffix TEXT, FirstSort TEXT,
             LastSort TEXT, CreationDate INTEGER, ModificationDate INTEGER,
             CompositeNameFallback TEXT, ExternalIdentifier TEXT, StoreID INTEGER,
             DisplayName TEXT, guid TEXT);
         CREATE TABLE ABMultiValue (UID INTEGER PRIMARY KEY, record_id INTEGER,
             property INTEGER, identifier INTEGER, label INTEGER, value TEXT, guid TEXT);
         CREATE TABLE ABMultiValueLabel (value TEXT, UNIQUE(value));
         INSERT INTO ABMultiValueLabel (value) VALUES ('_$!<Mobile>!$_'), ('_$!<Home>!$_');",
    )?;
    let mut uid = 0;
    for (i, (first, last, org, phones, emails)) in CARDS.iter().enumerate() {
        let person = i as i64 + 1;
        conn.execute(
            "INSERT INTO ABPerson (ROWID, First, Last, Organization, Kind, guid) \
             VALUES (?1, ?2, ?3, ?4, 0, ?5)",
            params![
                person,
                first,
                last,
                org,
                format!("B0000000-0000-4000-8000-00000000000{person}")
            ],
        )?;
        for (property, values) in [(3, *phones), (4, *emails)] {
            for value in values {
                uid += 1;
                conn.execute(
                    "INSERT INTO ABMultiValue (UID, record_id, property, identifier, label, value) \
                     VALUES (?1, ?2, ?3, 0, 1, ?4)",
                    params![uid, person, property, value],
                )?;
            }
        }
    }
    drop(conn);
    Ok(())
}

/// Writes a macOS `AddressBook-v22.abcddb` (`ZABCDRECORD` + `ZABCDPHONENUMBER` /
/// `ZABCDEMAILADDRESS`) with the same fictional contacts as [`write_address_book`].
pub fn write_mac_address_book(path: &Path) -> TestkitResult<()> {
    if path.exists() {
        std::fs::remove_file(path)?;
    }
    let conn = Connection::open(path)?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.execute_batch(
        "CREATE TABLE ZABCDRECORD (Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, Z_OPT INTEGER,
             ZFIRSTNAME VARCHAR, ZLASTNAME VARCHAR, ZMIDDLENAME VARCHAR, ZORGANIZATION VARCHAR,
             ZNICKNAME VARCHAR, ZUNIQUEID VARCHAR);
         CREATE TABLE ZABCDPHONENUMBER (Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, Z_OPT INTEGER,
             ZOWNER INTEGER, ZORDERINGINDEX INTEGER, ZFULLNUMBER VARCHAR, ZLABEL VARCHAR);
         CREATE TABLE ZABCDEMAILADDRESS (Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER,
             Z_OPT INTEGER, ZOWNER INTEGER, ZORDERINGINDEX INTEGER, ZADDRESS VARCHAR,
             ZADDRESSNORMALIZED VARCHAR, ZLABEL VARCHAR);",
    )?;
    let (mut phone_pk, mut email_pk) = (0, 0);
    for (i, (first, last, org, phones, emails)) in CARDS.iter().enumerate() {
        let record = i as i64 + 1;
        conn.execute(
            "INSERT INTO ZABCDRECORD (Z_PK, Z_ENT, Z_OPT, ZFIRSTNAME, ZLASTNAME, ZORGANIZATION, \
             ZUNIQUEID) VALUES (?1, 22, 1, ?2, ?3, ?4, ?5)",
            params![
                record,
                first,
                last,
                org,
                format!("C0000000-0000-4000-8000-00000000000{record}:ABPerson")
            ],
        )?;
        for phone in *phones {
            phone_pk += 1;
            conn.execute(
                "INSERT INTO ZABCDPHONENUMBER (Z_PK, Z_ENT, Z_OPT, ZOWNER, ZORDERINGINDEX, \
                 ZFULLNUMBER, ZLABEL) VALUES (?1, 18, 1, ?2, 0, ?3, '_$!<Mobile>!$_')",
                params![phone_pk, record, phone],
            )?;
        }
        for email in *emails {
            email_pk += 1;
            conn.execute(
                "INSERT INTO ZABCDEMAILADDRESS (Z_PK, Z_ENT, Z_OPT, ZOWNER, ZORDERINGINDEX, \
                 ZADDRESS, ZADDRESSNORMALIZED, ZLABEL) \
                 VALUES (?1, 9, 1, ?2, 0, ?3, lower(?3), '_$!<Home>!$_')",
                params![email_pk, record, email],
            )?;
        }
    }
    drop(conn);
    Ok(())
}

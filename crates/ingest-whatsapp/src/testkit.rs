//! Fictional WhatsApp fixtures for tests (feature `testkit`): a `ChatStorage.sqlite` with the
//! iPhone app's Core Data layout, an iOS address book, a fake iPhone backup holding both plus
//! media, and iPhone and Android "Export chat" files. Every person, number and message is
//! made up.

use std::error::Error;
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;

use chrono::{DateTime, Duration, TimeZone, Utc};
use rusqlite::{Connection, params};

/// Result type of fixture writers.
pub type TestkitResult<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

/// Fictional WhatsApp ids.
pub mod jids {
    /// Alex: in the phone's contacts as "Alex Example".
    pub const ALEX: &str = "15550100123@s.whatsapp.net";
    /// Jordan: not in contacts; WhatsApp name "Jordan S.".
    pub const JORDAN: &str = "15550100456@s.whatsapp.net";
    /// A group member known only by a privacy id (no phone number).
    pub const LID_MEMBER: &str = "123456789012345@lid";
    /// The "Soccer Parents" group.
    pub const GROUP: &str = "120363000000000001@g.us";
}

/// Fictional names.
pub mod names {
    /// Alex's name in the phone's contacts.
    pub const ALEX_CONTACT: &str = "Alex Example";
    /// Alex's name in WhatsApp's own list (`ZPARTNERNAME`).
    pub const ALEX_PARTNER: &str = "Alex E.";
    /// Alex's self-chosen WhatsApp name.
    pub const ALEX_PUSH: &str = "Alex";
    /// Jordan's self-chosen WhatsApp name.
    pub const JORDAN_PUSH: &str = "Jordan S.";
    /// The group's subject.
    pub const GROUP: &str = "Soccer Parents";
    /// The device owner's name in the chat export files.
    pub const EXPORT_OWNER: &str = "Sam Parent";
    /// The other person in the chat export files.
    pub const EXPORT_OTHER: &str = "Alex Example";
}

/// The 1:1 chat's messages (`Z_PK` 1–10) and the group's (`Z_PK` 11–16).
pub const ONE_TO_ONE_MESSAGES: usize = 10;
/// Messages in the group chat.
pub const GROUP_MESSAGES: usize = 6;

/// Media files present in the backup: (path under `Message/`, bytes). The sticker named in the
/// database (`Media/.../sticker1.webp`) is deliberately absent.
pub fn media_files() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        (
            "Media/15550100123@s.whatsapp.net/a/1/photo1.jpg",
            b"fictional photo bytes for the WhatsApp fixture".to_vec(),
        ),
        (
            "Media/15550100123@s.whatsapp.net/b/2/voice1.opus",
            b"fictional voice note bytes".to_vec(),
        ),
    ]
}

/// When the first fixture message was sent.
pub fn base_time() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2025, 3, 1, 15, 0, 0)
        .single()
        .unwrap_or_default()
}

/// `base_time()` plus `minutes`, as Apple-epoch seconds (what `ZMESSAGEDATE` stores).
pub fn apple_secs(minutes: i64) -> f64 {
    ((base_time() + Duration::minutes(minutes)).timestamp() - 978_307_200) as f64
}

/// The stanza id of fixture message `pk` (20 hex characters, like WhatsApp's, all different
/// within their first 17).
pub fn stanza(pk: i64) -> String {
    let mixed = (pk as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    format!("3EB0{mixed:016X}")
}

/// `ZMETADATA` of a reply quoting `quoted` (protobuf field 5).
pub fn reply_metadata(quoted: &str) -> Vec<u8> {
    let mut out = vec![0x2a, quoted.len() as u8];
    out.extend_from_slice(quoted.as_bytes());
    out.extend_from_slice(&[0x40, 0x01]);
    out
}

const SCHEMA: &str = "
CREATE TABLE ZWACHATSESSION (Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, Z_OPT INTEGER,
  ZARCHIVED INTEGER, ZCONTACTABID INTEGER, ZFLAGS INTEGER, ZHIDDEN INTEGER,
  ZMESSAGECOUNTER INTEGER, ZREMOVED INTEGER, ZSESSIONTYPE INTEGER, ZUNREADCOUNT INTEGER,
  ZGROUPINFO INTEGER, ZLASTMESSAGE INTEGER, ZPROPERTIES INTEGER, ZLASTMESSAGEDATE TIMESTAMP,
  ZCONTACTIDENTIFIER VARCHAR, ZCONTACTJID VARCHAR, ZETAG VARCHAR, ZLASTMESSAGETEXT VARCHAR,
  ZPARTNERNAME VARCHAR, ZSAVEDINPUT VARCHAR);
CREATE TABLE ZWAGROUPINFO (Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, Z_OPT INTEGER,
  ZSTATE INTEGER, ZCHATSESSION INTEGER, ZCREATIONDATE TIMESTAMP, ZCREATORJID VARCHAR,
  ZOWNERJID VARCHAR, ZSUBJECTOWNERJID VARCHAR);
CREATE TABLE ZWAGROUPMEMBER (Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, Z_OPT INTEGER,
  ZISACTIVE INTEGER, ZISADMIN INTEGER, ZSENDERKEYSENT INTEGER, ZCHATSESSION INTEGER,
  ZRECENTGROUPCHAT INTEGER, ZCONTACTIDENTIFIER VARCHAR, ZCONTACTNAME VARCHAR,
  ZFIRSTNAME VARCHAR, ZMEMBERJID VARCHAR);
CREATE TABLE ZWAMESSAGE (Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, Z_OPT INTEGER,
  ZCHILDMESSAGESDELIVEREDCOUNT INTEGER, ZCHILDMESSAGESPLAYEDCOUNT INTEGER,
  ZCHILDMESSAGESREADCOUNT INTEGER, ZDATAITEMVERSION INTEGER, ZDOCID INTEGER,
  ZENCRETRYCOUNT INTEGER, ZFILTEREDRECIPIENTCOUNT INTEGER, ZFLAGS INTEGER,
  ZGROUPEVENTTYPE INTEGER, ZISFROMME INTEGER, ZMESSAGEERRORSTATUS INTEGER,
  ZMESSAGESTATUS INTEGER, ZMESSAGETYPE INTEGER, ZSORT INTEGER, ZSPOTLIGHTSTATUS INTEGER,
  ZSTARRED INTEGER, ZCHATSESSION INTEGER, ZGROUPMEMBER INTEGER, ZLASTSESSION INTEGER,
  ZMEDIAITEM INTEGER, ZMESSAGEINFO INTEGER, ZPARENTMESSAGE INTEGER,
  ZMESSAGEDATE TIMESTAMP, ZSENTDATE TIMESTAMP, ZFROMJID VARCHAR, ZMEDIASECTIONID VARCHAR,
  ZPHASH VARCHAR, ZPUSHNAME VARCHAR, ZSTANZAID VARCHAR, ZTEXT VARCHAR, ZTOJID VARCHAR);
CREATE TABLE ZWAMEDIAITEM (Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, Z_OPT INTEGER,
  ZCLOUDSTATUS INTEGER, ZFILESIZE INTEGER, ZMEDIAORIGIN INTEGER, ZMOVIEDURATION INTEGER,
  ZMESSAGE INTEGER, ZASPECTRATIO FLOAT, ZHACCURACY FLOAT, ZLATITUDE FLOAT, ZLONGITUDE FLOAT,
  ZMEDIAURLDATE TIMESTAMP, ZAUTHORNAME VARCHAR, ZCOLLECTIONNAME VARCHAR,
  ZMEDIALOCALPATH VARCHAR, ZMEDIAURL VARCHAR, ZTHUMBNAILLOCALPATH VARCHAR, ZTITLE VARCHAR,
  ZVCARDNAME VARCHAR, ZVCARDSTRING VARCHAR, ZXMPPTHUMBPATH VARCHAR, ZMEDIAKEY BLOB,
  ZMETADATA BLOB);
CREATE TABLE ZWAVCARDMENTION (Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, Z_OPT INTEGER,
  ZMEDIAITEM INTEGER, ZMESSAGE INTEGER, ZSENDERJID VARCHAR, ZWHATSAPPID VARCHAR);
CREATE TABLE ZWAPROFILEPUSHNAME (Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, Z_OPT INTEGER,
  ZJID VARCHAR, ZPUSHNAME VARCHAR);
CREATE TABLE Z_METADATA (Z_VERSION INTEGER PRIMARY KEY, Z_UUID VARCHAR(255), Z_PLIST BLOB);
";

/// One fixture message.
struct Msg {
    pk: i64,
    session: i64,
    from_me: bool,
    kind: i64,
    text: Option<&'static str>,
    minutes: i64,
    member: Option<i64>,
}

/// One fixture media item: (message pk, path, title, size, vcard name, vcard, lat, lon,
/// duration, metadata).
type MediaRow = (
    i64,
    Option<&'static str>,
    Option<&'static str>,
    Option<i64>,
    Option<&'static str>,
    Option<&'static str>,
    Option<f64>,
    Option<f64>,
    Option<i64>,
    Option<Vec<u8>>,
);

/// Writes a fictional WhatsApp `ChatStorage.sqlite` at `path` (replacing any file there).
///
/// Chat 1 (1:1 with Alex, `Z_PK` 1–10): text in, text out, a photo with a caption, a reply
/// quoting message 1, a 42-second voice note, a message deleted for everyone, a document that
/// was never downloaded, a location, a contact card and a sticker whose file is not in the
/// backup. Chat 2 (group "Soccer Parents", `Z_PK` 11–16): a subject-change notice, messages
/// from Jordan, Alex and a privacy-id member, one from the owner, and a notice with only an
/// event code.
pub fn write_chat_storage(path: &Path) -> TestkitResult<()> {
    let _ = fs::remove_file(path);
    let conn = Connection::open(path)?;
    conn.execute_batch(SCHEMA)?;
    conn.execute(
        "INSERT INTO ZWACHATSESSION (Z_PK, Z_ENT, Z_OPT, ZSESSIONTYPE, ZCONTACTJID, ZPARTNERNAME, \
         ZGROUPINFO, ZMESSAGECOUNTER) VALUES (1, 4, 1, 0, ?1, ?2, NULL, 10)",
        params![jids::ALEX, names::ALEX_PARTNER],
    )?;
    conn.execute(
        "INSERT INTO ZWACHATSESSION (Z_PK, Z_ENT, Z_OPT, ZSESSIONTYPE, ZCONTACTJID, ZPARTNERNAME, \
         ZGROUPINFO, ZMESSAGECOUNTER) VALUES (2, 4, 1, 1, ?1, ?2, 1, 6)",
        params![jids::GROUP, names::GROUP],
    )?;
    conn.execute(
        "INSERT INTO ZWAGROUPINFO (Z_PK, Z_ENT, Z_OPT, ZCHATSESSION, ZCREATORJID) \
         VALUES (1, 3, 1, 2, ?1)",
        params![jids::JORDAN],
    )?;
    for (pk, jid, name) in [
        (1, jids::JORDAN, Some("Jordan")),
        (2, jids::ALEX, None),
        (3, jids::LID_MEMBER, None),
    ] {
        conn.execute(
            "INSERT INTO ZWAGROUPMEMBER (Z_PK, Z_ENT, Z_OPT, ZISACTIVE, ZCHATSESSION, ZMEMBERJID, \
             ZCONTACTNAME) VALUES (?1, 5, 1, 1, 2, ?2, ?3)",
            params![pk, jid, name],
        )?;
    }
    for (jid, name) in [
        (jids::ALEX, names::ALEX_PUSH),
        (jids::JORDAN, names::JORDAN_PUSH),
    ] {
        conn.execute(
            "INSERT INTO ZWAPROFILEPUSHNAME (Z_ENT, Z_OPT, ZJID, ZPUSHNAME) VALUES (9, 1, ?1, ?2)",
            params![jid, name],
        )?;
    }

    let m = |pk, session, from_me, kind, text, minutes, member| Msg {
        pk,
        session,
        from_me,
        kind,
        text,
        minutes,
        member,
    };
    let messages = [
        m(
            1,
            1,
            false,
            0,
            Some("Can you bring the kids at 5?"),
            0,
            None,
        ),
        m(
            2,
            1,
            true,
            0,
            Some("Yes, 5 works.\nRunning a bit late maybe."),
            2,
            None,
        ),
        m(3, 1, false, 1, None, 5, None),
        m(4, 1, true, 0, Some("I'll be there at 5."), 7, None),
        m(5, 1, false, 3, None, 9, None),
        m(6, 1, false, 14, None, 11, None),
        m(7, 1, false, 8, None, 13, None),
        m(8, 1, false, 5, None, 15, None),
        m(9, 1, true, 4, None, 17, None),
        m(10, 1, false, 15, None, 19, None),
        m(11, 2, false, 6, Some(names::GROUP), 60, None),
        m(
            12,
            2,
            false,
            0,
            Some("Practice moved to 6pm on Saturday."),
            61,
            Some(1),
        ),
        m(
            13,
            2,
            false,
            0,
            Some("Thanks for the heads up"),
            62,
            Some(2),
        ),
        m(14, 2, true, 0, Some("See you there"), 63, None),
        m(15, 2, false, 0, Some("Hi all, I'm new here"), 64, Some(3)),
        m(16, 2, false, 6, Some("12"), 65, None),
    ];
    let media: Vec<MediaRow> = vec![
        (
            3,
            Some("Media/15550100123@s.whatsapp.net/a/1/photo1.jpg"),
            Some("Their schedule"),
            Some(47),
            None,
            None,
            None,
            None,
            None,
            None,
        ),
        (
            4,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            Some(reply_metadata(&stanza(1))),
        ),
        (
            5,
            Some("Media/15550100123@s.whatsapp.net/b/2/voice1.opus"),
            None,
            Some(26),
            None,
            None,
            None,
            None,
            Some(42),
            None,
        ),
        (
            7,
            None,
            Some("Custody schedule.pdf"),
            Some(120_000),
            None,
            None,
            None,
            None,
            None,
            None,
        ),
        (
            8,
            None,
            Some("Riverside Park"),
            None,
            None,
            None,
            Some(40.785091),
            Some(-73.968285),
            None,
            None,
        ),
        (
            9,
            None,
            None,
            None,
            Some("Example Pediatrics"),
            Some(
                "BEGIN:VCARD\nVERSION:3.0\nFN:Example Pediatrics\nTEL;type=WORK:+1 555 010 0199\nEND:VCARD",
            ),
            None,
            None,
            None,
            None,
        ),
        (
            10,
            Some("Media/15550100123@s.whatsapp.net/c/3/sticker1.webp"),
            None,
            Some(9000),
            None,
            None,
            None,
            None,
            None,
            None,
        ),
    ];

    for msg in &messages {
        let (from, to) = match (msg.session, msg.from_me) {
            (1, false) => (Some(jids::ALEX), None),
            (1, true) => (None, Some(jids::ALEX)),
            (_, false) => (Some(jids::GROUP), None),
            (_, true) => (None, Some(jids::GROUP)),
        };
        let media_pk = media
            .iter()
            .position(|r| r.0 == msg.pk)
            .map(|i| i as i64 + 1);
        let date = apple_secs(msg.minutes) + if msg.pk == 2 { 0.5 } else { 0.0 };
        conn.execute(
            "INSERT INTO ZWAMESSAGE (Z_PK, Z_ENT, Z_OPT, ZISFROMME, ZMESSAGESTATUS, ZMESSAGETYPE, \
             ZCHATSESSION, ZGROUPMEMBER, ZMEDIAITEM, ZMESSAGEDATE, ZSENTDATE, ZFROMJID, ZTOJID, \
             ZSTANZAID, ZTEXT, ZGROUPEVENTTYPE) \
             VALUES (?1, 8, 1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            params![
                msg.pk,
                i64::from(msg.from_me),
                if msg.from_me { 8 } else { 0 },
                msg.kind,
                msg.session,
                msg.member,
                media_pk,
                date,
                date - 1.0,
                from,
                to,
                stanza(msg.pk),
                msg.text,
                if msg.kind == 6 { Some(1) } else { None },
            ],
        )?;
    }
    for (i, r) in media.iter().enumerate() {
        conn.execute(
            "INSERT INTO ZWAMEDIAITEM (Z_PK, Z_ENT, Z_OPT, ZMESSAGE, ZMEDIALOCALPATH, ZTITLE, \
             ZFILESIZE, ZVCARDNAME, ZVCARDSTRING, ZLATITUDE, ZLONGITUDE, ZMOVIEDURATION, \
             ZMETADATA) VALUES (?1, 7, 1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                i as i64 + 1,
                r.0,
                r.1,
                r.2,
                r.3,
                r.4,
                r.5,
                r.6,
                r.7,
                r.8,
                r.9
            ],
        )?;
    }
    conn.execute(
        "INSERT INTO ZWAVCARDMENTION (Z_ENT, Z_OPT, ZMEDIAITEM, ZMESSAGE) VALUES (6, 1, 6, 9)",
        [],
    )?;
    Ok(())
}

/// Writes an iOS `AddressBook.sqlitedb` that knows only Alex (as "Alex Example").
pub fn write_address_book(path: &Path) -> TestkitResult<()> {
    let _ = fs::remove_file(path);
    let conn = Connection::open(path)?;
    conn.execute_batch(
        "CREATE TABLE ABPerson (ROWID INTEGER PRIMARY KEY AUTOINCREMENT, First TEXT, Middle TEXT,
           Last TEXT, Organization TEXT, Nickname TEXT, Kind INTEGER);
         CREATE TABLE ABMultiValue (UID INTEGER PRIMARY KEY, record_id INTEGER, property INTEGER,
           identifier INTEGER, label INTEGER, value TEXT);
         INSERT INTO ABPerson (ROWID, First, Last, Kind) VALUES (1, 'Alex', 'Example', 0);
         INSERT INTO ABMultiValue (UID, record_id, property, identifier, label, value)
           VALUES (1, 1, 3, 0, 1, '+1 (555) 010-0123');",
    )?;
    Ok(())
}

/// Writes a fake iPhone backup at `dir` (plain, or encrypted with `password`) holding the
/// fixture `ChatStorage.sqlite` in WhatsApp's app group domain, the address book, and the
/// media from [`media_files`].
pub fn write_backup(dir: &Path, password: Option<&str>) -> TestkitResult<()> {
    let scratch = tempfile::tempdir()?;
    let db = scratch.path().join("ChatStorage.sqlite");
    let book = scratch.path().join("AddressBook.sqlitedb");
    write_chat_storage(&db)?;
    write_address_book(&book)?;
    let db_bytes = fs::read(&db)?;
    let book_bytes = fs::read(&book)?;
    let domain = crate::WhatsAppApp::WhatsApp.domain();
    let media = media_files();
    let media_paths: Vec<String> = media
        .iter()
        .map(|(p, _)| format!("{}{p}", crate::MEDIA_PREFIX))
        .collect();
    let mut files: Vec<(&str, &str, &[u8])> = vec![
        (domain, crate::CHAT_STORAGE_PATH, &db_bytes),
        (
            "HomeDomain",
            "Library/AddressBook/AddressBook.sqlitedb",
            &book_bytes,
        ),
    ];
    for ((_, bytes), path) in media.iter().zip(&media_paths) {
        files.push((domain, path, bytes));
    }
    ios_backup::testkit::write_backup(
        dir,
        password,
        &ios_backup::testkit::sample_device(),
        &files,
    )?;
    Ok(())
}

/// Bytes of the photo inside the sample export files.
pub const EXPORT_PHOTO_BYTES: &[u8] = b"fictional exported photo";

/// An iPhone-layout chat export (`_chat.txt`): month/day dates, 12-hour times with a narrow
/// no-break space before AM/PM, invisible marks before notices and media, a multi-line
/// message, a photo, a deleted message, an omitted image, a missed call and an edited message.
pub const IPHONE_EXPORT_TXT: &str = "\u{200e}[1/3/25, 9:15:03\u{202f}AM] Alex Example: \u{200e}Messages and calls are end-to-end encrypted. Only people in this chat can read, listen to, or share them.
[1/3/25, 9:15:03\u{202f}AM] Alex Example: Can you bring the kids at 5?
[1/3/25, 9:16:10\u{202f}AM] Sam Parent: Yes, 5 works.
Running a bit late maybe.
\u{200e}[1/3/25, 9:17:00\u{202f}AM] Alex Example: \u{200e}<attached: 00000003-PHOTO-2025-01-03-09-17-00.jpg>
[1/3/25, 9:18:00\u{202f}AM] Alex Example: \u{200e}This message was deleted.
\u{200e}[1/3/25, 9:19:00\u{202f}AM] Sam Parent: \u{200e}image omitted
[1/14/25, 7:05:00\u{202f}PM] Alex Example: \u{200e}Missed voice call
[1/14/25, 7:06:00\u{202f}PM] Sam Parent: Call me back please \u{200e}<This message was edited>
";

/// The same conversation in the Android layout (`dd/mm/yyyy, HH:MM`), as WhatsApp for Android
/// writes it.
pub const ANDROID_EXPORT_TXT: &str = "03/01/2025, 09:15 - Messages and calls are end-to-end encrypted. Only people in this chat can read, listen to, or share them. Learn more.
03/01/2025, 09:15 - Alex Example: Can you bring the kids at 5?
03/01/2025, 09:16 - Sam Parent: Yes, 5 works.
Running a bit late maybe.
03/01/2025, 09:17 - Alex Example: IMG-20250103-WA0003.jpg (file attached)
03/01/2025, 09:18 - Alex Example: This message was deleted
03/01/2025, 09:19 - Sam Parent: <Media omitted>
14/01/2025, 19:06 - Sam Parent: Call me back please
";

/// Messages in each sample export, notices included.
pub const IPHONE_EXPORT_MESSAGES: usize = 8;
/// Messages in the Android sample export, notices included.
pub const ANDROID_EXPORT_MESSAGES: usize = 7;

/// Writes a `.zip` at `path` holding `files` (name, bytes).
pub fn write_zip(path: &Path, files: &[(&str, &[u8])]) -> TestkitResult<()> {
    let file = File::create(path)?;
    let mut zip = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (name, bytes) in files {
        zip.start_file(*name, options)?;
        zip.write_all(bytes)?;
    }
    zip.finish()?;
    Ok(())
}

/// Writes `WhatsApp Chat - Alex Example.zip` (iPhone layout, with the photo) into `dir` and
/// returns its path.
pub fn write_iphone_export_zip(dir: &Path) -> TestkitResult<std::path::PathBuf> {
    fs::create_dir_all(dir)?;
    let path = dir.join("WhatsApp Chat - Alex Example.zip");
    write_zip(
        &path,
        &[
            ("_chat.txt", IPHONE_EXPORT_TXT.as_bytes()),
            ("00000003-PHOTO-2025-01-03-09-17-00.jpg", EXPORT_PHOTO_BYTES),
        ],
    )?;
    Ok(path)
}

/// Writes `WhatsApp Chat with Alex Example.zip` (Android layout, with the photo) into `dir`
/// and returns its path.
pub fn write_android_export_zip(dir: &Path) -> TestkitResult<std::path::PathBuf> {
    fs::create_dir_all(dir)?;
    let path = dir.join("WhatsApp Chat with Alex Example.zip");
    write_zip(
        &path,
        &[
            (
                "WhatsApp Chat with Alex Example.txt",
                ANDROID_EXPORT_TXT.as_bytes(),
            ),
            ("IMG-20250103-WA0003.jpg", EXPORT_PHOTO_BYTES),
        ],
    )?;
    Ok(path)
}

//! The `file` column of Manifest.db: a binary plist written by NSKeyedArchiver holding an
//! `MBFile` object (size, mode, times, protection class and, in encrypted backups, the
//! wrapped per-file key as an `NSData` whose first 4 bytes are the class, little-endian).

use plist::{Dictionary, Value};

/// The metadata this crate uses from an `MBFile`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct MbFile {
    pub size: Option<u64>,
    pub protection_class: Option<u32>,
    /// 40-byte RFC 3394-wrapped file key (the 4-byte class prefix removed).
    pub wrapped_key: Option<Vec<u8>>,
    pub mode: Option<u32>,
    pub last_modified: Option<i64>,
}

fn int(value: &Value) -> Option<i64> {
    value.as_signed_integer().or_else(|| {
        value
            .as_unsigned_integer()
            .and_then(|u| i64::try_from(u).ok())
    })
}

/// Follows an NSKeyedArchiver UID reference into `$objects`; other values are returned as is.
fn resolve<'a>(objects: &'a [Value], value: &'a Value) -> Option<&'a Value> {
    match value {
        Value::Uid(uid) => objects.get(usize::try_from(uid.get()).ok()?),
        other => Some(other),
    }
}

/// Parses an MBFile archive. Returns a description of the problem when it does not
/// follow the expected shape.
pub(crate) fn parse_mbfile(blob: &[u8]) -> Result<MbFile, String> {
    let root = Value::from_reader(std::io::Cursor::new(blob))
        .map_err(|e| format!("file metadata is not a property list: {e}"))?;
    let root = root
        .as_dictionary()
        .ok_or("file metadata is not a dictionary")?;
    let objects = root
        .get("$objects")
        .and_then(Value::as_array)
        .ok_or("file metadata has no $objects")?;
    let deref = |value| resolve(objects, value);
    let top = root
        .get("$top")
        .and_then(Value::as_dictionary)
        .and_then(|top| top.get("root"))
        .ok_or("file metadata has no $top.root")?;
    let file: &Dictionary = deref(top)
        .and_then(Value::as_dictionary)
        .ok_or("file metadata root is not an object")?;

    let get_int = |key: &str| file.get(key).and_then(deref).and_then(int);
    let size = get_int("Size").and_then(|s| u64::try_from(s).ok());
    let mut protection_class = get_int("ProtectionClass").and_then(|c| u32::try_from(c).ok());
    let mode = get_int("Mode").and_then(|m| u32::try_from(m).ok());
    let last_modified = get_int("LastModified");

    let mut wrapped_key = None;
    if let Some(key_value) = file.get("EncryptionKey") {
        let key_obj = deref(key_value).ok_or("EncryptionKey points outside $objects")?;
        let bytes = match key_obj {
            Value::Data(d) => d.as_slice(),
            Value::Dictionary(d) => d
                .get("NS.data")
                .and_then(Value::as_data)
                .ok_or("EncryptionKey has no NS.data")?,
            _ => return Err("EncryptionKey has an unexpected type".into()),
        };
        if bytes.len() != 44 {
            return Err(format!(
                "EncryptionKey is {} bytes, expected 44",
                bytes.len()
            ));
        }
        if protection_class.is_none() {
            protection_class = Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]));
        }
        wrapped_key = Some(bytes[4..].to_vec());
    }

    Ok(MbFile {
        size,
        protection_class,
        wrapped_key,
        mode,
        last_modified,
    })
}

/// Writes an MBFile archive the way iOS does (fixture writer only).
#[cfg(any(test, feature = "testkit"))]
pub(crate) fn build_mbfile(
    relative_path: &str,
    size: u64,
    mode: u32,
    protection_class: u32,
    mtime: i64,
    inode: u64,
    key_ns_data: Option<Vec<u8>>,
) -> Vec<u8> {
    use plist::{Integer, Uid};

    let int = |v: i64| Value::Integer(Integer::from(v));
    let mut file = Dictionary::new();
    file.insert("$class".into(), Value::Uid(Uid::new(0))); // patched below
    file.insert("Birth".into(), int(mtime));
    file.insert("Flags".into(), int(0));
    file.insert("GroupID".into(), int(501));
    file.insert("InodeNumber".into(), int(inode as i64));
    file.insert("LastModified".into(), int(mtime));
    file.insert("LastStatusChange".into(), int(mtime));
    file.insert("Mode".into(), int(i64::from(mode)));
    file.insert("ProtectionClass".into(), int(i64::from(protection_class)));
    file.insert("RelativePath".into(), Value::Uid(Uid::new(2)));
    file.insert("Size".into(), int(size as i64));
    file.insert("UserID".into(), int(501));

    let class_dict = |name: &str, chain: &[&str]| {
        let mut d = Dictionary::new();
        d.insert(
            "$classes".into(),
            Value::Array(chain.iter().map(|c| Value::String((*c).into())).collect()),
        );
        d.insert("$classname".into(), Value::String(name.into()));
        Value::Dictionary(d)
    };

    let mut objects = vec![
        Value::String("$null".into()),
        Value::Dictionary(Dictionary::new()), // MBFile, filled in below
        Value::String(relative_path.into()),
    ];
    if let Some(ns_data) = key_ns_data {
        file.insert("EncryptionKey".into(), Value::Uid(Uid::new(3)));
        let mut data = Dictionary::new();
        data.insert("$class".into(), Value::Uid(Uid::new(4)));
        data.insert("NS.data".into(), Value::Data(ns_data));
        objects.push(Value::Dictionary(data));
        objects.push(class_dict(
            "NSMutableData",
            &["NSMutableData", "NSData", "NSObject"],
        ));
    }
    file.insert("$class".into(), Value::Uid(Uid::new(objects.len() as u64)));
    objects.push(class_dict("MBFile", &["MBFile", "NSObject"]));
    objects[1] = Value::Dictionary(file);

    let mut top = Dictionary::new();
    top.insert("root".into(), Value::Uid(Uid::new(1)));
    let mut root = Dictionary::new();
    root.insert("$version".into(), int(100_000));
    root.insert("$archiver".into(), Value::String("NSKeyedArchiver".into()));
    root.insert("$top".into(), Value::Dictionary(top));
    root.insert("$objects".into(), Value::Array(objects));

    let mut out = Vec::new();
    // Writing a plist into a Vec cannot fail for these value types.
    Value::Dictionary(root)
        .to_writer_binary(&mut out)
        .expect("binary plist into memory");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_with_key() {
        let mut ns = 3u32.to_le_bytes().to_vec();
        ns.extend_from_slice(&[0xAB; 40]);
        let blob = build_mbfile(
            "Library/SMS/sms.db",
            1234,
            0o100644,
            3,
            1_700_000_000,
            7,
            Some(ns),
        );
        let parsed = parse_mbfile(&blob).unwrap();
        assert_eq!(parsed.size, Some(1234));
        assert_eq!(parsed.protection_class, Some(3));
        assert_eq!(parsed.wrapped_key.as_deref(), Some(&[0xAB; 40][..]));
        assert_eq!(parsed.mode, Some(0o100644));
    }

    #[test]
    fn garbage_is_an_error() {
        assert!(parse_mbfile(b"not a plist").is_err());
        assert!(parse_mbfile(&[]).is_err());
    }
}

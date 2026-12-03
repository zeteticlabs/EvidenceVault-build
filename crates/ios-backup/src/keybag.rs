//! Apple's backup keybag (`BackupKeyBag` in Manifest.plist): a flat list of
//! tag (4 ASCII bytes) / length (u32 big-endian) / value records.
//!
//! The header carries the KDF parameters (`SALT`, `ITER`, `DPSL`, `DPIC`). Each class key
//! starts with a `UUID` record (the first `UUID` belongs to the keybag itself) followed by
//! `CLAS`, `WRAP`, `KTYP`, `WPKY` and sometimes `PBKY`.

use std::collections::HashMap;

use secrecy::{ExposeSecret, SecretString};

use crate::crypto::{Key256, derive_passcode_key, unwrap_key256};
use crate::error::{BackupError, Result};

/// `WRAP` bit meaning the class key is wrapped with the passcode (backup password) key.
const WRAP_PASSCODE: u32 = 2;
/// Upper bounds on iteration counts so a crafted keybag cannot hang the program for hours.
/// Real backups use 10,000,000 (DPIC) and 10,000 (ITER).
const MAX_DPIC: u32 = 50_000_000;
const MAX_ITER: u32 = 10_000_000;

/// One class key record, still wrapped.
#[derive(Debug, Clone)]
struct ClassRecord {
    class: u32,
    wrap: u32,
    wrapped_key: Option<Vec<u8>>,
}

/// (class, wrap, wrapped key) of a class record while it is being parsed.
type PartialClass = (Option<u32>, Option<u32>, Option<Vec<u8>>);

/// A parsed, still locked keybag.
#[derive(Debug, Clone)]
pub(crate) struct Keybag {
    kind: Option<u32>,
    salt: Vec<u8>,
    iterations: u32,
    dpsl: Option<Vec<u8>>,
    dpic: Option<u32>,
    classes: Vec<ClassRecord>,
}

/// Unwrapped protection class keys.
pub(crate) struct ClassKeys {
    keys: HashMap<u32, Key256>,
}

impl ClassKeys {
    /// Unwraps a 40-byte wrapped file (or manifest) key with the key of `class`.
    pub(crate) fn unwrap_for_class(&self, class: u32, wrapped: &[u8]) -> Result<Key256> {
        let class_key = self.keys.get(&class).ok_or_else(|| {
            BackupError::Corrupt(format!(
                "the keybag has no key for protection class {class}"
            ))
        })?;
        if wrapped.len() != 40 {
            return Err(BackupError::Corrupt(format!(
                "wrapped key is {} bytes, expected 40",
                wrapped.len()
            )));
        }
        unwrap_key256(class_key, wrapped).ok_or_else(|| {
            BackupError::Corrupt(format!("a key for protection class {class} did not unwrap"))
        })
    }
}

fn be_u32(tag: &str, value: &[u8]) -> Result<u32> {
    let bytes: [u8; 4] = value.try_into().map_err(|_| {
        BackupError::Corrupt(format!("keybag {tag} is {} bytes, expected 4", value.len()))
    })?;
    Ok(u32::from_be_bytes(bytes))
}

/// Splits the keybag into (tag, value) records; a record that runs past the end is an error.
fn tlv_records(data: &[u8]) -> Result<Vec<([u8; 4], &[u8])>> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos < data.len() {
        let header = data
            .get(pos..pos + 8)
            .ok_or_else(|| BackupError::Corrupt("keybag is truncated (record header)".into()))?;
        let mut tag = [0u8; 4];
        tag.copy_from_slice(&header[..4]);
        let len = u32::from_be_bytes([header[4], header[5], header[6], header[7]]) as usize;
        let start = pos + 8;
        let end = start
            .checked_add(len)
            .filter(|&end| end <= data.len())
            .ok_or_else(|| BackupError::Corrupt("keybag is truncated (record value)".into()))?;
        out.push((tag, &data[start..end]));
        pos = end;
    }
    Ok(out)
}

impl Keybag {
    /// Parses keybag bytes. Never panics on malformed input.
    pub(crate) fn parse(data: &[u8]) -> Result<Keybag> {
        if data.is_empty() {
            return Err(BackupError::Corrupt("keybag is empty".into()));
        }
        let mut kind = None;
        let mut seen_uuid = false;
        let mut seen_global_wrap = false;
        let mut salt = None;
        let mut iterations = None;
        let mut dpsl = None;
        let mut dpic = None;
        let mut classes = Vec::new();
        // The class record being read.
        let mut current: Option<PartialClass> = None;

        let finish = |cur: Option<PartialClass>, classes: &mut Vec<ClassRecord>| -> Result<()> {
            if let Some((class, wrap, wrapped_key)) = cur {
                let class = class.ok_or_else(|| {
                    BackupError::Corrupt("keybag class record has no CLAS".into())
                })?;
                classes.push(ClassRecord {
                    class,
                    wrap: wrap.unwrap_or(0),
                    wrapped_key,
                });
            }
            Ok(())
        };

        for (tag, value) in tlv_records(data)? {
            match &tag {
                b"UUID" if !seen_uuid => seen_uuid = true,
                b"UUID" => {
                    finish(current.take(), &mut classes)?;
                    current = Some((None, None, None));
                }
                b"WRAP" if current.is_none() && !seen_global_wrap => {
                    seen_global_wrap = true;
                }
                b"CLAS" | b"WRAP" | b"WPKY" | b"KTYP" | b"PBKY" => {
                    let cur = current.as_mut().ok_or_else(|| {
                        BackupError::Corrupt("keybag class field before any class record".into())
                    })?;
                    match &tag {
                        b"CLAS" => cur.0 = Some(be_u32("CLAS", value)?),
                        b"WRAP" => cur.1 = Some(be_u32("WRAP", value)?),
                        b"WPKY" => cur.2 = Some(value.to_vec()),
                        _ => {}
                    }
                }
                b"TYPE" => kind = Some(be_u32("TYPE", value)?),
                b"SALT" => salt = Some(value.to_vec()),
                b"ITER" => iterations = Some(be_u32("ITER", value)?),
                b"DPSL" => dpsl = Some(value.to_vec()),
                b"DPIC" => dpic = Some(be_u32("DPIC", value)?),
                _ => {}
            }
        }
        finish(current.take(), &mut classes)?;

        let salt = salt.ok_or_else(|| BackupError::Corrupt("keybag has no SALT".into()))?;
        let iterations =
            iterations.ok_or_else(|| BackupError::Corrupt("keybag has no ITER".into()))?;
        if dpsl.is_some() != dpic.is_some() {
            return Err(BackupError::Corrupt(
                "keybag has only one of DPSL and DPIC".into(),
            ));
        }
        if classes.is_empty() {
            return Err(BackupError::Corrupt("keybag has no class keys".into()));
        }
        Ok(Keybag {
            kind,
            salt,
            iterations,
            dpsl,
            dpic,
            classes,
        })
    }

    /// Derives the passcode key from `password` and unwraps every passcode-wrapped class
    /// key. Any unwrap failure means the password is wrong.
    pub(crate) fn unlock(&self, password: &SecretString) -> Result<ClassKeys> {
        if let Some(kind) = self.kind
            && kind > 3
        {
            return Err(BackupError::UnsupportedBackup(format!(
                "keybag type {kind} is not a backup keybag"
            )));
        }
        check_iterations("ITER", self.iterations, MAX_ITER)?;
        let dp = match (&self.dpsl, self.dpic) {
            (Some(dpsl), Some(dpic)) => {
                check_iterations("DPIC", dpic, MAX_DPIC)?;
                Some((dpsl.as_slice(), dpic))
            }
            _ => None,
        };
        let passcode_key = derive_passcode_key(
            password.expose_secret().as_bytes(),
            dp,
            &self.salt,
            self.iterations,
        );

        let mut keys = HashMap::new();
        for record in &self.classes {
            let Some(wrapped) = &record.wrapped_key else {
                continue;
            };
            if record.wrap & WRAP_PASSCODE == 0 {
                continue;
            }
            let key = unwrap_key256(&passcode_key, wrapped).ok_or(BackupError::WrongPassword)?;
            keys.insert(record.class, key);
        }
        if keys.is_empty() {
            return Err(BackupError::UnsupportedBackup(
                "the keybag has no password-wrapped class keys".into(),
            ));
        }
        Ok(ClassKeys { keys })
    }
}

fn check_iterations(name: &str, value: u32, max: u32) -> Result<()> {
    if value == 0 {
        return Err(BackupError::Corrupt(format!("keybag {name} is zero")));
    }
    if value > max {
        return Err(BackupError::UnsupportedBackup(format!(
            "keybag {name} of {value} iterations is above the limit of {max}"
        )));
    }
    Ok(())
}

/// Builds keybag bytes for the fixture writer.
#[cfg(any(test, feature = "testkit"))]
pub(crate) fn build_keybag(
    salt: &[u8; 20],
    iterations: u32,
    dpsl: &[u8; 20],
    dpic: u32,
    passcode_key: &[u8; 32],
    class_keys: &[(u32, [u8; 32])],
    seed: &dyn Fn(&str) -> [u8; 32],
) -> Vec<u8> {
    use crate::crypto::encrypt::aes_wrap;

    fn rec(out: &mut Vec<u8>, tag: &[u8; 4], value: &[u8]) {
        out.extend_from_slice(tag);
        out.extend_from_slice(&(value.len() as u32).to_be_bytes());
        out.extend_from_slice(value);
    }
    let mut out = Vec::new();
    rec(&mut out, b"VERS", &3u32.to_be_bytes());
    rec(&mut out, b"TYPE", &1u32.to_be_bytes());
    rec(&mut out, b"UUID", &seed("keybag uuid")[..16]);
    let mut hmck = seed("keybag hmck").to_vec();
    hmck.extend_from_slice(&seed("keybag hmck tail")[..8]);
    rec(&mut out, b"HMCK", &hmck);
    rec(&mut out, b"WRAP", &0u32.to_be_bytes());
    rec(&mut out, b"SALT", salt);
    rec(&mut out, b"ITER", &iterations.to_be_bytes());
    rec(&mut out, b"DPWT", &1u32.to_be_bytes());
    rec(&mut out, b"DPIC", &dpic.to_be_bytes());
    rec(&mut out, b"DPSL", dpsl);
    for (class, key) in class_keys {
        rec(
            &mut out,
            b"UUID",
            &seed(&format!("class uuid {class}"))[..16],
        );
        rec(&mut out, b"CLAS", &class.to_be_bytes());
        rec(&mut out, b"WRAP", &WRAP_PASSCODE.to_be_bytes());
        rec(&mut out, b"KTYP", &0u32.to_be_bytes());
        rec(&mut out, b"WPKY", &aes_wrap(passcode_key, key));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seed(label: &str) -> [u8; 32] {
        use sha2::Digest;
        sha2::Sha256::digest(label.as_bytes()).into()
    }

    fn sample(password: &str) -> Vec<u8> {
        let salt = [1u8; 20];
        let dpsl = [2u8; 20];
        let key = derive_passcode_key(password.as_bytes(), Some((&dpsl, 7)), &salt, 3);
        build_keybag(
            &salt,
            3,
            &dpsl,
            7,
            &key,
            &[(1, [5u8; 32]), (3, [6u8; 32])],
            &seed,
        )
    }

    #[test]
    fn parses_and_unlocks() {
        let bag = Keybag::parse(&sample("pw")).unwrap();
        assert_eq!(bag.classes.len(), 2);
        assert_eq!(bag.iterations, 3);
        assert_eq!(bag.dpic, Some(7));
        let keys = bag.unlock(&SecretString::from("pw")).unwrap();
        assert_eq!(*keys.keys[&3], [6u8; 32]);
        assert!(matches!(
            bag.unlock(&SecretString::from("nope")),
            Err(BackupError::WrongPassword)
        ));
    }

    #[test]
    fn truncation_never_panics() {
        let full = sample("pw");
        let pw = SecretString::from("pw");
        for len in 0..full.len() {
            // Cuts on a record boundary can still parse (fewer class keys); the point is
            // that nothing panics and a cut inside a record is always an error.
            let _ = Keybag::parse(&full[..len]).and_then(|bag| bag.unlock(&pw));
        }
        assert!(Keybag::parse(&full[..full.len() - 1]).is_err());
        assert!(Keybag::parse(&full[..13]).is_err());
        assert!(Keybag::parse(&[]).is_err());
        assert!(Keybag::parse(&[0xff; 64]).is_err());
    }

    #[test]
    fn huge_iteration_count_refused() {
        let mut bytes = sample("pw");
        let at = bytes.windows(4).position(|w| w == b"DPIC").unwrap();
        bytes[at + 8..at + 12].copy_from_slice(&u32::MAX.to_be_bytes());
        let bag = Keybag::parse(&bytes).unwrap();
        assert!(matches!(
            bag.unlock(&SecretString::from("pw")),
            Err(BackupError::UnsupportedBackup(_))
        ));
    }
}

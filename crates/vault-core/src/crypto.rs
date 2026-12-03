//! Key derivation and blob encryption.
//!
//! - Argon2id(passphrase, salt) gives a 32-byte master key.
//! - HKDF-SHA256 over the master key gives one subkey for SQLCipher and one for blobs.
//! - Blobs are AES-256-GCM with a fresh random 96-bit nonce each; the plaintext SHA-256
//!   (as its 64 lowercase hex characters) is the associated data, so a blob cannot be
//!   swapped for another blob's file without failing authentication.

use aes_gcm::aead::{Aead, Payload};
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use argon2::{Algorithm, Argon2, Params, Version};
use hkdf::Hkdf;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::error::{Result, VaultError};

/// A 32-byte key that is wiped from memory when dropped.
pub(crate) type Key32 = Zeroizing<[u8; 32]>;

/// First bytes of every blob file, so a stray file is recognised as "not ours".
const BLOB_MAGIC: &[u8; 4] = b"EVB1";
const NONCE_LEN: usize = 12;
const SALT_LEN: usize = 16;

const INFO_SQLCIPHER: &[u8] = b"ios-evidence-vault/v1/sqlcipher";
const INFO_BLOBS: &[u8] = b"ios-evidence-vault/v1/blobs";

/// Argon2id cost parameters, stored in `vault.json` so a vault always reopens with the
/// parameters it was created with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KdfParams {
    /// Memory cost in KiB.
    pub m_cost_kib: u32,
    /// Number of passes.
    pub t_cost: u32,
    /// Lanes.
    pub p_cost: u32,
}

impl KdfParams {
    /// The production default: 64 MiB, 3 passes, 1 lane.
    pub const DEFAULT: KdfParams = KdfParams {
        m_cost_kib: 64 * 1024,
        t_cost: 3,
        p_cost: 1,
    };

    /// Cheap parameters for tests only (8 KiB, 1 pass). Never use for a real case.
    pub const INSECURE_FAST_FOR_TESTS: KdfParams = KdfParams {
        m_cost_kib: 8,
        t_cost: 1,
        p_cost: 1,
    };

    /// Upper bounds that keep a hostile `vault.json` from asking for absurd work.
    const MAX_M_COST_KIB: u32 = 4 * 1024 * 1024;
    const MAX_T_COST: u32 = 64;
    const MAX_P_COST: u32 = 64;

    fn to_argon2(self) -> Result<Params> {
        if self.m_cost_kib > Self::MAX_M_COST_KIB
            || self.t_cost > Self::MAX_T_COST
            || self.p_cost > Self::MAX_P_COST
        {
            return Err(VaultError::InvalidKdfParams(format!(
                "m={} KiB t={} p={} is above the allowed maximum",
                self.m_cost_kib, self.t_cost, self.p_cost
            )));
        }
        Params::new(self.m_cost_kib, self.t_cost, self.p_cost, Some(32))
            .map_err(|e| VaultError::InvalidKdfParams(e.to_string()))
    }
}

impl Default for KdfParams {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// The two working keys derived from the passphrase.
pub(crate) struct VaultKeys {
    pub sqlcipher: Key32,
    pub blobs: Key32,
}

/// Fills a buffer from the operating system's random source.
pub(crate) fn random_bytes<const N: usize>() -> Result<[u8; N]> {
    let mut buf = [0u8; N];
    getrandom::fill(&mut buf).map_err(|_| VaultError::Crypto("operating system RNG failed"))?;
    Ok(buf)
}

/// A new random KDF salt.
pub(crate) fn new_salt() -> Result<[u8; SALT_LEN]> {
    random_bytes::<SALT_LEN>()
}

/// Argon2id then HKDF-SHA256 into the SQLCipher and blob keys.
pub(crate) fn derive_keys(passphrase: &[u8], salt: &[u8], params: KdfParams) -> Result<VaultKeys> {
    let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, params.to_argon2()?);
    let mut master: Key32 = Zeroizing::new([0u8; 32]);
    argon
        .hash_password_into(passphrase, salt, master.as_mut())
        .map_err(|e| VaultError::InvalidKdfParams(e.to_string()))?;

    let hk = Hkdf::<Sha256>::new(Some(salt), master.as_ref());
    let mut sqlcipher: Key32 = Zeroizing::new([0u8; 32]);
    let mut blobs: Key32 = Zeroizing::new([0u8; 32]);
    hk.expand(INFO_SQLCIPHER, sqlcipher.as_mut())
        .map_err(|_| VaultError::Crypto("HKDF expand failed"))?;
    hk.expand(INFO_BLOBS, blobs.as_mut())
        .map_err(|_| VaultError::Crypto("HKDF expand failed"))?;
    Ok(VaultKeys { sqlcipher, blobs })
}

/// Encrypts one blob. Output: magic, nonce, ciphertext with tag.
pub(crate) fn seal_blob(
    key: &Key32,
    plaintext_sha256_hex: &str,
    plaintext: &[u8],
) -> Result<Vec<u8>> {
    let cipher = Aes256Gcm::new_from_slice(key.as_ref())
        .map_err(|_| VaultError::Crypto("bad AES key length"))?;
    let nonce = random_bytes::<NONCE_LEN>()?;
    let ciphertext = cipher
        .encrypt(
            Nonce::from_slice(&nonce),
            Payload {
                msg: plaintext,
                aad: plaintext_sha256_hex.as_bytes(),
            },
        )
        .map_err(|_| VaultError::Crypto("AES-GCM encryption failed"))?;
    let mut out = Vec::with_capacity(BLOB_MAGIC.len() + NONCE_LEN + ciphertext.len());
    out.extend_from_slice(BLOB_MAGIC);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ciphertext);
    Ok(out)
}

/// Decrypts one blob file's bytes. `None` when the file fails authentication or is not a blob.
pub(crate) fn open_blob(key: &Key32, plaintext_sha256_hex: &str, sealed: &[u8]) -> Option<Vec<u8>> {
    let header = BLOB_MAGIC.len() + NONCE_LEN;
    if sealed.len() < header || &sealed[..BLOB_MAGIC.len()] != BLOB_MAGIC {
        return None;
    }
    let cipher = Aes256Gcm::new_from_slice(key.as_ref()).ok()?;
    let nonce = Nonce::from_slice(&sealed[BLOB_MAGIC.len()..header]);
    cipher
        .decrypt(
            nonce,
            Payload {
                msg: &sealed[header..],
                aad: plaintext_sha256_hex.as_bytes(),
            },
        )
        .ok()
}

/// First bytes of a chunked blob file (`EVB2`): large recordings are encrypted streaming, in
/// [`STREAM_CHUNK`] pieces, so a file is never held in memory whole.
pub(crate) const BLOB2_MAGIC: &[u8; 4] = b"EVB2";
/// Plaintext bytes per chunk of an `EVB2` blob.
pub(crate) const STREAM_CHUNK: usize = 1 << 20;
/// Nonce prefix of the STREAM construction (12-byte GCM nonce minus 5 bytes of counter and flag).
const STREAM_NONCE_LEN: usize = 7;
/// AES-GCM tag length.
pub(crate) const TAG_LEN: usize = 16;
/// Bytes before the first chunk of an `EVB2` file.
pub(crate) const STREAM_HEADER_LEN: usize = BLOB2_MAGIC.len() + STREAM_NONCE_LEN;

type StreamEncryptor = aes_gcm::aead::stream::EncryptorBE32<Aes256Gcm>;
type StreamDecryptor = aes_gcm::aead::stream::DecryptorBE32<Aes256Gcm>;

/// Encrypts an `EVB2` blob chunk by chunk (`aes-gcm`'s STREAM construction `EncryptorBE32`;
/// the last chunk is flagged, so a blob cut at a chunk boundary fails). Every chunk carries the
/// plaintext SHA-256 hex as associated data, like `EVB1`.
pub(crate) struct StreamSealer {
    enc: StreamEncryptor,
    aad: String,
}

impl StreamSealer {
    /// A new sealer and the file header (magic and nonce prefix) to write first.
    pub(crate) fn new(key: &Key32, plaintext_sha256_hex: &str) -> Result<(StreamSealer, Vec<u8>)> {
        let cipher = Aes256Gcm::new_from_slice(key.as_ref())
            .map_err(|_| VaultError::Crypto("bad AES key length"))?;
        let prefix = random_bytes::<STREAM_NONCE_LEN>()?;
        let enc = StreamEncryptor::from_aead(
            cipher,
            aes_gcm::aead::generic_array::GenericArray::from_slice(&prefix),
        );
        let mut header = Vec::with_capacity(STREAM_HEADER_LEN);
        header.extend_from_slice(BLOB2_MAGIC);
        header.extend_from_slice(&prefix);
        Ok((
            StreamSealer {
                enc,
                aad: plaintext_sha256_hex.to_string(),
            },
            header,
        ))
    }

    /// Encrypts a chunk that is not the last one (exactly [`STREAM_CHUNK`] bytes).
    pub(crate) fn next(&mut self, chunk: &[u8]) -> Result<Vec<u8>> {
        self.enc
            .encrypt_next(Payload {
                msg: chunk,
                aad: self.aad.as_bytes(),
            })
            .map_err(|_| VaultError::Crypto("AES-GCM stream encryption failed"))
    }

    /// Encrypts the last chunk (at most [`STREAM_CHUNK`] bytes, possibly empty).
    pub(crate) fn last(self, chunk: &[u8]) -> Result<Vec<u8>> {
        let aad = self.aad;
        self.enc
            .encrypt_last(Payload {
                msg: chunk,
                aad: aad.as_bytes(),
            })
            .map_err(|_| VaultError::Crypto("AES-GCM stream encryption failed"))
    }
}

/// Decrypts an `EVB2` blob chunk by chunk. `None` from a method means the chunk failed
/// authentication (altered, cut short, reordered or not ours).
pub(crate) struct StreamOpener {
    dec: StreamDecryptor,
    aad: String,
}

impl StreamOpener {
    /// Reads the header; `None` when it is not an `EVB2` header.
    pub(crate) fn new(
        key: &Key32,
        plaintext_sha256_hex: &str,
        header: &[u8],
    ) -> Option<StreamOpener> {
        if header.len() != STREAM_HEADER_LEN || &header[..BLOB2_MAGIC.len()] != BLOB2_MAGIC {
            return None;
        }
        let cipher = Aes256Gcm::new_from_slice(key.as_ref()).ok()?;
        let dec = StreamDecryptor::from_aead(
            cipher,
            aes_gcm::aead::generic_array::GenericArray::from_slice(&header[BLOB2_MAGIC.len()..]),
        );
        Some(StreamOpener {
            dec,
            aad: plaintext_sha256_hex.to_string(),
        })
    }

    pub(crate) fn next(&mut self, sealed: &[u8]) -> Option<Vec<u8>> {
        self.dec
            .decrypt_next(Payload {
                msg: sealed,
                aad: self.aad.as_bytes(),
            })
            .ok()
    }

    pub(crate) fn last(self, sealed: &[u8]) -> Option<Vec<u8>> {
        let aad = self.aad;
        self.dec
            .decrypt_last(Payload {
                msg: sealed,
                aad: aad.as_bytes(),
            })
            .ok()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn stream_round_trip_and_truncation() {
        let k = keys();
        let (mut s, header) = StreamSealer::new(&k.blobs, "aa").expect("sealer");
        let a = vec![1u8; STREAM_CHUNK];
        let c1 = s.next(&a).expect("next");
        let c2 = s.last(b"tail").expect("last");
        assert_eq!(c1.len(), STREAM_CHUNK + TAG_LEN);
        let mut o = StreamOpener::new(&k.blobs, "aa", &header).expect("opener");
        assert_eq!(o.next(&c1).as_deref(), Some(&a[..]));
        assert_eq!(o.last(&c2).as_deref(), Some(&b"tail"[..]));
        // Cut at the chunk boundary: the first chunk is not flagged last.
        let o = StreamOpener::new(&k.blobs, "aa", &header).expect("opener");
        assert!(o.last(&c1).is_none());
        // Another blob's hash fails.
        let mut o = StreamOpener::new(&k.blobs, "bb", &header).expect("opener");
        assert!(o.next(&c1).is_none());
    }

    use super::*;

    fn keys() -> VaultKeys {
        derive_keys(
            b"correct horse",
            b"0123456789abcdef",
            KdfParams::INSECURE_FAST_FOR_TESTS,
        )
        .expect("derive")
    }

    #[test]
    fn subkeys_differ_and_are_deterministic() {
        let a = keys();
        let b = keys();
        assert_eq!(*a.sqlcipher, *b.sqlcipher);
        assert_eq!(*a.blobs, *b.blobs);
        assert_ne!(*a.sqlcipher, *a.blobs);
        let other = derive_keys(
            b"wrong horse",
            b"0123456789abcdef",
            KdfParams::INSECURE_FAST_FOR_TESTS,
        )
        .expect("derive");
        assert_ne!(*a.sqlcipher, *other.sqlcipher);
    }

    #[test]
    fn blob_round_trip_and_aad_binding() {
        let k = keys();
        let sealed = seal_blob(&k.blobs, "aa", b"hello").expect("seal");
        assert_eq!(
            open_blob(&k.blobs, "aa", &sealed).as_deref(),
            Some(&b"hello"[..])
        );
        assert!(open_blob(&k.blobs, "bb", &sealed).is_none());
        let mut flipped = sealed.clone();
        let last = flipped.len() - 1;
        flipped[last] ^= 1;
        assert!(open_blob(&k.blobs, "aa", &flipped).is_none());
        assert!(open_blob(&k.blobs, "aa", b"EVB1short").is_none());
    }

    #[test]
    fn nonces_are_fresh() {
        let k = keys();
        let a = seal_blob(&k.blobs, "aa", b"same").expect("seal");
        let b = seal_blob(&k.blobs, "aa", b"same").expect("seal");
        assert_ne!(a, b);
    }

    #[test]
    fn rejects_absurd_params() {
        let p = KdfParams {
            m_cost_kib: u32::MAX,
            t_cost: 1,
            p_cost: 1,
        };
        assert!(derive_keys(b"x", b"0123456789abcdef", p).is_err());
    }
}

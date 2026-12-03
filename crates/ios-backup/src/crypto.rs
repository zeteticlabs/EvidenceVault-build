//! The cryptography Apple uses for encrypted backups: PBKDF2 for the passcode key,
//! RFC 3394 AES key wrap for class and file keys, and AES-256-CBC with a zero IV and
//! PKCS#7 padding for Manifest.db and every file.

use std::io::{Read, Write};

use aes::Aes256;
use aes::cipher::generic_array::GenericArray;
use aes::cipher::{BlockDecrypt, KeyInit};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::error::{BackupError, Result};

/// A 256-bit AES key that is wiped from memory when dropped.
pub(crate) type Key256 = Zeroizing<[u8; 32]>;

const AES_BLOCK: usize = 16;
const KEY_WRAP_IV: u64 = 0xA6A6_A6A6_A6A6_A6A6;
/// Read size for streaming decryption; a multiple of the AES block size.
const CHUNK: usize = 1 << 20;

fn cipher_for(key: &[u8; 32]) -> Aes256 {
    Aes256::new(GenericArray::from_slice(key))
}

/// Derives the backup passcode key: PBKDF2-HMAC-SHA256 over the password with DPSL/DPIC
/// (iOS 10.2 and later), then PBKDF2-HMAC-SHA1 with SALT/ITER. When the keybag has no
/// DPSL (older iOS), only the SHA-1 round is used.
pub(crate) fn derive_passcode_key(
    password: &[u8],
    dpsl_dpic: Option<(&[u8], u32)>,
    salt: &[u8],
    iterations: u32,
) -> Key256 {
    let mut out = Zeroizing::new([0u8; 32]);
    match dpsl_dpic {
        Some((dpsl, dpic)) => {
            let mut round1 = Zeroizing::new([0u8; 32]);
            pbkdf2::pbkdf2_hmac::<Sha256>(password, dpsl, dpic, round1.as_mut());
            pbkdf2::pbkdf2_hmac::<sha1::Sha1>(round1.as_ref(), salt, iterations, out.as_mut());
        }
        None => pbkdf2::pbkdf2_hmac::<sha1::Sha1>(password, salt, iterations, out.as_mut()),
    }
    out
}

/// RFC 3394 AES key unwrap. Returns `None` when the integrity check fails, which for a
/// backup means the key-encryption key (and so the password) is wrong.
pub(crate) fn aes_unwrap(kek: &[u8; 32], wrapped: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    if wrapped.len() < 24 || !wrapped.len().is_multiple_of(8) {
        return None;
    }
    let n = wrapped.len() / 8 - 1;
    let cipher = cipher_for(kek);
    let mut a = u64::from_be_bytes(wrapped[..8].try_into().ok()?);
    let mut r: Zeroizing<Vec<u64>> = Zeroizing::new(Vec::with_capacity(n));
    for i in 0..n {
        let start = 8 * (i + 1);
        r.push(u64::from_be_bytes(
            wrapped[start..start + 8].try_into().ok()?,
        ));
    }
    let mut block = GenericArray::from([0u8; 16]);
    for j in (0..6u64).rev() {
        for i in (0..n).rev() {
            let t = (n as u64) * j + (i as u64 + 1);
            block[..8].copy_from_slice(&(a ^ t).to_be_bytes());
            block[8..].copy_from_slice(&r[i].to_be_bytes());
            cipher.decrypt_block(&mut block);
            a = u64::from_be_bytes(block[..8].try_into().ok()?);
            r[i] = u64::from_be_bytes(block[8..].try_into().ok()?);
        }
    }
    block.iter_mut().for_each(|b| *b = 0);
    if a != KEY_WRAP_IV {
        return None;
    }
    let mut out = Zeroizing::new(Vec::with_capacity(8 * n));
    for v in r.iter() {
        out.extend_from_slice(&v.to_be_bytes());
    }
    Some(out)
}

/// Unwraps a 40-byte wrapped key into a 32-byte AES key.
pub(crate) fn unwrap_key256(kek: &[u8; 32], wrapped: &[u8]) -> Option<Key256> {
    if wrapped.len() != 40 {
        return None;
    }
    let plain = aes_unwrap(kek, wrapped)?;
    let mut key = Zeroizing::new([0u8; 32]);
    key.copy_from_slice(plain.get(..32)?);
    Some(key)
}

/// What streaming decryption produced.
pub(crate) struct DecryptOutcome {
    pub cipher_sha256: String,
    pub cipher_len: u64,
    pub plain_sha256: String,
    pub plain_len: u64,
    /// Set when the plaintext length could not be taken from valid PKCS#7 padding, or does
    /// not match what the manifest says.
    pub note: Option<String>,
}

/// Fills `buf` from `input` as far as possible; returns the number of bytes read
/// (less than `buf.len()` only at end of input).
fn read_full(input: &mut impl Read, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut filled = 0;
    while filled < buf.len() {
        match input.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(filled)
}

/// Decrypts AES-256-CBC (zero IV) from `input` to `output`, streaming, and removes the
/// PKCS#7 padding iOS adds. The plaintext length comes from the padding; when the padding
/// is not valid, `expected_size` (the manifest's `Size`) is used to trim instead. Any
/// disagreement is reported in [`DecryptOutcome::note`].
pub(crate) fn decrypt_cbc_stream(
    key: &[u8; 32],
    input: &mut impl Read,
    output: &mut impl Write,
    expected_size: Option<u64>,
    io_context: &str,
) -> Result<DecryptOutcome> {
    let cipher = cipher_for(key);
    let mut cipher_hash = Sha256::new();
    let mut plain_hash = Sha256::new();
    let mut prev = [0u8; AES_BLOCK];
    let mut buf = Zeroizing::new(vec![0u8; CHUNK]);
    // The last decrypted block is held back until we know whether it carries the padding.
    let mut pending: Option<Zeroizing<[u8; AES_BLOCK]>> = None;
    let mut cipher_len = 0u64;
    let mut plain_len = 0u64;
    let io_err = |source| BackupError::Io {
        context: io_context.to_string(),
        source,
    };

    loop {
        let n = read_full(input, &mut buf).map_err(io_err)?;
        if n == 0 {
            break;
        }
        cipher_len += n as u64;
        if n % AES_BLOCK != 0 {
            return Err(BackupError::Corrupt(format!(
                "{io_context}: encrypted length {cipher_len} is not a multiple of 16"
            )));
        }
        let chunk = &mut buf[..n];
        cipher_hash.update(&*chunk);
        let (cipher_blocks, _) = chunk.as_chunks::<AES_BLOCK>();
        let mut blocks: Vec<_> = cipher_blocks
            .iter()
            .map(|b| GenericArray::from(*b))
            .collect();
        cipher.decrypt_blocks(&mut blocks);
        for (block, ct) in blocks.iter_mut().zip(cipher_blocks) {
            for (b, p) in block.iter_mut().zip(prev.iter()) {
                *b ^= *p;
            }
            prev.copy_from_slice(ct);
            if let Some(done) = pending.take() {
                output.write_all(done.as_ref()).map_err(io_err)?;
                plain_hash.update(done.as_ref());
                plain_len += AES_BLOCK as u64;
            }
            let mut held = Zeroizing::new([0u8; AES_BLOCK]);
            held.copy_from_slice(block);
            block.iter_mut().for_each(|b| *b = 0);
            pending = Some(held);
        }
        if n < CHUNK {
            break;
        }
    }

    let mut note = None;
    if let Some(last) = pending {
        let pad = last[AES_BLOCK - 1] as usize;
        let padding_ok = (1..=AES_BLOCK).contains(&pad)
            && last[AES_BLOCK - pad..].iter().all(|&b| b as usize == pad);
        let keep = if padding_ok {
            AES_BLOCK - pad
        } else {
            // No valid padding: fall back to the manifest's size if it lands in this block.
            match expected_size {
                Some(size) if size >= plain_len && size <= plain_len + AES_BLOCK as u64 => {
                    note = Some(format!(
                        "no valid padding at the end; trimmed to the manifest size of {size} bytes"
                    ));
                    (size - plain_len) as usize
                }
                _ => {
                    note = Some(
                        "no valid padding at the end and no usable manifest size; kept every decrypted byte"
                            .to_string(),
                    );
                    AES_BLOCK
                }
            }
        };
        output.write_all(&last[..keep]).map_err(io_err)?;
        plain_hash.update(&last[..keep]);
        plain_len += keep as u64;
    }
    output.flush().map_err(io_err)?;

    if note.is_none()
        && let Some(size) = expected_size
        && size != plain_len
    {
        note = Some(format!(
            "decrypted {plain_len} bytes; the manifest records {size} bytes"
        ));
    }

    Ok(DecryptOutcome {
        cipher_sha256: hex::encode(cipher_hash.finalize()),
        cipher_len,
        plain_sha256: hex::encode(plain_hash.finalize()),
        plain_len,
        note,
    })
}

/// Encryption helpers used only by the fixture writer.
#[cfg(any(test, feature = "testkit"))]
pub(crate) mod encrypt {
    use aes::cipher::BlockEncrypt;

    use super::*;

    /// RFC 3394 AES key wrap.
    pub(crate) fn aes_wrap(kek: &[u8; 32], plain: &[u8]) -> Vec<u8> {
        assert!(
            plain.len().is_multiple_of(8) && plain.len() >= 16,
            "key wrap input size"
        );
        let n = plain.len() / 8;
        let cipher = cipher_for(kek);
        let mut a = KEY_WRAP_IV;
        let mut r: Vec<u64> = plain
            .as_chunks::<8>()
            .0
            .iter()
            .map(|c| u64::from_be_bytes(*c))
            .collect();
        let mut block = GenericArray::from([0u8; 16]);
        for j in 0..6u64 {
            for (i, ri) in r.iter_mut().enumerate() {
                let t = (n as u64) * j + (i as u64 + 1);
                block[..8].copy_from_slice(&a.to_be_bytes());
                block[8..].copy_from_slice(&ri.to_be_bytes());
                cipher.encrypt_block(&mut block);
                let mut hi = [0u8; 8];
                hi.copy_from_slice(&block[..8]);
                let mut lo = [0u8; 8];
                lo.copy_from_slice(&block[8..]);
                a = u64::from_be_bytes(hi) ^ t;
                *ri = u64::from_be_bytes(lo);
            }
        }
        let mut out = a.to_be_bytes().to_vec();
        for v in r {
            out.extend_from_slice(&v.to_be_bytes());
        }
        out
    }

    /// AES-256-CBC with a zero IV and PKCS#7 padding, as iOS writes backup files.
    pub(crate) fn encrypt_cbc_padded(key: &[u8; 32], plain: &[u8]) -> Vec<u8> {
        let cipher = cipher_for(key);
        let pad = AES_BLOCK - plain.len() % AES_BLOCK;
        let mut data = plain.to_vec();
        data.extend(std::iter::repeat_n(pad as u8, pad));
        let mut prev = [0u8; AES_BLOCK];
        for chunk in data.as_chunks_mut::<AES_BLOCK>().0 {
            for (b, p) in chunk.iter_mut().zip(prev.iter()) {
                *b ^= *p;
            }
            let block = GenericArray::from_mut_slice(chunk.as_mut_slice());
            cipher.encrypt_block(block);
            prev.copy_from_slice(block);
        }
        data
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 3394 section 4.6: wrap 256 bits of key data with a 256-bit KEK.
    #[test]
    fn rfc3394_vector_unwraps() {
        let kek: [u8; 32] =
            hex::decode("000102030405060708090A0B0C0D0E0F101112131415161718191A1B1C1D1E1F")
                .unwrap()
                .try_into()
                .unwrap();
        let wrapped = hex::decode(
            "28C9F404C4B810F4CBCCB35CFB87F8263F5786E2D80ED326CBC7F0E71A99F43BFB988B9B7A02DD21",
        )
        .unwrap();
        let plain = aes_unwrap(&kek, &wrapped).unwrap();
        assert_eq!(
            hex::encode_upper(plain.as_slice()),
            "00112233445566778899AABBCCDDEEFF000102030405060708090A0B0C0D0E0F"
        );
        let mut bad = wrapped.clone();
        bad[10] ^= 1;
        assert!(aes_unwrap(&kek, &bad).is_none());
        assert!(aes_unwrap(&kek, &wrapped[..7]).is_none());
    }

    /// RFC 6070 test vector for PBKDF2-HMAC-SHA1 (the second derivation round).
    #[test]
    fn pbkdf2_sha1_vector() {
        let key = derive_passcode_key(b"password", None, b"salt", 2);
        assert_eq!(
            hex::encode(&key[..20]),
            "ea6c014dc72d6f8ccd1ed92ace1d41f0d8de8957"
        );
    }

    #[test]
    fn cbc_stream_handles_chunk_edges_and_padding() {
        let key = [7u8; 32];
        for len in [
            0usize,
            1,
            15,
            16,
            17,
            CHUNK - 16,
            CHUNK - 1,
            CHUNK,
            CHUNK + 5,
        ] {
            let plain: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
            let ct = encrypt::encrypt_cbc_padded(&key, &plain);
            let mut out = Vec::new();
            let res = decrypt_cbc_stream(&key, &mut ct.as_slice(), &mut out, Some(len as u64), "t")
                .unwrap();
            assert_eq!(out, plain, "len {len}");
            assert_eq!(res.plain_len, len as u64);
            assert_eq!(res.cipher_len, ct.len() as u64);
            assert!(res.note.is_none());
        }
    }

    #[test]
    fn cbc_stream_rejects_partial_block() {
        let key = [1u8; 32];
        let mut out = Vec::new();
        let err = decrypt_cbc_stream(&key, &mut [0u8; 20].as_slice(), &mut out, None, "t");
        assert!(matches!(err, Err(BackupError::Corrupt(_))));
    }

    #[test]
    fn wrap_then_unwrap() {
        let kek = [9u8; 32];
        let key = [3u8; 32];
        let wrapped = encrypt::aes_wrap(&kek, &key);
        assert_eq!(wrapped.len(), 40);
        assert_eq!(*unwrap_key256(&kek, &wrapped).unwrap(), key);
        assert!(unwrap_key256(&[8u8; 32], &wrapped).is_none());
    }
}

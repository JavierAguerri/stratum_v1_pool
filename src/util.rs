use anyhow::Result;
use sha2::{Digest, Sha256};

/// Double SHA-256 hash (used for Bitcoin block hashing).
#[must_use]
pub fn sha256d(data: &[u8]) -> [u8; 32] {
    let first = Sha256::digest(data);
    let second = Sha256::digest(first);
    let mut out = [0u8; 32];
    out.copy_from_slice(&second);
    out
}

/// Reverse byte order of a hex string (big-endian <-> little-endian).
#[allow(dead_code)]
pub fn reverse_hex(hex_str: &str) -> Result<String> {
    let bytes = hex::decode(hex_str)?;
    let rev: Vec<u8> = bytes.into_iter().rev().collect();
    Ok(hex::encode(rev))
}

/// Reverse order of 4-byte words in a hex string.
/// Used for Stratum `prevhash` encoding.
pub fn reverse_words_4bytes_hex(hex_str: &str) -> Result<String> {
    let bytes = hex::decode(hex_str)?;
    if bytes.len() % 4 != 0 {
        anyhow::bail!(
            "reverse_words_4bytes_hex: input is {} bytes, not a multiple of 4",
            bytes.len()
        );
    }
    let mut out = Vec::with_capacity(bytes.len());
    for chunk in bytes.chunks(4).rev() {
        out.extend_from_slice(chunk);
    }
    Ok(hex::encode(out))
}

/// Encode a positive integer as minimal Bitcoin script number (BIP34 style)
pub fn encode_script_num(value: u32) -> Vec<u8> {
    if value == 0 {
        return vec![0];
    }
    let mut v = value;
    let mut result = Vec::new();
    while v > 0 {
        result.push((v & 0xff) as u8);
        v >>= 8;
    }
    if let Some(last) = result.last() {
        if last & 0x80 != 0 {
            result.push(0x00);
        }
    }
    result
}

/// Very simple varint encoder for small values (< 0xfd)
pub fn encode_varint_small(n: u64) -> Result<u8> {
    if n >= 0xfd {
        anyhow::bail!("encode_varint_small only supports n < 0xfd");
    }
    Ok(n as u8)
}

/// Convert Bitcoin compact nBits to a 256-bit target in little-endian.
#[must_use]
pub fn compact_to_target_le(nbits: u32) -> [u8; 32] {
    let mut target_be = [0u8; 32];

    let exp = (nbits >> 24) as u8;
    let mut mant = nbits & 0x007fffff;

    if mant == 0 || (nbits & 0x00800000) != 0 {
        return [0u8; 32];
    }

    if exp <= 3 {
        mant >>= 8 * (3 - exp as u32);
        let b0 = ((mant >> 16) & 0xff) as u8;
        let b1 = ((mant >> 8) & 0xff) as u8;
        let b2 = (mant & 0xff) as u8;
        target_be[29] = b0;
        target_be[30] = b1;
        target_be[31] = b2;
    } else {
        let idx = match 32usize.checked_sub(exp as usize) {
            Some(i) => i,
            None => return [0xffu8; 32],
        };
        if idx + 3 > 32 {
            return [0xffu8; 32];
        }
        let b0 = ((mant >> 16) & 0xff) as u8;
        let b1 = ((mant >> 8) & 0xff) as u8;
        let b2 = (mant & 0xff) as u8;
        target_be[idx] = b0;
        target_be[idx + 1] = b1;
        target_be[idx + 2] = b2;
    }

    let mut target_le = target_be;
    target_le.reverse();
    target_le
}

/// Compare two 256-bit little-endian numbers a and b, return true if a <= b.
#[must_use]
pub fn le_bytes_leq(a: &[u8; 32], b: &[u8; 32]) -> bool {
    for i in (0..32).rev() {
        if a[i] < b[i] {
            return true;
        } else if a[i] > b[i] {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_num_basic() {
        assert_eq!(encode_script_num(0), vec![0]);
        assert_eq!(encode_script_num(1), vec![1]);
        assert_eq!(encode_script_num(0x7f), vec![0x7f]);
        assert_eq!(encode_script_num(0x80), vec![0x80, 0x00]);
    }

    #[test]
    fn compact_to_target_difficulty1() {
        let mut target_be = compact_to_target_le(0x1d00ffff);
        target_be.reverse();
        assert_eq!(
            hex::encode(target_be),
            "00000000ffff0000000000000000000000000000000000000000000000000000"
        );
    }

    #[test]
    fn le_bytes_compare() {
        let mut a = [0u8; 32];
        let mut b = [0u8; 32];

        a[0] = 1;
        b[0] = 2;

        assert!(le_bytes_leq(&a, &b));
        assert!(le_bytes_leq(&a, &a));
        assert!(!le_bytes_leq(&b, &a));
    }

    #[test]
    fn sha256d_genesis_header_matches_known_hash() {
        // Bitcoin mainnet genesis block header.
        // Expected block hash (big-endian):
        // 000000000019d6689c085ae165831e934ff763ae46a2a6c172b3f1b60a8ce26f
        let version = 1u32.to_le_bytes();
        let prevhash = [0u8; 32];

        let merkle_root_be = hex::decode(
            "4a5e1e4baab89f3a32518a88c31bc87f618f76673e2cc77ab2127b7afdeda33b",
        )
            .unwrap();
        let mut merkle_root_le = merkle_root_be.clone();
        merkle_root_le.reverse();

        let time = 1231006505u32.to_le_bytes(); // 0x495fab29
        let bits = 0x1d00ffffu32.to_le_bytes();
        let nonce = 2083236893u32.to_le_bytes(); // 0x7c2bac1d

        let mut header = Vec::new();
        header.extend_from_slice(&version);
        header.extend_from_slice(&prevhash);
        header.extend_from_slice(&merkle_root_le);
        header.extend_from_slice(&time);
        header.extend_from_slice(&bits);
        header.extend_from_slice(&nonce);
        assert_eq!(header.len(), 80);

        let h = sha256d(&header);
        let mut h_be = h;
        h_be.reverse();

        assert_eq!(
            hex::encode(h_be),
            "000000000019d6689c085ae165831e934ff763ae46a2a6c172b3f1b60a8ce26f"
        );
    }

    #[test]
    fn reverse_words_4bytes_behaves_as_expected() {
        let inp = "00112233445566778899aabbccddeeff";
        let out = reverse_words_4bytes_hex(inp).unwrap();
        assert_eq!(out, "ccddeeff8899aabb4455667700112233");
    }
}

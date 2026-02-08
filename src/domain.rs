use crate::util::{
    compact_to_target_le, encode_script_num, encode_varint_small, le_bytes_leq,
    reverse_words_4bytes_hex, sha256d,
};
use anyhow::{Context, Result};
use serde::Deserialize;

/// Satoshis per Bitcoin
const COIN: u64 = 100_000_000;

/// Block interval between halvings
const HALVING_INTERVAL: u64 = 210_000;

#[derive(Debug, Deserialize, Clone)]
pub struct BlockTemplate {
    pub version: i32,
    pub previousblockhash: String, // standard big-endian hex
    pub bits: String,              // compact (big-endian hex)
    pub curtime: u64,
    pub height: u64,
    #[allow(dead_code)] // We compute subsidy ourselves for empty-block mining
    pub coinbasevalue: u64,
}

/// Minimal job state required by Stratum session (coinbase-only / empty blocks)
#[derive(Clone)]
pub struct MiningJob {
    pub job_id: String,

    // Stratum v1 fields
    pub prevhash_stratum: String, // 8x4-byte-word-reversed format
    pub coinb1: String,
    pub coinb2: String,
    pub merkle_branch: Vec<String>, // empty => mine empty blocks
    pub version_hex: String,
    pub nbits_hex: String,
    pub ntime_hex: String,
    pub extranonce1: String,
    pub extranonce2_size: u8,

    // bookkeeping
    pub height: u64,
    pub prevhash_be: String,

    // internal for block building:
    prevhash_le: Vec<u8>, // header prevhash bytes (little-endian)
    nbits_u32: u32,
    target_le: [u8; 32],
}

impl MiningJob {
    pub fn from_template(
        tpl: BlockTemplate,
        coinbase_script_pubkey: &str,
        extranonce1: String,
    ) -> Result<Self> {
        let height_u32: u32 = tpl
            .height
            .try_into()
            .context("template height does not fit u32")?;
        let curtime_u32: u32 = tpl
            .curtime
            .try_into()
            .context("template curtime does not fit u32")?;

        // Minimal: mine empty blocks and claim only the subsidy.
        let subsidy = block_subsidy_sats(tpl.height);

        // Stratum extranonce2 size (miner-controlled).
        let extranonce2_size: u8 = 4;

        let (coinb1, coinb2) = build_coinbase_parts(
            height_u32,
            subsidy,
            coinbase_script_pubkey,
            &extranonce1,
            extranonce2_size,
        )?;

        // Stratum prevhash is word-order reversed (8 words, 4 bytes each).
        let prevhash_be = tpl.previousblockhash.clone();
        let prevhash_stratum = reverse_words_4bytes_hex(&prevhash_be)?;

        // Header needs full byte-reversed (little-endian) prevhash.
        let mut prevhash_le = hex::decode(&prevhash_be)?;
        if prevhash_le.len() != 32 {
            anyhow::bail!(
                "previousblockhash must be 32 bytes, got {}",
                prevhash_le.len()
            );
        }
        prevhash_le.reverse();

        let version_hex = format!("{:08x}", tpl.version as u32);
        let nbits_hex = tpl.bits.clone();
        let ntime_hex = format!("{:08x}", curtime_u32);

        let nbits_u32 = u32::from_str_radix(&nbits_hex, 16)
            .with_context(|| format!("invalid bits hex '{}'", nbits_hex))?;
        let target_le = compact_to_target_le(nbits_u32);

        // Job id: avoid "height only" (forks can share height).
        let job_id = {
            let suffix = &prevhash_be[prevhash_be.len().saturating_sub(8)..];
            format!("{}-{}", tpl.height, suffix)
        };

        Ok(MiningJob {
            job_id,
            prevhash_stratum,
            coinb1,
            coinb2,
            merkle_branch: Vec::new(),
            version_hex,
            nbits_hex,
            ntime_hex,
            extranonce1,
            extranonce2_size,
            height: tpl.height,
            prevhash_be,
            prevhash_le,
            nbits_u32,
            target_le,
        })
    }

    /// Build full block hex (EMPTY: coinbase only) and check PoW against header target.
    /// If version_bits_hex is provided, applies BIP310:
    /// nVersion = (job_version & ~last_mask) | (version_bits & last_mask)
    pub fn build_block_hex_and_check_pow(
        &self,
        extranonce2_hex: &str,
        ntime_hex: &str,
        nonce_hex: &str,
        version_bits_hex: Option<&str>,
        last_mask: Option<u32>,
    ) -> Result<(String, bool)> {
        // ---------- Coinbase ----------
        let coinb1_bytes = hex::decode(&self.coinb1)?;
        let coinb2_bytes = hex::decode(&self.coinb2)?;
        let ex1_bytes = hex::decode(&self.extranonce1)?;
        let ex2_bytes = hex::decode(extranonce2_hex)?;

        if ex2_bytes.len() != self.extranonce2_size as usize {
            anyhow::bail!(
                "extranonce2 length mismatch: expected {} bytes, got {}",
                self.extranonce2_size,
                ex2_bytes.len()
            );
        }

        let mut coinbase = Vec::<u8>::with_capacity(
            coinb1_bytes.len() + ex1_bytes.len() + ex2_bytes.len() + coinb2_bytes.len(),
        );
        coinbase.extend_from_slice(&coinb1_bytes);
        coinbase.extend_from_slice(&ex1_bytes);
        coinbase.extend_from_slice(&ex2_bytes);
        coinbase.extend_from_slice(&coinb2_bytes);

        // txid bytes in internal order (this is what you use for merkle root hashing)
        let mut merkle = sha256d(&coinbase);

        // ---------- Merkle branch (empty for coinbase-only blocks) ----------
        for b in &self.merkle_branch {
            let branch = hex::decode(b)?;
            if branch.len() != 32 {
                anyhow::bail!("merkle branch hash must be 32 bytes, got {}", branch.len());
            }
            let mut concat = Vec::<u8>::with_capacity(64);
            concat.extend_from_slice(&merkle);
            concat.extend_from_slice(&branch);
            merkle = sha256d(&concat);
        }

        // ---------- Header fields ----------
        let job_version = u32::from_str_radix(&self.version_hex, 16)?;
        let version = match version_bits_hex {
            None => job_version,
            Some(vbits_hex) => {
                let mask = last_mask.ok_or_else(|| {
                    anyhow::anyhow!("version_bits provided but no version-rolling mask negotiated")
                })?;
                let version_bits = u32::from_str_radix(vbits_hex, 16)
                    .with_context(|| format!("invalid version_bits hex '{}'", vbits_hex))?;

                if (version_bits & !mask) != 0 {
                    anyhow::bail!(
                        "miner set disallowed version bits: version_bits={:08x} mask={:08x}",
                        version_bits,
                        mask
                    );
                }

                (job_version & !mask) | (version_bits & mask)
            }
        };

        let ntime = u32::from_str_radix(ntime_hex, 16)
            .with_context(|| format!("invalid ntime hex '{}'", ntime_hex))?;
        let nonce = u32::from_str_radix(nonce_hex, 16)
            .with_context(|| format!("invalid nonce hex '{}'", nonce_hex))?;

        // ---------- Header ----------
        let mut header = Vec::<u8>::with_capacity(80);
        header.extend_from_slice(&version.to_le_bytes());
        header.extend_from_slice(&self.prevhash_le);
        header.extend_from_slice(&merkle);
        header.extend_from_slice(&ntime.to_le_bytes());
        header.extend_from_slice(&self.nbits_u32.to_le_bytes());
        header.extend_from_slice(&nonce.to_le_bytes());

        if header.len() != 80 {
            anyhow::bail!("block header must be 80 bytes, got {}", header.len());
        }

        let header_hash = sha256d(&header);

        // PoW check in consistent little-endian representation.
        let is_valid_pow = le_bytes_leq(&header_hash, &self.target_le);

        // ---------- Full block (coinbase-only) ----------
        let mut block = Vec::<u8>::new();
        block.extend_from_slice(&header);

        // tx count = 1
        block.push(encode_varint_small(1)?);

        // tx[0] = coinbase
        block.extend_from_slice(&coinbase);

        Ok((hex::encode(block), is_valid_pow))
    }
}

fn block_subsidy_sats(height: u64) -> u64 {
    let halvings = height / HALVING_INTERVAL;
    if halvings >= 64 {
        return 0;
    }
    // Safe: halvings < 64 is guaranteed above, so cast to u32 is safe
    // and shift amount is always < 64
    (50 * COIN) >> (halvings as u32)
}

/// Coinbase transaction version (standard v2 for BIP68 compliance)
const COINBASE_TX_VERSION: u32 = 2;

/// Encode block height for BIP34 coinbase scriptSig.
/// Must match Bitcoin Core's `CScript() << height` behavior:
/// - Height 0: OP_0 (0x00)
/// - Height 1-16: OP_1 to OP_16 (0x51-0x60)
/// - Height 17+: PUSHBYTES_N followed by minimal little-endian encoding
fn encode_bip34_height(height: u32) -> Vec<u8> {
    if height == 0 {
        // OP_0
        vec![0x00]
    } else if height <= 16 {
        // OP_1 (0x51) through OP_16 (0x60)
        vec![0x50 + height as u8]
    } else {
        // PUSHDATA: push opcode + minimal little-endian bytes
        let num_bytes = encode_script_num(height);
        let mut result = Vec::with_capacity(1 + num_bytes.len());
        result.push(num_bytes.len() as u8); // PUSHBYTES_N opcode
        result.extend_from_slice(&num_bytes);
        result
    }
}

/// Build coinb1 / coinb2 for Stratum V1
///
/// Coinbase: version + vin[0] (with scriptSig containing height + extranonce1+2) + vout[0] + locktime.
/// coinb1 = everything up to, but not including, extranonce bytes.
/// coinb2 = everything after extranonce bytes.
fn build_coinbase_parts(
    height: u32,
    value_sats: u64,
    script_pubkey_hex: &str,
    extranonce1_hex: &str,
    extranonce2_size: u8,
) -> Result<(String, String)> {

    let ex1_bytes = hex::decode(extranonce1_hex)?;
    let ex2_len = extranonce2_size as usize;
    let script_pubkey =
        hex::decode(script_pubkey_hex).with_context(|| "invalid coinbase_script_pubkey hex")?;

    // BIP34 height encoding: must match Bitcoin Core's CScript() << height
    // - Height 0: OP_0 (0x00)
    // - Height 1-16: OP_1 to OP_16 (0x51-0x60)  
    // - Height 17+: PUSHBYTES_N followed by minimal little-endian bytes
    let height_bytes = encode_bip34_height(height);

    let extranonce_total_len = ex1_bytes.len() + ex2_len;

    // scriptSig: <height_bytes> <push(extranonce_total_len)> <extranonce1+2_bytes>
    let script_len = height_bytes.len() + 1 + extranonce_total_len;
    if !(2..=100).contains(&script_len) {
        anyhow::bail!("coinbase scriptSig length must be 2..100, got {}", script_len);
    }
    if script_len >= 0xfd {
        anyhow::bail!(
            "script_len {} too large for encode_varint_small",
            script_len
        );
    }

    let script_len_byte = encode_varint_small(script_len as u64)?;

    let mut prefix = Vec::<u8>::new();

    prefix.extend_from_slice(&COINBASE_TX_VERSION.to_le_bytes());
    prefix.push(1u8);

    prefix.extend_from_slice(&[0u8; 32]);
    prefix.extend_from_slice(&0xffffffffu32.to_le_bytes());

    prefix.push(script_len_byte);
    prefix.extend_from_slice(&height_bytes);
    prefix.push(extranonce_total_len as u8);

    let coinb1_hex = hex::encode(&prefix);

    let mut suffix = Vec::<u8>::new();

    suffix.extend_from_slice(&0xffffffffu32.to_le_bytes());

    suffix.push(1u8);

    suffix.extend_from_slice(&value_sats.to_le_bytes());

    if script_pubkey.len() >= 0xfd {
        anyhow::bail!("scriptPubKey too long ({} bytes)", script_pubkey.len());
    }
    suffix.push(script_pubkey.len() as u8);
    suffix.extend_from_slice(&script_pubkey);

    suffix.extend_from_slice(&0u32.to_le_bytes());

    let coinb2_hex = hex::encode(&suffix);

    Ok((coinb1_hex, coinb2_hex))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::sha256d;

    #[test]
    fn mining_job_builds_block_and_computes_hash() {
        let tpl = BlockTemplate {
            version: 0x20000000,
            previousblockhash:
                "0000000000000000000000000000000000000000000000000000000000000000".to_string(),
            bits: "207fffff".to_string(), // regtest target
            curtime: 100_000_000,
            height: 1,
            coinbasevalue: 5_000_000_000,
        };

        let job = MiningJob::from_template(tpl, "51", "01020304".to_string())
            .expect("job creation should succeed");

        let (block_hex, _pow_valid) = job
            .build_block_hex_and_check_pow("00000000", &job.ntime_hex, "00000000", None, None)
            .expect("block building should succeed");

        // Block hex should contain header (80 bytes) + varint (1 byte) + coinbase tx
        assert!(
            block_hex.len() >= 162,
            "Block hex too short: {}",
            block_hex.len()
        );

        // Verify the block hex can be decoded and header is 80 bytes
        let block_bytes = hex::decode(&block_hex).expect("block hex should be valid");
        assert!(
            block_bytes.len() >= 81,
            "Block bytes too short: {}",
            block_bytes.len()
        );

        // Verify header hash can be computed
        let header = &block_bytes[0..80];
        let hash = sha256d(header);
        assert_eq!(hash.len(), 32, "Hash should be 32 bytes");
    }

    #[test]
    fn pow_check_rejects_hard_target() {
        // Use mainnet difficulty-1 target which is extremely hard
        let tpl = BlockTemplate {
            version: 0x20000000,
            previousblockhash:
                "0000000000000000000000000000000000000000000000000000000000000000".to_string(),
            bits: "1d00ffff".to_string(), // mainnet difficulty 1
            curtime: 100_000_000,
            height: 1,
            coinbasevalue: 5_000_000_000,
        };

        let job = MiningJob::from_template(tpl, "51", "01020304".to_string())
            .expect("job creation should succeed");

        let (_block_hex, pow_valid) = job
            .build_block_hex_and_check_pow("00000000", &job.ntime_hex, "00000000", None, None)
            .expect("block building should succeed");

        // With mainnet difficulty, random nonce should NOT pass PoW
        assert!(!pow_valid, "Random hash should not pass mainnet difficulty");
    }

    #[test]
    fn block_subsidy_halvings() {
        // Initial subsidy: 50 BTC
        assert_eq!(block_subsidy_sats(0), 50 * COIN);
        assert_eq!(block_subsidy_sats(209_999), 50 * COIN);

        // First halving: 25 BTC
        assert_eq!(block_subsidy_sats(210_000), 25 * COIN);
        assert_eq!(block_subsidy_sats(419_999), 25 * COIN);

        // Second halving: 12.5 BTC
        assert_eq!(block_subsidy_sats(420_000), 1_250_000_000);

        // After 64 halvings: 0
        assert_eq!(block_subsidy_sats(64 * 210_000), 0);
    }
}

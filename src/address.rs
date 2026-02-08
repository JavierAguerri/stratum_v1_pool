//! Bitcoin address parsing and scriptPubKey derivation.
//!
//! Supports:
//! - Bech32 (SegWit v0): bc1q... / tb1q... (P2WPKH, P2WSH)
//! - Bech32m (SegWit v1+): bc1p... / tb1p... (P2TR)
//! - Base58Check: 1.../m.../n... (P2PKH), 3.../2... (P2SH)

use crate::util::sha256d;
use anyhow::{bail, Context, Result};

/// Derive the scriptPubKey (hex) from a Bitcoin address.
///
/// # Supported formats
/// - **Bech32 (SegWit v0)**: `bc1q...`, `tb1q...`, `bcrt1q...`
/// - **Bech32m (Taproot)**: `bc1p...`, `tb1p...`, `bcrt1p...`
/// - **Base58 P2PKH**: `1...` (mainnet), `m...`/`n...` (testnet)
/// - **Base58 P2SH**: `3...` (mainnet), `2...` (testnet)
pub fn address_to_script_pubkey(address: &str) -> Result<String> {
    let address = address.trim();

    if address.is_empty() {
        bail!("address is empty");
    }

    // Try bech32/bech32m first (starts with bc1, tb1, or bcrt1)
    let lower = address.to_lowercase();
    if lower.starts_with("bc1")
        || lower.starts_with("tb1")
        || lower.starts_with("bcrt1")
    {
        return decode_bech32_address(address);
    }

    // Otherwise try base58
    decode_base58_address(address)
}

/// Decode a bech32/bech32m segwit address to scriptPubKey hex.
fn decode_bech32_address(address: &str) -> Result<String> {
    // Use segwit-specific decoding which handles the witness version and program extraction
    let (hrp, witness_version, witness_program) =
        bech32::segwit::decode(address)
            .map_err(|e| anyhow::anyhow!("invalid bech32/bech32m segwit address: {}", e))?;

    // Validate HRP (case-insensitive)
    let hrp_lower = hrp.as_str().to_lowercase();
    if hrp_lower != "bc" && hrp_lower != "tb" && hrp_lower != "bcrt" {
        bail!("unknown bech32 HRP: {}", hrp.as_str());
    }

    // Build scriptPubKey: OP_n <push_len> <witness_program>
    // OP_0 = 0x00, OP_1..OP_16 = 0x51..0x60
    let op_n = if witness_version.to_u8() == 0 {
        0x00u8
    } else {
        0x50 + witness_version.to_u8()
    };

    let prog_len = witness_program.len();
    let mut script = Vec::with_capacity(2 + prog_len);
    script.push(op_n);
    script.push(prog_len as u8);
    script.extend_from_slice(&witness_program);

    Ok(hex::encode(script))
}

/// Decode a base58check address to scriptPubKey hex.
fn decode_base58_address(address: &str) -> Result<String> {
    let decoded = bs58::decode(address)
        .into_vec()
        .with_context(|| format!("invalid base58 address: {}", address))?;

    if decoded.len() < 5 {
        bail!("base58 address too short");
    }

    // Verify checksum (last 4 bytes = first 4 bytes of sha256d of payload)
    let payload_len = decoded.len() - 4;
    let payload = &decoded[..payload_len];
    let checksum = &decoded[payload_len..];

    let hash = sha256d(payload);
    if &hash[..4] != checksum {
        bail!("base58 address checksum mismatch");
    }

    let version = payload[0];
    let hash160 = &payload[1..];

    if hash160.len() != 20 {
        bail!(
            "invalid hash160 length: {} (expected 20)",
            hash160.len()
        );
    }

    match version {
        // P2PKH: mainnet (0x00), testnet (0x6f)
        0x00 | 0x6f => {
            // scriptPubKey: OP_DUP OP_HASH160 <20 bytes> OP_EQUALVERIFY OP_CHECKSIG
            // = 76 a9 14 <hash160> 88 ac
            let mut script = Vec::with_capacity(25);
            script.push(0x76); // OP_DUP
            script.push(0xa9); // OP_HASH160
            script.push(0x14); // Push 20 bytes
            script.extend_from_slice(hash160);
            script.push(0x88); // OP_EQUALVERIFY
            script.push(0xac); // OP_CHECKSIG
            Ok(hex::encode(script))
        }
        // P2SH: mainnet (0x05), testnet (0xc4)
        0x05 | 0xc4 => {
            // scriptPubKey: OP_HASH160 <20 bytes> OP_EQUAL
            // = a9 14 <hash160> 87
            let mut script = Vec::with_capacity(23);
            script.push(0xa9); // OP_HASH160
            script.push(0x14); // Push 20 bytes
            script.extend_from_slice(hash160);
            script.push(0x87); // OP_EQUAL
            Ok(hex::encode(script))
        }
        _ => bail!("unknown base58 address version: 0x{:02x}", version),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ==================== Bech32 P2WPKH Tests ====================

    #[test]
    fn mainnet_p2wpkh_address() {
        // bc1qw508d6qejxtdg4y5r3zarvary0c5xw7kv8f3t4
        // This is a well-known test vector
        let spk = address_to_script_pubkey("bc1qw508d6qejxtdg4y5r3zarvary0c5xw7kv8f3t4")
            .expect("valid address");
        assert_eq!(spk, "0014751e76e8199196d454941c45d1b3a323f1433bd6");
    }

    #[test]
    fn testnet_p2wpkh_address() {
        // tb1qt9t8guccyat7k5zmyvqjkgyrm9fqcf3ln9jejj (from user's config)
        let spk = address_to_script_pubkey("tb1qt9t8guccyat7k5zmyvqjkgyrm9fqcf3ln9jejj")
            .expect("valid address");
        assert_eq!(spk, "001459567473182757eb505b23012b2083d9520c263f");
    }

    #[test]
    fn regtest_p2wpkh_address() {
        // bcrt1q... addresses (regtest uses bcrt prefix)
        let spk = address_to_script_pubkey("bcrt1qw508d6qejxtdg4y5r3zarvary0c5xw7kygt080")
            .expect("valid address");
        assert_eq!(spk, "0014751e76e8199196d454941c45d1b3a323f1433bd6");
    }

    // ==================== Bech32 P2WSH Tests ====================

    #[test]
    fn mainnet_p2wsh_address() {
        // 32-byte witness program
        let spk = address_to_script_pubkey(
            "bc1qrp33g0q5c5txsp9arysrx4k6zdkfs4nce4xj0gdcccefvpysxf3qccfmv3",
        )
        .expect("valid address");
        // 0020 + 32-byte hash
        assert!(spk.starts_with("0020"));
        assert_eq!(spk.len(), 68); // 2 + 32*2
    }

    // ==================== Bech32m P2TR (Taproot) Tests ====================

    #[test]
    fn mainnet_p2tr_address() {
        // bc1p... taproot address (BIP350 test vector)
        let spk = address_to_script_pubkey(
            "bc1p0xlxvlhemja6c4dqv22uapctqupfhlxm9h8z3k2e72q4k9hcz7vqzk5jj0",
        )
        .expect("valid address");
        // OP_1 (0x51) + push32 (0x20) + 32-byte x-only pubkey
        assert!(spk.starts_with("5120"));
        assert_eq!(spk.len(), 68);
    }

    #[test]
    fn testnet_p2tr_address() {
        // tb1p... taproot address
        let spk = address_to_script_pubkey(
            "tb1pqqqqp399et2xygdj5xreqhjjvcmzhxw4aywxecjdzew6hylgvsesf3hn0c",
        )
        .expect("valid address");
        assert!(spk.starts_with("5120"));
        assert_eq!(spk.len(), 68);
    }

    // ==================== Base58 P2PKH Tests ====================

    #[test]
    fn mainnet_p2pkh_address() {
        // 1BvBMSEYstWetqTFn5Au4m4GFg7xJaNVN2 (well-known)
        let spk = address_to_script_pubkey("1BvBMSEYstWetqTFn5Au4m4GFg7xJaNVN2")
            .expect("valid address");
        // OP_DUP OP_HASH160 <20 bytes> OP_EQUALVERIFY OP_CHECKSIG
        assert!(spk.starts_with("76a914"));
        assert!(spk.ends_with("88ac"));
        assert_eq!(spk.len(), 50); // 3 + 20*2 + 2
    }

    #[test]
    fn testnet_p2pkh_address_m_prefix() {
        // Testnet P2PKH with 'm' prefix
        let spk = address_to_script_pubkey("mipcBbFg9gMiCh81Kj8tqqdgoZub1ZJRfn")
            .expect("valid address");
        assert!(spk.starts_with("76a914"));
        assert!(spk.ends_with("88ac"));
    }

    #[test]
    fn testnet_p2pkh_address_n_prefix() {
        // Testnet P2PKH with 'n' prefix
        let spk = address_to_script_pubkey("n3GNqMveyvaPvUbH469vDRadqpJMPc84JA")
            .expect("valid address");
        assert!(spk.starts_with("76a914"));
        assert!(spk.ends_with("88ac"));
    }

    // ==================== Base58 P2SH Tests ====================

    #[test]
    fn mainnet_p2sh_address() {
        // 3J98t1WpEZ73CNmQviecrnyiWrnqRhWNLy (well-known)
        let spk = address_to_script_pubkey("3J98t1WpEZ73CNmQviecrnyiWrnqRhWNLy")
            .expect("valid address");
        // OP_HASH160 <20 bytes> OP_EQUAL
        assert!(spk.starts_with("a914"));
        assert!(spk.ends_with("87"));
        assert_eq!(spk.len(), 46); // 2 + 20*2 + 1
    }

    #[test]
    fn testnet_p2sh_address() {
        // Testnet P2SH with '2' prefix
        let spk = address_to_script_pubkey("2MzQwSSnBHWHqSAqtTVQ6v47XtaisrJa1Vc")
            .expect("valid address");
        assert!(spk.starts_with("a914"));
        assert!(spk.ends_with("87"));
    }

    // ==================== Edge Cases & Error Handling ====================

    #[test]
    fn empty_address_fails() {
        assert!(address_to_script_pubkey("").is_err());
        assert!(address_to_script_pubkey("   ").is_err());
    }

    #[test]
    fn invalid_bech32_fails() {
        assert!(address_to_script_pubkey("bc1qinvalid").is_err());
    }

    #[test]
    fn invalid_base58_checksum_fails() {
        // Modified last character to break checksum
        assert!(address_to_script_pubkey("1BvBMSEYstWetqTFn5Au4m4GFg7xJaNVN3").is_err());
    }

    #[test]
    fn address_with_whitespace_works() {
        let spk = address_to_script_pubkey("  tb1qt9t8guccyat7k5zmyvqjkgyrm9fqcf3ln9jejj  ")
            .expect("should trim whitespace");
        assert_eq!(spk, "001459567473182757eb505b23012b2083d9520c263f");
    }

    #[test]
    fn case_insensitive_bech32() {
        // Bech32 is case insensitive (but must be all upper or all lower)
        let lower = address_to_script_pubkey("tb1qt9t8guccyat7k5zmyvqjkgyrm9fqcf3ln9jejj")
            .expect("lowercase");
        let upper = address_to_script_pubkey("TB1QT9T8GUCCYAT7K5ZMYVQJKGYRM9FQCF3LN9JEJJ")
            .expect("uppercase");
        assert_eq!(lower, upper);
    }
}

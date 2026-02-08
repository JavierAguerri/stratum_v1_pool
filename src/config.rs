use crate::address::address_to_script_pubkey;
use anyhow::{Context, Result};
use log::info;
use serde::Deserialize;
use std::fs;
use std::path::Path;

/// Default job refresh interval in seconds
const DEFAULT_JOB_REFRESH_INTERVAL_SECS: u64 = 3;

/// Default RPC timeout in seconds
const DEFAULT_RPC_TIMEOUT_SECS: u64 = 30;

#[derive(Debug, Deserialize, Clone)]
pub struct StratumConfig {
    pub bind_address: String,
    /// How often to poll for new block templates (default: 5 seconds)
    job_refresh_interval_secs: Option<u64>,
}

impl StratumConfig {
    #[must_use]
    pub fn job_refresh_interval_secs(&self) -> u64 {
        self.job_refresh_interval_secs
            .unwrap_or(DEFAULT_JOB_REFRESH_INTERVAL_SECS)
    }
}

/// Raw config as read from TOML file
#[derive(Debug, Deserialize)]
struct BitcoinConfigRaw {
    rpc_url: String,
    rpc_user: String,
    rpc_password: String,
    coinbase_address: String,
    /// Expected network (e.g., "main", "testnet4", "signet", "regtest")
    /// Validated against bitcoind's getblockchaininfo at startup
    network: String,
    /// HTTP timeout for RPC calls (default: 30 seconds)
    rpc_timeout_secs: Option<u64>,
}

/// Processed Bitcoin config with derived scriptPubKey
#[derive(Debug, Clone)]
pub struct BitcoinConfig {
    pub rpc_url: String,
    pub rpc_user: String,
    pub rpc_password: String,
    #[allow(dead_code)] // Kept for logging/debugging
    pub coinbase_address: String,
    pub coinbase_script_pubkey: String,
    /// Expected network name from config
    pub network: String,
    /// HTTP timeout for RPC calls
    rpc_timeout_secs: u64,
}

impl BitcoinConfig {
    #[must_use]
    pub fn rpc_timeout_secs(&self) -> u64 {
        self.rpc_timeout_secs
    }
}

/// Raw config as read from TOML file
#[derive(Debug, Deserialize)]
struct AppConfigRaw {
    stratum: StratumConfig,
    bitcoin: BitcoinConfigRaw,
}

#[derive(Debug, Clone)]
pub struct AppConfig {
    pub stratum: StratumConfig,
    pub bitcoin: BitcoinConfig,
}

impl AppConfig {
    /// Load configuration from a TOML file.
    ///
    /// The `coinbase_address` is automatically converted to a scriptPubKey.
    ///
    /// Environment variables can override sensitive settings:
    /// - `BITCOIN_RPC_URL` overrides `bitcoin.rpc_url`
    /// - `BITCOIN_RPC_USER` overrides `bitcoin.rpc_user`
    /// - `BITCOIN_RPC_PASSWORD` overrides `bitcoin.rpc_password`
    pub fn from_file<P: AsRef<Path>>(path: P) -> Result<Self> {
        let data = fs::read_to_string(&path)
            .with_context(|| format!("Failed to read config file {:?}", path.as_ref()))?;
        let raw: AppConfigRaw =
            toml::from_str(&data).with_context(|| "Failed to parse TOML config")?;

        // Build mutable config
        let mut rpc_url = raw.bitcoin.rpc_url;
        let mut rpc_user = raw.bitcoin.rpc_user;
        let mut rpc_password = raw.bitcoin.rpc_password;
        let coinbase_address = raw.bitcoin.coinbase_address;

        // Allow environment variables to override sensitive config
        if let Ok(url) = std::env::var("BITCOIN_RPC_URL") {
            info!("Using BITCOIN_RPC_URL from environment");
            rpc_url = url;
        }
        if let Ok(user) = std::env::var("BITCOIN_RPC_USER") {
            info!("Using BITCOIN_RPC_USER from environment");
            rpc_user = user;
        }
        if let Ok(password) = std::env::var("BITCOIN_RPC_PASSWORD") {
            info!("Using BITCOIN_RPC_PASSWORD from environment");
            rpc_password = password;
        }

        // Derive scriptPubKey from address
        let coinbase_script_pubkey = address_to_script_pubkey(&coinbase_address)
            .with_context(|| format!("Invalid coinbase_address: '{}'", coinbase_address))?;

        info!(
            "Coinbase address '{}' -> scriptPubKey '{}'",
            coinbase_address, coinbase_script_pubkey
        );

        Ok(AppConfig {
            stratum: raw.stratum,
            bitcoin: BitcoinConfig {
                rpc_url,
                rpc_user,
                rpc_password,
                coinbase_address,
                coinbase_script_pubkey,
                network: raw.bitcoin.network,
                rpc_timeout_secs: raw
                    .bitcoin
                    .rpc_timeout_secs
                    .unwrap_or(DEFAULT_RPC_TIMEOUT_SECS),
            },
        })
    }
}

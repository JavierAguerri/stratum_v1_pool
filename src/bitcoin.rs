use crate::config::BitcoinConfig;
use crate::domain::BlockTemplate;
use anyhow::{anyhow, Context, Result};
use log::{debug, error, info};
use reqwest::Client;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::time::Duration;

#[derive(Deserialize, Debug)]
struct BlockchainInfo {
    chain: String,
    blocks: u64,
}

#[derive(Clone)]
pub struct BitcoinRpcClient {
    client: Client,
    cfg: BitcoinConfig,
}

impl BitcoinRpcClient {
    pub fn new(cfg: BitcoinConfig) -> Result<Self> {
        info!(
            "BitcoinRpcClient: RPC endpoint {} (timeout={}s)",
            cfg.rpc_url,
            cfg.rpc_timeout_secs()
        );
        let client = Client::builder()
            .timeout(Duration::from_secs(cfg.rpc_timeout_secs()))
            .build()
            .context("Failed to build HTTP client")?;
        Ok(BitcoinRpcClient { client, cfg })
    }

    /// Verify that bitcoind's network matches the expected network from config.
    /// Fails if there's a mismatch to prevent mining on the wrong chain.
    pub async fn verify_network(&self, expected_network: &str) -> Result<()> {
        let params = serde_json::json!([]);
        let resp: RpcResponse<BlockchainInfo> =
            self.call_rpc("getblockchaininfo", params).await?;
        let info = resp.into_result()?;

        validate_network(expected_network, &info.chain)?;

        info!(
            "Connected to Bitcoin node: chain={} height={}",
            info.chain, info.blocks
        );
        Ok(())
    }

    pub async fn get_block_template(&self) -> Result<BlockTemplate> {
        // Tell bitcoind we understand segwit rules (even though we mine empty blocks).
        let params = serde_json::json!([{
            "rules": ["segwit"]
        }]);
        debug!("RPC getblocktemplate: params={}", params);

        let result: RpcResponse<BlockTemplate> = self
            .call_rpc("getblocktemplate", params)
            .await
            .context("getblocktemplate RPC failed")?;

        let tpl = result.into_result()?;

        debug!(
            "getblocktemplate: height={} prevhash={} bits={} curtime={} coinbasevalue={}",
            tpl.height, tpl.previousblockhash, tpl.bits, tpl.curtime, tpl.coinbasevalue
        );

        Ok(tpl)
    }

    /// Returns Ok(()) when accepted, Err(...) when rejected.
    pub async fn submit_block(&self, block_hex: &str) -> Result<()> {
        let preview_len = std::cmp::min(64, block_hex.len());
        info!(
            "submitblock: submitting block, hex_len={}, head_prefix={}",
            block_hex.len(),
            &block_hex[..preview_len]
        );

        let params = serde_json::json!([block_hex]);

        // Use raw JSON so we can properly detect "result": null (success case).
        // Per Bitcoin Core/BIP22: null = accepted, string = rejection reason.
        let resp: RpcResponse<serde_json::Value> = self.call_rpc("submitblock", params).await?;

        if let Some(err) = resp.error {
            return Err(anyhow!("submitblock: RPC error: {:?}", err));
        }

        match resp.result {
            // Bitcoin Core returns null on success
            Some(serde_json::Value::Null) | None => {
                info!("submitblock: accepted");
                Ok(())
            }
            // Rejection returns a string reason (e.g., "high-hash", "duplicate")
            Some(serde_json::Value::String(reason)) => {
                Err(anyhow!("submitblock: rejected: {}", reason))
            }
            // Unexpected response type
            Some(other) => Err(anyhow!("submitblock: unexpected result: {}", other)),
        }
    }

    async fn call_rpc<T: DeserializeOwned>(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<RpcResponse<T>> {
        let body = RpcRequest {
            jsonrpc: "1.0".to_string(),
            id: "light-stratum-v1".to_string(),
            method: method.to_string(),
            params,
        };

        // Don't dump huge payloads (submitblock can be massive).
        debug!("RPC request: method={} id={}", method, body.id);

        let resp = self
            .client
            .post(&self.cfg.rpc_url)
            .basic_auth(&self.cfg.rpc_user, Some(&self.cfg.rpc_password))
            .json(&body)
            .send()
            .await
            .context("RPC HTTP request failed")?;

        let status = resp.status();
        debug!("RPC HTTP status for {}: {}", method, status);

        if !status.is_success() {
            let body_text = resp
                .text()
                .await
                .unwrap_or_else(|_| "<failed to read error body>".to_string());
            error!(
                "RPC HTTP error for {}: status={} body={}",
                method, status, body_text
            );
            return Err(anyhow!("RPC HTTP error: {}", status));
        }

        let parsed: RpcResponse<T> = resp
            .json()
            .await
            .context("Failed to parse RPC JSON response")?;

        Ok(parsed)
    }
}

#[derive(Serialize)]
struct RpcRequest {
    jsonrpc: String,
    id: String,
    method: String,
    params: serde_json::Value,
}

#[derive(Deserialize, Debug)]
pub struct RpcResponse<T> {
    pub result: Option<T>,
    pub error: Option<serde_json::Value>,
    #[allow(dead_code)]
    pub id: serde_json::Value,
}

impl<T> RpcResponse<T> {
    pub fn into_result(self) -> Result<T> {
        if let Some(err) = self.error {
            Err(anyhow!("RPC error: {:?}", err))
        } else if let Some(r) = self.result {
            Ok(r)
        } else {
            Err(anyhow!("RPC response has neither result nor error"))
        }
    }
}

/// Validate that actual network matches expected network.
/// Returns Ok(()) if they match, Err with descriptive message if not.
fn validate_network(expected: &str, actual: &str) -> Result<()> {
    if actual != expected {
        anyhow::bail!(
            "Network mismatch: config expects '{}' but bitcoind is running '{}'",
            expected,
            actual
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_validation_matches() {
        assert!(validate_network("testnet4", "testnet4").is_ok());
        assert!(validate_network("main", "main").is_ok());
        assert!(validate_network("regtest", "regtest").is_ok());
        assert!(validate_network("signet", "signet").is_ok());
    }

    #[test]
    fn network_validation_mismatch_fails() {
        let err = validate_network("testnet4", "main").unwrap_err();
        assert!(err.to_string().contains("Network mismatch"));
        assert!(err.to_string().contains("testnet4"));
        assert!(err.to_string().contains("main"));
    }

    #[test]
    fn network_validation_mismatch_regtest_vs_testnet4() {
        let err = validate_network("regtest", "testnet4").unwrap_err();
        assert!(err
            .to_string()
            .contains("config expects 'regtest' but bitcoind is running 'testnet4'"));
    }
}

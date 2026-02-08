use crate::bitcoin::BitcoinRpcClient;
use crate::config::AppConfig;
use crate::domain::MiningJob;
use crate::util::sha256d;
use anyhow::{anyhow, Context, Result};
use log::{error, info, trace, warn};
use serde_json::Value;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::tcp::OwnedWriteHalf;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch};
use tokio::time::{sleep, Duration};

/// BIP320 version-rolling mask: allows miner to modify bits 13-28 of block version.
/// Binary: 0001_1111_1111_1111_1110_0000_0000_0000
const DEFAULT_VERSION_ROLLING_MASK: u32 = 0x1fffe000;

/// Fixed extranonce1 for single-miner setup.
/// In a multi-miner pool, this would be unique per connection.
const FIXED_EXTRANONCE1: &str = "01020304";

/// Sentinel value indicating version-rolling mask not yet negotiated.
const VERSION_MASK_UNSET: u32 = u32::MAX;

/// Channel capacity for outgoing JSON messages.
const WRITE_CHANNEL_CAPACITY: usize = 64;

/// PUBLIC ENTRYPOINT
pub async fn run_stratum_server(cfg: AppConfig, rpc: BitcoinRpcClient) -> Result<()> {
    let addr = &cfg.stratum.bind_address;
    let listener = TcpListener::bind(addr)
        .await
        .with_context(|| format!("Failed to bind Stratum on {addr}"))?;
    info!("Stratum proxy listening on {}", addr);

    let cfg = Arc::new(cfg);
    let rpc = Arc::new(rpc);

    loop {
        let (socket, peer) = listener.accept().await?;
        info!("Miner connected from {}", peer);

        let cfg = Arc::clone(&cfg);
        let rpc = Arc::clone(&rpc);

        tokio::spawn(async move {
            if let Err(e) = handle_connection(socket, cfg, rpc).await {
                error!("Connection error: {e:?}");
            }
        });
    }
}

/// HANDLE A SINGLE MINER CONNECTION
async fn handle_connection(
    socket: TcpStream,
    cfg: Arc<AppConfig>,
    rpc: Arc<BitcoinRpcClient>,
) -> Result<()> {
    let _ = socket.set_nodelay(true);

    let (reader, writer) = socket.into_split();
    let mut reader = BufReader::new(reader);

    // Channel for serialized writes (avoids mutex contention)
    let (write_tx, write_rx) = mpsc::channel::<String>(WRITE_CHANNEL_CAPACITY);

    // Watch channel for current job (single producer, multiple consumers)
    let (job_tx, job_rx) = watch::channel::<Option<Arc<MiningJob>>>(None);

    // Atomic for version-rolling mask (lock-free)
    let version_rolling_mask = Arc::new(AtomicU32::new(VERSION_MASK_UNSET));

    // Spawn writer task
    tokio::spawn(writer_task(writer, write_rx));

    // Spawn background job refresh loop
    {
        let rpc = Arc::clone(&rpc);
        let job_tx = job_tx.clone();
        let job_rx = job_rx.clone();
        let write_tx = write_tx.clone();
        let coinbase_script_pubkey = cfg.bitcoin.coinbase_script_pubkey.clone();
        let job_refresh_interval_secs = cfg.stratum.job_refresh_interval_secs();

        tokio::spawn(async move {
            if let Err(e) = job_refresh_loop(
                rpc,
                &coinbase_script_pubkey,
                job_tx,
                job_rx,
                write_tx,
                job_refresh_interval_secs,
            )
            .await
            {
                error!("job_refresh_loop error: {e:?}");
            }
        });
    }

    let mut line = String::new();

    loop {
        line.clear();
        let n = reader.read_line(&mut line).await?;
        if n == 0 {
            break;
        }

        trace!("Raw line from miner: {}", line.trim_end());

        let msg: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                warn!("Bad JSON from miner: {} line={:?}", e, line.trim_end());
                continue;
            }
        };

        let id = msg.get("id").cloned().unwrap_or(Value::Null);
        let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");

        match method {
            "mining.configure" => {
                handle_configure(
                    &id,
                    &msg,
                    &version_rolling_mask,
                    &write_tx,
                )
                .await?;
            }

            "mining.subscribe" => {
                let job = create_new_job(
                    Arc::clone(&rpc),
                    &cfg.bitcoin.coinbase_script_pubkey,
                )
                .await
                .context("create_new_job failed in mining.subscribe")?;

                let job = Arc::new(job);
                let _ = job_tx.send(Some(Arc::clone(&job)));

                let resp = serde_json::json!({
                    "id": id,
                    "result": [
                        [
                            ["mining.set_difficulty", "subid1"],
                            ["mining.notify", "subid2"]
                        ],
                        job.extranonce1,
                        job.extranonce2_size
                    ],
                    "error": null
                });
                send_json(&write_tx, &resp).await?;

                // Keep pool difficulty LOW so miner never filters out network-valid blocks.
                let set_diff = serde_json::json!({
                    "id": null,
                    "method": "mining.set_difficulty",
                    "params": [1]
                });
                send_json(&write_tx, &set_diff).await?;

                send_notify(&write_tx, &job).await?;
            }

            "mining.extranonce.subscribe" => {
                let resp = serde_json::json!({
                    "id": id,
                    "result": true,
                    "error": null
                });
                send_json(&write_tx, &resp).await?;
            }

            "mining.authorize" => {
                let resp = serde_json::json!({
                    "id": id,
                    "result": true,
                    "error": null
                });
                send_json(&write_tx, &resp).await?;
            }

            "mining.submit" => {
                handle_submit(
                    &id,
                    &msg,
                    &job_rx,
                    &version_rolling_mask,
                    &rpc,
                    &write_tx,
                )
                .await?;
            }

            _ => {
                let resp = serde_json::json!({
                    "id": id,
                    "result": null,
                    "error": "unknown-method"
                });
                send_json(&write_tx, &resp).await?;
            }
        }
    }

    Ok(())
}

/// Dedicated writer task - receives JSON strings and writes to socket.
async fn writer_task(mut writer: OwnedWriteHalf, mut rx: mpsc::Receiver<String>) {
    while let Some(msg) = rx.recv().await {
        if let Err(e) = writer.write_all(msg.as_bytes()).await {
            error!("Writer task failed: {e:?}");
            break;
        }
    }
}

/// Send JSON to the write channel (non-blocking).
async fn send_json(tx: &mpsc::Sender<String>, msg: &Value) -> Result<()> {
    let serialized = msg.to_string() + "\n";
    tx.send(serialized)
        .await
        .map_err(|_| anyhow!("Write channel closed"))
}

/// Send mining.notify for a job.
async fn send_notify(tx: &mpsc::Sender<String>, job: &MiningJob) -> Result<()> {
    let notify = serde_json::json!({
        "id": null,
        "method": "mining.notify",
        "params": [
            job.job_id,
            job.prevhash_stratum,
            job.coinb1,
            job.coinb2,
            job.merkle_branch,
            job.version_hex,
            job.nbits_hex,
            job.ntime_hex,
            true
        ]
    });
    send_json(tx, &notify).await
}

/// Handle mining.configure request.
async fn handle_configure(
    id: &Value,
    msg: &Value,
    version_rolling_mask: &AtomicU32,
    write_tx: &mpsc::Sender<String>,
) -> Result<()> {
    let params = msg.get("params").and_then(|p| p.as_array());
    let ext_list = params
        .and_then(|p| p.first())
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let ext_params = params
        .and_then(|p| p.get(1))
        .and_then(|v| v.as_object());

    let mut result_map = serde_json::Map::new();

    for ext in ext_list {
        let Some(code) = ext.as_str() else { continue };

        match code {
            "version-rolling" => {
                let miner_mask_hex = ext_params
                    .and_then(|m| m.get("version-rolling.mask"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("ffffffff");

                let miner_mask = match u32::from_str_radix(miner_mask_hex, 16) {
                    Ok(v) => v,
                    Err(_) => {
                        result_map.insert(
                            "version-rolling".to_string(),
                            Value::String("invalid version-rolling.mask".to_string()),
                        );
                        continue;
                    }
                };

                let response_mask = miner_mask & DEFAULT_VERSION_ROLLING_MASK;
                version_rolling_mask.store(response_mask, Ordering::Release);

                result_map.insert("version-rolling".to_string(), Value::Bool(true));
                result_map.insert(
                    "version-rolling.mask".to_string(),
                    Value::String(format!("{:08x}", response_mask)),
                );
            }
            other => {
                result_map.insert(other.to_string(), Value::Bool(false));
            }
        }
    }

    let resp = serde_json::json!({
        "id": id,
        "result": Value::Object(result_map),
        "error": null
    });
    send_json(write_tx, &resp).await
}

/// Handle mining.submit request.
async fn handle_submit(
    id: &Value,
    msg: &Value,
    job_rx: &watch::Receiver<Option<Arc<MiningJob>>>,
    version_rolling_mask: &AtomicU32,
    rpc: &Arc<BitcoinRpcClient>,
    write_tx: &mpsc::Sender<String>,
) -> Result<()> {
    let params = msg["params"]
        .as_array()
        .ok_or_else(|| anyhow!("Bad submit params"))?;

    if params.len() < 5 {
        warn!("mining.submit with too few params: {:?}", params);
        return Ok(());
    }

    let worker = params[0].as_str().unwrap_or("");
    let job_id = params[1].as_str().unwrap_or("");
    let extranonce2 = params[2].as_str().unwrap_or("");
    let ntime = params[3].as_str().unwrap_or("");
    let nonce = params[4].as_str().unwrap_or("");
    let version_bits = params.get(5).and_then(|v| v.as_str());

    // Get current job (cheap clone of Arc - borrow dropped immediately)
    let job = {
        let borrowed = job_rx.borrow();
        borrowed.clone()
    };
    let job = match job {
        Some(j) => j,
        None => {
            let resp = serde_json::json!({
                "id": id,
                "result": false,
                "error": "no-active-job"
            });
            send_json(write_tx, &resp).await?;
            return Ok(());
        }
    };

    if job.job_id != job_id {
        let resp = serde_json::json!({
            "id": id,
            "result": false,
            "error": "stale-job"
        });
        send_json(write_tx, &resp).await?;
        return Ok(());
    }

    // Get or set version-rolling mask atomically
    let mask_opt = {
        let current = version_rolling_mask.load(Ordering::Acquire);
        if current == VERSION_MASK_UNSET {
            if version_bits.is_some() {
                // Miner sending version_bits without negotiation - use default
                version_rolling_mask.store(DEFAULT_VERSION_ROLLING_MASK, Ordering::Release);
                Some(DEFAULT_VERSION_ROLLING_MASK)
            } else {
                None
            }
        } else {
            Some(current)
        }
    };

    match job.build_block_hex_and_check_pow(extranonce2, ntime, nonce, version_bits, mask_opt) {
        Ok((block_hex, is_valid_pow)) => {
            if is_valid_pow {
                // Compute block hash for logging (rare path)
                let block_hash_be = match hex::decode(&block_hex)
                    .ok()
                    .and_then(|b| b.get(0..80).map(sha256d))
                {
                    Some(mut h) => {
                        h.reverse();
                        hex::encode(h)
                    }
                    None => "<hash-unavailable>".to_string(),
                };

                info!(
                    "FOUND BLOCK: worker={} job_id={} block_hash={} ntime={} nonce={} extranonce2={} version_bits={:?} mask={:?}",
                    worker, job_id, block_hash_be, ntime, nonce, extranonce2,
                    version_bits, mask_opt.map(|m| format!("{:08x}", m))
                );

                let rpc = Arc::clone(rpc);
                tokio::spawn(async move {
                    if let Err(e) = rpc.submit_block(&block_hex).await {
                        error!("submitblock: rejected: {e:?}");
                    } else {
                        info!("submitblock: accepted by node");
                    }
                });
            }

            // Minimal pool: accept all shares at Stratum layer
            let resp = serde_json::json!({
                "id": id,
                "result": true,
                "error": null
            });
            send_json(write_tx, &resp).await?;
        }
        Err(e) => {
            let resp = serde_json::json!({
                "id": id,
                "result": false,
                "error": format!("block-building-failed: {e}")
            });
            send_json(write_tx, &resp).await?;
        }
    }

    Ok(())
}

/// Background loop: refresh jobs when a new block/template is available and notify miner.
async fn job_refresh_loop(
    rpc: Arc<BitcoinRpcClient>,
    coinbase_script_pubkey: &str,
    job_tx: watch::Sender<Option<Arc<MiningJob>>>,
    job_rx: watch::Receiver<Option<Arc<MiningJob>>>,
    write_tx: mpsc::Sender<String>,
    job_refresh_interval_secs: u64,
) -> Result<()> {
    loop {
        sleep(Duration::from_secs(job_refresh_interval_secs)).await;

        // Get current job without cloning the MiningJob itself
        let current_job = match job_rx.borrow().as_ref() {
            Some(j) => Arc::clone(j),
            None => continue,
        };

        let tpl = match rpc.get_block_template().await {
            Ok(t) => t,
            Err(e) => {
                error!("job_refresh_loop: get_block_template failed: {e:?}");
                continue;
            }
        };

        // Check if template changed
        if tpl.height == current_job.height
            && tpl.previousblockhash == current_job.prevhash_be
            && tpl.bits == current_job.nbits_hex
        {
            continue;
        }

        let new_job = MiningJob::from_template(tpl, coinbase_script_pubkey, FIXED_EXTRANONCE1.to_string())?;
        let new_job = Arc::new(new_job);

        // Update job state
        let _ = job_tx.send(Some(Arc::clone(&new_job)));

        // Notify miner
        if send_notify(&write_tx, &new_job).await.is_err() {
            error!("job_refresh_loop: failed to send mining.notify (channel closed)");
            break;
        }
    }

    Ok(())
}

/// Creates a new mining job from RPC.
async fn create_new_job(
    rpc: Arc<BitcoinRpcClient>,
    coinbase_script_pubkey: &str,
) -> Result<MiningJob> {
    let tpl = rpc.get_block_template().await?;
    MiningJob::from_template(tpl, coinbase_script_pubkey, FIXED_EXTRANONCE1.to_string())
}

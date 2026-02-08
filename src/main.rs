mod address;
mod bitcoin;
mod config;
mod domain;
mod stratum;
mod util;

use crate::bitcoin::BitcoinRpcClient;
use crate::config::AppConfig;
use anyhow::{Context, Result};
use env_logger::Env;
use log::{error, info};
use std::env;
use std::process;
use tokio::signal;

fn print_usage() {
    eprintln!("Usage: light_stratum_v1 <CONFIG_FILE>");
    eprintln!();
    eprintln!("Arguments:");
    eprintln!("  CONFIG_FILE  Path to config file (required)");
    eprintln!();
    eprintln!("Examples:");
    eprintln!("  light_stratum_v1 testnet4.toml");
    eprintln!("  light_stratum_v1 regtest.toml");
    eprintln!();
    eprintln!("See config.example.toml for configuration options.");
}

#[tokio::main]
async fn main() -> Result<()> {
    // Default to info if RUST_LOG is not set
    let env = Env::default().default_filter_or("info");
    env_logger::Builder::from_env(env).init();

    let args: Vec<String> = env::args().collect();

    // Handle --help / -h
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print_usage();
        return Ok(());
    }

    // Config file is required
    let config_path = match args.get(1) {
        Some(path) => path.as_str(),
        None => {
            eprintln!("Error: config file is required\n");
            print_usage();
            process::exit(1);
        }
    };

    let cfg = AppConfig::from_file(config_path)
        .with_context(|| format!("Failed to load config from '{}'", config_path))?;

    info!(
        "Loaded config from '{}': stratum.bind_address={}, bitcoin.rpc_url={}",
        config_path, cfg.stratum.bind_address, cfg.bitcoin.rpc_url
    );

    let rpc = BitcoinRpcClient::new(cfg.bitcoin.clone())?;
    rpc.verify_network(&cfg.bitcoin.network).await?;
    info!("Initialized Bitcoin RPC client");

    // Run server with graceful shutdown on Ctrl+C
    tokio::select! {
        result = stratum::run_stratum_server(cfg, rpc) => {
            if let Err(e) = result {
                error!("Stratum server terminated with error: {e:?}");
                return Err(e);
            }
        }
        _ = signal::ctrl_c() => {
            info!("Received shutdown signal, shutting down gracefully...");
        }
    }

    Ok(())
}

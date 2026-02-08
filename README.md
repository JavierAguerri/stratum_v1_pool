# Lightweight Stratum Proxy

A lightweight Bitcoin Stratum v1 mining proxy written in Rust. Designed for solo mining setups where simplicity and low overhead are priorities.

> ⚠️ **Experimental Software** — This project has not been extensively tested. While it supports mainnet, it is primarily intended for use with testnets (testnet3, testnet4, signet, regtest). Use on mainnet at your own risk.

## What is Stratum?

Stratum is a communication protocol that allows mining hardware (ASICs, FPGAs) to receive work from and submit solutions to a mining pool or proxy. It replaced the older `getwork` protocol around 2012, offering lower bandwidth usage and better scalability.

**How it works:**
1. The miner connects to a Stratum server (pool or proxy) via TCP
2. The server sends a *job* containing block header data, a coinbase template, and a *share difficulty*
3. The miner searches for a nonce that produces a hash below the pool difficulty - that is called a share
4. When found, the miner submits the solution (the *share*) back to the server
5. If the share also meets the network difficulty, it's a valid block—the server submits it to Bitcoin

**Regarding shares:** Pools set the threshold lower than the network difficulty so miners submit shares frequently, proving they're working. Most shares aren't valid blocks—but when one *also* meets the network difficulty, it becomes a real block and earns the reward.

**Stratum v1 vs v2:** Stratum v1 is the original protocol, widely supported by mining hardware. Stratum v2 (2020+) adds encryption, better efficiency, and allows miners to select their own transactions—but requires newer infrastructure and hardware support.

## Motivation

Acquiring meaningful quantities of testnet coins through faucets is often impractical—rate limits are strict, and available amounts are typically insufficient for sustained development or testing. Mining testnet blocks directly is a viable alternative, but the infrastructure requirements present their own challenges.

**Stratum v2** would be the ideal protocol choice, offering improved security and efficiency. However, deploying it requires:

1. A production-grade Stratum v2 pool implementation
2. A v2-to-v1 translation proxy (since hardware like NerdQAxe++ only supports Stratum v1)
3. A custom Bitcoin Core build with the IPC mining interface enabled—this component is not included in standard binary distributions

**Stratum v1 pools** seemed like a simpler path, but available implementations are largely unmaintained, outdated, or non-functional. After evaluating several options without success, implementing a minimal, purpose-built Stratum v1 proxy became the pragmatic solution.

This project fills that gap: a lightweight, single-file-friendly proxy that bridges Stratum v1 miners to Bitcoin Core's RPC interface—no pool infrastructure, no translation layers, no custom builds.

## Features

- **Stratum v1 Protocol** — Full support for `mining.subscribe`, `mining.authorize`, `mining.submit`, and `mining.configure`
- **BIP320 Version Rolling** — Supports miner-side version rolling for ASICBoost compatibility
- **Multi-Network Support** — Works with mainnet, testnet3, testnet4, signet, and regtest
- **Address Auto-Detection** — Just provide your Bitcoin address; scriptPubKey is derived automatically
- **Graceful Shutdown** — Clean shutdown on `Ctrl+C` / `SIGINT`

## Limitations

- **Same network required** — Miner, proxy, and bitcoind must be reachable on the same network (no NAT traversal)
- **Single miner only** — Uses a fixed `extranonce1`; not suitable for pool operation with multiple miners
- **Empty blocks only** — Does not include mempool transactions (coinbase-only, no fee revenue)
- **No TLS** — Stratum connections are unencrypted
- **No IPv6** — Only tested with IPv4 addresses

## Requirements

- Rust 1.70+ (uses async/await with Tokio)
- Bitcoin Core node with RPC enabled (`bitcoind`)
- Stratum v1 compatible miner (e.g., NerdQAxe++, Bitaxe, Antminer, Whatsminer, cgminer, bfgminer)

## Configuration

Create a config file for your network by copying the example:

```bash
cp config.example.toml mainnet.toml
cp config.example.toml testnet4.toml
cp config.example.toml regtest.toml
```

Edit the config file with your settings:

```toml
[stratum]
bind_address = "0.0.0.0:3333"

[bitcoin]
# Default RPC ports: mainnet=8332, testnet3=18332, testnet4=48332, signet=38332, regtest=18443
rpc_url = "http://127.0.0.1:48332"
rpc_user = "your_rpc_user"
rpc_password = "your_rpc_password"

# Expected network — validated against bitcoind at startup
# Values: "main", "test", "testnet4", "signet", "regtest"
network = "testnet4"

# Bitcoin address to receive block rewards
# Supports: bc1q/tb1q (SegWit), bc1p/tb1p (Taproot), 1/m/n (P2PKH), 3/2 (P2SH)
coinbase_address = "tb1qyouraddresshere..."
```

### Securing Credentials

Config files containing credentials are **gitignored by default**.

```bash
# Set restrictive permissions (owner read/write only)
chmod 600 testnet4.toml
```

**Environment variable overrides** (optional, for scripts/Docker):

| Variable | Overrides |
|----------|-----------|
| `BITCOIN_RPC_URL` | `bitcoin.rpc_url` |
| `BITCOIN_RPC_USER` | `bitcoin.rpc_user` |
| `BITCOIN_RPC_PASSWORD` | `bitcoin.rpc_password` |

## Building

```bash
# Debug build
cargo build

# Release build (recommended for production)
cargo build --release
```

## Running

```bash
# Config file is required
cargo run --release -- testnet4.toml
cargo run --release -- regtest.toml

# With custom log level
RUST_LOG=debug cargo run --release -- testnet4.toml

# Show help
cargo run --release -- --help
```

## Usage

Configure your Stratum v1 miner to connect to the proxy. For NerdQAxe++, open the dashboard and navigate to **Settings**:

![NerdQAxe++ Dashboard Settings](docs/nerdaxe_dashboard.png)

| Field | Value |
|-------|-------|
| **Hostname** | A name for your miner |
| **WiFi SSID** | Your WiFi network name |
| **WiFi Password** | Your WiFi password |
| **Stratum Host** | IP of the machine running the proxy |
| **Stratum Port** | `3333` (or your configured port) |
| **Stratum User** | Anything (not validated in solo mode) |
| **Stratum Password** | Anything (not validated in solo mode) |

### Bitcoin Core Configuration

The proxy connects to Bitcoin Core via JSON-RPC. Your `bitcoin.conf` must have RPC enabled. See [`docs/bitcoin.conf`](docs/bitcoin.conf) for a complete testnet4 example.

```ini
testnet4=1                  # Enable testnet4 network

server=1                    # Enable RPC server
daemon=1                    # Run in background

[testnet4]
datadir=/path/to/bitcoin/data/directory/      # Where blockchain data is stored

rpcuser=your_rpc_username
rpcpassword=your_rpc_password
rpcbind=127.0.0.1           # Listen on localhost only
rpcallowip=127.0.0.1        # Accept connections from localhost only
rpcport=48332               # RPC port (default for testnet4)
```

> **Note**: If the proxy runs on a different machine than bitcoind, adjust `rpcbind` and `rpcallowip` accordingly.

### Network Statistics

To check current mining difficulty, hashrate, and block times for testnets:

- **Testnet3**: [mempool.space/testnet/mining](https://mempool.space/testnet/mining)
- **Testnet4**: [mempool.space/testnet4/mining](https://mempool.space/testnet4/mining)

These dashboards show network hashrate, difficulty adjustments, and recent blocks — useful for estimating how long it might take your miner to find a block.

#### Expected Time to Find a Block

For a small miner like NerdQAxe++ (~2.4 TH/s with BIP320 version rolling), expected time depends heavily on network difficulty.

**Real-world example (Jan 2026):**

| Network | Difficulty | Expected Time (2.4 TH/s) |
|---------|------------|--------------------------|
| Testnet3 | ~12.84M | ~6-7 hours |
| Testnet4 | ~973.64M | ~20 days |

**Reference table:**

| Difficulty | Expected Time (2.4 TH/s) |
|------------|--------------------------|
| 1,000 | ~30 minutes |
| 10,000 | ~5 hours |
| 1,000,000 | ~21 hours |
| 10,000,000 | ~9 days |
| 100,000,000 | ~3 months |
| 1,000,000,000 | ~2.5 years |

**Formula**: `Expected time (seconds) = Difficulty × 2³² / Hashrate (H/s)`

> **Note**: Testnet difficulty varies significantly based on mining activity. Check the dashboards above for current values before estimating your wait time.

## Architecture

```
┌─────────────┐     Stratum v1      ┌──────────────────┐      JSON-RPC       ┌──────────────┐
│   Miner     │ ◄─────────────────► │  Stratum Proxy   │ ◄─────────────────► │ Bitcoin Core │
│  (ASIC)     │     TCP:3333        │  (this project)  │     HTTP:8332       │    (bitcoind)│
└─────────────┘                     └──────────────────┘                     └──────────────┘
```

### Module Overview

| Module | Description |
|--------|-------------|
| `main.rs` | Entry point, initialization, and graceful shutdown |
| `stratum.rs` | Stratum v1 server and protocol handling |
| `bitcoin.rs` | Bitcoin Core RPC client |
| `domain.rs` | Mining job construction and block building |
| `config.rs` | Configuration loading with env var support |
| `address.rs` | Bitcoin address parsing and scriptPubKey derivation |
| `util.rs` | Cryptographic utilities (SHA256d, target conversion) |

## How Stratum v1 Works

Stratum v1 is a protocol that lets mining hardware communicate with a pool (or proxy) to receive work and submit solutions.

### Protocol Flow

```
Miner                              Proxy                           Bitcoin Core
  │                                  │                                  │
  │──── mining.subscribe ───────────►│                                  │
  │◄─── [subscriptions, extranonce] ─│                                  │
  │                                  │                                  │
  │──── mining.authorize ───────────►│                                  │
  │◄─── true ───────────────────────│                                  │
  │                                  │                                  │
  │◄─── mining.set_difficulty ──────│                                  │
  │◄─── mining.notify (job) ────────│◄──── getblocktemplate ───────────│
  │                                  │                                  │
  │     [miner hashes locally]       │                                  │
  │                                  │                                  │
  │──── mining.submit ──────────────►│                                  │
  │◄─── true ───────────────────────│────── submitblock ──────────────►│
  │                                  │                                  │
```

### Key Concepts

**1. Subscription (`mining.subscribe`)**

The miner connects and subscribes. The proxy responds with:
- `extranonce1`: A prefix unique to this connection (we use fixed `01020304`)
- `extranonce2_size`: How many bytes the miner controls (we use 4)

**2. Job Notification (`mining.notify`)**

The proxy sends work to the miner containing:
- `job_id`: Identifier for this job
- `prevhash`: Previous block hash (in Stratum's word-reversed format)
- `coinb1` / `coinb2`: Coinbase transaction split around the extranonce
- `merkle_branch`: Hashes to compute merkle root (empty for us—coinbase only)
- `version`, `nbits`, `ntime`: Block header fields

**3. Share Submission (`mining.submit`)**

When the miner finds a hash below the target, it submits:
- `extranonce2`: The miner's portion of the coinbase
- `ntime`: Timestamp used
- `nonce`: The winning nonce
- `version_bits` (optional): For version rolling (BIP320)

The proxy reconstructs the full block and checks if it meets the network target.

### Implementation in This Repo

| Stratum Concept | Implementation |
|-----------------|----------------|
| Job creation | `MiningJob::from_template()` in `domain.rs` |
| Coinbase building | `build_coinbase_parts()` splits tx around extranonce |
| Block reconstruction | `build_block_hex_and_check_pow()` assembles header + coinbase |
| PoW validation | Compare `sha256d(header)` against target from `nbits` |
| Job refresh | Background task polls `getblocktemplate` (default: 3 seconds) |

## Simplifications

This proxy is intentionally simplified for solo mining. Here's what's different from a production pool:

### Single Miner Support

| Production Pool | This Proxy |
|-----------------|------------|
| Unique `extranonce1` per connection | Fixed `01020304` for all |
| Track shares per worker | Accept all shares |
| Vardiff (variable difficulty) | Fixed difficulty = 1 |

**Why:** With one miner, there's no need to partition the nonce space or track contributions.

### Empty Blocks (No Transactions)

| Production Pool | This Proxy |
|-----------------|------------|
| Include mempool transactions | Coinbase only |
| Maximize fees | Subsidy only |
| Complex merkle tree | Single coinbase = merkle root |

**Why:** Simpler implementation. On testnet/regtest, fees are negligible anyway. The `coinbasevalue` from `getblocktemplate` is ignored—we compute subsidy directly from height.

### No Difficulty Adjustment

| Production Pool | This Proxy |
|-----------------|------------|
| Adjust difficulty per miner hashrate | Difficulty = 1 (accept everything) |
| Reject shares above target | Forward all valid-PoW blocks |

**Why:** Solo mining means every share that meets network difficulty is a block. Low pool difficulty ensures we never filter out a valid block.

### Simplified Job Management

| Production Pool | This Proxy |
|-----------------|------------|
| Multiple job IDs in flight | One active job |
| Stale share handling | Reject if `job_id` doesn't match |
| Work restart on new block | Poll on interval + notify |

**Why:** Single miner doesn't need complex job queuing. The default 3-second poll is simple and sufficient for testnet block times (configurable via `job_refresh_interval_secs`).

### No Persistence

| Production Pool | This Proxy |
|-----------------|------------|
| Database for shares, payouts | Stateless |
| Worker statistics | None |
| Payout system | Direct to `coinbase_address` |

**Why:** Solo mining pays directly to your address in the coinbase. No accounting needed.

## Testing

```bash
cargo test
```

## Hardcoded Values & Network Assumptions

Most values are hardcoded but sensible defaults. Two are configurable:

| Value | Default | Description | Configurable |
|-------|---------|-------------|--------------|
| `job_refresh_interval_secs` | 3s | How often to poll `getblocktemplate` for new work | ✅ `[stratum]` |
| `rpc_timeout_secs` | 30s | HTTP timeout for Bitcoin Core RPC calls | ✅ `[bitcoin]` |
| `extranonce1` | `01020304` | Unique prefix per connection; fixed since single miner | ❌ |
| `extranonce2_size` | 4 bytes | Nonce space the miner controls in coinbase | ❌ |
| Pool difficulty | 1 | Share difficulty; low ensures no valid blocks filtered | ❌ |
| Write channel capacity | 64 | Internal buffer for outgoing Stratum messages | ❌ |
| Version rolling mask | `0x1fffe000` | BIP320 bits miners can modify for ASICBoost | ❌ |

## Potential issues:**

| Scenario | Problem | Solution |
|----------|---------|----------|
| Miner can't reach proxy | Firewall blocking port 3333 | Open port or use `0.0.0.0` binding |
| Proxy can't reach bitcoind | Wrong `rpc_url` or firewall | Check URL, ensure `rpcallowip` in bitcoin.conf |
| High latency to bitcoind | RPC timeout (30s default) | Increase `rpc_timeout_secs` in config |
| Miner sends too fast | Channel buffer overflow | Unlikely with single miner |

## License

MIT

# mizan-dag

**`264 KB` Pure-Rust (`0` external crates, `#![forbid(unsafe_code)]`) conflict-free DAG scheduler, file-lock/GPU contention simulator, and `SINGLE_AGENT_WINS` token break-even gate for multi-agent coding fleets.**

[![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/Rust-0%20crates-orange.svg)](Cargo.toml)
[![Unsafe Code](https://img.shields.io/badge/unsafe__code-forbid-brightgreen.svg)](src/main.rs)

## Reproducible Scaling Benchmark (`2026-12-07`, `0` LLM Tokens)

| Scenario | Tasks | MAST Trials | Runtime | Throughput | Paid Token Savings (vs Single / Naive Swarm) | Lock Wait |
|---|---:|---:|---:|---:|---|---:|
| 6-Repo Flagship | `10` | `5,000` | `2.71 ms` | — | **`-94.9%` / `-98.8%`** | `125.3s -> 0.0s` |
| Full 18-Repo Portfolio | `22` | `25,000` | **`62.30 ms`** | **`401,284 /s`** | **`-68.5%` / `-91.9%`** | `49.9s -> 0.0s` |
| Enterprise 4-Squad + GPU | `40` | `25,000` | **`58.77 ms`** | **`425,387 /s`** | **`-71.4%` / `-91.6%`** | `75.0s -> 0.0s` |

## Quick Start
```bash
cargo build --release --locked
./target/release/mizan-dag tasks.json --runs 5000 --log telemetry.jsonl
cargo test --locked
```

> Part of the **Maqam & Mizan** ecosystem ([mizan](https://github.com/csa7mdm/mizan) · [a2a-gateway](https://github.com/csa7mdm/a2a-gateway) · [langextract-core](https://github.com/csa7mdm/langextract-core) · [maqam-proof](https://github.com/csa7mdm/maqam-proof)).

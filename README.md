# mizan-dag

**Small pure-Rust tool (`0` external crates, `#![forbid(unsafe_code)]`) that turns a task list into a schedule where no two parallel agents touch the same file, and tells you when one agent is the better choice.**

[![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/Rust-0%20crates-orange.svg)](Cargo.toml)
[![Unsafe Code](https://img.shields.io/badge/unsafe__code-forbid-brightgreen.svg)](src/main.rs)
[![GitHub Stars](https://img.shields.io/github/stars/csa7mdm/mizan-dag?style=social)](https://github.com/csa7mdm/mizan-dag/stargazers)

## Quick Start
```bash
cargo build --release --locked
./target/release/mizan-dag examples/release.json --runs 5000 --log telemetry.jsonl
cargo test --locked
```

## The whole idea, at a door

[![Two men at a doorway, each insisting the other goes in first, while a crowd builds up behind them](docs/after-you.gif)](https://youtu.be/SAyViNAaRmI)

Everyone is polite, everyone waits, and nobody eats. Coding agents get stuck the same way when each one waits for the other, and they overwrite each other when they all rush the same file.

```bash
./target/release/mizan-dag examples/after-you-stuck.json   # each waits for the other: refused before you spend a token
./target/release/mizan-dag examples/after-you.json         # one door, three people: one queue
```

<sub>Click for the full 27-second story. Animation made with AI.</sub>

## What is computed and what is modelled

**Computed from your plan:** the waves, what each unit waits for (`after`), and the schedule length, both wave by wave and with each unit started as soon as it can.

**Modelled, not measured:** token savings, retry rates and lock wait. They come from fixed assumptions in `src/main.rs`: work marked `non_pii` or local costs `0`, a mid-price model costs `0.35` of a frontier model, and the single agent always pays the frontier price. So the savings mostly reflect how you label the tasks:

| Example (same 7 tasks) | Modelled token change vs one frontier agent | Verdict |
|---|---:|---|
| `examples/release.json` (mixed models) | `-50.9%` | `MIZAN_DAG_WINS` |
| `examples/release-all-frontier.json` | `+2.3%` | `SINGLE_AGENT_WINS` |

An earlier version of this page listed savings of up to 98.8% without saying they were modelled. They have not been confirmed against real token bills.

## How conflicts are handled

- Two tasks write the same file, or both need the local GPU: one worker does both, unless that would break a dependency. Then they run one after the other.
- One task reads what another writes: they run in order. Readers can run together.
- Without a declared dependency, input order decides who goes first.
- An unknown dependency, a duplicate id, a cycle or malformed JSON is an error, never a verdict.

Paths are compared as text: `src\a.cs` and `./src/a.cs` match, but an absolute path does not match a relative one, and globs are not expanded.

## Speed

Windows 11, 25,000 simulated runs, best of 5: `22 ms` for 10 tasks, `60 ms` for 40, `273 ms` for 200. A plan where 1,000 tasks all write one file takes about 6 seconds.

> Part of the **Maqam & Mizan** ecosystem ([mizan](https://github.com/csa7mdm/mizan) · [a2a-gateway](https://github.com/csa7mdm/a2a-gateway) · [langextract-core](https://github.com/csa7mdm/langextract-core) · [maqam-proof](https://github.com/csa7mdm/maqam-proof)).

## Related Projects

Part of the Mizan local-first multi-agent ecosystem by [csa7mdm](https://github.com/csa7mdm):

- [mizan](https://github.com/csa7mdm/mizan): Local-first multi-agent coding control plane
- [a2a-gateway](https://github.com/csa7mdm/a2a-gateway): Rust A2A v1.0 and MCP 2.0 edge gateway
- [subagent-gate](https://github.com/csa7mdm/subagent-gate): Deterministic subagent policy & verification gate

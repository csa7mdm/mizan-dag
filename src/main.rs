#![forbid(unsafe_code)]
//! Mizan DAG — Pure-Rust (0 external crates) Conflict-Free DAG Scheduler,
//! File-Lock Contention Simulator & Brutally Honest Token Break-Even Gate.
//!
//! Empirical priors grounded in UC Berkeley MAST (2025-2026) & Mizan's 168.1h ledger:
//! - Cold-start prefix per spawned worker: ~3,000 tokens (Mizan slimmed prefix)
//! - Naive swarm MAST misalignment retry penalty scales with parallel worker count & file collisions
//! - Single-GPU constraint (RTX 2060 6GB): local Ollama jobs serialize (max 1 concurrent)
//! - Honesty Gate: emits SINGLE_AGENT_WINS whenever orchestration fails to beat 1 strong agent.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::time::Instant;

#[derive(Clone, Debug)]
struct Task {
    id: String,
    est_tokens: u64,
    est_secs: f64,
    read_files: Vec<String>,
    write_files: Vec<String>,
    depends_on: Vec<String>,
    non_pii: bool,
    deterministic_local: bool,
    needs_frontier: bool,
    needs_local_gpu: bool,
}

#[derive(Clone, Debug)]
struct Unit {
    id: String,
    tasks: Vec<Task>,
    provider: String,
    paid_token_factor: f64, // 0.0 for local-0-token / openai-free-mini / ollama-local; 0.35 for flash; 1.0 for frontier
    est_tokens: u64,
    est_secs: f64,
    merged_due_to_lock: bool,
    depends_on_units: BTreeSet<usize>,
}

#[derive(Clone, Debug)]
struct SimStats {
    paid_tokens_p10: u64,
    paid_tokens_p50: u64,
    paid_tokens_p90: u64,
    wall_s_p10: f64,
    wall_s_p50: f64,
    wall_s_p90: f64,
    lock_wait_s_mean: f64,
    retry_rate_pct: f64,
}

// Fast deterministic PRNG (Xorshift64*) — zero dependencies
struct Rng(u64);
impl Rng {
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn uniform(&mut self, lo: f64, hi: f64) -> f64 {
        let f = (self.next_u64() >> 11) as f64 / ((1u64 << 53) as f64);
        lo + f * (hi - lo)
    }
}

// Minimal strict JSON value parser (zero external crates)
#[derive(Clone, Debug)]
enum JVal {
    Str(String),
    Num(f64),
    Bool(bool),
    Arr(Vec<JVal>),
    Obj(BTreeMap<String, JVal>),
    Null,
}

struct Parser<'a> {
    b: &'a [u8],
    i: usize,
}
impl<'a> Parser<'a> {
    fn skip(&mut self) {
        while self.i < self.b.len() && self.b[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }
    fn parse_val(&mut self) -> Result<JVal, String> {
        self.skip();
        if self.i >= self.b.len() {
            return Err("unexpected EOF".into());
        }
        match self.b[self.i] {
            b'"' => Ok(JVal::Str(self.parse_str()?)),
            b'[' => {
                self.i += 1;
                let mut arr = Vec::new();
                loop {
                    self.skip();
                    if self.i < self.b.len() && self.b[self.i] == b']' {
                        self.i += 1;
                        return Ok(JVal::Arr(arr));
                    }
                    arr.push(self.parse_val()?);
                    self.skip();
                    if self.i < self.b.len() && self.b[self.i] == b',' {
                        self.i += 1;
                    }
                }
            }
            b'{' => {
                self.i += 1;
                let mut map = BTreeMap::new();
                loop {
                    self.skip();
                    if self.i < self.b.len() && self.b[self.i] == b'}' {
                        self.i += 1;
                        return Ok(JVal::Obj(map));
                    }
                    let k = self.parse_str()?;
                    self.skip();
                    if self.i >= self.b.len() || self.b[self.i] != b':' {
                        return Err("expected ':'".into());
                    }
                    self.i += 1;
                    let v = self.parse_val()?;
                    map.insert(k, v);
                    self.skip();
                    if self.i < self.b.len() && self.b[self.i] == b',' {
                        self.i += 1;
                    }
                }
            }
            b't' => {
                self.i += 4;
                Ok(JVal::Bool(true))
            }
            b'f' => {
                self.i += 5;
                Ok(JVal::Bool(false))
            }
            b'n' => {
                self.i += 4;
                Ok(JVal::Null)
            }
            _ => {
                let start = self.i;
                while self.i < self.b.len()
                    && (self.b[self.i].is_ascii_digit() || b".-+eE".contains(&self.b[self.i]))
                {
                    self.i += 1;
                }
                let s = std::str::from_utf8(&self.b[start..self.i]).map_err(|e| e.to_string())?;
                Ok(JVal::Num(s.parse::<f64>().map_err(|e| e.to_string())?))
            }
        }
    }
    fn parse_str(&mut self) -> Result<String, String> {
        self.skip();
        if self.i >= self.b.len() || self.b[self.i] != b'"' {
            return Err("expected '\"'".into());
        }
        self.i += 1;
        let mut out = String::new();
        while self.i < self.b.len() {
            let c = self.b[self.i];
            self.i += 1;
            if c == b'"' {
                return Ok(out);
            }
            if c == b'\\' && self.i < self.b.len() {
                let esc = self.b[self.i];
                self.i += 1;
                match esc {
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'\\' => out.push('\\'),
                    b'"' => out.push('"'),
                    other => out.push(other as char),
                }
            } else {
                out.push(c as char);
            }
        }
        Err("unterminated string".into())
    }
}

fn j_str(obj: &BTreeMap<String, JVal>, k: &str, d: &str) -> String {
    match obj.get(k) {
        Some(JVal::Str(s)) => s.clone(),
        _ => d.to_string(),
    }
}
fn j_num(obj: &BTreeMap<String, JVal>, k: &str, d: f64) -> f64 {
    match obj.get(k) {
        Some(JVal::Num(n)) => *n,
        _ => d,
    }
}
fn j_bool(obj: &BTreeMap<String, JVal>, k: &str, d: bool) -> bool {
    match obj.get(k) {
        Some(JVal::Bool(b)) => *b,
        _ => d,
    }
}
fn j_str_arr(obj: &BTreeMap<String, JVal>, k: &str) -> Vec<String> {
    match obj.get(k) {
        Some(JVal::Arr(a)) => a
            .iter()
            .filter_map(|v| match v {
                JVal::Str(s) => Some(s.to_lowercase()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn parse_tasks(raw: &str) -> Result<Vec<Task>, String> {
    let mut p = Parser {
        b: raw.as_bytes(),
        i: 0,
    };
    let root = p.parse_val()?;
    let arr = match root {
        JVal::Obj(m) => match m.get("tasks") {
            Some(JVal::Arr(a)) => a.clone(),
            _ => return Err("missing 'tasks' array".into()),
        },
        JVal::Arr(a) => a,
        _ => return Err("root must be object or array".into()),
    };
    let mut tasks = Vec::new();
    for item in arr {
        if let JVal::Obj(o) = item {
            tasks.push(Task {
                id: j_str(&o, "id", "T"),
                est_tokens: j_num(&o, "est_tokens", 12000.0) as u64,
                est_secs: j_num(&o, "est_secs", 45.0),
                read_files: j_str_arr(&o, "read_files"),
                write_files: j_str_arr(&o, "write_files"),
                depends_on: j_str_arr(&o, "depends_on"),
                non_pii: j_bool(&o, "non_pii", false),
                deterministic_local: j_bool(&o, "deterministic_local", false),
                needs_frontier: j_bool(&o, "needs_frontier", false),
                needs_local_gpu: j_bool(&o, "needs_local_gpu", false),
            });
        }
    }
    Ok(tasks)
}

fn tasks_conflict(a: &Task, b: &Task) -> bool {
    let wa: BTreeSet<&str> = a.write_files.iter().map(|s| s.as_str()).collect();
    let wb: BTreeSet<&str> = b.write_files.iter().map(|s| s.as_str()).collect();
    let ra: BTreeSet<&str> = a.read_files.iter().map(|s| s.as_str()).collect();
    let rb: BTreeSet<&str> = b.read_files.iter().map(|s| s.as_str()).collect();
    // Write-Write, Write-Read, Read-Write, or RTX 2060 6GB VRAM dual-GPU conflict
    if !wa.is_disjoint(&wb) || !wa.is_disjoint(&rb) || !wb.is_disjoint(&ra) {
        return true;
    }
    if a.needs_local_gpu && b.needs_local_gpu {
        return true;
    }
    false
}

fn pick_provider(tasks: &[Task]) -> (String, f64) {
    if tasks.iter().all(|t| t.deterministic_local) {
        return ("local-rust-python-0tok".into(), 0.0);
    }
    if tasks.iter().all(|t| t.needs_local_gpu && !t.needs_frontier) {
        return ("ollama-local-rtx2060-seq".into(), 0.0);
    }
    if tasks.iter().all(|t| t.non_pii && !t.needs_frontier) {
        return ("openai-free-mini-pool".into(), 0.0);
    }
    if tasks.iter().any(|t| t.needs_frontier) {
        return ("lead-frontier-single".into(), 1.0);
    }
    ("antigravity-flash".into(), 0.35)
}

type UnitGraph = (Vec<Unit>, usize, Vec<Vec<usize>>);

fn build_units(tasks: &[Task]) -> Result<UnitGraph, String> {
    let n = tasks.len();
    let mut parent: Vec<usize> = (0..n).collect();
    fn find(p: &mut [usize], x: usize) -> usize {
        if p[x] != x {
            p[x] = find(p, p[x]);
        }
        p[x]
    }
    let mut conflicts = 0usize;
    for i in 0..n {
        for j in (i + 1)..n {
            if tasks_conflict(&tasks[i], &tasks[j]) {
                conflicts += 1;
                let ri = find(&mut parent, i);
                let rj = find(&mut parent, j);
                if ri != rj {
                    parent[rj] = ri;
                }
            }
        }
    }

    let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for i in 0..n {
        let r = find(&mut parent, i);
        groups.entry(r).or_default().push(i);
    }

    let mut task_to_unit: BTreeMap<String, usize> = BTreeMap::new();
    let mut units: Vec<Unit> = Vec::new();
    for (u_idx, (_root, idxs)) in groups.into_iter().enumerate() {
        let mut group_tasks = Vec::new();
        for &i in &idxs {
            task_to_unit.insert(tasks[i].id.to_lowercase(), u_idx);
            group_tasks.push(tasks[i].clone());
        }
        let (provider, factor) = pick_provider(&group_tasks);
        let est_tokens: u64 = group_tasks.iter().map(|t| t.est_tokens).sum();
        let est_secs: f64 = group_tasks.iter().map(|t| t.est_secs).sum();
        let merged = group_tasks.len() > 1;
        let id = group_tasks
            .iter()
            .map(|t| t.id.as_str())
            .collect::<Vec<_>>()
            .join("+");
        units.push(Unit {
            id,
            tasks: group_tasks,
            provider,
            paid_token_factor: factor,
            est_tokens,
            est_secs,
            merged_due_to_lock: merged,
            depends_on_units: BTreeSet::new(),
        });
    }

    // Wire inter-unit dependencies
    let mut indeg = vec![0usize; units.len()];
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); units.len()];
    for u_idx in 0..units.len() {
        let mut deps = BTreeSet::new();
        for t in &units[u_idx].tasks {
            for dep in &t.depends_on {
                if let Some(&d_unit) = task_to_unit.get(dep) {
                    if d_unit != u_idx {
                        deps.insert(d_unit);
                    }
                }
            }
        }
        for &d in &deps {
            adj[d].push(u_idx);
            indeg[u_idx] += 1;
        }
        units[u_idx].depends_on_units = deps;
    }

    // Kahn's topological wave scheduling
    let mut q = VecDeque::new();
    for (i, &d) in indeg.iter().enumerate() {
        if d == 0 {
            q.push_back(i);
        }
    }
    let mut waves: Vec<Vec<usize>> = Vec::new();
    let mut visited = 0usize;
    while !q.is_empty() {
        let wave_len = q.len();
        let mut wave = Vec::with_capacity(wave_len);
        for _ in 0..wave_len {
            let u = q.pop_front().unwrap();
            wave.push(u);
            visited += 1;
            for &nxt in &adj[u] {
                indeg[nxt] -= 1;
                if indeg[nxt] == 0 {
                    q.push_back(nxt);
                }
            }
        }
        waves.push(wave);
    }
    if visited != units.len() {
        return Err("Dependency cycle detected in task graph (fail-closed)".into());
    }
    Ok((units, conflicts, waves))
}

fn simulate(
    tasks: &[Task],
    units: &[Unit],
    conflicts: usize,
    waves: &[Vec<usize>],
    runs: usize,
) -> (SimStats, SimStats, SimStats) {
    const COLD_PREFIX: f64 = 3_000.0;
    let mut rng = Rng(0x5EED_2026_1207_CAFE);

    let mut run_stats = |mode: u8| -> SimStats {
        let mut toks = Vec::with_capacity(runs);
        let mut secs = Vec::with_capacity(runs);
        let mut lock_sum = 0.0;
        let mut retry_hits = 0usize;

        for _ in 0..runs {
            let jitter = rng.uniform(0.85, 1.20);
            match mode {
                // Mode 0: Single Strong Frontier Agent (1 session, 0 locks, grows context linearly)
                0 => {
                    let mut cum_ctx = COLD_PREFIX;
                    let mut total_t = COLD_PREFIX;
                    let mut total_s = 0.0;
                    let mut had_retry = false;
                    for t in tasks {
                        if t.deterministic_local {
                            total_s += t.est_secs * 0.2;
                            continue;
                        }
                        let retry = rng.uniform(0.0, 1.0) < 0.08;
                        if retry {
                            had_retry = true;
                        }
                        let mult = if retry { 1.45 } else { 1.0 };
                        // Context re-read drag when stacking many tasks in one session
                        let turn_tok = (t.est_tokens as f64 + cum_ctx * 0.18) * mult * jitter;
                        total_t += turn_tok;
                        cum_ctx += t.est_tokens as f64 * 0.25;
                        total_s += t.est_secs * mult * jitter;
                    }
                    if had_retry {
                        retry_hits += 1;
                    }
                    toks.push(total_t as u64);
                    secs.push(total_s);
                }
                // Mode 1: Naive Unpartitioned Swarm (1 worker per task -> cold prefix x N + lock contention + MAST misalignment)
                1 => {
                    let n_workers = tasks.len().max(1);
                    let mast_p = (0.12
                        + 0.07 * (n_workers.saturating_sub(1) as f64)
                        + 0.14 * (conflicts as f64))
                        .min(0.85);
                    let mut total_t = 0.0;
                    let mut max_s = 0.0f64;
                    let mut had_retry = false;
                    let lock_wait = (conflicts as f64) * rng.uniform(12.0, 38.0);
                    lock_sum += lock_wait;
                    for t in tasks {
                        let retry = rng.uniform(0.0, 1.0) < mast_p;
                        if retry {
                            had_retry = true;
                        }
                        let mult = if retry { 1.85 } else { 1.0 };
                        total_t += (COLD_PREFIX + t.est_tokens as f64) * mult * jitter;
                        let s = t.est_secs * mult * jitter;
                        if s > max_s {
                            max_s = s;
                        }
                    }
                    // Orchestrator synthesis overhead
                    total_t += COLD_PREFIX + (n_workers as f64) * 1800.0;
                    if had_retry {
                        retry_hits += 1;
                    }
                    toks.push(total_t as u64);
                    secs.push(max_s + lock_wait + (n_workers as f64) * 4.0);
                }
                // Mode 2: Mizan Conflict-Free Partitioned DAG (0 lock wait, free/local offload, compact <=100w handoff)
                _ => {
                    let mut paid_t = 0.0;
                    let mut total_s = 0.0;
                    let mut had_retry = false;
                    for wave in waves {
                        let mut wave_max_s = 0.0f64;
                        let parallel_k = wave.len();
                        let mast_p =
                            (0.06 + 0.02 * (parallel_k.saturating_sub(1) as f64)).min(0.25);
                        for &u_idx in wave {
                            let u = &units[u_idx];
                            let retry = if u.paid_token_factor == 0.0
                                && u.provider.starts_with("local-rust")
                            {
                                false
                            } else {
                                rng.uniform(0.0, 1.0) < mast_p
                            };
                            if retry {
                                had_retry = true;
                            }
                            let mult = if retry { 1.35 } else { 1.0 };
                            let raw_tok = if u.provider.starts_with("local-rust") {
                                0.0
                            } else {
                                (COLD_PREFIX + u.est_tokens as f64) * mult * jitter
                            };
                            paid_t += raw_tok * u.paid_token_factor;
                            let s = u.est_secs * mult * jitter;
                            if s > wave_max_s {
                                wave_max_s = s;
                            }
                        }
                        // Tiny handoff tax (~250 tokens compact JSON per wave)
                        paid_t += 250.0 * (wave.len() as f64);
                        total_s += wave_max_s;
                    }
                    if had_retry {
                        retry_hits += 1;
                    }
                    toks.push(paid_t as u64);
                    secs.push(total_s);
                }
            }
        }

        toks.sort_unstable();
        secs.sort_by(|a, b| a.partial_cmp(b).unwrap());
        SimStats {
            paid_tokens_p10: toks[runs / 10],
            paid_tokens_p50: toks[runs / 2],
            paid_tokens_p90: toks[(runs * 9) / 10],
            wall_s_p10: (secs[runs / 10] * 10.0).round() / 10.0,
            wall_s_p50: (secs[runs / 2] * 10.0).round() / 10.0,
            wall_s_p90: (secs[(runs * 9) / 10] * 10.0).round() / 10.0,
            lock_wait_s_mean: ((lock_sum / runs as f64) * 10.0).round() / 10.0,
            retry_rate_pct: ((retry_hits as f64 / runs as f64) * 1000.0).round() / 10.0,
        }
    };

    (run_stats(0), run_stats(1), run_stats(2))
}

fn decide_verdict(single: &SimStats, dag: &SimStats) -> (&'static str, String) {
    let tok_saving_pct = if single.paid_tokens_p50 > 0 {
        (1.0 - (dag.paid_tokens_p50 as f64 / single.paid_tokens_p50 as f64)) * 100.0
    } else {
        0.0
    };
    let time_saving_pct = if single.wall_s_p50 > 0.0 {
        (1.0 - (dag.wall_s_p50 / single.wall_s_p50)) * 100.0
    } else {
        0.0
    };
    if tok_saving_pct >= 10.0
        || (time_saving_pct >= 20.0 && dag.paid_tokens_p90 <= single.paid_tokens_p90)
    {
        (
            "MIZAN_DAG_WINS",
            format!("Saves {:.1}% paid tokens (p50) and {:.1}% wall-clock (p50) with 0 file-lock contention.", tok_saving_pct, time_saving_pct),
        )
    } else {
        (
            "SINGLE_AGENT_WINS",
            format!("Honesty Gate: DAG only shifts tokens {:.1}% / time {:.1}% — orchestration adds overhead without real gain. Run directly in 1 strong agent!", tok_saving_pct, time_saving_pct),
        )
    }
}

fn main() {
    let t0 = Instant::now();
    let args: Vec<String> = env::args().collect();
    if args.len() < 2 {
        eprintln!("Usage: mizan-dag <tasks.json> [--runs 5000] [--log <telemetry.jsonl>]");
        std::process::exit(2);
    }
    let input_path = &args[1];
    let mut runs = 5000usize;
    let mut log_path: Option<String> = None;
    let mut i = 2;
    while i < args.len() {
        if args[i] == "--runs" && i + 1 < args.len() {
            runs = args[i + 1].parse().unwrap_or(5000);
            i += 2;
        } else if args[i] == "--log" && i + 1 < args.len() {
            log_path = Some(args[i + 1].clone());
            i += 2;
        } else {
            i += 1;
        }
    }

    let raw = fs::read_to_string(input_path).unwrap_or_else(|e| {
        eprintln!("Failed to read {}: {}", input_path, e);
        std::process::exit(1);
    });
    let tasks = parse_tasks(&raw).unwrap_or_else(|e| {
        eprintln!("Invalid task JSON: {}", e);
        std::process::exit(1);
    });
    let (units, conflicts, waves) = build_units(&tasks).unwrap_or_else(|e| {
        eprintln!("DAG error: {}", e);
        std::process::exit(1);
    });
    let (single, naive, dag) = simulate(&tasks, &units, conflicts, &waves, runs);
    let (verdict, reason) = decide_verdict(&single, &dag);
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;

    let mut wave_json = String::from("[");
    for (wi, w) in waves.iter().enumerate() {
        if wi > 0 {
            wave_json.push(',');
        }
        wave_json.push('[');
        for (ui, &u_idx) in w.iter().enumerate() {
            if ui > 0 {
                wave_json.push(',');
            }
            let u = &units[u_idx];
            wave_json.push_str(&format!(
                "{{\"unit\":\"{}\",\"provider\":\"{}\",\"merged_lock\":{},\"est_tokens\":{},\"est_secs\":{:.1}}}",
                u.id, u.provider, u.merged_due_to_lock, u.est_tokens, u.est_secs
            ));
        }
        wave_json.push(']');
    }
    wave_json.push(']');

    let out_json = format!(
        "{{\n  \"engine\": \"mizan-dag (Pure Rust, 0 crates)\",\n  \"runtime_ms\": {:.2},\n  \"monte_carlo_runs\": {},\n  \"tasks_in\": {},\n  \"conflict_edges_merged\": {},\n  \"execution_units\": {},\n  \"verdict\": \"{}\",\n  \"reason\": \"{}\",\n  \"waves\": {},\n  \"strategies\": {{\n    \"single_frontier\": {{\"paid_tok_p10\":{},\"paid_tok_p50\":{},\"paid_tok_p90\":{},\"wall_s_p10\":{:.1},\"wall_s_p50\":{:.1},\"wall_s_p90\":{:.1},\"lock_wait_s\":{:.1},\"retry_pct\":{:.1}}},\n    \"naive_swarm\": {{\"paid_tok_p10\":{},\"paid_tok_p50\":{},\"paid_tok_p90\":{},\"wall_s_p10\":{:.1},\"wall_s_p50\":{:.1},\"wall_s_p90\":{:.1},\"lock_wait_s\":{:.1},\"retry_pct\":{:.1}}},\n    \"mizan_dag\": {{\"paid_tok_p10\":{},\"paid_tok_p50\":{},\"paid_tok_p90\":{},\"wall_s_p10\":{:.1},\"wall_s_p50\":{:.1},\"wall_s_p90\":{:.1},\"lock_wait_s\":{:.1},\"retry_pct\":{:.1}}}\n  }}\n}}",
        elapsed_ms, runs, tasks.len(), conflicts, units.len(), verdict, reason, wave_json,
        single.paid_tokens_p10, single.paid_tokens_p50, single.paid_tokens_p90, single.wall_s_p10, single.wall_s_p50, single.wall_s_p90, single.lock_wait_s_mean, single.retry_rate_pct,
        naive.paid_tokens_p10, naive.paid_tokens_p50, naive.paid_tokens_p90, naive.wall_s_p10, naive.wall_s_p50, naive.wall_s_p90, naive.lock_wait_s_mean, naive.retry_rate_pct,
        dag.paid_tokens_p10, dag.paid_tokens_p50, dag.paid_tokens_p90, dag.wall_s_p10, dag.wall_s_p50, dag.wall_s_p90, dag.lock_wait_s_mean, dag.retry_rate_pct,
    );
    println!("{}", out_json);

    if let Some(lp) = log_path {
        if let Some(parent) = std::path::Path::new(&lp).parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&lp) {
            let line = format!(
                "{{\"tasks\":{},\"conflicts\":{},\"units\":{},\"verdict\":\"{}\",\"single_p50_tok\":{},\"dag_p50_tok\":{},\"single_p50_s\":{:.1},\"dag_p50_s\":{:.1},\"runtime_ms\":{:.2}}}\n",
                tasks.len(), conflicts, units.len(), verdict, single.paid_tokens_p50, dag.paid_tokens_p50, single.wall_s_p50, dag.wall_s_p50, elapsed_ms
            );
            let _ = f.write_all(line.as_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_conflicting_file_edits_and_triggers_honesty_gate() {
        let json = r#"{"tasks":[
            {"id":"A","est_tokens":8000,"est_secs":20,"write_files":["server.mjs"],"needs_frontier":true},
            {"id":"B","est_tokens":8000,"est_secs":20,"write_files":["server.mjs"],"needs_frontier":true}
        ]}"#;
        let tasks = parse_tasks(json).unwrap();
        let (units, conflicts, waves) = build_units(&tasks).unwrap();
        assert_eq!(conflicts, 1);
        assert_eq!(units.len(), 1);
        let (single, _naive, dag) = simulate(&tasks, &units, conflicts, &waves, 1000);
        let (verdict, _) = decide_verdict(&single, &dag);
        assert_eq!(verdict, "SINGLE_AGENT_WINS");
    }

    #[test]
    fn disjoint_free_and_flash_tasks_win_in_dag() {
        let json = r#"{"tasks":[
            {"id":"Grants","est_tokens":28000,"est_secs":60,"read_files":["funding.md"],"write_files":["ops/funding-hub/out.md"],"non_pii":true},
            {"id":"Warsha","est_tokens":32000,"est_secs":75,"read_files":["mizan-demo.md"],"write_files":["ops/social-hub/warsha.md"],"non_pii":false},
            {"id":"LocalSim","est_tokens":0,"est_secs":2,"read_files":["ledger.jsonl"],"write_files":["bench.json"],"deterministic_local":true}
        ]}"#;
        let tasks = parse_tasks(json).unwrap();
        let (units, conflicts, waves) = build_units(&tasks).unwrap();
        assert_eq!(conflicts, 0);
        assert_eq!(units.len(), 3);
        let (single, _naive, dag) = simulate(&tasks, &units, conflicts, &waves, 2000);
        let (verdict, _) = decide_verdict(&single, &dag);
        assert_eq!(verdict, "MIZAN_DAG_WINS");
        assert!(dag.paid_tokens_p50 < single.paid_tokens_p50);
    }

    #[test]
    fn serializes_two_local_gpu_tasks_for_rtx2060() {
        let json = r#"{"tasks":[
            {"id":"SecAudit","est_tokens":10000,"est_secs":30,"write_files":["a.md"],"needs_local_gpu":true},
            {"id":"CodeGen","est_tokens":10000,"est_secs":30,"write_files":["b.md"],"needs_local_gpu":true}
        ]}"#;
        let tasks = parse_tasks(json).unwrap();
        let (units, conflicts, _waves) = build_units(&tasks).unwrap();
        assert_eq!(conflicts, 1);
        assert_eq!(units.len(), 1);
        assert_eq!(units[0].provider, "ollama-local-rtx2060-seq");
    }
}

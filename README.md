# The Campaign for North Africa (1979 SPI) — 1:1 Rust Engine & 10-LLM Playthrough

**[Explore the Live Interactive Campaign Replay & Logs at c4na.xyz →](https://c4na.xyz)**

A deterministic Rust simulation of Richard Berg's legendary 1979 SPI monster wargame **The Campaign for North Africa: The Desert War, 1940–43**, played end-to-end across all **111 Game-Turns (334 Operations Stages)** by **10 parallel local LLM commanders** (5 Axis + 5 Commonwealth) running `LFM3-1.7B-MIX-Q4_K_M` on a single GTX 1080 Ti.

---

## Highlights

- **Interactive Web Replay Studio (`https://c4na.xyz`):** Static Vercel-hosted war room rendering all **7,073 hexes** (Maps A–E + Malta), roads/rail/tracks/escarpments, 10 VP cities, supply dumps, NATO counters, air sortie arcs, combat bursts, clickable hex/stack inspection, VP timeline sparkline, and searchable logs across all **1,554 LLM commander dispatches** and **1,926 SPI combat/air/logistics events** (~500 KB compressed over the wire).
- **1:1 SPI 1979 Rules & Upstream Data:** Loads the full structured 1979 SPI dataset from [`basmith7/cna`](https://github.com/basmith7/cna) (CC0-1.0) with automated startup verification of the official September 1979 SPI Errata (`E-008`, `E-025`, `E-031`, `E-035` + `Map D2228|D2328` escarpment), `503/504` (`99.8%`) OA weapon-system resolution, real Barrage / Anti-Armour / Close Assault / Morale / Prisoners / Malta / Evaporation / Water / Italian Pasta (`§52.6`) mechanics, and **bit-exact seeded determinism**.
- **Full Fidelity Documentation & Candid Red-Team Audit:** Read **[`FAITHFULNESS.md`](./FAITHFULNESS.md)** for the complete SPI Case-by-Case breakdown, Before-vs-After red-team metrics, and transparent disclosure of operational abstractions.

---

## Archived Campaign Result (`runs/campaign-111t-llm-v2/`)

| Field | Result |
|---|---|
| Scenario | Campaign Game (`GT 1–111`, Sep 1940 – Jan 1943, Seed `19400913`) |
| LLM Backend | 10 parallel `LFM3-1.7B-MIX-Q4_K_M` commanders (CUDA 12.8, `91.9 tok/s`, `1261.7s`) |
| Structured Directives | `1,554 / 1,554` (`100.0%` strict JSON Schema valid, `0` fallbacks) |
| Final Outcome (`§64.76`) | **Axis Smashing Victory — Axis 307 vs. CW 18 (`17.06:1`)** |
| Physically Occupied VP Cities | Axis: Tobruk (`200`), Benghazi (`75`), Derna (`25`) · CW: Sollum (`10`) · 6 empty cities (`0`) |
| Combat Telemetry | `48` Barrage hits · `350` KO tanks (`38` wrecks recovered) · `368` POWs · `1,404` air sorties |
| Logistics Telemetry | `1,600,570t` Axis convoy delivered / `406,430t` sunk (`20.3%`) · Malta budgets `[56, 25, 12, 12]` · `9,671w` Italian pasta water |

---

## Repository Structure

```text
├── public/                     # Static Vercel website for c4na.xyz
│   ├── index.html              # Interactive 7,073-hex Replay Studio, Log Explorer & Audit view
│   ├── og-map.png              # 1200×630 Open Graph / Twitter Card map thumbnail
│   └── data/                   # Pre-exported compact map + campaign-111t-llm-v2 replay assets
├── runs/campaign-111t-llm-v2/  # Unmodified raw archival logs (meta.json, events/chatter/snapshots.jsonl)
├── crates/
│   ├── cna-data/               # Upstream JSON loader, OA weapon resolver, SPI Sept 1979 errata validator
│   ├── cna-core/               # Pure deterministic 1:1 SPI rules engine (BTreeMap/ChaCha8Rng, millipoints)
│   ├── cna-solvers/            # Half-CP A* pathfinding, supply/construction, air & combat tactical solvers
│   ├── cna-agents/             # 10-commander parallel LLM harness, grounded briefings & strict JSON schemas
│   └── cna-sim/                # CLI runner (`run`), local Replay Studio (`replay`), static exporter (`export-web`)
├── data/cna-upstream/          # Git submodule: basmith7/cna (1979 SPI data, errata, rules & rulings)
├── FAITHFULNESS.md             # Deep-dive SPI rules fidelity documentation & candid red-team audit
├── ARCHITECTURE.md             # Original Rust engine & hardware architecture notes
├── vercel.json                 # Static deployment config for c4na.xyz
└── run.sh                      # Convenience script for CUDA llama-server + headless runs + replay
```

---

## Quick Start

### 1. Deploy / Preview the Website (`c4na.xyz`)
Import this repository directly into Vercel — `vercel.json` serves `public/` with zero build step required. To preview locally:

```bash
python3 -m http.server 8080 --directory public
# Open http://127.0.0.1:8080
```

### 2. Build & Verify the Rust Simulation Engine
```bash
git clone --recursive https://github.com/elstongun/campaign.git
cd campaign
cargo test --workspace
cargo build --release
```

### 3. Run a Campaign & Re-Export Web Assets
```bash
# Pure-Rust deterministic 111-turn run (~2.9 seconds)
./run.sh run-fast 111 my-fast-run

# 10-LLM 111-turn run (requires local llama-server + GGUF model in models/)
./run.sh run 111 my-llm-run

# Re-export compact static JSON assets into public/data/
./target/release/cna-sim export-web --runs-dir runs --out public/data

# Or launch the local Rust Replay Studio directly on http://127.0.0.1:3000
./run.sh replay
```

*(Note: Local quantized model weights in `models/` and `llama.cpp` binaries in `tools/` are excluded via `.gitignore`. Pure-Rust `--heuristic-only` runs with `--seed 19400913` are 100% bit-for-bit reproducible; re-running live 10-LLM inference with `LFM3-1.7B-MIX-Q4_K_M.gguf` uses `temperature: 0.2` across GPU backends and produces a fresh valid playthrough, while the exact archived `campaign-111t-llm-v2` raw logs are committed in `runs/campaign-111t-llm-v2/`.)*

---

## Attribution & Licensing

- Structured 1979 SPI map, OA, table, scenario, and errata data comes from [`basmith7/cna`](https://github.com/basmith7/cna) (`data/` licensed **CC0-1.0**; `rules/` and `rulings/` licensed **CC-BY-SA-4.0**, incorporating NJHarman's CNA rulings).
- *The Campaign for North Africa* (1979) was designed by Richard Berg and originally published by Simulations Publications, Inc. (SPI). This project is an independent open-source software simulation and historical rules research artifact.

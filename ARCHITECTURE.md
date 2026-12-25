# The Campaign for North Africa (CNA) — 1:1 Rust Simulation & Multi-Agent Playthrough Architecture

## 1. Project Vision & Goals

Build a **1:1 rules-accurate, deterministic simulation** of SPI's *The Campaign for North Africa: The Desert War, 1940–43* (1978/1979, Richard Berg) written **exclusively in Rust**, and run a **full 111-turn campaign playthrough** driven by fast, quantized local LLM agents mirroring the game's original 10-player (5 commanders per side) command hierarchy.

### Core Design Principles
1. **100% Rust, Zero Runtime Overhead:** Engine, data validators, logistics/pathfinding solvers, agent orchestrator, checkpointing, and replay tooling all live in a single Cargo workspace.
2. **Engine Owns All Rules & Math:** Agents never track water evaporation, British 7% vs. Axis 3% fuel loss, pasta rations, breakdown points, or CRT lookups. The Rust engine enforces every rule and exposes only legal actions and compact structured briefings.
3. **Traceable 1:1 Fidelity:** Every mechanic cites its original SPI Case number (e.g., `SPI 8.37`, `SPI 49.31`). Because SPI never completed full playtesting before shipping, every ambiguity or contradiction in the 1979 text is resolved through an explicit, versioned `Ruling` table rather than silent assumptions.
4. **Deterministic & Resumable:** Seeded PRNG (`ChaCha8Rng`), event-sourced action logs, and compressed snapshots at every Operations Stage (OpStage) allow bit-exact replays, debugging, and resuming multi-hour agent runs without losing progress.
5. **Tuned for This Workstation:** Designed to run the entire 111-turn campaign locally in hours (not 1,500 hours) on a single **GTX 1080 Ti (11 GB VRAM)** + **16 GB RAM** host.

---

## 2. Target Hardware & Local Toolchain

Verified on this machine:
- **CPU:** AMD Ryzen 7 2700X (8 cores / 16 threads)
- **RAM:** 16 GB DDR4 (~5.6 GB free under normal desktop load)
- **GPU:** NVIDIA GeForce GTX 1080 Ti (**11 GB GDDR5X VRAM**, ~484 GB/s memory bandwidth, Pascal `sm_61`, NVIDIA driver `580.196.07`)
- **Storage:** 416 GB free NVMe
- **Rust Toolchain:** `rustc 1.98.0` / `cargo 1.98.0` (already installed)

### Hardware-Specific Constraints That Shape the Architecture
- **VRAM fits everything; System RAM is tight (16 GB):** Models must stay **100% VRAM-resident inside 11 GB** (leaving ~1.5–3 GB for KV cache and parallel slots). Avoid large CPU-offloaded MoE setups that assume 24–32 GB of host RAM.
- **Pascal (`sm_61`) has high memory bandwidth but no Tensor Cores:** Token generation (`tg`) is fast, while prompt prefill (`pp`) is slower than RTX-era GPUs. Therefore:
  - Keep agent state briefings compact (**~800–1,800 tokens**).
  - Maximize **KV prefix caching** (`llama-server` slot reuse) with static system prompts per commander role.
  - Use **`llama.cpp` built with CUDA `sm_61` support or its Vulkan backend** (since some newer prebuilt CUDA 13 binaries drop Pascal).

---

## 3. Authentic Rules, Data Sources & Validation Pipeline

### Primary Ground-Truth Sources
1. **Original 1979 SPI Booklets (Scans):** Hosted at `spigames.net/rules_downloads.htm` — Land Game Rules (`CNA_LandGameRules.pdf`), Air & Logistics Rules, Scenarios, Common/Axis/Commonwealth Charts & Tables, Log Sheets, Counters, and Maps.
2. **Official September 1979 SPI Errata:** `spigames.net/db_pages/ERR_CampaignforNorthAfrica.pdf` plus community errata at `wargameacademy.org/CNA/CNA_errata.html`.
3. **VASSAL Reference Module (`CNA.vmod`, v1.0):** Full SPI map, SVG counters, Organization & Arrival (OA) charts, scenarios, and September 1979 errata applied.
4. **Structured Machine-Readable Bootstrap (`basmith7/cna`):** Open-source Living Rules project (`basmith.net/cna`, GitHub `basmith7/cna`) whose `data/` directory (CC0-1.0) already provides structured JSON with schemas and provenance:
   - `data/map/` — All 5 map sheets + Malta hex terrain, hexside features (roads, tracks, escarpments, wadis, ports), and named locations (extracted from VASSAL and verified against archive.org SPI map scans).
   - `data/tables/` — CRTs, barrage tables, terrain effects, weather, breakdown, evaporation, unit & weapon characteristics.
   - `data/oa/` — Organization & Arrival sheets and reinforcement schedules.
   - `data/scenarios/` — Scenario setups from short introductory scenarios up to the 111-turn full campaign.
   - `data/errata/`, `data/schema/`, and `data/spi-cases.json` — Errata mappings, JSON schemas, and SPI case index.

### Authenticity Validation Protocol (`cna-data verify`)
Before trusting any ingested JSON for 1:1 play, `cna-data` runs a strict verification pass:
- **Schema & Referential Integrity:** Every scenario unit ID exists in `oa/` and `tables/`; every hex coordinate exists on Maps A–E; every hexside feature is symmetric across adjacent hexes (e.g., verifying Sept 1979 errata `Map D hexside 2228/2328 escarpment`).
- **Errata Spot-Check Suite:** Automated assertions against specific known September 1979 SPI errata items (e.g., Sirte/Cirene/Marmarica Italian OA sheets present, Gladiator fuel consumption = `1`, PzIIIE stats = `25 1 - 4 - 3 4/4 3 0`, 7.62cm Pak(R) CPA = `15`, Marder CPA = `25`, Bf.109E no `"D"` capability, A9 Cruiser BAR = `1`).
- **Provenance Lockfile:** Pin exact source commit/hashes and compile validated JSON into a fast binary artifact (`cna.bin` via `bincode`/`rkyv`) so simulation startup takes milliseconds.

---

## 4. Rust Cargo Workspace Architecture

```text
africa/
├── Cargo.toml                  # Workspace root (edition = "2024", LTO/release profile)
├── ARCHITECTURE.md
├── data/                       # Pinned & validated CNA JSON data + rulings.toml
├── crates/
│   ├── cna-data/               # Schemas, JSON loader, SPI errata validator, binary compiler
│   ├── cna-core/               # Pure 1:1 deterministic rules engine (zero I/O)
│   ├── cna-solvers/            # Supply max-flow, hex A* pathfinding, tactical micro-solvers
│   ├── cna-agents/             # 10-commander LLM harness, GBNF/JSON schemas, llama-server client
│   ├── cna-sim/                # CLI runner, campaign loop, checkpoints, fuzz/bench harness
│   └── cna-viz/                # (Later phase) TUI (ratatui) / Web replay viewer
└── tests/
    └── scenarios/              # End-to-end deterministic scenario & SPI case regression tests
```

### Key Rust Engineering Choices
- **Strongly-Typed Dense Indices (`u16`/`u32` Newtypes):** `HexId`, `UnitId`, `FormationId`, `DumpId`, `AircraftId`, `ConvoyId`, `PortId`. Store entities in dense `Vec` / `SlotMap` arenas for cache-friendly iteration and O(1) cloning for solver lookahead.
- **Exact Fixed-Point Arithmetic for Logistics:** Use integer millipoints (e.g., `SupplyQty(i64)` where `1000 = 1.000` store/water/fuel point) instead of `f32`/`f64` so 3% / 7% evaporation, spillage, and pasta-water deductions are 100% deterministic and auditable across platforms.
- **Hex Grid Representation:** Precompute a flat array of hexes with direct `[Option<HexId>; 6]` neighbor tables and bitpacked terrain/hexside flags (`u64`) for nanosecond movement-cost and ZOC queries.
- **Pure State Transition API (`cna-core`):**
  ```rust
  pub fn apply_action(
      state: &mut GameState,
      rules: &CompiledRules,
      action: Action,
  ) -> Result<Vec<GameEvent>, RuleViolation>
  ```
  `cna-core` has **no network, no filesystem, and no system clock**. All randomness flows through `state.rng: ChaCha8Rng`.

---

## 5. The 1:1 Rules Engine State Machine (`cna-core`)

Each of the **111 Game-Turns** (1 week each) advances through an explicit, type-checked phase state machine (`Phase` enum). Illegal out-of-phase actions are rejected at the engine boundary.

### High-Level Game-Turn Flow
1. **Strategic & Naval/Convoy Phase (Start of Turn):**
   - Strategic air mission planning & **Malta Raid** resolution (`Air §33–47`)
   - **Axis Convoy** planning, shipping lane allocation, and Commonwealth naval/air convoy raids
   - **Commonwealth Fleet** deployment & **Ship Repair**
   - **Weather Determination** (directly modifies evaporation, air ops, movement, breakdowns)
   - **Initiative Determination** (sets turn order / OpStage initiative)
2. **Logistics & Maintenance Phase (`Logistics §48–58`):**
   - Cargo transport between African ports & bringing convoys ashore
   - Supply dump rearrangement & truck pool loading/unloading
   - **Stores, Fuel, and Water Distribution & Consumption** (including **Italian pasta-water surcharge**)
   - **Evaporation & Spillage** (3% standard fuel loss vs. **7% Commonwealth 50-gallon drum fuel loss**; weather-scaled water evaporation across all dumps and units)
   - **Attrition** for units short of water/stores
   - Unit reorganization, **Construction**, **Training**, and **Breakdown Repair** starts
3. **Three Operations Stages (OpStages 1, 2, 3 — repeated per turn):**
   For each OpStage (active side, with opponent reactions):
   - **Tactical Air Sub-Phase:** Fuel check → mission assignment → air-to-air combat → flak → mission execution → return to base → aircraft maintenance
   - **Reserve Placement**
   - **Land Movement & Reaction (`Land §6–10`):**
     - Capability Point Allowance (**CPA**) tracking, Cohesion, Stacking Point limits, ZOC/Holding Off
     - Fuel expenditure and **Breakdown Points** vs. terrain & weather
     - **Enemy Reaction** movement & Breaking Off
     - Motorized/Truck movement & Rail movement
   - **Land Combat (`Land §11–18`):**
     - Forward vs. Back tank/gun deployment designation
     - **Barrage** (artillery plotting & resolution, facility barrage)
     - **Retreat Before Assault**
     - **Secret / Simultaneous Role Assignment:** Anti-Armor vs. Close-Assault
     - Anti-Armor fire → Ammunition adjustment → Destroyed tank markers & TOE record updates
     - Probes & Close Assaults → Post-combat cohesion/retreat/advance
   - **End-of-OpStage:** Release reserves, rear truck movement, patrol resolution, start breakdown repairs.

### Handling Unplaytested Ambiguities
Every known rules gap is encoded in `data/rulings.toml` as a `RulingId` (mapped to `basmith7/cna/rulings/`), selectable via `RuleConfig`. This lets us prove exact compliance with SPI's printed text while documenting every ruling needed to make 111 turns complete cleanly.

---

## 6. Deterministic Operational Solvers (`cna-solvers`)

Tiny LLMs fail if asked to move 400 individual counters across 10,000+ hexes or solve truck-routing math manually. `cna-solvers` translates **high-level commander directives** into **100% legal micro-actions** inside `cna-core`:

1. **Logistics Network Flow Solver (`supply_flow.rs`):**
   - Models ports, supply dumps, railheads, truck pools, and frontline formations as a directed capacity graph.
   - Takes the Logistics Commander's **priority weights** (e.g., *7th Armoured Div = CRITICAL, Airfield B = HIGH, Rear Dump = LOW*) and solves a fast min-cost max-flow / priority-allocation pass to generate legal truck loads, dump transfers, and water/fuel/ammo distribution actions.
2. **CPA-Aware Hex Pathfinding (`pathfind.rs`):**
   - Multi-goal A* / Dijkstra over the precomputed hex graph respecting terrain CPA costs, escarpment hexsides, roads/tracks, ZOC, stacking limits, fuel burn, and breakdown risk budgets.
   - Translates Front-line Commander **formation orders** (`AdvanceTo(hex)`, `HoldLine(sector)`, `Screen`, `RetreatTo(line)`, `Reserve`) into exact per-counter step sequences.
3. **Tactical Combat Allocator (`combat_alloc.rs`):**
   - Given a Front-line Commander's tactical posture (`Aggressive`, `Attritional`, `Delay`, `ConserveAmmo`), computes legal artillery barrage targets, forward/back gun splits, anti-armor vs. close-assault allocations, and retreat-before-assault thresholds using the exact CRT/Anti-Armor tables from `cna-core`.
4. **Air Mission Planner (`air_plan.rs`):**
   - Given Air Commander mission priorities (Malta suppression, convoy interdiction, fighter sweep, close air support), selects fueled/maintained squadrons within range and generates legal sortie assignments.

*Crucial property:* Every action emitted by `cna-solvers` still goes through `cna-core::apply_action()`—the solvers have zero special privileges and cannot cheat the rules.

---

## 7. Multi-Agent Command Architecture (`cna-agents`)

Mirrors CNA's recommended **5-commander team per side** (10 logical agents total, sharing a single loaded local model on GPU with role-specific system prompts):

| Role | Decision Cadence | Inputs (Compact Briefing) | Structured JSON Outputs |
| --- | --- | --- | --- |
| **Commander-in-Chief (C-in-C)** | 1× per Game-Turn | Theater map digest, VP status, overall fuel/water runway, subordinate memos | Theater strategy, priority targets, fuel/shipping split across Air vs. Front vs. Rear |
| **Logistics Commander** | 1× per Game-Turn | Port capacities, dump levels, evaporation forecast, truck pool health, C-in-C weights | Convoy cargo mix, dump build/evac orders, formation supply priority weights |
| **Rear Area Commander** | 1× per Game-Turn | Damaged units/ports/ships, reinforcement queue, construction/training backlog | Repair/construction/training queue, reserve release to Front-line |
| **Air Commander** | 1× per Turn + 3× OpStages | Squadron readiness, fuel reserves, Malta/convoy threat, frontline requests | Strategic (Malta/Convoy) & tactical air priority allocations |
| **Front-line Commander** | 3× per Turn (each OpStage) + Reactions | Active-sector force ratios, supply status, terrain chokepoints, enemy sightings | Formation movement objectives, reaction triggers, combat posture & barrage focus |

### Reliability & Speed Techniques in `cna-agents`
- **Grammar-Constrained Decoding (JSON Schema / GBNF):** Every `llama-server` call passes a strict `response_format` JSON schema generated directly from Rust structs (`schemars`). Tiny models **cannot** hallucinate invalid JSON, missing fields, or non-existent formation IDs.
- **Sector-Summarized Briefings:** Instead of dumping 1,800 counters into context, a deterministic Rust `BriefingCompiler` aggregates the board into ~8–12 named operational sectors (e.g., *Tobruk Perimeter*, *Halfaya Pass*, *Sidi Barrani*, *Benghazi Port*) plus exact numerical alerts (e.g., `63rd Cirene Div: 1.4 turns water remaining`).
- **Short Inter-Commander Memos:** Each commander appends a 1–2 sentence memo to a bounded per-turn team bulletin so C-in-C / Logistics / Air / Front-line actually coordinate (and disagree over scarce fuel!).
- **Prefix-Cache Friendly Prompts:** Static role instructions + schema rules stay byte-identical at the start of every prompt so `llama-server` caches the KV prefix across turns, slashing Pascal prefill latency.
- **Zero-Cost Fallback Safety Net:** If an agent ever times out or emits a semantically infeasible directive, the deterministic solver executes a sensible default doctrine and logs the event—guaranteeing a 111-turn run never stalls overnight.

---

## 8. Local Quantized Model Selection (Hugging Face & X/Twitter 2026 Research)

Research across Hugging Face and X/Twitter benchmarks (late 2026) highlights four standout classes of quantized/optimized models that fit cleanly inside **11 GB VRAM** on the GTX 1080 Ti without spilling into the 16 GB system RAM:

### Top Candidates (Ranked for GTX 1080 Ti 11 GB VRAM + 16 GB RAM)

| Model & Quant (Hugging Face) | Architecture / Optimization | Weight Size (VRAM w/ KV) | Est. Speed on 1080 Ti | Pros & Role Fit |
| --- | --- | --- | --- | --- |
| **`Xylolabs/LFM3-1.7B-GGUF`** (`MIX-Q4_K_M`) | LiquidAI tri-hybrid (13 gated conv + 5 SWA + 6 global attn), **agent/tool-calling post-trained** | ~1.09 GB (~1.6–2.0 GB total) | **~150–170 tok/s** decode, **~1,500+ tok/s** prefill | **Speed King.** Blazing fast even on older GPUs (150 tok/s measured on 2019 RX 5700 XT). Ideal for rapid full-campaign sweeps, testing, and routine OpStage calls. |
| **`prism-ml/Ternary-Bonsai-2-4B-gguf`** (`Q2_0` or `PQ2_0-MTP-Q8_0`) | Ternary `{-1, 0, +1}` Qwen3.5-4B (3:1 linear/full attn) + **built-in MTP draft head** | ~1.15–1.27 GB (~2.0 GB total) | **~100–140+ tok/s** (higher w/ MTP) | Tiny footprint, massive 262K hybrid-attention window, runs on upstream `llama.cpp` (`Q2_0`) or PrismML fork (`PQ2_0` + MTP). |
| **`unsloth/Qwen3.5-4B-GGUF`** (`Q4_K_M` / `IQ4_XS`) | Qwen3.5 3:1 hybrid attention (tiny KV cache: ~1 GB at 32K) | ~2.7 GB (~3.8 GB total) | **~80–95 tok/s** | **Best Balanced Workhorse.** Strong reasoning + structured JSON reliability while easily supporting 2–4 parallel `llama-server` slots in 11 GB VRAM. |
| **`prism-ml/Ternary-Bonsai-2-9B`** (`PQ2_0` / `Q2_0`) | Ternary 9B derived from Qwen3.5-9B | ~2.4–2.6 GB (~3.3 GB total) | **~50–60 tok/s** | 9B intelligence in 2.5 GB VRAM (measured 47.6 tok/s + 5/5 tool-call pass on RX 5700 XT). |
| **`unsloth/Qwen3.5-9B-MTP-GGUF`** (`Q4_K_M` / `IQ4_NL`) | 9B hybrid attention + **MTP speculative draft head** | ~5.4–5.7 GB (~7.0 GB total) | **~45–65 tok/s** (boosted by MTP) | **Best Quality-First Dense Option.** Highest strategic planning quality that still leaves ~4 GB VRAM headroom. (Reference: `Qwen3-8B Q5_K_M` measured 36.8 tok/s on a real GTX 1080 Ti.) |
| **`unsloth/gemma-4-E4B-it-GGUF`** (`IQ4_XS` / `UD-Q4_K_XL`) | Gemma 4 E4B + **MTP draft included** | ~4.7–5.1 GB (~6.2 GB total) | **~60–80 tok/s** | Strong alternative to Qwen3.5-4B/9B with native MTP support. |
| **`Anjielon/Thor-T-35B-A3B`** (`XS` 8.04 GB / `S` 8.82 GB) or **`Inkling-2-Mini` (`IQ2_S` 8.05 GB)** | **Ternary / GSQ-RCO MoE** (26B–35B total, only 3B–4B active/token + ternary MTP) | ~8.0–8.8 GB (~9.8–10.5 GB w/ `q4_0` KV) | **~55–80 tok/s** | **Experimental "Big-Brain" MoE.** Fits 100% in 11 GB VRAM with `q4_0` KV cache (`Thor-T` requires `Anjielon/llama.cpp` fork; `Inkling-2-Mini` runs on stock `llama.cpp` b12611+). |

*Why we skip `Qwen4-35B-A3B` (2.6bpw Ora / GSQ-RCO, 11.9 GB) for now:* Despite viral X/Twitter benchmarks (~85–265 tok/s on RTX 3060/4060), its 11.9 GB trunk + CPU-pinned PLE Engram table relies on 24–32 GB system RAM + fast NVMe streaming; on 16 GB system RAM it risks swap thrashing.

### Recommended Default Model Strategy
1. **Dev & Fast Campaign Sweeps:** `LFM3-1.7B` (`MIX-Q4_K_M`) or `Qwen3.5-4B` (`Q4_K_M`) — **~2 to 5 hours** for a full 111-turn playthrough.
2. **Flagship "Smart" 111-Turn Playthrough:** `Qwen3.5-9B` (`IQ4_NL` / `Q4_K_M` with `--spec-type draft-mtp`) or `Ternary-Bonsai-2-9B` (`PQ2_0`) — **~6 to 9 hours** (single overnight run).
3. **Single-Model Server Policy:** Keep **one** model loaded in `llama-server` at a time (all 10 commanders call the same endpoint with different system prompts) to avoid VRAM load/unload stalls, using `-np 2` (or `-np 4` on 1.7B–4B models) + `--cache-type-k q8_0 --cache-type-v q8_0` (or `q4_0` for larger models) and `-fa on` (if supported on backend).

### Example `llama-server` Launch Profile (GTX 1080 Ti)
```bash
# Fast balanced profile (Qwen3.5-4B Q4_K_M, 2 parallel slots, prefix caching)
llama-server \
  -m models/Qwen3.5-4B-Q4_K_M.gguf \
  -ngl 99 \
  -c 16384 \
  -np 2 \
  --cache-type-k q8_0 --cache-type-v q8_0 \
  --slot-save-path ./kv-cache \
  --port 8080

# Ultra-fast sweep profile (LFM3-1.7B MIX-Q4_K_M, 4 parallel slots)
llama-server \
  -m models/LFM3-1.7B-MIX-Q4_K_M.gguf \
  -ngl 99 \
  -c 16384 \
  -np 4 \
  --port 8080
```

---

## 9. Phased Implementation Roadmap

### Phase 0 — Workspace & Ground-Truth Data Ingestion
- Initialize Cargo workspace (`cna-data`, `cna-core`, `cna-solvers`, `cna-agents`, `cna-sim`).
- Pull `basmith7/cna/data/` (CC0 JSON) into `data/` and build `cna-data` typed deserializers.
- Write `cna-data verify` to cross-check hex map symmetry, OA sheets, CRT tables, and September 1979 SPI errata against the `spigames.net` PDFs and VASSAL module.
- Output compiled binary dataset (`cna.bin`) and document initial `data/rulings.toml`.

### Phase 1 — Land Game Core (`cna-core`) + Introductory Scenario
- Implement Hex Graph, Unit/Formation/TOE state, CPA, Cohesion, Stacking, ZOC, Movement, Reaction, Barrage, Retreat Before Assault, Anti-Armor, and Close Assault (`Land §5–18`).
- Write SPI case-tagged unit tests for every rule section.
- Load and run the shortest introductory scenario (**Graziani's Italian Offensive, Sept 1940** or **Operation Brevity**) end-to-end with random/heuristic bots.

### Phase 2 — Logistics Game (`§48–58`) + Supply Solvers (`cna-solvers`)
- Implement Stores, Fuel, Water, Ammo, Truck Pools, Supply Dumps, Ports, Rail, Convoys, Evaporation (3% vs. 7% British drums), Weather effects, Italian Pasta-Water Rule, Attrition, Construction, Training, and Breakdown Repair.
- Implement `cna-solvers` min-cost supply flow solver, CPA-aware A* pathfinder, and tactical combat allocator.
- Run a **100% deterministic Rust bot vs. bot 111-turn stress test** (completing in seconds!) to catch panics, infinite loops, supply deadlocks, and unplaytested late-game rule edge cases.

### Phase 3 — Air & Naval Game (`§33–47`)
- Implement Airfields, Squadrons, Aircraft Characteristics, Fuel/Maintenance, Malta Raids, Convoy Interdiction, Commonwealth Fleet & Ship Repair, Air-to-Air Combat, Flak, and Tactical Ground Support.
- Extend the deterministic 111-turn stress test to cover all 3 games (Land + Logistics + Air) together.

### Phase 4 — Multi-Agent Harness (`cna-agents`) & Local LLM Benchmarking
- Implement `llama-server` async Rust client (`tokio` + `reqwest`) with JSON-schema constrained decoding (`schemars`).
- Build the `BriefingCompiler`, 5-role commander prompts (Axis & Commonwealth), inter-commander memo bus, and directive-to-solver bridge.
- Benchmark `LFM3-1.7B`, `Qwen3.5-4B`, `Ternary-Bonsai-2-4B/9B`, and `Qwen3.5-9B` on this GTX 1080 Ti over a 6-turn mini-campaign to measure real `pp`/`tg` speeds, JSON adherence, and strategic quality.

### Phase 5 — Full 111-Turn Tiny-Agent Campaign & Replay Viewer (`cna-sim`, `cna-viz`)
- Execute a full **111-turn Campaign Game** with automatic per-OpStage checkpointing and full JSONL telemetry (unit losses, water/fuel burned, evaporation totals, Malta raids, commander memos, hex control timeline).
- Build `cna-viz` (Rust `ratatui` TUI or Rust/WASM hex map viewer) to scrub through the entire 3-year desert war turn-by-turn and inspect commander decisions.

---

## 10. Verification & Observability Strategy

1. **SPI Case Regression Suite:** Every implemented rule gets a dedicated test naming its SPI case (e.g., `test_spi_49_31_british_7pct_fuel_evap`, `test_spi_italian_pasta_water`).
2. **State Invariant Checker (`debug_assert_invariants`):** Run after every phase transition in dev/fuzz builds:
   - Conservation of supplies (no negative dumps/trucks, no magic water/fuel creation outside convoys/wells/oases).
   - Stacking limits respected, no duplicate unit IDs on the board, every active unit references a valid hex and formation.
3. **Fast-Forward Fuzzing Before GPU Runs:** Because `cna-core` + `cna-solvers` are pure Rust, we can simulate **100+ full 111-turn heuristic campaigns in minutes** to harden every rule edge case before spending GPU hours on LLM agents.
4. **Full Audit Trail:** Every campaign produces:
   - `events.jsonl.zst` — every rule event, die roll, CRT lookup, and supply deduction.
   - `agent_transcripts.jsonl.zst` — every commander briefing, memo, prompt/response token count, latency, and issued JSON directive.
   - `checkpoints/turn_XXX_op_Y.bin.zst` — instant resume from any point in the war.

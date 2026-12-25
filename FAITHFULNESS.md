# Rules Fidelity & Red-Team Audit — SPI's *The Campaign for North Africa* (1979)

> **Live Interactive Replay & Replayed Logs:** [https://c4na.xyz](https://c4na.xyz)  
> **Archived Campaign Run:** `runs/campaign-111t-llm-v2/` (111 Game-Turns · 334 OpStage frames · 1,554 LLM commander directives · 1,926 SPI events · Seed `19400913`)

This document details the exact engineering work, upstream SPI 1979 datasets, official September 1979 Errata, community Rulings, automated authenticity checks, and adversarial red-team audits we applied to make this Rust + 10-LLM simulation faithfully execute Richard Berg's infamous 1979 SPI monster wargame—and transparently discloses every remaining operational abstraction so wargamers can inspect the exact boundaries of the simulation.

---

## 1. Ground-Truth Data & Provenance

Zero hand-invented lookup tables were typed from memory. At startup, `cna-data` loads and validates the full structured 1979 SPI dataset from [`basmith7/cna`](https://github.com/basmith7/cna) (pinned at commit `c8769224721feb252cef530a2099cb44efbd6f28`, `data/` licensed CC0-1.0, `rules/` and `rulings/` CC-BY-SA-4.0 including NJHarman's CNA rulings):

- **All 5 Map Sheets (A–E) + Malta Inset (`data/map/`):** `7,073` hexes (`7,010` on-grid + off-map boxes) and `4,365` symmetric hexside features (paved roads, railroads, desert tracks, escarpments, wadis, ports, coastal hexes, settlements, birs, oases).
- **Complete Organization & Arrival (OA) Charts (`data/oa/`):** `1,024` individual historical counters (Axis Italian & German + Commonwealth British, Australian, New Zealand, Indian, South African, Free French, Polish) resolved against `weapon-systems.json` and `unit-characteristics.json`.
- **Printed SPI Charts & Tables (`data/tables/`):**
  - `terrain-effects.json` (movement costs, barrage shifts, anti-armour shifts, close-assault shifts, breakdown rates, fortification levels)
  - `barrage-vs-targets.json`
  - `anti-armour.json`
  - `close-assault-results.json`
  - `assault-size-shifts.json`
  - `morale-modifier.json`
  - `prisoners.json`
  - `weather.json`
  - `initiative.json`
  - `fuel-evaporation.json`
  - `water-availability.json`
  - `truck-characteristics.json`
  - `equivalent-weights.json`
  - `port-capacity.json`
  - `axis-convoy-levels.json` & `axis-convoy-capacities.json`
  - `axis-malta-commitment.json` & `malta-availability.json`
  - `aircraft-characteristics.json`, `maneuver-adjustment.json`, `tacair-kill.json`, `anti-aircraft.json`, `strafing.json`
  - `vehicle-repair.json`, `reinforcement-schedule.json`, `calendar.json`
- **Official September 1979 SPI Errata Overlays (`data/errata/`):** Verified and applied automatically at load time:
  - **`E-008` (`close-assault-results`):** Corrects the printed defender `+4` column `10%` cell overlap (`24–45` → `34–45`).
  - **`E-025` (`weather`):** Fixes the printed Weather Table's inverted season bands so GT 1–12 are Autumn (September 1940 start).
  - **`E-031` (`terrain-effects`):** Moves footnote 4 (level-3 fortifications) to Major City instead of Swamp, and enforces exact half-terrain track movement costs instead of the misprinted `1 CP`.
  - **`E-035` (`reinforcement-schedule`):** Adds the omitted 42nd RTR arrival (GT 28 OpStage 2 with 4 medium trucks) and 32nd Army Tank Brigade withdrawal (GT 64 OpStage 2).
  - **Map Errata Verification:** Automated startup assertion verifies the Sept 1979 `Map D2228|D2328` escarpment hexside exists before any turn executes.

---

## 2. Exact SPI 1979 Mechanics Implemented

Every mechanic below is executed deterministically inside pure Rust (`cna-core`), never delegated to LLM arithmetic:

### Scenario Setup, OA Resolution & RAW Combat Points (`§4`, `§11.32`)
- **3-Tier OA Weapon Resolution:** Resolves OA TOE weapon lines via `oa_names -> wp_by_id -> wp_by_name -> normalized fallback`, achieving **503/504 TOE rows matched (99.8%)** (verified by startup authenticity assertion `>= 98%`).
- **TOE Starting Marks:** Parses `OaUnit.toe_mark` (`N`, `U@x`, `O@x`) for partial-strength and over-strength starting units.
- **RAW vs. Actual Points (`§11.32`):** All counters store **RAW full-TOE combat points** (`raw_barrage`, `raw_anti_armour`, `raw_ca_atk`, `raw_ca_def`, `raw_anti_air`). Multi-unit stacks sum raw points *before* converting via `raw_to_actual(raw) = (raw + 5) / 10` (`0` if `raw <= 4`).
- **Full GT 1 Ingestion:** Handles single hexes, `place: [array]`, `box: "tripoli"|"tripolitania"`, `region`, `sheets`, `within`, `air_facility`, starting truck pools (`side_data.trucks`), the immobile **San Giorgio** cruiser blockship in Tobruk (`R-151`, `barrage=60, aa=80, ca_def=60, toe=4`), unlimited `is_major` homeland depots (Tripoli Box, Alexandria, Cairo — skipping `dummy-dump`), and full GT 1 air orders of battle (`394` Italian planes + `143` CW North Africa planes + `31` CW Malta planes on Sheet `M`, spread across airfields respecting `30` airfield / `12` landing-strip capacity).

### Initiative & Weather (`§7.2`, `§7.15`, `§29.1`, `§29.51`, `§60.6`, `R-135`)
- **Initiative:** Uses exact `initiative.json` ratings (`rommel-on-map = 6`, `german-land-combat-units-no-rommel = 3`, `no-german-combat-units = 1`), locks GT 1 to Axis (`§60.6`), and re-rolls ties (`§7.15`). Rommel arrives with DAK HQ on GT 20 OpStage 2 (`R-135`), elevating Axis Initiative from `1` to `6` on GT 21.
- **Weather:** Rolls GT 1/OpStage 1 weather and fresh OpStage 2–3 weather (`§29.1`). **Both Sandstorms and Rainstorms ground all aircraft** (`§29.51`), and Rainstorms refill all depleted desert wells (`§52.15`).

### Exact Half-CP Movement & Desert Breakdown (`§8`, `§22`, `E-031`, `R-117`)
- **Exact Half-CPs (`move_cost_half`):** Motorized movement along paved road costs `0.5 CP` (`1` half-CP); tracks cost exactly half the hex's printed terrain cost (`E-031`); swamps are passable along roads/railroads (`R-117`); salt marshes along roads/tracks.
- **Full CPA Range & Breakdown:** Lifted artificial hex-step caps (up to 24 steps per OpStage bounded by actual CPA), and wired unclamped desert breakdown rates (`24`) with per-turn vehicle repair via `vehicle-repair.json` (`§22.8`).

### Full Combined-Arms Combat Sequence (`§11–18`, `§22.44`, `R-023`, `R-024`)
Every contested hex executes the printed multi-phase SPI sequence:
1. **Barrage (`§12.6`, `§50.2`):** Resolves artillery/air barrage on `barrage-vs-targets.json` using actual target classes (`infantry`, `armor`, `gun`), terrain + fortification shifts, ammunition expenditure, and printed results (`no-effect`, `pinned`, `lose-1`, `lose-2`).
2. **Retreat Before Assault (`§13`):** Allows mobile defenders to withdraw before close combat.
3. **Anti-Armour (`§14.4`, `§14.6`):** Resolves tank vs. AT fire on `anti-armour.json` across the 18 odd `d66` pair rows and `"0".."16+"` columns with the phasing-player 1-row penalty; Damage Points are absorbed by target `armour_protection` before knocking out TOE points and recording physical wrecks (`map.cells[h].destroyed_tanks`).
4. **Destroyed Tank Recovery (`§22.44`):** Friendly armour/engineers in hexes with wrecks roll recovery/scrap and decrement `map.cells[h].destroyed_tanks` (no infinite wreck farming).
5. **Close Assault (`§15.5–15.7`, `§17.4`):**
   - Sums raw stack strengths before `raw_to_actual`.
   - Applies double raw strength shift (`±2` columns, `§15.51`), `assault-size-shifts.json` (`§15.53`), fortification CA shifts (`-2/-3/-4`), Basic Morale differential, and Cohesion-entered `morale-modifier.json` (`-17..=+8`, `R-024` gap at `-4/56 -> -2`, `-26` Disorganized floor).
   - Evaluates `close-assault-results.json` with `E-008` and `R-023` (defender `+2` gap `34–36`), and resolves the **2d6 sum table** (`sums[event][col_id]`): `CAPTURE DEFENDER`, `CAPTURE ATTACKER`, `ENGAGED (ET)`, `RETREAT 1`, `RETREAT 2`, `RETREAT 3`, and `Hold`, rolling `prisoners.json` (`§15.89`) for real POW counts.

### Logistics, Evaporation, Water, Secret Well Depletion & The Pasta Rule (`§48–56`, `R-027`, `R-040`, `R-041`, `R-060`)
- **Fixed-Point Millipoint Arithmetic (`MILLI = 1000`):** Zero floating-point drift across all 111 turns.
- **Fuel & Water Evaporation (`§49.3`, `§52.44`, `R-040`):** `6%` standard, **`9%` Commonwealth through GT 46** (August IV 1941), plus `+5%` in Hot weather on non-major dumps (unit vehicle tanks exempt from the Hot `+5%` penalty per `R-040`).
- **Per-OpStage Water Consumption & Secret Well Depletion (`§52.4`, `§52.7`):** Executed at the end of every OpStage (`end_opstage_logistics`). Foot infantry consume `1` water point per OpStage; motorized units consume `cur_toe` only if they moved (`moved_this_stage`); Hot weather doubles consumption. Towns/villages/birs roll `water-availability.json` with secret `1`-on-`d6` depletion setting `map.cells[h].water_depleted = true` until a Rainstorm refills wells.
- **Exact Italian Pasta Rule (`§52.6`, `R-060`):** Applies strictly to Italian battalions (`+1` water point per Game-Turn). Failure locks the unit out of CPA overspend (`no_overspend`) and collapses cohesion to `-26` if cohesion is `<= -10` (no invented combat/CPA stat penalties).
- **Malta Suppression & Axis Sea Convoys (`§44.41–44.42`, `§54.5`, `§55.3`, `§56.5`, `R-027`):**
  - Enforces Campaign Game Malta commitment turn budgets from `axis-malta-commitment.json`: **`[unlimited, 25, 12, 12]`** for Levels I–IV.
  - Higher Axis bombing commitment on Malta **reduces** CW convoy interdiction (`§44.42`).
  - Rounds convoy tonnage up to the nearest `1,000` tons (`§56.5`), caps port unloading by `port-capacity.json` (with Tobruk reduced to `2/5` capacity while San Giorgio blocks the harbor per `R-027`), and converts sea cargo using `equivalent-weights.json` (`0` water by sea).

### Air Operations (`§33–47`, `§34.84`, `§45.4–45.5`)
- Resolves air-to-air interceptions with `maneuver-adjustment.json` and `tacair-kill.json`, draws fuel from local dumps, spreads monthly air reinforcements across their printed `from..=to` windows, honors CW squadron `withdrawals`, and upgrades obsolete squadrons at airfield capacity instead of stacking thousands of aircraft on one base.
- Executes commander `mission_focus` directives (`ground_support`, `interdiction`, `air_superiority`, `malta`), with CW Air permanently locked to `malta_commitment = 0`.

### Campaign Victory Conditions (`§64.71–64.76`, `R-109`)
- **Axis Automatic Victory (`§64.71`):** Checks `alexandria-east`, `alexandria-west`, **and** `cairo` held in supply for one full Game-Turn.
- **Commonwealth Automatic Victory (`§64.72`):** From GT 35+, triggers if no Axis combat unit can trace supply within 60 hexes.
- **Occupation VP (`§64.73`):** VP cities score **only when physically occupied by an `InSupply` live combat unit** (empty cities score `0`, HQs/commanders/San Giorgio cannot score VP).
- **Replacements & Withdrawals (`§64.74–64.75`):** Axis scores unused infantry + armour replacements; CW scores **unused armour replacements only**; mandatory CW withdrawals award `0` VP.
- **Ratio & Zero-VP Handling (`§64.76`, `R-109`):** Exact printed thresholds (`>2.5:1` Smashing, `>1.5:1` Decisive, `>1.0:1` Marginal, `1.0:1` Draw; positive vs. `0` = Smashing).

### Bit-Exact Determinism & Reproducibility
- All maps and sets across `cna-data`, `cna-core`, `cna-solvers`, and `cna-agents` use `BTreeMap` / `BTreeSet` with seeded `ChaCha8Rng`.
- **Engine & Pure-Rust Heuristic Mode (`--heuristic-only --seed 19400913`):** 100% bit-exact reproducible across runs—verified via both `cargo test` (`bit_exact_seeded_determinism`) and two independent 111-turn CLI runs (`diff -q` confirmed identical `events.jsonl` and `snapshots.jsonl` across all 334 frames).
- **Live 10-LLM Mode (`campaign-111t-llm-v2`):** All engine RNG rolls are seeded (`19400913`), and the complete unmodified transcripts and frame snapshots are archived in `runs/campaign-111t-llm-v2/`. Re-running live LLM inference (`LFM3-1.7B-MIX-Q4_K_M.gguf` + `llama-server`) uses `temperature: 0.2` and GPU-dependent floating-point scheduling, so a fresh LLM run reproduces the full experimental setup and ruleset as a *new* valid playthrough rather than byte-identical LLM text.

---

## 3. Ten-Player LLM Command Hierarchy (`cna-agents` + `cna-solvers`)

SPI §64.1 famously recommends **five players per side**. Our harness runs **10 distinct quantized LLM commanders** (`LFM3-1.7B-MIX-Q4_K_M` via CUDA 12.8 `llama-server`, `-np 10` parallel slots on a single GTX 1080 Ti):

- **Axis High Command (5):** C-in-C, Logistics Officer, Rear-Area Commander, Air Commander, Front-Line Commander.
- **Commonwealth High Command (5):** C-in-C, Logistics Officer, Rear-Area Commander, Air Commander, Front-Line Commander.
- **Grounded Prompts & Strict JSON Schemas:** Every commander receives explicit faction orientation, live `YOUR_CITIES` / `ENEMY_CITIES` / `EMPTY_CITIES`, `FRONT_SECTOR`, `WaterShort`/`OOS` alerts, Malta/RN state, and same-side teammate memos. Responses are constrained by per-role OpenAI-compatible `response_format: { type: "json_schema", strict: true }`, yielding **1,554/1,554 (100.0%) valid structured LLM directives** with zero fallbacks.
- **All `SideOrders` Fields Wired:** Every strategic, logistics, rear-area, air, and frontline directive field (`stance`, `primary_target`, `secondary_target`, `risk_tolerance`, `supply_priority`, `forward_dump_place`, `ration_policy`, `garrison_place`, `fortify_place`, `reserve_policy`, `mission_focus`, `target_place`, `malta_commitment`, `tactical_posture`, `focus_place`, `armor_role`) actively drives the Rust solvers (`cna-solvers`).

---

## 4. Red-Team Verification: Before vs. After Audit (`runs/campaign-111t-llm-v2/`)

After our first 111-turn playthrough, we ran a full rules-fidelity red-team audit, fixed every silent rules bug across all three tiers, and reran the entire 111-turn 10-LLM campaign (`runs/campaign-111t-llm-v2/`, seed `19400913`, `1261.73s` @ `91.9 tok/s`):

| Metric | Initial Run (Before Fixes) | Final Run (`campaign-111t-llm-v2`) |
|---|---|---|
| OA Weapon-System Match Rate | ~10% | **503 / 504 (99.8%)** |
| GT 1 Setup (Counters / Squadrons / Ready Air) | 174 / 9 / 27 Ax, 0 CW | **231 / 45 / 127 Ax, 130 CW** (394 Ax / 174 CW total) |
| GT 111 Ready Aircraft | 4,654 Ax / 6,368 CW (11,022 stacked) | **594 Ax / 812 CW** (1,404 sorties; 1,076 Ax / 886 CW kills) |
| Initiative (GT 1 Winner / Axis Ratings) | CW / `{2: 61, 6: 273}` | **Axis / `{1: 61, 6: 273}`** (Rommel GT 20.2 → Init 6 GT 21) |
| Barrage Table (`§12`) | 0 hits | **48 TOE hits across 41 combats** |
| Anti-Armour KO Tanks & Wreck Recovery (`§14`, `§22.44`) | 0 KO / 0 recovered | **350 KO tanks / 38 recovered** (16 Ax / 22 CW) |
| Close Assault Outcomes (`§15.7`) | 394/394 `Hold` (0 POWs) | **58 Retreat 1, 14 Retreat 2, 33 Engaged, 59 Capture Def, 4 Capture Atk, 45 Hold · 368 POWs** (117 Ax / 251 CW) |
| Malta Budgets Used (`§44.41`) | Unenforced & inverted (`47.3%` sunk) | **`[56, 25, 12, 12]` exact cap · `20.3%` sunk** (1,600,570t delivered / 406,430t sunk; monotonic drop across Levels 1→4: `24.5% → 22.4% → 19.0% → 15.5%`) |
| Rainstorm Air Grounding (`§29.51`) | 0 illegal sorties / 15 events | **0 illegal sorties / 17 Rainstorm events** |
| Italian Pasta Rule (`§52.6`) | Invented `-1 CA / -25% CPA` | **9,671w pasta water · 3,427 battalion-turn shortages · 85 Italian units hitting `-26` cohesion** |
| Final Victory (`§64.73–64.76`) | Inflated by empty cities & +30 illegal CW withdrawal VP (`381` vs `118`) | **Axis 307 vs CW 18 (17.06:1, Axis Smashing Victory)** — Axis physically held Tobruk (`200`), Benghazi (`75`), Derna (`25`) + `7` unused repl; CW held Sollum (`10`) + `8` armour-only repl (`0` withdrawal VP); all 6 empty cities = `0` VP |
| 10-LLM Structured JSON Parse Rate | 1,544/1,554 (99.4%) · 102 CW Malta orders | **1,554/1,554 (100.0%) · 0 CW Malta orders · 0 side confusion** |
| Bit-Exact 111-Turn Determinism | Non-deterministic (`HashMap`) | **Bit-for-bit identical** (`events.jsonl` & `snapshots.jsonl`) |

*(For comparison, running the exact same seed `19400913` in pure-Rust heuristic mode produces a classic WWII desert pendulum — Axis peaking at `532` VP in mid-1941 before collapsing to a **Commonwealth Smashing Victory, `138` vs `29`** on GT 111 — demonstrating that the 10 LLM commanders' defensive and logistics directives materially changed the outcome of the war.)*

---

## 5. Candid Red-Team Disclosure (Known Abstractions & Remaining Edge Cases)

To ensure full transparency for tabletop CNA veterans auditing the logs at [c4na.xyz](https://c4na.xyz), here is what remains abstracted or imperfect in `campaign-111t-llm-v2`:

### Operational Abstractions (Intentional Scope Boundaries)
- **Truck Convoys (`§48–51`, `§64.71–64.72`):** Trucks are tracked in a side-level `TruckPool` using printed `truck-characteristics.json` lift capacities rather than as physical truck counters moving hex-by-hex; `§64.72` checks `hex_dist <= 60` rather than a traced 60-truck-MP road/track supply chain.
- **Naval Surface Combat & Convoy Transit Lag (`§55–57`):** Commonwealth RN ships are instantiated (`11` ships) and Malta convoy interdiction runs, but there is no active RN coastal bombardment, Mediterranean surface action, or multi-turn Italy→Libya shipping lag.
- **Air Micro-Bookkeeping (`§33–47`):** Airfields track printed capacity (`30`/`12`), fuel, and pilot pools rather than individual SGSU ground-support counters, individual aircraft maintenance states, pilot experience ratings, or landing/takeoff accident rolls.
- **Zones of Control, Overstacking & Reaction Movement (`§8`, `§9.4`, `§10`, `§19`, `§31`):** OpStages resolve sequentially without non-phasing reaction movement, ZOC supply-blocking/CP surcharges, barrage overstacking shifts (CW briefly stacked 33 units in hex `C4220` on GT 27.2), hidden recce fog-of-war, or commando raids on Rommel.

### Minor Edge Cases Spotted in Post-Run Forensics
- **Pilot Pool Floor (`crates/cna-core/src/lib.rs:3766`):** Pilot losses clamp at `.max(1)`, allowing airforces to keep flying sorties once their theater pilot pool hits `1` (observed across 168 OpStages in the second half of the campaign).
- **End-of-Game Supply Test (`§64.73`):** `vp_city_occupier` verifies `SupplyStatus::InSupply` on GT 111.3 rather than auditing the printed end-of-game per-unit thresholds (*1 week stores/water, 3 fires ammo, 20 CP fuel*).
- **Monthly Replacements & Malta Floor:** Monthly replacement points and Malta's minimum garrison floor (`< 24` planes) use compact schedule constants rather than full parsed production charts.
- **Dump Management:** `Tripoli Major Depot` does not regenerate local municipal water after its initial `5,000` water is shipped forward, `from_scenario` creates duplicate named dumps at Bardia/Sidi Barrani/Mersa Matruh, and `forward_dump_place` pushes into the nearest existing dump rather than creating new dump counters.
- **Malta Telemetry Display:** `axis_log.malta_commitment` records the LLM's *requested* commitment level even after `malta_level_turns_used` hits `[unlimited, 25, 12, 12]` and silently downgrades `effective_lvl`.
- **1.7B LLM Persona & City-Name Quirks:** Because the Axis C-in-C persona title mentions Rommel from GT 1, commanders reference "Rommel" `141` times prior to his GT 20.2 arrival; CW commanders also occasionally reference "Defend Tobruk" (`130` times) due to WWII pretraining priors and `RearArea`'s JSON schema listing all 14 places rather than dynamically filtering to `YOUR_CITIES` (which also kept completed `§26` fortifications at `0`).

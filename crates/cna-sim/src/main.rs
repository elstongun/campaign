use anyhow::{Context, Result};
use axum::extract::{Path as AxumPath, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Json};
use axum::routing::get;
use axum::Router;
use clap::{Parser, Subcommand};
use cna_agents::{AgentOrchestrator, CommanderMessage, LlmTelemetry, PlayerChatterSummary};
use cna_core::{GameEvent, GameState, HexMap, MILLI, SideLogistics, SimRng, VictoryAssessment};
use cna_data::{CnaDataset, Side};
use cna_solvers::{
    PathfinderScratch, run_air_ops, run_opstage_side, run_supply_and_construction,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use tower_http::cors::CorsLayer;

const INDEX_HTML: &str = include_str!("../static/index.html");

#[derive(Parser, Debug)]
#[command(
    name = "cna-sim",
    about = "1:1 SPI Campaign for North Africa (1979) — Headless Max-Speed Engine + Video Replay Studio"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Run a headless 1:1 campaign at maximum speed and archive full replay files to disk.
    Run {
        #[arg(long, default_value = "data/cna-upstream/data")]
        data_dir: PathBuf,
        #[arg(long, default_value = "campaign-game")]
        scenario: String,
        #[arg(long, default_value_t = 111)]
        turns: u16,
        #[arg(long, default_value_t = 19400913)]
        seed: u64,
        #[arg(long, default_value = "http://127.0.0.1:18080")]
        llm_url: String,
        #[arg(long, default_value = "LFM3-1.7B-MIX-Q4_K_M")]
        model: String,
        #[arg(long, default_value_t = false)]
        heuristic_only: bool,
        #[arg(long, default_value = "runs/campaign-latest")]
        out: PathBuf,
    },
    /// Serve the Video-Ready Replay Studio UI on localhost to review & record completed runs.
    Replay {
        #[arg(long, default_value = "data/cna-upstream/data")]
        data_dir: PathBuf,
        #[arg(long, default_value = "runs")]
        runs_dir: PathBuf,
        #[arg(long, default_value_t = 3000)]
        port: u16,
    },
    /// Export compact static JSON assets (map + deduplicated campaign replays) for Vercel / static hosting.
    ExportWeb {
        #[arg(long, default_value = "data/cna-upstream/data")]
        data_dir: PathBuf,
        #[arg(long, default_value = "runs")]
        runs_dir: PathBuf,
        #[arg(long, default_value = "public/data")]
        out: PathBuf,
    },
}

// ---------------------------------------------------------------------------
// Serializable Static Map & Compact Video-Ready Replay Frame Structures
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
struct MapHexDto {
    idx: usize,
    id: String,
    gcol: i32,
    grow: i32,
    terrain: String,
    settlement: Option<String>,
    coastal: bool,
    place: Option<String>,
    port: bool,
}

#[derive(Debug, Clone, Serialize)]
struct MapEdgeDto {
    a: usize,
    b: usize,
    kind: &'static str,
}

#[derive(Debug, Clone, Serialize)]
struct MapPayload {
    hexes: Vec<MapHexDto>,
    edges: Vec<MapEdgeDto>,
    places: Vec<(usize, String, bool)>,
    vp_places: Vec<(usize, String, i32, i32)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct UnitFrameDto {
    uid: u32,
    name: String,
    abbrev: String,
    side: Side,
    nation: String,
    hex: usize,
    hex_id: String,
    is_hq: bool,
    is_armor: bool,
    is_artillery: bool,
    is_commander: bool,
    is_blockship: bool,
    cur_toe: i32,
    max_toe: i32,
    broken_toe: i32,
    cohesion: i8,
    supply_status: String,
    engaged: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DumpFrameDto {
    id: u32,
    side: Side,
    name: String,
    hex: usize,
    is_major: bool,
    fuel: i64,
    water: i64,
    ammo: i64,
    stores: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ReplayFrame {
    frame_idx: u32,
    game_turn: u16,
    max_turn: u16,
    opstage: u8,
    date_label: String,
    season: String,
    weather: String,
    initiative: Side,
    axis_init_rating: i32,
    cw_init_rating: i32,
    rommel_on_map: bool,
    axis_ready_planes: u16,
    cw_ready_planes: u16,
    cw_active_ships: u16,
    victory: VictoryAssessment,
    axis_log: SideLogistics,
    cw_log: SideLogistics,
    units: Vec<UnitFrameDto>,
    dumps: Vec<DumpFrameDto>,
    frame_events: Vec<GameEvent>,
    chatter_summaries: Vec<PlayerChatterSummary>,
    frame_chatter: Vec<CommanderMessage>,
    telemetry: LlmTelemetry,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RunMeta {
    run_id: String,
    scenario_id: String,
    scenario_name: String,
    seed: u64,
    turns_requested: u16,
    turns_completed: u16,
    total_frames: u32,
    model_name: String,
    heuristic_only: bool,
    elapsed_secs: f64,
    total_llm_calls: u64,
    total_llm_tokens: u64,
    avg_tok_per_sec: f64,
    final_victory: VictoryAssessment,
    authenticity_checks: Vec<String>,
    errata_applied: Vec<String>,
}

fn build_map_payload(map: &HexMap, ds: &CnaDataset) -> MapPayload {
    let mut hexes = Vec::with_capacity(map.cells.len());
    let mut edges = Vec::new();
    let mut places = Vec::new();
    let mut vp_places = Vec::new();

    for vp in &ds.campaign_vp_places {
        if let Some(&idx) = map.place_to_idx.get(&vp.place) {
            let label = map.cells[idx]
                .place_name
                .clone()
                .unwrap_or_else(|| vp.place.clone());
            vp_places.push((idx, label, vp.axis, vp.cw));
        }
    }

    for c in &map.cells {
        if c.gcol < 0 {
            continue;
        }
        if let Some(p) = &c.place_name {
            places.push((c.idx, p.clone(), c.is_port));
        }
        hexes.push(MapHexDto {
            idx: c.idx,
            id: c.id.clone(),
            gcol: c.gcol,
            grow: c.grow,
            terrain: c.terrain.clone(),
            settlement: c.settlement.clone(),
            coastal: c.coastal,
            place: c.place_name.clone(),
            port: c.is_port,
        });
        for nb in c.iter_neighbors() {
            if c.idx < nb.to {
                if nb.road {
                    edges.push(MapEdgeDto {
                        a: c.idx,
                        b: nb.to,
                        kind: "road",
                    });
                } else if nb.railroad {
                    edges.push(MapEdgeDto {
                        a: c.idx,
                        b: nb.to,
                        kind: "rail",
                    });
                } else if nb.track {
                    edges.push(MapEdgeDto {
                        a: c.idx,
                        b: nb.to,
                        kind: "track",
                    });
                }
                if nb.escarpment_up || nb.escarpment_down {
                    edges.push(MapEdgeDto {
                        a: c.idx,
                        b: nb.to,
                        kind: "escarp",
                    });
                }
            }
        }
    }
    MapPayload {
        hexes,
        edges,
        places,
        vp_places,
    }
}

fn capture_frame(
    frame_idx: u32,
    state: &GameState,
    map: &HexMap,
    orch: &AgentOrchestrator,
    last_event_id: u64,
    frame_chatter: Vec<CommanderMessage>,
) -> ReplayFrame {
    let units: Vec<UnitFrameDto> = state
        .units
        .iter()
        .filter(|u| u.alive())
        .map(|u| UnitFrameDto {
            uid: u.uid,
            name: u.name.clone(),
            abbrev: u.abbrev.clone(),
            side: u.side,
            nation: format!("{:?}", u.nation).to_lowercase(),
            hex: u.hex,
            hex_id: map.cells[u.hex].id.clone(),
            is_hq: u.is_hq,
            is_armor: u.is_armor,
            is_artillery: u.is_artillery,
            is_commander: u.is_commander,
            is_blockship: u.is_blockship,
            cur_toe: u.cur_toe,
            max_toe: u.max_toe,
            broken_toe: u.broken_toe,
            cohesion: u.cohesion,
            supply_status: format!("{:?}", u.supply_status),
            engaged: u.engaged,
        })
        .collect();

    let dumps: Vec<DumpFrameDto> = state
        .dumps
        .iter()
        .map(|d| DumpFrameDto {
            id: d.id,
            side: d.side,
            name: d.name.clone(),
            hex: d.hex,
            is_major: d.is_major,
            fuel: d.fuel_milli / MILLI,
            water: d.water_milli / MILLI,
            ammo: d.ammo_milli / MILLI,
            stores: d.stores_milli / MILLI,
        })
        .collect();

    let frame_events: Vec<GameEvent> = state
        .events
        .iter()
        .filter(|e| e.id > last_event_id)
        .cloned()
        .collect();

    let axis_ready_planes: u16 = state
        .squadrons
        .iter()
        .filter(|s| s.side == Side::Axis)
        .map(|s| s.ready_planes)
        .sum();
    let cw_ready_planes: u16 = state
        .squadrons
        .iter()
        .filter(|s| s.side == Side::Cw)
        .map(|s| s.ready_planes)
        .sum();
    let cw_active_ships = state.cw_fleet.iter().filter(|s| s.active).count() as u16;

    ReplayFrame {
        frame_idx,
        game_turn: state.game_turn,
        max_turn: state.max_turn,
        opstage: state.opstage,
        date_label: state.date_label.clone(),
        season: state.season.clone(),
        weather: state.weather.label().into(),
        initiative: state.initiative,
        axis_init_rating: state.axis_init_rating,
        cw_init_rating: state.cw_init_rating,
        rommel_on_map: state.rommel_on_map,
        axis_ready_planes,
        cw_ready_planes,
        cw_active_ships,
        victory: state.victory.clone(),
        axis_log: state.axis_log.clone(),
        cw_log: state.cw_log.clone(),
        units,
        dumps,
        frame_events,
        chatter_summaries: orch.ordered_summaries(),
        frame_chatter,
        telemetry: orch.telemetry.clone(),
    }
}

// ---------------------------------------------------------------------------
// Headless Max-Speed Campaign Runner (`cna-sim run`)
// ---------------------------------------------------------------------------

async fn run_headless(
    data_dir: PathBuf,
    scenario: String,
    turns: u16,
    seed: u64,
    llm_url: String,
    model: String,
    heuristic_only: bool,
    out_dir: PathBuf,
) -> Result<()> {
    let t_load = Instant::now();
    let ds = CnaDataset::load_from_dir(&data_dir)?;
    let checks = ds.verify_authenticity()?;
    let mut map = HexMap::build(&ds);
    let mut state = GameState::from_scenario(&ds, &map, &scenario)?;
    state.max_turn = turns.min(state.max_turn);

    println!("=========================================================================");
    println!("  THE CAMPAIGN FOR NORTH AFRICA (1979 SPI 1:1 ENGINE) — HEADLESS RUNNER  ");
    println!("=========================================================================");
    for c in &checks {
        println!("  [OK] {c}");
    }
    println!(
        "  Loaded in {:?} | Target: {} Game-Turns | Mode: {} | Output: {}",
        t_load.elapsed(),
        state.max_turn,
        if heuristic_only {
            "Pure-Rust Heuristic"
        } else {
            &model
        },
        out_dir.display()
    );
    println!("=========================================================================");

    fs::create_dir_all(&out_dir).with_context(|| format!("creating {}", out_dir.display()))?;
    let mut snap_writer = BufWriter::new(File::create(out_dir.join("snapshots.jsonl"))?);
    let mut ev_writer = BufWriter::new(File::create(out_dir.join("events.jsonl"))?);
    let mut chat_writer = BufWriter::new(File::create(out_dir.join("chatter.jsonl"))?);

    let mut rng = SimRng::new(seed);
    let mut scratch = PathfinderScratch::new(map.cells.len());
    let mut orch = AgentOrchestrator::new(llm_url, model.clone(), heuristic_only);

    let mut frame_idx = 0u32;
    let mut last_event_id = 0u64;

    // Save Frame 0 (initial deployment)
    let f0 = capture_frame(frame_idx, &state, &map, &orch, last_event_id, Vec::new());
    for e in &f0.frame_events {
        serde_json::to_writer(&mut ev_writer, e)?;
        ev_writer.write_all(b"\n")?;
        last_event_id = e.id;
    }
    serde_json::to_writer(&mut snap_writer, &f0)?;
    snap_writer.write_all(b"\n")?;
    frame_idx += 1;

    let t_run = Instant::now();
    let max_t = state.max_turn;

    for gt in 1..=max_t {
        let t_turn = Instant::now();
        state.game_turn = gt;
        state.opstage = 1;
        state.start_game_turn(&ds, &mut map, &mut rng);
        if state.finished {
            break;
        }

        // Single 10-slot GPU wave: ALL 10 commanders (including OpStage 1 Frontline) simultaneously!
        let mut turn_msgs = orch.consult_all_ten_wave(&state, &map).await;
        for m in &turn_msgs {
            serde_json::to_writer(&mut chat_writer, m)?;
            chat_writer.write_all(b"\n")?;
        }

        // Logistics & Construction (both sides)
        let ax_ord = orch.axis_orders.clone();
        let cw_ord = orch.cw_orders.clone();
        run_supply_and_construction(&mut state, &ds, &mut map, Side::Axis, &ax_ord);
        run_supply_and_construction(&mut state, &ds, &mut map, Side::Cw, &cw_ord);

        // 3 OpStages per Game-Turn
        for op in 1..=3u8 {
            state.opstage = op;
            state.begin_opstage();
            state.process_reinforcements(&ds, &map, &mut rng);

            let mut combined_chatter = Vec::new();
            if op == 1 {
                combined_chatter.append(&mut turn_msgs);
            } else {
                // Parallel 2-slot GPU wave for OpStage 2 & 3 Front-line commanders
                let fl_msgs = orch.consult_frontline_wave(&state, &map).await;
                for m in &fl_msgs {
                    serde_json::to_writer(&mut chat_writer, m)?;
                    chat_writer.write_all(b"\n")?;
                }
                combined_chatter.extend(fl_msgs);
            }

            let (first, second) = if state.initiative == Side::Axis {
                (Side::Axis, Side::Cw)
            } else {
                (Side::Cw, Side::Axis)
            };
            for s in [first, second] {
                let ord = orch.orders_for(s).clone();
                run_air_ops(&mut state, &ds, &map, s, &ord, &mut rng);
                run_opstage_side(&mut state, &ds, &mut map, s, &ord, &mut scratch, &mut rng);
            }

            // Per-OpStage Water Consumption (§52.4), Water Availability/Depletion (§52.7), OpStage Weather (§29.1), & §64.71 Tick
            state.end_opstage_logistics(&ds, &mut map, &mut rng);
            state.victory = state.evaluate_victory(&ds, &map);
            if state.victory.automatic_winner.is_some() {
                state.finished = true;
            }

            let frame = capture_frame(
                frame_idx,
                &state,
                &map,
                &orch,
                last_event_id,
                combined_chatter,
            );
            for e in &frame.frame_events {
                serde_json::to_writer(&mut ev_writer, e)?;
                ev_writer.write_all(b"\n")?;
                last_event_id = e.id;
            }
            serde_json::to_writer(&mut snap_writer, &frame)?;
            snap_writer.write_all(b"\n")?;
            frame_idx += 1;

            if state.finished {
                break;
            }
        }

        let elapsed = t_run.elapsed().as_secs_f64();
        let per_turn = elapsed / gt as f64;
        let eta = per_turn * (max_t.saturating_sub(gt)) as f64;
        let ax_cnt = state
            .units
            .iter()
            .filter(|u| u.alive() && u.side == Side::Axis)
            .count();
        let cw_cnt = state
            .units
            .iter()
            .filter(|u| u.alive() && u.side == Side::Cw)
            .count();

        println!(
            "GT {:>3}/{:<3} ({:<11}) | {:>4.1}s | ETA {:>5.0}s | Units Ax:{:>3} CW:{:>3} | VP Ax:{:>3} CW:{:>3} | Pasta:{:>5.0}w | LLM:{:>5.1} tok/s",
            gt,
            max_t,
            state.date_label,
            t_turn.elapsed().as_secs_f64(),
            eta,
            ax_cnt,
            cw_cnt,
            state.victory.axis_vp,
            state.victory.cw_vp,
            state.axis_log.pasta_water_milli as f64 / MILLI as f64,
            orch.telemetry.avg_tok_per_sec,
        );
    }

    snap_writer.flush()?;
    ev_writer.flush()?;
    chat_writer.flush()?;

    let final_vic = state.evaluate_victory(&ds, &map);
    let run_id = out_dir
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("campaign")
        .to_string();
    let meta = RunMeta {
        run_id,
        scenario_id: state.scenario_id.clone(),
        scenario_name: state.scenario_name.clone(),
        seed,
        turns_requested: turns,
        turns_completed: state.game_turn,
        total_frames: frame_idx,
        model_name: model,
        heuristic_only,
        elapsed_secs: (t_run.elapsed().as_secs_f64() * 100.0).round() / 100.0,
        total_llm_calls: orch.telemetry.total_calls,
        total_llm_tokens: orch.telemetry.total_tokens,
        avg_tok_per_sec: (orch.telemetry.avg_tok_per_sec * 10.0).round() / 10.0,
        final_victory: final_vic.clone(),
        authenticity_checks: checks,
        errata_applied: ds.errata_applied.clone(),
    };
    fs::write(out_dir.join("meta.json"), serde_json::to_string_pretty(&meta)?)?;

    println!("=========================================================================");
    println!(
        "  RUN COMPLETE in {:.2}s | {} frames archived to {}",
        meta.elapsed_secs,
        meta.total_frames,
        out_dir.display()
    );
    println!(
        "  SPI §64.76 Outcome: {} (Axis {} vs CW {}, ratio {:.2}:1)",
        final_vic.level, final_vic.axis_vp, final_vic.cw_vp, final_vic.ratio
    );
    println!("  Review & record video: ./target/release/cna-sim replay --runs-dir runs --port 3000");
    println!("=========================================================================");
    Ok(())
}

// ---------------------------------------------------------------------------
// Video-Ready Replay Studio HTTP Server (`cna-sim replay`)
// ---------------------------------------------------------------------------

struct ReplayServerState {
    map_payload: Arc<MapPayload>,
    runs_dir: PathBuf,
}

async fn serve_index() -> Html<&'static str> {
    Html(INDEX_HTML)
}

async fn api_map(State(st): State<Arc<ReplayServerState>>) -> Json<MapPayload> {
    Json((*st.map_payload).clone())
}

async fn api_list_runs(State(st): State<Arc<ReplayServerState>>) -> Json<Vec<RunMeta>> {
    let mut runs = Vec::new();
    if let Ok(entries) = fs::read_dir(&st.runs_dir) {
        for e in entries.flatten() {
            let meta_path = e.path().join("meta.json");
            if meta_path.exists() {
                if let Ok(text) = fs::read_to_string(&meta_path) {
                    if let Ok(m) = serde_json::from_str::<RunMeta>(&text) {
                        runs.push(m);
                    }
                }
            }
        }
    }
    runs.sort_by(|a, b| b.run_id.cmp(&a.run_id));
    Json(runs)
}

#[derive(Serialize)]
struct FullReplayPayload {
    meta: RunMeta,
    frames: Vec<ReplayFrame>,
}

async fn api_get_run(
    State(st): State<Arc<ReplayServerState>>,
    AxumPath(run_id): AxumPath<String>,
) -> impl IntoResponse {
    if run_id.contains("..") || run_id.contains('/') || run_id.contains('\\') {
        return (StatusCode::BAD_REQUEST, "invalid run id").into_response();
    }
    let dir = st.runs_dir.join(&run_id);
    let Ok(meta_text) = fs::read_to_string(dir.join("meta.json")) else {
        return (StatusCode::NOT_FOUND, "run not found").into_response();
    };
    let Ok(meta) = serde_json::from_str::<RunMeta>(&meta_text) else {
        return (StatusCode::INTERNAL_SERVER_ERROR, "corrupt meta.json").into_response();
    };
    let Ok(file) = File::open(dir.join("snapshots.jsonl")) else {
        return (StatusCode::NOT_FOUND, "snapshots.jsonl missing").into_response();
    };
    let reader = BufReader::new(file);
    let mut frames = Vec::new();
    for line in reader.lines().map_while(Result::ok) {
        if line.trim().is_empty() {
            continue;
        }
        if let Ok(f) = serde_json::from_str::<ReplayFrame>(&line) {
            frames.push(f);
        }
    }
    Json(FullReplayPayload { meta, frames }).into_response()
}

async fn run_replay_server(data_dir: PathBuf, runs_dir: PathBuf, port: u16) -> Result<()> {
    let ds = CnaDataset::load_from_dir(&data_dir)?;
    let checks = ds.verify_authenticity()?;
    let map = HexMap::build(&ds);
    let map_payload = Arc::new(build_map_payload(&map, &ds));
    fs::create_dir_all(&runs_dir)?;

    for c in &checks {
        println!("[OK] {c}");
    }

    let state = Arc::new(ReplayServerState {
        map_payload,
        runs_dir: runs_dir.clone(),
    });

    let app = Router::new()
        .route("/", get(serve_index))
        .route("/api/map", get(api_map))
        .route("/api/runs", get(api_list_runs))
        .route("/api/runs/{id}", get(api_get_run))
        .layer(CorsLayer::permissive())
        .with_state(state);

    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    println!("=========================================================================");
    println!("  CNA 1:1 VIDEO REPLAY STUDIO READY -> http://{addr}");
    println!("  Reading archived runs from: {}", runs_dir.display());
    println!("=========================================================================");
    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, app).await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Static Compact Web Exporter (`cna-sim export-web`) for Vercel / c4na.xyz
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
struct StaticUnitMeta {
    name: String,
    abbrev: String,
    side: Side,
    nation: String,
    max_toe: i32,
    flags: u8, // bit0: hq, bit1: armor, bit2: artillery, bit3: commander, bit4: blockship
}

#[derive(Debug, Clone, Serialize)]
struct StaticDumpMeta {
    id: u32,
    side: Side,
    name: String,
    hex: usize,
    is_major: bool,
}

#[derive(Debug, Clone, Serialize)]
struct CompactReplayFrame {
    frame_idx: u32,
    game_turn: u16,
    max_turn: u16,
    opstage: u8,
    date_label: String,
    season: String,
    weather: String,
    initiative: Side,
    axis_init_rating: i32,
    cw_init_rating: i32,
    rommel_on_map: bool,
    axis_ready_planes: u16,
    cw_ready_planes: u16,
    cw_active_ships: u16,
    victory: VictoryAssessment,
    axis_log: SideLogistics,
    cw_log: SideLogistics,
    // Compact unit tuples: [uid, hex, cur_toe, broken_toe, cohesion, supply_code(0..3), engaged(0|1)]
    units: Vec<(u32, usize, i32, i32, i8, u8, u8)>,
    // Compact dump tuples: [id, fuel, water, ammo, stores]
    dumps: Vec<(u32, i64, i64, i64, i64)>,
    frame_events: Vec<GameEvent>,
    frame_chatter: Vec<CommanderMessage>,
    telemetry: LlmTelemetry,
}

#[derive(Debug, Clone, Serialize)]
struct CompactReplayPayload {
    format: &'static str,
    meta: RunMeta,
    unit_catalog: BTreeMap<u32, StaticUnitMeta>,
    dump_catalog: BTreeMap<u32, StaticDumpMeta>,
    initial_summaries: Vec<PlayerChatterSummary>,
    frames: Vec<CompactReplayFrame>,
}

fn encode_supply_code(s: &str) -> u8 {
    match s {
        "InSupply" => 0,
        "WaterShort" => 1,
        "PastaShort" => 2,
        _ => 3,
    }
}

fn run_export_web(data_dir: PathBuf, runs_dir: PathBuf, out_dir: PathBuf) -> Result<()> {
    let ds = CnaDataset::load_from_dir(&data_dir)?;
    let checks = ds.verify_authenticity()?;
    for c in &checks {
        println!("  [OK] {c}");
    }
    let map = HexMap::build(&ds);
    let map_payload = build_map_payload(&map, &ds);
    fs::create_dir_all(&out_dir)?;

    let map_path = out_dir.join("map.json");
    serde_json::to_writer(BufWriter::new(File::create(&map_path)?), &map_payload)?;
    println!(
        "Exported map ({} hexes, {} edges, {} places, {} VP cities) -> {}",
        map_payload.hexes.len(),
        map_payload.edges.len(),
        map_payload.places.len(),
        map_payload.vp_places.len(),
        map_path.display()
    );

    let mut runs: Vec<RunMeta> = Vec::new();
    let mut entries: Vec<PathBuf> = fs::read_dir(&runs_dir)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir() && p.join("meta.json").exists())
        .collect();
    entries.sort();

    for dir in entries {
        let meta: RunMeta = serde_json::from_str(&fs::read_to_string(dir.join("meta.json"))?)?;
        let run_out = out_dir.join(&meta.run_id);
        fs::create_dir_all(&run_out)?;
        fs::write(
            run_out.join("meta.json"),
            serde_json::to_string_pretty(&meta)?,
        )?;

        let mut unit_catalog: BTreeMap<u32, StaticUnitMeta> = BTreeMap::new();
        let mut dump_catalog: BTreeMap<u32, StaticDumpMeta> = BTreeMap::new();
        let mut initial_summaries: Vec<PlayerChatterSummary> = Vec::new();
        let mut frames: Vec<CompactReplayFrame> = Vec::new();

        let snap_reader = BufReader::new(File::open(dir.join("snapshots.jsonl"))?);
        for line in snap_reader.lines().map_while(Result::ok) {
            if line.trim().is_empty() {
                continue;
            }
            let f: ReplayFrame = serde_json::from_str(&line)?;
            if initial_summaries.is_empty() {
                initial_summaries = f.chatter_summaries.clone();
            }
            let mut c_units = Vec::with_capacity(f.units.len());
            for u in f.units {
                unit_catalog.entry(u.uid).or_insert_with(|| {
                    let mut flags = 0u8;
                    if u.is_hq {
                        flags |= 1;
                    }
                    if u.is_armor {
                        flags |= 2;
                    }
                    if u.is_artillery {
                        flags |= 4;
                    }
                    if u.is_commander {
                        flags |= 8;
                    }
                    if u.is_blockship {
                        flags |= 16;
                    }
                    StaticUnitMeta {
                        name: u.name,
                        abbrev: u.abbrev,
                        side: u.side,
                        nation: u.nation,
                        max_toe: u.max_toe,
                        flags,
                    }
                });
                c_units.push((
                    u.uid,
                    u.hex,
                    u.cur_toe,
                    u.broken_toe,
                    u.cohesion,
                    encode_supply_code(&u.supply_status),
                    u.engaged as u8,
                ));
            }
            let mut c_dumps = Vec::with_capacity(f.dumps.len());
            for d in f.dumps {
                dump_catalog.entry(d.id).or_insert_with(|| StaticDumpMeta {
                    id: d.id,
                    side: d.side,
                    name: d.name,
                    hex: d.hex,
                    is_major: d.is_major,
                });
                c_dumps.push((d.id, d.fuel, d.water, d.ammo, d.stores));
            }
            frames.push(CompactReplayFrame {
                frame_idx: f.frame_idx,
                game_turn: f.game_turn,
                max_turn: f.max_turn,
                opstage: f.opstage,
                date_label: f.date_label,
                season: f.season,
                weather: f.weather,
                initiative: f.initiative,
                axis_init_rating: f.axis_init_rating,
                cw_init_rating: f.cw_init_rating,
                rommel_on_map: f.rommel_on_map,
                axis_ready_planes: f.axis_ready_planes,
                cw_ready_planes: f.cw_ready_planes,
                cw_active_ships: f.cw_active_ships,
                victory: f.victory,
                axis_log: f.axis_log,
                cw_log: f.cw_log,
                units: c_units,
                dumps: c_dumps,
                frame_events: f.frame_events,
                frame_chatter: f.frame_chatter,
                telemetry: f.telemetry,
            });
        }

        let payload = CompactReplayPayload {
            format: "cna-compact-v1",
            meta: meta.clone(),
            unit_catalog,
            dump_catalog,
            initial_summaries,
            frames,
        };
        let replay_path = run_out.join("replay.json");
        serde_json::to_writer(BufWriter::new(File::create(&replay_path)?), &payload)?;

        // Also copy raw events.jsonl & chatter.jsonl as downloadable static logs for reviewers!
        if dir.join("events.jsonl").exists() {
            fs::copy(dir.join("events.jsonl"), run_out.join("events.jsonl"))?;
        }
        if dir.join("chatter.jsonl").exists() {
            fs::copy(dir.join("chatter.jsonl"), run_out.join("chatter.jsonl"))?;
        }

        println!(
            "Exported run '{}' ({} frames, {} catalog units) -> {}",
            meta.run_id,
            payload.frames.len(),
            payload.unit_catalog.len(),
            replay_path.display()
        );
        runs.push(meta);
    }

    runs.sort_by(|a, b| b.run_id.cmp(&a.run_id));
    fs::write(
        out_dir.join("runs.json"),
        serde_json::to_string_pretty(&runs)?,
    )?;
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Commands::Run {
            data_dir,
            scenario,
            turns,
            seed,
            llm_url,
            model,
            heuristic_only,
            out,
        } => {
            run_headless(
                data_dir,
                scenario,
                turns,
                seed,
                llm_url,
                model,
                heuristic_only,
                out,
            )
            .await
        }
        Commands::Replay {
            data_dir,
            runs_dir,
            port,
        } => run_replay_server(data_dir, runs_dir, port).await,
        Commands::ExportWeb {
            data_dir,
            runs_dir,
            out,
        } => run_export_web(data_dir, runs_dir, out),
    }
}

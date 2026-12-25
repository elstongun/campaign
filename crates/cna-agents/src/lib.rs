use cna_core::{GameState, HexMap, MILLI, SupplyStatus};
use cna_data::Side;
use cna_solvers::{
    AirDirective, FrontlineDirective, LogisticsDirective, RearAreaDirective, SideOrders,
    StrategicDirective,
};
use futures_util::future::join_all;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CommanderRole {
    CinC,
    Logistics,
    RearArea,
    Air,
    Frontline,
}

impl CommanderRole {
    pub fn all() -> [Self; 5] {
        [
            Self::CinC,
            Self::Logistics,
            Self::RearArea,
            Self::Air,
            Self::Frontline,
        ]
    }
    pub fn turn_start_roles() -> [Self; 4] {
        [Self::CinC, Self::Logistics, Self::RearArea, Self::Air]
    }
    pub fn title(self) -> &'static str {
        match self {
            Self::CinC => "Commander-in-Chief",
            Self::Logistics => "Logistics Officer",
            Self::RearArea => "Rear Area Commander",
            Self::Air => "Air Commander",
            Self::Frontline => "Front-line Commander",
        }
    }
    pub fn short(self) -> &'static str {
        match self {
            Self::CinC => "C-in-C",
            Self::Logistics => "Logistics",
            Self::RearArea => "Rear Area",
            Self::Air => "Air Cmdr",
            Self::Frontline => "Front-line",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AgentId {
    pub side: Side,
    pub role: CommanderRole,
}

impl AgentId {
    pub fn all_ten() -> Vec<Self> {
        let mut out = Vec::with_capacity(10);
        for side in [Side::Axis, Side::Cw] {
            for role in CommanderRole::all() {
                out.push(Self { side, role });
            }
        }
        out
    }
    pub fn key(self) -> String {
        format!("{:?}:{:?}", self.side, self.role)
    }
    pub fn historical_persona(self) -> &'static str {
        match (self.side, self.role) {
            (Side::Axis, CommanderRole::CinC) => "Erwin \"Check Engine Light\" Rommel",
            (Side::Axis, CommanderRole::Logistics) => "Chef Boyardee, Minister of Pasta Water",
            (Side::Axis, CommanderRole::RearArea) => "Col. Luigi \"Tobruk Is Fine\" Spaghet",
            (Side::Axis, CommanderRole::Air) => "Oberst Hans \"Out of Fuel\" Luftwaffle",
            (Side::Axis, CommanderRole::Frontline) => "Gen. Blitzkrieg McBreakdown",
            (Side::Cw, CommanderRole::CinC) => "Sir Archibald \"Tea First\" Wavell",
            (Side::Cw, CommanderRole::Logistics) => "QM Nigel \"9% Evaporated\" Petrol",
            (Side::Cw, CommanderRole::RearArea) => "Brig. Barnaby \"More Trenches\" Crumpet",
            (Side::Cw, CommanderRole::Air) => "Wing Cmdr. Nigel \"Tallyho\" Spitfire",
            (Side::Cw, CommanderRole::Frontline) => "Gen. Monty \"400 More Trucks\" Python",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommanderMessage {
    pub id: u64,
    pub turn: u16,
    pub opstage: u8,
    pub side: Side,
    pub role: CommanderRole,
    pub persona: String,
    pub headline: String,
    pub summary: String,
    pub directive_json: String,
    pub used_llm: bool,
    pub latency_ms: u64,
    pub tokens: u32,
    pub tok_per_sec: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlayerChatterSummary {
    pub key: String,
    pub side: Side,
    pub role: CommanderRole,
    pub role_short: String,
    pub persona: String,
    pub latest_headline: String,
    pub latest_summary: String,
    pub latest_directive: String,
    pub last_turn: u16,
    pub last_opstage: u8,
    pub total_calls: u32,
    pub llm_calls: u32,
    pub avg_tok_per_sec: f64,
    pub recent_notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LlmTelemetry {
    pub endpoint: String,
    pub model_name: String,
    pub connected: bool,
    pub heuristic_only: bool,
    pub total_calls: u64,
    pub total_tokens: u64,
    pub last_tok_per_sec: f64,
    pub avg_tok_per_sec: f64,
    pub total_llm_secs: f64,
}

#[derive(Debug, Clone)]
pub struct AgentOrchestrator {
    pub llm_url: String,
    pub model_name: String,
    pub heuristic_only: bool,
    pub client: reqwest::Client,
    pub axis_orders: SideOrders,
    pub cw_orders: SideOrders,
    pub summaries: BTreeMap<String, PlayerChatterSummary>,
    pub chatter_log: Vec<CommanderMessage>,
    pub telemetry: LlmTelemetry,
    pub next_msg_id: u64,
}

const VALID_PLACES: &[&str] = &[
    "tripoli",
    "benghazi",
    "derna",
    "tobruk",
    "bardia",
    "sollum",
    "sidi-barrani",
    "mersa-matruh",
    "el-alamein",
    "alexandria",
    "cairo",
    "siwa",
    "giarabub",
    "jalo",
];

impl AgentOrchestrator {
    pub fn new(llm_url: String, model_name: String, heuristic_only: bool) -> Self {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .pool_max_idle_per_host(16)
            .build()
            .expect("reqwest client");

        let mut summaries = BTreeMap::new();
        for id in AgentId::all_ten() {
            summaries.insert(
                id.key(),
                PlayerChatterSummary {
                    key: id.key(),
                    side: id.side,
                    role: id.role,
                    role_short: id.role.short().into(),
                    persona: id.historical_persona().into(),
                    latest_headline: "Standing by for GT 1 briefing".into(),
                    latest_summary: "Reviewing SPI 1979 desert deployments and water tables.".into(),
                    latest_directive: "awaiting_orders".into(),
                    last_turn: 1,
                    last_opstage: 1,
                    total_calls: 0,
                    llm_calls: 0,
                    avg_tok_per_sec: 0.0,
                    recent_notes: Vec::new(),
                },
            );
        }

        let telemetry = LlmTelemetry {
            endpoint: llm_url.clone(),
            model_name: model_name.clone(),
            connected: !heuristic_only,
            heuristic_only,
            ..Default::default()
        };

        Self {
            llm_url,
            model_name,
            heuristic_only,
            client,
            axis_orders: SideOrders::default_for(Side::Axis),
            cw_orders: SideOrders::default_for(Side::Cw),
            summaries,
            chatter_log: Vec::new(),
            telemetry,
            next_msg_id: 1,
        }
    }

    pub fn orders_for(&self, side: Side) -> &SideOrders {
        match side {
            Side::Axis => &self.axis_orders,
            Side::Cw => &self.cw_orders,
        }
    }

    pub fn ordered_summaries(&self) -> Vec<PlayerChatterSummary> {
        AgentId::all_ten()
            .into_iter()
            .filter_map(|id| self.summaries.get(&id.key()).cloned())
            .collect()
    }

    /// Fires ALL 10 Commanders (4 Turn-Start + Frontline x 2 sides) simultaneously in ONE 10-slot GPU batch!
    pub async fn consult_all_ten_wave(&mut self, state: &GameState, map: &HexMap) -> Vec<CommanderMessage> {
        let jobs = AgentId::all_ten();
        self.run_parallel_wave(state, map, &jobs).await
    }

    /// Fires ALL 8 Turn-Start Commanders (4 Axis + 4 CW) simultaneously in ONE parallel GPU batch!
    pub async fn consult_turn_wave(&mut self, state: &GameState, map: &HexMap) -> Vec<CommanderMessage> {
        let mut jobs = Vec::with_capacity(8);
        for side in [Side::Axis, Side::Cw] {
            for role in CommanderRole::turn_start_roles() {
                jobs.push(AgentId { side, role });
            }
        }
        self.run_parallel_wave(state, map, &jobs).await
    }

    /// Fires BOTH Front-line Commanders (Axis + CW) simultaneously in ONE parallel GPU batch!
    pub async fn consult_frontline_wave(
        &mut self,
        state: &GameState,
        map: &HexMap,
    ) -> Vec<CommanderMessage> {
        let jobs = [
            AgentId {
                side: Side::Axis,
                role: CommanderRole::Frontline,
            },
            AgentId {
                side: Side::Cw,
                role: CommanderRole::Frontline,
            },
        ];
        self.run_parallel_wave(state, map, &jobs).await
    }

    async fn run_parallel_wave(
        &mut self,
        state: &GameState,
        map: &HexMap,
        agents: &[AgentId],
    ) -> Vec<CommanderMessage> {
        if self.heuristic_only {
            let mut msgs = Vec::with_capacity(agents.len());
            for &agent in agents {
                let raw = fallback_json(agent, state);
                let msg = self.apply_and_record(agent, state, &raw, false, 0, 0, 0.0);
                msgs.push(msg);
            }
            return msgs;
        }

        // Build all grounded prompts + JSON Schemas first (no locks needed!)
        let requests: Vec<(AgentId, String, String, Value)> = agents
            .iter()
            .map(|&agent| {
                let (sys, usr) = build_grounded_prompt(
                    agent,
                    state,
                    map,
                    self.orders_for(agent.side),
                    &self.summaries,
                );
                let schema = build_role_json_schema(agent);
                (agent, sys, usr, schema)
            })
            .collect();

        let client = self.client.clone();
        let url = format!("{}/v1/chat/completions", self.llm_url.trim_end_matches('/'));
        let model = self.model_name.clone();

        // Launch ALL requests concurrently so llama-server (-np 10) batches them on GTX 1080 Ti CUDA!
        let futs = requests.into_iter().map(|(agent, sys, usr, schema)| {
            let c = client.clone();
            let u = url.clone();
            let m = model.clone();
            async move {
                let res = call_llama_structured(&c, &u, &m, &sys, &usr, &schema).await;
                (agent, res)
            }
        });

        let t_wave = Instant::now();
        let results = join_all(futs).await;
        let wave_secs = t_wave.elapsed().as_secs_f64().max(0.001);
        let mut wave_tokens = 0u64;
        let mut msgs = Vec::with_capacity(results.len());

        for (agent, res) in results {
            match res {
                Ok((val, ms, toks, tps)) => {
                    self.telemetry.connected = true;
                    wave_tokens += toks as u64;
                    msgs.push(self.apply_and_record(agent, state, &val, true, ms, toks, tps));
                }
                Err(_) => {
                    let fb = fallback_json(agent, state);
                    msgs.push(self.apply_and_record(agent, state, &fb, false, 0, 0, 0.0));
                }
            }
        }
        if wave_tokens > 0 {
            self.telemetry.total_llm_secs += wave_secs;
            self.telemetry.last_tok_per_sec = wave_tokens as f64 / wave_secs;
            self.telemetry.avg_tok_per_sec =
                self.telemetry.total_tokens as f64 / self.telemetry.total_llm_secs;
        }
        msgs
    }

    fn apply_and_record(
        &mut self,
        agent: AgentId,
        state: &GameState,
        val: &Value,
        used_llm: bool,
        latency_ms: u64,
        tokens: u32,
        tok_per_sec: f64,
    ) -> CommanderMessage {
        let headline = val
            .get("headline")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("Orders Issued")
            .chars()
            .take(54)
            .collect::<String>();
        let summary = val
            .get("summary")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("Holding desert sector and monitoring water and fuel dumps.")
            .chars()
            .take(155)
            .collect::<String>();

        let orders = match agent.side {
            Side::Axis => &mut self.axis_orders,
            Side::Cw => &mut self.cw_orders,
        };
        let default_place = if agent.side == Side::Axis {
            "sidi-barrani"
        } else {
            "bardia"
        };

        let directive_label = match agent.role {
            CommanderRole::CinC => {
                orders.strategic = StrategicDirective {
                    stance: clamp_enum(
                        val.get("stance").and_then(|v| v.as_str()),
                        &["offensive", "defensive", "mobile_defense", "reorganize"],
                        "offensive",
                    ),
                    primary_target: clamp_place(
                        val.get("primary_target").and_then(|v| v.as_str()),
                        default_place,
                    ),
                    secondary_target: clamp_place(
                        val.get("secondary_target").and_then(|v| v.as_str()),
                        if agent.side == Side::Axis { "mersa-matruh" } else { "tobruk" },
                    ),
                    risk_tolerance: clamp_enum(
                        val.get("risk_tolerance").and_then(|v| v.as_str()),
                        &["low", "medium", "high"],
                        "medium",
                    ),
                };
                format!(
                    "{} -> {} / {}",
                    orders.strategic.stance,
                    orders.strategic.primary_target,
                    orders.strategic.secondary_target
                )
            }
            CommanderRole::Logistics => {
                orders.logistics = LogisticsDirective {
                    supply_priority: clamp_enum(
                        val.get("supply_priority").and_then(|v| v.as_str()),
                        &["fuel", "water", "ammo", "balanced", "pasta"],
                        if agent.side == Side::Axis { "pasta" } else { "fuel" },
                    ),
                    forward_dump_place: clamp_place(
                        val.get("forward_dump_place").and_then(|v| v.as_str()),
                        if agent.side == Side::Axis { "bardia" } else { "mersa-matruh" },
                    ),
                    ration_policy: clamp_enum(
                        val.get("ration_policy").and_then(|v| v.as_str()),
                        &["full", "conserve", "emergency"],
                        "full",
                    ),
                };
                format!(
                    "prio:{} dump:{} ({})",
                    orders.logistics.supply_priority,
                    orders.logistics.forward_dump_place,
                    orders.logistics.ration_policy
                )
            }
            CommanderRole::RearArea => {
                orders.rear = RearAreaDirective {
                    garrison_place: clamp_place(
                        val.get("garrison_place").and_then(|v| v.as_str()),
                        if agent.side == Side::Axis { "tobruk" } else { "alexandria" },
                    ),
                    fortify_place: clamp_place(
                        val.get("fortify_place").and_then(|v| v.as_str()),
                        if agent.side == Side::Axis { "bardia" } else { "mersa-matruh" },
                    ),
                    reserve_policy: clamp_enum(
                        val.get("reserve_policy").and_then(|v| v.as_str()),
                        &["hold", "commit_forward", "patrol"],
                        "commit_forward",
                    ),
                };
                format!(
                    "gar:{} fort:{} ({})",
                    orders.rear.garrison_place,
                    orders.rear.fortify_place,
                    orders.rear.reserve_policy
                )
            }
            CommanderRole::Air => {
                // SPI §44.41 Malta Commitment is AXIS-ONLY; CW Air always has 0!
                let mc = if agent.side == Side::Axis {
                    val.get("malta_commitment")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(1)
                        .min(4) as u8
                } else {
                    0
                };
                let allowed_focus: &[&str] = if agent.side == Side::Axis {
                    &["ground_support", "interdiction", "air_superiority", "malta"]
                } else {
                    &["ground_support", "interdiction", "air_superiority"]
                };
                orders.air = AirDirective {
                    mission_focus: clamp_enum(
                        val.get("mission_focus").and_then(|v| v.as_str()),
                        allowed_focus,
                        "ground_support",
                    ),
                    target_place: clamp_place(
                        val.get("target_place").and_then(|v| v.as_str()),
                        default_place,
                    ),
                    malta_commitment: mc,
                };
                if agent.side == Side::Axis {
                    format!(
                        "{} @ {} (Malta:{})",
                        orders.air.mission_focus,
                        orders.air.target_place,
                        orders.air.malta_commitment
                    )
                } else {
                    format!("{} @ {}", orders.air.mission_focus, orders.air.target_place)
                }
            }
            CommanderRole::Frontline => {
                orders.frontline = FrontlineDirective {
                    tactical_posture: clamp_enum(
                        val.get("tactical_posture").and_then(|v| v.as_str()),
                        &["assault", "probe", "hold", "counterattack", "withdraw"],
                        "assault",
                    ),
                    focus_place: clamp_place(
                        val.get("focus_place").and_then(|v| v.as_str()),
                        default_place,
                    ),
                    armor_role: clamp_enum(
                        val.get("armor_role").and_then(|v| v.as_str()),
                        &["spearhead", "flank", "reserve"],
                        "spearhead",
                    ),
                };
                format!(
                    "{} @ {} ({})",
                    orders.frontline.tactical_posture,
                    orders.frontline.focus_place,
                    orders.frontline.armor_role
                )
            }
        };

        if used_llm {
            self.telemetry.total_calls += 1;
            self.telemetry.total_tokens += tokens as u64;
        }

        let id = self.next_msg_id;
        self.next_msg_id += 1;
        let msg = CommanderMessage {
            id,
            turn: state.game_turn,
            opstage: state.opstage,
            side: agent.side,
            role: agent.role,
            persona: agent.historical_persona().into(),
            headline: headline.clone(),
            summary: summary.clone(),
            directive_json: directive_label.clone(),
            used_llm,
            latency_ms,
            tokens,
            tok_per_sec,
        };

        if let Some(s) = self.summaries.get_mut(&agent.key()) {
            s.latest_headline = headline;
            s.latest_summary = summary.clone();
            s.latest_directive = directive_label;
            s.last_turn = state.game_turn;
            s.last_opstage = state.opstage;
            s.total_calls += 1;
            if used_llm {
                s.llm_calls += 1;
                s.avg_tok_per_sec = if s.avg_tok_per_sec == 0.0 {
                    tok_per_sec
                } else {
                    s.avg_tok_per_sec * 0.75 + tok_per_sec * 0.25
                };
            }
            s.recent_notes
                .push(format!("T{}.{}: {}", state.game_turn, state.opstage, summary));
            if s.recent_notes.len() > 3 {
                s.recent_notes.remove(0);
            }
        }

        self.chatter_log.push(msg.clone());
        if self.chatter_log.len() > 600 {
            self.chatter_log.drain(0..100);
        }
        msg
    }
}

/// Build strict JSON Schema per commander role so llama-server constrains enums & places natively!
fn build_role_json_schema(agent: AgentId) -> Value {
    let places: Vec<Value> = VALID_PLACES.iter().map(|&p| json!(p)).collect();
    let place_prop = json!({ "type": "string", "enum": places });
    let headline_prop = json!({ "type": "string" });
    let summary_prop = json!({ "type": "string" });

    let (name, props, req): (&str, Value, Vec<&str>) = match agent.role {
        CommanderRole::CinC => (
            "cinc_orders",
            json!({
                "headline": headline_prop,
                "summary": summary_prop,
                "stance": { "type": "string", "enum": ["offensive", "defensive", "mobile_defense", "reorganize"] },
                "primary_target": place_prop,
                "secondary_target": place_prop,
                "risk_tolerance": { "type": "string", "enum": ["low", "medium", "high"] }
            }),
            vec![
                "headline",
                "summary",
                "stance",
                "primary_target",
                "secondary_target",
                "risk_tolerance",
            ],
        ),
        CommanderRole::Logistics => (
            "logistics_orders",
            json!({
                "headline": headline_prop,
                "summary": summary_prop,
                "supply_priority": {
                    "type": "string",
                    "enum": if agent.side == Side::Axis {
                        vec!["fuel", "water", "ammo", "balanced", "pasta"]
                    } else {
                        vec!["fuel", "water", "ammo", "balanced"]
                    }
                },
                "forward_dump_place": place_prop,
                "ration_policy": { "type": "string", "enum": ["full", "conserve", "emergency"] }
            }),
            vec![
                "headline",
                "summary",
                "supply_priority",
                "forward_dump_place",
                "ration_policy",
            ],
        ),
        CommanderRole::RearArea => (
            "rear_orders",
            json!({
                "headline": headline_prop,
                "summary": summary_prop,
                "garrison_place": place_prop,
                "fortify_place": place_prop,
                "reserve_policy": { "type": "string", "enum": ["hold", "commit_forward", "patrol"] }
            }),
            vec![
                "headline",
                "summary",
                "garrison_place",
                "fortify_place",
                "reserve_policy",
            ],
        ),
        CommanderRole::Air => {
            if agent.side == Side::Axis {
                (
                    "axis_air_orders",
                    json!({
                        "headline": headline_prop,
                        "summary": summary_prop,
                        "mission_focus": { "type": "string", "enum": ["ground_support", "interdiction", "air_superiority", "malta"] },
                        "target_place": place_prop,
                        "malta_commitment": { "type": "integer", "enum": [0, 1, 2, 3, 4] }
                    }),
                    vec![
                        "headline",
                        "summary",
                        "mission_focus",
                        "target_place",
                        "malta_commitment",
                    ],
                )
            } else {
                (
                    "cw_air_orders",
                    json!({
                        "headline": headline_prop,
                        "summary": summary_prop,
                        "mission_focus": { "type": "string", "enum": ["ground_support", "interdiction", "air_superiority"] },
                        "target_place": place_prop
                    }),
                    vec!["headline", "summary", "mission_focus", "target_place"],
                )
            }
        }
        CommanderRole::Frontline => (
            "frontline_orders",
            json!({
                "headline": headline_prop,
                "summary": summary_prop,
                "tactical_posture": { "type": "string", "enum": ["assault", "probe", "hold", "counterattack", "withdraw"] },
                "focus_place": place_prop,
                "armor_role": { "type": "string", "enum": ["spearhead", "flank", "reserve"] }
            }),
            vec![
                "headline",
                "summary",
                "tactical_posture",
                "focus_place",
                "armor_role",
            ],
        ),
    };

    json!({
        "type": "json_schema",
        "json_schema": {
            "name": name,
            "strict": true,
            "schema": {
                "type": "object",
                "properties": props,
                "required": req,
                "additionalProperties": false
            }
        }
    })
}

/// Fast structured CUDA HTTP call with JSON-Schema constrained decoding (and automatic plain-JSON fallback)!
async fn call_llama_structured(
    client: &reqwest::Client,
    url: &str,
    model: &str,
    system: &str,
    user: &str,
    response_format: &Value,
) -> Result<(Value, u64, u32, f64), String> {
    let body = json!({
        "model": model,
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": user}
        ],
        "temperature": 0.4,
        "max_tokens": 128,
        "response_format": response_format,
        "reasoning_format": "none",
        "chat_template_kwargs": { "enable_thinking": false }
    });

    let t0 = Instant::now();
    let resp = client
        .post(url)
        .json(&body)
        .send()
        .await
        .map_err(|e| e.to_string())?;

    // If server rejects json_schema, retry once cleanly without response_format
    let resp = if resp.status().as_u16() == 400 || resp.status().as_u16() == 422 {
        let plain_body = json!({
            "model": model,
            "messages": [
                {"role": "system", "content": system},
                {"role": "user", "content": user}
            ],
            "temperature": 0.4,
            "max_tokens": 128,
            "reasoning_format": "none",
            "chat_template_kwargs": { "enable_thinking": false }
        });
        client
            .post(url)
            .json(&plain_body)
            .send()
            .await
            .map_err(|e| e.to_string())?
    } else {
        resp
    };

    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status()));
    }
    let j: Value = resp.json().await.map_err(|e| e.to_string())?;
    let elapsed_ms = t0.elapsed().as_millis().max(1) as u64;

    let raw_content = j
        .pointer("/choices/0/message/content")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let tokens = j
        .pointer("/usage/completion_tokens")
        .and_then(|v| v.as_u64())
        .unwrap_or(64) as u32;
    let tps = (tokens as f64) / (elapsed_ms as f64 / 1000.0);

    let parsed = extract_json_object(raw_content).ok_or_else(|| "invalid json".to_string())?;
    Ok((parsed, elapsed_ms, tokens, tps))
}

fn extract_json_object(raw: &str) -> Option<Value> {
    let cleaned = if let Some(idx) = raw.find("</think>") {
        &raw[idx + 8..]
    } else {
        raw
    };
    let start = cleaned.find('{')?;
    if let Some(end) = cleaned.rfind('}') {
        if end > start {
            if let Ok(v) = serde_json::from_str::<Value>(&cleaned[start..=end]) {
                return Some(v);
            }
        }
    }
    let slice = cleaned[start..].trim_end();
    for suffix in ["}", "\"}", "\":\"\"}"] {
        let cand = format!("{slice}{suffix}");
        if let Ok(v) = serde_json::from_str::<Value>(&cand) {
            return Some(v);
        }
    }
    None
}

fn clamp_enum(val: Option<&str>, allowed: &[&str], default: &str) -> String {
    if let Some(s) = val {
        let low = s.trim().to_lowercase().replace([' ', '-'], "_");
        for &a in allowed {
            if low == a || low.contains(a) {
                return a.to_string();
            }
        }
    }
    default.to_string()
}

fn clamp_place(val: Option<&str>, default: &str) -> String {
    if let Some(s) = val {
        let low = s.trim().to_lowercase().replace([' ', '_'], "-");
        for &p in VALID_PLACES {
            if low == p || low.contains(p) || p.contains(&low) && low.len() >= 4 {
                return p.to_string();
            }
        }
        if low.len() >= 3 {
            let pfx = &low[..3];
            for &p in VALID_PLACES {
                if p.starts_with(pfx) {
                    return p.to_string();
                }
            }
        }
    }
    default.to_string()
}

/// Build grounded, side-explicit tactical briefing with live city occupancy, supply warnings & teammate memos!
fn build_grounded_prompt(
    agent: AgentId,
    state: &GameState,
    map: &HexMap,
    cur_orders: &SideOrders,
    summaries: &BTreeMap<String, PlayerChatterSummary>,
) -> (String, String) {
    let opp = agent.side.opposite();

    let side_units = state
        .units
        .iter()
        .filter(|u| u.alive() && u.side == agent.side)
        .count();
    let opp_units = state
        .units
        .iter()
        .filter(|u| u.alive() && u.side == opp)
        .count();
    let water_short = state
        .units
        .iter()
        .filter(|u| u.alive() && u.side == agent.side && u.supply_status == SupplyStatus::WaterShort)
        .count();
    let oos_cnt = state
        .units
        .iter()
        .filter(|u| u.alive() && u.side == agent.side && u.supply_status == SupplyStatus::OutOfSupply)
        .count();
    let side_fuel: i64 = state
        .dumps
        .iter()
        .filter(|d| d.side == agent.side && !d.is_major)
        .map(|d| d.fuel_milli / MILLI)
        .sum();
    let side_water: i64 = state
        .dumps
        .iter()
        .filter(|d| d.side == agent.side && !d.is_major)
        .map(|d| d.water_milli / MILLI)
        .sum();
    let planes: u16 = state
        .squadrons
        .iter()
        .filter(|s| s.side == agent.side && map.cells[s.hex].sheet != "M")
        .map(|s| s.ready_planes)
        .sum();

    // Live physical occupation of key cities (so commanders NEVER attack friendly cities or fortify enemy ones!)
    let mut your_cities: Vec<&str> = Vec::new();
    let mut enemy_cities: Vec<&str> = Vec::new();
    let mut empty_cities: Vec<&str> = Vec::new();
    for &p in &[
        "tripoli",
        "benghazi",
        "derna",
        "tobruk",
        "bardia",
        "sollum",
        "sidi-barrani",
        "mersa-matruh",
        "el-alamein",
        "alexandria",
        "cairo",
        "siwa",
        "giarabub",
    ] {
        match state.vp_city_occupier(map, p) {
            Some(s) if s == agent.side => your_cities.push(p),
            Some(_) => enemy_cities.push(p),
            None => empty_cities.push(p),
        }
    }
    let your_str = if your_cities.is_empty() {
        "none".to_string()
    } else {
        your_cities.join(",")
    };
    let enemy_str = if enemy_cities.is_empty() {
        "none".to_string()
    } else {
        enemy_cities.join(",")
    };
    let empty_str = if empty_cities.is_empty() {
        "none".to_string()
    } else {
        empty_cities.iter().take(5).copied().collect::<Vec<_>>().join(",")
    };

    // Determine active front-line sector (closest opposing units)
    let front_sector = state
        .units
        .iter()
        .filter(|u| u.alive() && u.side == agent.side && !u.is_hq && !u.is_commander)
        .filter_map(|u| {
            let best_opp = state
                .units
                .iter()
                .filter(|e| e.alive() && e.side == opp && !e.is_commander)
                .map(|e| map.hex_dist(u.hex, e.hex))
                .min()?;
            Some((best_opp, u.hex))
        })
        .min_by_key(|&(d, _)| d)
        .and_then(|(_, h)| {
            // Find nearest named place to front-line contact hex
            VALID_PLACES
                .iter()
                .filter_map(|&p| map.place_to_idx.get(p).map(|&ph| (map.hex_dist(h, ph), p)))
                .min_by_key(|&(d, _)| d)
                .map(|(_, p)| p)
        })
        .unwrap_or("sidi-barrani");

    // Teammate memo coordination (same side ONLY!)
    let memo = match agent.role {
        CommanderRole::CinC => {
            let log_key = AgentId {
                side: agent.side,
                role: CommanderRole::Logistics,
            }
            .key();
            let fl_key = AgentId {
                side: agent.side,
                role: CommanderRole::Frontline,
            }
            .key();
            let lm = summaries
                .get(&log_key)
                .map(|s| s.latest_headline.as_str())
                .unwrap_or("supply nominal");
            let fm = summaries
                .get(&fl_key)
                .map(|s| s.latest_headline.as_str())
                .unwrap_or("front holding");
            format!("Staff memos: Log='{}' | Front='{}'", lm, fm)
        }
        _ => {
            let cinc_key = AgentId {
                side: agent.side,
                role: CommanderRole::CinC,
            }
            .key();
            let cm = summaries
                .get(&cinc_key)
                .map(|s| s.latest_headline.as_str())
                .unwrap_or("execute plan");
            format!(
                "C-in-C order: {} -> {} / {} ('{}')",
                cur_orders.strategic.stance,
                cur_orders.strategic.primary_target,
                cur_orders.strategic.secondary_target,
                cm
            )
        }
    };

    let side_geo = if agent.side == Side::Axis {
        "YOUR SIDE: Axis (Italians + Afrika Korps, advancing EAST from Libya into Egypt). ENEMY: Commonwealth (British 8th Army)."
    } else {
        "YOUR SIDE: Commonwealth (British 8th Army, defending Egypt & counterattacking WEST into Libya). ENEMY: Axis (Italians + Afrika Korps)."
    };

    let role_rule = match agent.role {
        CommanderRole::CinC => {
            "Pick primary_target & secondary_target from ENEMY_CITIES or EMPTY_CITIES (never attack YOUR_CITIES). Keep headline <=5 words, summary <=14 words."
        }
        CommanderRole::Logistics => {
            "Pick forward_dump_place from YOUR_CITIES near the front line (never enemy cities). Watch fuel, water, and Italian pasta shortages. Keep headline <=5 words, summary <=14 words."
        }
        CommanderRole::RearArea => {
            "Pick garrison_place & fortify_place from YOUR_CITIES (never enemy cities!). Fortifying requires engineers & stores. Keep headline <=5 words, summary <=14 words."
        }
        CommanderRole::Air => {
            if agent.side == Side::Axis {
                "Pick target_place from ENEMY_CITIES or FRONT_SECTOR. Higher malta_commitment (0..4) SUPPRESSES Malta & REDUCES Axis convoy losses (Levels II-IV have finite turns!). Keep headline <=5 words, summary <=14 words."
            } else {
                "Pick target_place from ENEMY_CITIES or FRONT_SECTOR. Choose ground_support, interdiction (dumps), or air_superiority (airfields). Keep headline <=5 words, summary <=14 words."
            }
        }
        CommanderRole::Frontline => {
            "Pick focus_place from ENEMY_CITIES, EMPTY_CITIES, or FRONT_SECTOR when attacking, or YOUR_CITIES when holding/withdrawing. Keep headline <=5 words, summary <=14 words."
        }
    };

    let sys = format!(
        "You are {} ({}, {}) in SPI's 1979 Campaign for North Africa. {} {} Reply ONLY with a single JSON object.",
        agent.historical_persona(),
        agent.side.label(),
        agent.role.title(),
        side_geo,
        role_rule,
    );

    let extra = if agent.side == Side::Axis {
        format!(
            "Convoy={} MaltaSupp={}% PastaShort={} POWs={}",
            state.axis_log.axis_convoy_level,
            state.axis_log.malta_suppression_pct,
            state.axis_log.pasta_shortages,
            state.axis_log.prisoners_held
        )
    } else {
        let malta_planes: u16 = state
            .squadrons
            .iter()
            .filter(|s| s.side == Side::Cw && map.cells[s.hex].sheet == "M")
            .map(|s| s.ready_planes)
            .sum();
        format!(
            "RN={} MaltaAir={} POWs={}",
            state.cw_fleet.iter().filter(|s| s.active).count(),
            malta_planes,
            state.cw_log.prisoners_held
        )
    };

    let usr = format!(
        "GT{}/Op{} ({}) Wx={} Init={} Rommel={} | VP Ax:{} CW:{} | FRONT_SECTOR={} | YOUR_CITIES=[{}] | ENEMY_CITIES=[{}] | EMPTY_CITIES=[{}] | Units You:{} Enemy:{} | FwdFuel={} FwdWater={} WaterShort={} OOS={} ReadyAir={} | {} | {}",
        state.game_turn,
        state.opstage,
        state.date_label,
        state.weather.label(),
        state.initiative.label(),
        state.rommel_on_map,
        state.victory.axis_vp,
        state.victory.cw_vp,
        front_sector,
        your_str,
        enemy_str,
        empty_str,
        side_units,
        opp_units,
        side_fuel,
        side_water,
        water_short,
        oos_cnt,
        planes,
        extra,
        memo,
    );

    (sys, usr)
}

fn fallback_json(agent: AgentId, state: &GameState) -> Value {
    match (agent.side, agent.role) {
        (Side::Axis, CommanderRole::CinC) => json!({
            "headline": "Drive East Along Via Balbia",
            "summary": format!("GT{}: Press Axis divisions toward Sidi Barrani and Mersa Matruh while watching fuel.", state.game_turn),
            "stance": "offensive", "primary_target": "sidi-barrani", "secondary_target": "mersa-matruh", "risk_tolerance": "medium"
        }),
        (Side::Axis, CommanderRole::Logistics) => json!({
            "headline": "Protect Fuel & Pasta Water",
            "summary": format!("GT{}: Convoy level {} landing; prioritizing pasta water and forward fuel at Bardia.", state.game_turn, state.axis_log.axis_convoy_level),
            "supply_priority": "pasta", "forward_dump_place": "bardia", "ration_policy": "full"
        }),
        (Side::Axis, CommanderRole::RearArea) => json!({
            "headline": "Fortify Bardia & Tobruk",
            "summary": "Securing coastal ports against Commonwealth flanking columns and reinforcing forward dumps.",
            "garrison_place": "tobruk", "fortify_place": "bardia", "reserve_policy": "commit_forward"
        }),
        (Side::Axis, CommanderRole::Air) => json!({
            "headline": "Regia Aeronautica Ground Support",
            "summary": "Flying close support along the frontier while keeping pressure on Malta convoys.",
            "mission_focus": "ground_support", "target_place": "sidi-barrani", "malta_commitment": 1
        }),
        (Side::Axis, CommanderRole::Frontline) => json!({
            "headline": "Armour Spearhead Forward",
            "summary": "Leading with mobile armour and artillery barrages along the escarpment road.",
            "tactical_posture": "assault", "focus_place": "sidi-barrani", "armor_role": "spearhead"
        }),
        (Side::Cw, CommanderRole::CinC) => json!({
            "headline": "Mobile Defense & Counterstroke",
            "summary": format!("GT{}: Bleed Axis logistics across the desert, then strike hard toward Bardia and Tobruk.", state.game_turn),
            "stance": "mobile_defense", "primary_target": "bardia", "secondary_target": "tobruk", "risk_tolerance": "medium"
        }),
        (Side::Cw, CommanderRole::Logistics) => json!({
            "headline": "Railhead Fuel Push to Matruh",
            "summary": "Countering 9% early-war petrol evaporation by shuttling fuel and water to Mersa Matruh.",
            "supply_priority": "fuel", "forward_dump_place": "mersa-matruh", "ration_policy": "full"
        }),
        (Side::Cw, CommanderRole::RearArea) => json!({
            "headline": "Hold Matruh & Alexandria Box",
            "summary": "Digging defensive fortifications at Mersa Matruh while releasing mobile reserves.",
            "garrison_place": "alexandria", "fortify_place": "mersa-matruh", "reserve_policy": "commit_forward"
        }),
        (Side::Cw, CommanderRole::Air) => json!({
            "headline": "DAF Fighter-Bomber Strikes",
            "summary": "Hurricanes and Blenheims strafing Axis supply columns along the coastal road.",
            "mission_focus": "ground_support", "target_place": "bardia", "malta_commitment": 0
        }),
        (Side::Cw, CommanderRole::Frontline) => json!({
            "headline": "7th Armoured Flank Counterattack",
            "summary": "Cruiser tanks probing the southern desert flank to cut off forward Axis infantry.",
            "tactical_posture": "counterattack", "focus_place": "sidi-barrani", "armor_role": "flank"
        }),
    }
}

use anyhow::{Context, Result};
use cna_data::{CnaDataset, Nation, Side};
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

pub const MILLI: i64 = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Weather {
    Normal,
    Hot,
    Sandstorm,
    Rainstorm,
}

impl Weather {
    pub fn label(self) -> &'static str {
        match self {
            Weather::Normal => "Normal",
            Weather::Hot => "Hot (+5% Fuel/Water Evap / 2× Water)",
            Weather::Sandstorm => "Sandstorm (No Air / ½ CPA)",
            Weather::Rainstorm => "Rainstorm (Mud / No Air)",
        }
    }
}

/// SPI §11.32 Raw-to-Actual strength conversion: divide raw sum by 10, rounding halves up (0 if <=4).
#[inline]
pub fn raw_to_actual(raw: i32) -> i32 {
    if raw <= 4 {
        0
    } else {
        (raw + 5) / 10
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SupplyStatus {
    InSupply,
    WaterShort,
    PastaShort,
    OutOfSupply,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Posture {
    Attack,
    Defend,
    Reserve,
    Patrol,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct HexNeighbor {
    pub to: usize,
    pub road: bool,
    pub track: bool,
    pub railroad: bool,
    pub escarpment_up: bool,
    pub escarpment_down: bool,
    pub pass: bool,
    pub wadi: bool,
    pub ridge: bool,
}

#[derive(Debug, Clone)]
pub struct HexCell {
    pub idx: usize,
    pub id: String,
    pub sheet: String,
    pub gcol: i32,
    pub grow: i32,
    pub terrain: String,
    pub settlement: Option<String>,
    pub coastal: bool,
    pub place_id: Option<String>,
    pub place_name: Option<String>,
    pub is_port: bool,
    pub is_oasis: bool,
    pub water_depleted: bool,
    pub fort_level: u8,
    pub destroyed_tanks: u16,
    pub cp_mot: u8,
    pub cp_non_mot: u8,
    pub breakdown_val: u8,
    pub barrage_shift: i8,
    pub aa_shift: i8,
    pub ca_shift: i8,
    pub stacking_cap: u16,
    pub impassable: bool,
    pub neighbors: [Option<HexNeighbor>; 6],
    pub neighbor_len: u8,
}

impl HexCell {
    #[inline]
    pub fn iter_neighbors(&self) -> impl Iterator<Item = &HexNeighbor> {
        self.neighbors[..self.neighbor_len as usize]
            .iter()
            .filter_map(|o| o.as_ref())
    }
}

#[derive(Debug, Clone)]
pub struct HexMap {
    pub cells: Vec<HexCell>,
    pub id_to_idx: BTreeMap<String, usize>,
    pub place_to_idx: BTreeMap<String, usize>,
    pub track_halves_terrain: bool,
    pub terrain_cp_mot: BTreeMap<String, u8>,
    pub terrain_cp_non_mot: BTreeMap<String, u8>,
    pub terrain_breakdown: BTreeMap<String, u8>,
    pub terrain_barrage_shift: BTreeMap<String, i8>,
    pub terrain_aa_shift: BTreeMap<String, i8>,
    pub terrain_ca_shift: BTreeMap<String, i8>,
    pub terrain_stacking_tenths: BTreeMap<String, u16>,
}

fn parse_hex_coords(id: &str) -> Option<(i32, i32)> {
    let bytes = id.as_bytes();
    if bytes.len() < 5 {
        return None;
    }
    let sheet_idx = match bytes[0] as char {
        'A' => 0,
        'B' => 1,
        'C' => 2,
        'D' => 3,
        'E' => 4,
        _ => return None,
    };
    // SPI CNA hex ID format: <Sheet><Row 01..61 South->North><Col 01..33 West->East>
    let row: i32 = id[1..3].parse().ok()?;
    let col: i32 = id[3..5].parse().ok()?;
    Some((sheet_idx * 33 + (col - 1), 62 - row))
}

impl HexMap {
    pub fn build(ds: &CnaDataset) -> Self {
        let mut cells = Vec::with_capacity(ds.hexes.len());
        let mut id_to_idx = BTreeMap::new();
        let mut coord_to_idx: BTreeMap<(i32, i32), usize> = BTreeMap::new();

        let mut place_by_hex: BTreeMap<String, (String, String, bool)> = BTreeMap::new();
        for p in &ds.places {
            place_by_hex.insert(p.hex.clone(), (p.id.clone(), p.name.clone(), p.port));
            for h in &p.hexes {
                place_by_hex.insert(h.clone(), (p.id.clone(), p.name.clone(), p.port));
            }
        }

        for h in &ds.hexes {
            let (gcol, grow) = parse_hex_coords(&h.id).unwrap_or((-100, -100));
            let idx = cells.len();
            let (place_id, place_name, is_port) = place_by_hex
                .get(&h.id)
                .map(|(a, b, c)| (Some(a.clone()), Some(b.clone()), *c))
                .unwrap_or((None, None, false));
            let is_oasis = h.terrain == "oasis"
                || h.settlement.as_deref() == Some("oasis");
            id_to_idx.insert(h.id.clone(), idx);
            if gcol >= 0 {
                coord_to_idx.insert((gcol, grow), idx);
            }
            // Only sea and Qattara are unconditionally impassable; salt-marsh & swamp depend on road/track/railroad!
            let impassable = matches!(h.terrain.as_str(), "sea" | "qattara");
            let cp_mot = *ds.terrain_cp_mot.get(&h.terrain).unwrap_or(&2);
            let cp_non_mot = *ds.terrain_cp_non_mot.get(&h.terrain).unwrap_or(&2);
            let breakdown_val = *ds.terrain_breakdown.get(&h.terrain).unwrap_or(&4);
            let barrage_shift = *ds.terrain_barrage_shift.get(&h.terrain).unwrap_or(&0);
            let aa_shift = *ds.terrain_aa_shift.get(&h.terrain).unwrap_or(&0);
            let ca_shift = *ds.terrain_ca_shift.get(&h.terrain).unwrap_or(&0);
            let stacking_cap = *ds.terrain_stacking_tenths.get(&h.terrain).unwrap_or(&60);
            // SPI §8.37 / E-031 footnote 4: Alexandria & Cairo are fort level 3; other major cities level 2!
            let fort_level = match place_id.as_deref() {
                Some("alexandria-east" | "alexandria-west" | "cairo") => 3,
                _ if h.settlement.as_deref() == Some("major-city") => 2,
                _ if h.settlement.as_deref() == Some("port") || is_port => 1,
                _ => 0,
            };
            cells.push(HexCell {
                idx,
                id: h.id.clone(),
                sheet: h.sheet.clone(),
                gcol,
                grow,
                terrain: h.terrain.clone(),
                settlement: h.settlement.clone(),
                coastal: h.coastal,
                place_id,
                place_name,
                is_port,
                is_oasis,
                water_depleted: false,
                fort_level,
                destroyed_tanks: 0,
                cp_mot,
                cp_non_mot,
                breakdown_val,
                barrage_shift,
                aa_shift,
                ca_shift,
                stacking_cap,
                impassable,
                neighbors: [None; 6],
                neighbor_len: 0,
            });
        }

        let mut edge_feats: BTreeMap<(usize, usize), (Vec<String>, Option<usize>)> = BTreeMap::new();
        for hs in &ds.hexsides {
            if let (Some(&ia), Some(b_id)) = (id_to_idx.get(&hs.a), hs.b.as_ref()) {
                if let Some(&ib) = id_to_idx.get(b_id) {
                    let up_idx = hs.up.as_ref().and_then(|u| id_to_idx.get(u).copied());
                    let key = if ia < ib { (ia, ib) } else { (ib, ia) };
                    edge_feats.insert(key, (hs.features.clone(), up_idx));
                }
            }
        }
        for seam in &ds.seams {
            for pair in &seam.pairs {
                if let (Some(&ia), Some(&ib)) =
                    (id_to_idx.get(&pair.west), id_to_idx.get(&pair.east))
                {
                    let up_idx = pair.up.as_ref().and_then(|u| id_to_idx.get(u).copied());
                    let key = if ia < ib { (ia, ib) } else { (ib, ia) };
                    edge_feats.insert(key, (pair.features.clone(), up_idx));
                }
            }
        }

        let mut adj: Vec<Vec<usize>> = vec![Vec::with_capacity(6); cells.len()];
        for c in &cells {
            if c.gcol < 0 {
                continue;
            }
            let offsets: [(i32, i32); 6] = if c.grow % 2 == 0 {
                [(-1, 0), (1, 0), (0, -1), (1, -1), (0, 1), (1, 1)]
            } else {
                [(-1, 0), (1, 0), (-1, -1), (0, -1), (-1, 1), (0, 1)]
            };
            for (dc, dr) in offsets {
                if let Some(&nb) = coord_to_idx.get(&(c.gcol + dc, c.grow + dr)) {
                    if nb != c.idx && !adj[c.idx].contains(&nb) {
                        adj[c.idx].push(nb);
                    }
                }
            }
        }
        for (&(ia, ib), _) in &edge_feats {
            if !adj[ia].contains(&ib) {
                adj[ia].push(ib);
            }
            if !adj[ib].contains(&ia) {
                adj[ib].push(ia);
            }
        }

        for i in 0..cells.len() {
            adj[i].sort_unstable();
            let mut count = 0usize;
            for &nb in &adj[i] {
                if count >= 6 {
                    break;
                }
                let key = if i < nb { (i, nb) } else { (nb, i) };
                let (feats, up_idx) = edge_feats
                    .get(&key)
                    .map(|(f, u)| (f.as_slice(), *u))
                    .unwrap_or((&[], None));
                let has = |s: &str| feats.iter().any(|x| x == s);
                let escarp = has("escarpment") || has("heavy-escarpment");
                let escarpment_up = escarp && up_idx == Some(nb);
                let escarpment_down = escarp && up_idx == Some(i);
                cells[i].neighbors[count] = Some(HexNeighbor {
                    to: nb,
                    road: has("road"),
                    track: has("track"),
                    railroad: has("railroad"),
                    escarpment_up,
                    escarpment_down,
                    pass: has("pass"),
                    wadi: has("wadi"),
                    ridge: has("ridge"),
                });
                count += 1;
            }
            cells[i].neighbor_len = count as u8;
        }

        let mut place_to_idx = BTreeMap::new();
        for p in &ds.places {
            if let Some(&idx) = id_to_idx.get(&p.hex) {
                place_to_idx.insert(p.id.clone(), idx);
            }
        }
        // Standard aliases so scenario/LLM names always resolve cleanly!
        if let Some(&idx) = place_to_idx.get("alexandria-west") {
            place_to_idx.entry("alexandria".into()).or_insert(idx);
        }
        if let Some(&idx) = place_to_idx.get("nofilia") {
            place_to_idx.entry("tripoli".into()).or_insert(idx);
        }
        if let Some(&idx) = place_to_idx.get("el-hamman") {
            place_to_idx.entry("el-alamein".into()).or_insert(idx);
        }

        Self {
            cells,
            id_to_idx,
            place_to_idx,
            track_halves_terrain: ds.track_halves_terrain,
            terrain_cp_mot: ds.terrain_cp_mot.clone(),
            terrain_cp_non_mot: ds.terrain_cp_non_mot.clone(),
            terrain_breakdown: ds.terrain_breakdown.clone(),
            terrain_barrage_shift: ds.terrain_barrage_shift.clone(),
            terrain_aa_shift: ds.terrain_aa_shift.clone(),
            terrain_ca_shift: ds.terrain_ca_shift.clone(),
            terrain_stacking_tenths: ds.terrain_stacking_tenths.clone(),
        }
    }

    #[inline]
    pub fn hex_dist(&self, a: usize, b: usize) -> i32 {
        let ca = &self.cells[a];
        let cb = &self.cells[b];
        if ca.gcol < 0 || cb.gcol < 0 {
            return 999;
        }
        let ax = ca.gcol - (ca.grow - (ca.grow & 1)) / 2;
        let az = ca.grow;
        let ay = -ax - az;
        let bx = cb.gcol - (cb.grow - (cb.grow & 1)) / 2;
        let bz = cb.grow;
        let by = -bx - bz;
        ((ax - bx).abs() + (ay - by).abs() + (az - bz).abs()) / 2
    }

    /// SPI §8.37 + Sept 1979 Errata E-031 exact movement cost in HALF-CPs (1 CP = 2 half-CPs).
    /// Road = 0.5 CP (1 half-CP) motorized, 1.0 CP (2 half-CPs) non-motorized.
    /// Track = exact half of hex terrain CP (`base` half-CPs) per E-031!
    #[inline]
    pub fn move_cost_half(&self, _from: usize, nb: &HexNeighbor, motorized: bool) -> Option<u8> {
        let to = &self.cells[nb.to];
        if to.impassable {
            return None;
        }
        // Swamp: enterable only on road or railroad (R-117: costs road rate)
        if to.terrain == "swamp" {
            if !(nb.road || nb.railroad) {
                return None;
            }
            return Some(if motorized { 1 } else { 2 });
        }
        // Salt marsh: enterable only on road or track (footnote 2)
        if to.terrain == "salt-marsh" && !(nb.road || nb.track) {
            return None;
        }
        if nb.escarpment_up && !nb.road && !nb.pass && !nb.track && motorized {
            return None;
        }
        let base = if motorized { to.cp_mot } else { to.cp_non_mot };
        let mut half_cost: u8 = if nb.road {
            if motorized { 1 } else { 2 }
        } else if to.settlement.as_deref() == Some("major-city") {
            if motorized { 1 } else { 2 }
        } else if nb.track && self.track_halves_terrain {
            // Exact half of (base * 2) half-CPs = base half-CPs!
            base.max(1)
        } else if nb.track {
            2
        } else {
            base.saturating_mul(2)
        };
        if !nb.road {
            if nb.escarpment_up && !nb.pass {
                half_cost = half_cost.saturating_add(12); // +6 CP non-mot
            } else if nb.escarpment_down && !nb.pass {
                let add = if motorized { 16 } else { 8 }; // +8/+4 CP
                half_cost = half_cost.saturating_add(if nb.track { add / 2 } else { add });
            }
            if nb.wadi {
                let add = if motorized { 8 } else { 2 }; // +4/+1 CP
                half_cost = half_cost.saturating_add(if nb.track { add / 2 } else { add });
            }
            if nb.ridge {
                let add = if motorized { 8 } else { 4 }; // +4/+2 CP
                half_cost = half_cost.saturating_add(if nb.track { add / 2 } else { add });
            }
        }
        Some(half_cost.max(1))
    }

    /// Whole-CP convenience wrapper over `move_cost_half`.
    #[inline]
    pub fn move_cost(&self, from: usize, nb: &HexNeighbor, motorized: bool) -> Option<u8> {
        self.move_cost_half(from, nb, motorized).map(|h| (h + 1) / 2)
    }

    #[inline]
    pub fn stacking_cap_tenths(&self, hex: usize) -> u16 {
        self.cells[hex].stacking_cap
    }

    #[inline]
    pub fn breakdown_cost(&self, hex: usize, nb: &HexNeighbor) -> u8 {
        if nb.road {
            1 // 0.5 rounded cleanly at accumulation
        } else if nb.track {
            (self.cells[hex].breakdown_val + 1) / 2
        } else {
            self.cells[hex].breakdown_val
        }
    }
}

// ---------------------------------------------------------------------------
// Active Simulation Entities (1:1 Individual Counters, Squadrons, Fleet, Dumps)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Unit {
    pub uid: u32,
    pub def_id: String,
    pub name: String,
    pub abbrev: String,
    pub side: Side,
    pub nation: Nation,
    pub formation_name: String,
    pub unit_type: String,
    #[serde(default)]
    pub equivalent: String,
    pub hex: usize,
    pub stacking_tenths: u16,
    pub is_hq: bool,
    pub is_armor: bool,
    pub is_artillery: bool,
    pub is_aa: bool,
    pub is_engineer: bool,
    pub is_recce: bool,
    pub is_commander: bool,
    pub is_blockship: bool,
    pub cpa: u8,
    pub cp_used: u8,
    #[serde(default)]
    pub cp_half_used: u16,
    pub max_toe: i32,
    pub cur_toe: i32,
    pub broken_toe: i32,
    /// Raw Anti-Aircraft points (SPI §11.3: not divided by 10)
    pub anti_air: i32,
    /// Raw Barrage points at full TOE (SPI §11.32)
    pub barrage: i32,
    /// Raw Anti-Armour points at full TOE (SPI §11.32)
    pub anti_armour: i32,
    pub armour_protection: i32,
    /// Raw Close Assault Offense at full TOE (SPI §11.32)
    pub ca_off: i32,
    /// Raw Close Assault Defense at full TOE (SPI §11.32)
    pub ca_def: i32,
    pub fuel_rate: i32,
    pub bar_shift: i8,
    pub morale: i32,
    pub cohesion: i8,
    pub breakdown_pts: u8,
    pub fuel_milli: i64,
    pub water_milli: i64,
    pub ammo_milli: i64,
    pub stores_milli: i64,
    pub supply_status: SupplyStatus,
    pub posture: Posture,
    pub engaged: bool, // SPI §15.7 ET (Engaged lock)
    #[serde(default)]
    pub pinned: bool, // SPI §12.6 Barrage pin
    #[serde(default)]
    pub moved_this_stage: bool, // SPI §52.42 Vehicle water only when CP expended
    #[serde(default)]
    pub no_overspend: bool, // SPI §52.6 Pasta shortage forbids CPA overspend
    #[serde(default)]
    pub pre_pasta_cohesion: Option<i8>, // SPI §52.6 Cohesion before -26 pasta collapse
    #[serde(default)]
    pub dry_stages: u8, // Consecutive WaterShort OpStages (§52.52 dehydration)
    pub forward_deployed: bool, // SPI §11.1 Forward vs Back guns/tanks
    pub destroyed: bool,
    pub withdrawn: bool,
}

impl Unit {
    #[inline]
    pub fn alive(&self) -> bool {
        !self.destroyed && !self.withdrawn && self.cur_toe > 0
    }

    #[inline]
    pub fn is_motorized(&self) -> bool {
        self.cpa >= 15 || self.is_armor || self.is_artillery || self.is_aa
    }

    #[inline]
    pub fn ratio(&self) -> f64 {
        if self.max_toe <= 0 {
            0.0
        } else {
            (self.cur_toe as f64 / self.max_toe as f64).clamp(0.0, 1.0)
        }
    }

    /// SPI §11.32 Raw Close Assault Offense scaled by current TOE.
    /// WaterShort or Pinned or Disorganized (-26) units cannot initiate offensive Close Assault!
    #[inline]
    pub fn eff_raw_ca_off(&self) -> i32 {
        if !self.alive()
            || self.pinned
            || self.cohesion <= -26
            || self.supply_status == SupplyStatus::WaterShort
        {
            return 0;
        }
        ((self.ca_off as f64) * self.ratio()).round() as i32
    }

    /// SPI §11.32 Raw Close Assault Defense scaled by current TOE.
    /// WaterShort halves raw defense (§52.51-52.52); Disorganized (-26) halves defense (§17.3).
    #[inline]
    pub fn eff_raw_ca_def(&self) -> i32 {
        if !self.alive() {
            return 0;
        }
        let mut raw = ((self.ca_def as f64) * self.ratio()).round() as i32;
        if self.supply_status == SupplyStatus::WaterShort {
            raw /= 2;
        }
        if self.cohesion <= -26 {
            raw /= 2;
        }
        raw.max(1)
    }

    /// SPI §11.32 Raw Barrage points scaled by current TOE.
    #[inline]
    pub fn eff_raw_barrage(&self) -> i32 {
        if !self.alive() || self.pinned || self.cohesion <= -26 {
            return 0;
        }
        ((self.barrage as f64) * self.ratio()).round() as i32
    }

    /// SPI §11.32 Raw Anti-Armour points scaled by current TOE.
    #[inline]
    pub fn eff_raw_anti_armour(&self) -> i32 {
        if !self.alive() || self.cohesion <= -26 {
            return 0;
        }
        let mut raw = ((self.anti_armour as f64) * self.ratio()).round() as i32;
        if self.pinned {
            raw /= 2;
        }
        raw
    }

    /// SPI §49.13 / R-041 Effective fuel rate per 5-CP block, proportional to cur_toe / max_toe.
    #[inline]
    pub fn eff_fuel_rate_milli(&self) -> i64 {
        if !self.is_motorized() || self.fuel_rate <= 0 {
            return 0;
        }
        let scaled = (self.fuel_rate as f64) * self.ratio();
        (scaled * MILLI as f64).round().max(250.0) as i64
    }

    /// Actual per-unit CA Offense (for heuristics/UI; stack combat uses raw sum -> raw_to_actual!).
    #[inline]
    pub fn eff_ca_off(&self) -> i32 {
        raw_to_actual(self.eff_raw_ca_off())
    }

    /// Actual per-unit CA Defense (for heuristics/UI; stack combat uses raw sum -> raw_to_actual!).
    #[inline]
    pub fn eff_ca_def(&self) -> i32 {
        raw_to_actual(self.eff_raw_ca_def()).max(if self.alive() { 1 } else { 0 })
    }

    #[inline]
    pub fn eff_barrage(&self) -> i32 {
        raw_to_actual(self.eff_raw_barrage())
    }

    #[inline]
    pub fn eff_anti_armour(&self) -> i32 {
        raw_to_actual(self.eff_raw_anti_armour())
    }

    /// Effective CPA in whole CPs (SPI §8, §29, §52.5 — NO invented PastaShort CPA penalty!).
    #[inline]
    pub fn eff_cpa(&self, weather: Weather) -> u8 {
        if self.is_blockship || self.cohesion <= -26 {
            return 0;
        }
        // §52.51: Water-short vehicles cannot move!
        if self.supply_status == SupplyStatus::WaterShort && self.is_motorized() {
            return 0;
        }
        let mut c = self.cpa;
        if self.supply_status == SupplyStatus::OutOfSupply {
            c /= 2;
        }
        if weather == Weather::Sandstorm {
            c = (c / 2).max(2);
        } else if weather == Weather::Rainstorm {
            c = (c * 2) / 3;
        }
        if self.cohesion <= -12 {
            c = (c / 2).max(2);
        }
        c
    }

    #[inline]
    pub fn eff_cpa_half(&self, weather: Weather) -> u16 {
        (self.eff_cpa(weather) as u16) * 2
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SupplyDump {
    pub id: u32,
    pub side: Side,
    pub name: String,
    pub hex: usize,
    pub is_major: bool,
    pub ammo_milli: i64,
    pub fuel_milli: i64,
    pub stores_milli: i64,
    pub water_milli: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AirFacility {
    pub id: u32,
    pub side: Side,
    pub name: String,
    pub hex: usize,
    pub capacity: u16,
    pub damaged: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AirSquadron {
    pub id: u32,
    pub side: Side,
    pub nation: Nation,
    pub aircraft_id: String,
    pub aircraft_name: String,
    pub is_fighter: bool,
    pub hex: usize,
    pub ready_planes: u16,
    pub refit_planes: u16,
    pub range: u16,
    pub tac_air: i32,
    pub maneuver: i32,
    pub bomb: i32,
    pub fuel_per_plane: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FleetShip {
    pub name: String,
    pub ship_type: String,
    pub gun_rating: i32,
    pub aa_rating: i32,
    pub active: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TruckPool {
    pub light: i64,
    pub medium: i64,
    pub heavy: i64,
}

impl TruckPool {
    pub fn total(&self) -> i64 {
        self.light + self.medium + self.heavy
    }
    /// SPI §48.2 Exact supply-point carry capacity from `truck-characteristics.json`!
    pub fn carry_supply_points(&self, ds: &CnaDataset, supply_kind: &str) -> i64 {
        let lt = ds
            .trucks
            .get("light")
            .and_then(|r| r.supply_points.get(supply_kind).copied())
            .unwrap_or(5) as i64;
        let md = ds
            .trucks
            .get("medium")
            .and_then(|r| r.supply_points.get(supply_kind).copied())
            .unwrap_or(10) as i64;
        let hv = ds
            .trucks
            .get("heavy")
            .and_then(|r| r.supply_points.get(supply_kind).copied())
            .unwrap_or(15) as i64;
        self.light * lt + self.medium * md + self.heavy * hv
    }
    pub fn carry_tons(&self) -> i64 {
        // Legacy metric: medium-equivalent supply carry capacity
        self.light * 5 + self.medium * 10 + self.heavy * 15
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SideLogistics {
    pub trucks: TruckPool,
    pub pilot_pool: i32,
    pub unused_inf_replacements: i32,
    pub unused_armour_replacements: i32,
    pub prisoners_held: i32,
    pub withdrawal_vp: i32,
    pub fuel_evaporated_milli: i64,
    #[serde(default)]
    pub water_evaporated_milli: i64,
    pub water_consumed_milli: i64,
    pub pasta_water_milli: i64,
    pub pasta_shortages: u32,
    pub convoy_tons_delivered: i64,
    pub convoy_tons_sunk: i64,
    pub breakdown_losses: u32,
    pub vehicles_repaired: u32,
    pub tanks_recovered: u32,
    pub air_sorties: u32,
    pub air_kills: u32,
    pub air_losses: u32,
    pub malta_commitment: u8,
    #[serde(default)]
    pub malta_level_turns_used: [u16; 4],
    #[serde(default)]
    pub malta_suppression_pct: i32,
    pub axis_convoy_level: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameEvent {
    pub id: u64,
    pub turn: u16,
    pub opstage: u8,
    pub category: String, // "turn","move","combat","air","logistics","pasta","reinforcement","naval","victory"
    pub side: Option<Side>,
    pub from_hex: Option<String>,
    pub to_hex: Option<String>,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VictoryAssessment {
    pub axis_vp: i32,
    pub cw_vp: i32,
    pub ratio: f64,
    pub leader: String,
    pub level: String,
    pub automatic_winner: Option<Side>,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameState {
    pub scenario_id: String,
    pub scenario_name: String,
    pub game_turn: u16,
    pub max_turn: u16,
    pub opstage: u8,
    pub date_label: String,
    pub season: String,
    pub weather: Weather,
    pub initiative: Side,
    pub axis_init_rating: i32,
    pub cw_init_rating: i32,
    pub rommel_on_map: bool,
    pub rommel_arrived: bool,
    pub axis_alexandria_cairo_turns: u8,
    pub place_owner: BTreeMap<String, Side>,
    pub finished: bool,
    pub victory: VictoryAssessment,
    pub units: Vec<Unit>,
    pub dumps: Vec<SupplyDump>,
    pub air_facilities: Vec<AirFacility>,
    pub squadrons: Vec<AirSquadron>,
    pub cw_fleet: Vec<FleetShip>,
    pub axis_log: SideLogistics,
    pub cw_log: SideLogistics,
    pub railhead_hex: usize,
    pub next_uid: u32,
    pub next_event_id: u64,
    pub events: Vec<GameEvent>,
    #[serde(skip)]
    pub hex_axis_cnt: Vec<u16>,
    #[serde(skip)]
    pub hex_cw_cnt: Vec<u16>,
    #[serde(skip)]
    pub hex_axis_sp: Vec<u16>,
    #[serde(skip)]
    pub hex_cw_sp: Vec<u16>,
    #[serde(skip)]
    pub hex_axis_zoc: Vec<u16>,
    #[serde(skip)]
    pub hex_cw_zoc: Vec<u16>,
}

// ---------------------------------------------------------------------------
// SPI Dice & Exact Table Helpers (d6, 2d6, d66)
// ---------------------------------------------------------------------------

pub struct SimRng {
    pub rng: StdRng,
}

impl SimRng {
    pub fn new(seed: u64) -> Self {
        Self {
            rng: StdRng::seed_from_u64(seed),
        }
    }
    #[inline]
    pub fn d6(&mut self) -> u8 {
        self.rng.random_range(1..=6)
    }
    #[inline]
    pub fn two_d6(&mut self) -> u8 {
        self.d6() + self.d6()
    }
    #[inline]
    pub fn d66(&mut self) -> u8 {
        self.d6() * 10 + self.d6()
    }
}

fn parse_placement_hex(
    placement: &Value,
    map: &HexMap,
    side: Side,
    ordinal: usize,
) -> Option<usize> {
    if let Some(h) = placement.get("hex").and_then(|v| v.as_str()) {
        if let Some(&idx) = map.id_to_idx.get(h) {
            return Some(idx);
        }
    }
    if let Some(p_val) = placement.get("place") {
        if let Some(p) = p_val.as_str() {
            if let Some(&idx) = map.place_to_idx.get(p) {
                return Some(idx);
            }
        } else if let Some(arr) = p_val.as_array() {
            for item in arr {
                if let Some(p) = item.as_str() {
                    if let Some(&idx) = map.place_to_idx.get(p) {
                        return Some(idx);
                    }
                }
            }
        }
    }
    if let Some(arr) = placement.get("hexes").and_then(|v| v.as_array()) {
        if !arr.is_empty() {
            let pick = &arr[ordinal % arr.len()];
            if let Some(h) = pick.as_str() {
                if let Some(&idx) = map.id_to_idx.get(h) {
                    return Some(idx);
                }
            }
        }
        for item in arr {
            if let Some(h) = item.as_str() {
                if let Some(&idx) = map.id_to_idx.get(h) {
                    return Some(idx);
                }
            }
        }
    }
    if let Some(within) = placement.get("within") {
        if let Some(of) = within.get("of").and_then(|v| v.as_str()) {
            if let Some(&idx) = map.id_to_idx.get(of).or_else(|| map.place_to_idx.get(of)) {
                return Some(idx);
            }
        }
    }
    if let Some(bx) = placement.get("box").and_then(|v| v.as_str()) {
        let target = match bx {
            "tripoli" => "nofilia",          // A2703: westernmost coastal port gateway to Tripoli Box
            "tripolitania" => "marble-arch", // A2109: western Tripolitania coastal highway
            _ => "benghazi",
        };
        if let Some(&idx) = map.place_to_idx.get(target) {
            return Some(idx);
        }
    }
    if placement
        .get("air_facility")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        let fallback = if side == Side::Axis {
            ["el-adem", "benina", "tobruk"][ordinal % 3]
        } else {
            ["mersa-matruh", "fuka", "alexandria-west"][ordinal % 3]
        };
        if let Some(&idx) = map
            .place_to_idx
            .get(fallback)
            .or_else(|| map.place_to_idx.get(if side == Side::Axis { "tobruk" } else { "mersa-matruh" }))
        {
            return Some(idx);
        }
    }
    let region = placement.get("region").and_then(|v| v.as_str());
    let sheets: Vec<&str> = placement
        .get("sheets")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str()).collect())
        .unwrap_or_default();
    if region.is_some() || !sheets.is_empty() {
        let fallback_places: &[&str] = match (side, region, sheets.as_slice()) {
            (Side::Axis, _, s) if s.contains(&"C") => &["gambut", "el-adem", "bardia"],
            (Side::Axis, _, s) if s.contains(&"A") || s.contains(&"B") => {
                &["benghazi", "derna", "el-agheila"]
            }
            (Side::Axis, Some("libya"), _) => &["benghazi", "tobruk", "derna"],
            (Side::Cw, _, s) if s.contains(&"C") || s.contains(&"D") => {
                &["mersa-matruh", "fuka", "sidi-barrani"]
            }
            (Side::Cw, _, _) => &["mersa-matruh", "alexandria-west", "cairo"],
            _ => &["tobruk", "benghazi"],
        };
        let pick = fallback_places[ordinal % fallback_places.len()];
        if let Some(&idx) = map
            .place_to_idx
            .get(pick)
            .or_else(|| map.place_to_idx.get(if side == Side::Axis { "benghazi" } else { "mersa-matruh" }))
        {
            return Some(idx);
        }
    }
    None
}

fn collect_unit_tree(
    ds: &CnaDataset,
    root_id: &str,
    alone: bool,
    excluded: &BTreeSet<String>,
    out: &mut Vec<String>,
) {
    if excluded.contains(root_id) {
        return;
    }
    if ds.unit_defs.contains_key(root_id) && !out.iter().any(|x| x == root_id) {
        out.push(root_id.to_string());
    }
    if alone {
        return;
    }
    if let Some(kids) = ds.children_by_parent.get(root_id) {
        for k in kids {
            collect_unit_tree(ds, k, false, excluded, out);
        }
    }
}

fn spawn_single_unit(
    ds: &CnaDataset,
    def_id: &str,
    hex: usize,
    next_uid: &mut u32,
) -> Option<Unit> {
    let def = ds.unit_defs.get(def_id)?;
    let uid = *next_uid;
    *next_uid += 1;
    let is_blockship = def.is_blockship;
    let max_toe = def.toe_points.max(1);
    let cur_toe = def.start_toe.clamp(1, max_toe);
    Some(Unit {
        uid,
        def_id: def.id.clone(),
        name: def.name.clone(),
        abbrev: def.abbrev.clone(),
        side: def.nation.side(),
        nation: def.nation,
        formation_name: def.formation_name.clone(),
        unit_type: def.unit_type.clone(),
        equivalent: def.equivalent.clone(),
        hex,
        stacking_tenths: def.stacking_tenths,
        is_hq: def.is_hq,
        is_armor: def.is_armor,
        is_artillery: def.is_artillery,
        is_aa: def.is_aa,
        is_engineer: def.is_engineer,
        is_recce: def.is_recce,
        is_commander: def.is_commander,
        is_blockship,
        cpa: def.cpa,
        cp_used: 0,
        cp_half_used: 0,
        max_toe,
        cur_toe,
        broken_toe: 0,
        anti_air: def.anti_air,
        barrage: def.barrage,
        anti_armour: def.anti_armour,
        armour_protection: def.armour_protection,
        ca_off: def.ca_off,
        ca_def: def.ca_def,
        fuel_rate: def.fuel_rate,
        bar_shift: def.bar_shift,
        morale: def.morale,
        cohesion: 0,
        breakdown_pts: 0,
        fuel_milli: (def.fuel_rate as i64 * 8 + 10) * MILLI,
        water_milli: (cur_toe as i64 * 4 + 12) * MILLI,
        ammo_milli: (cur_toe as i64 * 8 + 12) * MILLI,
        stores_milli: (cur_toe as i64 * 6 + 10) * MILLI,
        supply_status: SupplyStatus::InSupply,
        posture: Posture::Defend,
        engaged: false,
        pinned: false,
        moved_this_stage: false,
        no_overspend: false,
        pre_pasta_cohesion: None,
        dry_stages: 0,
        forward_deployed: def.is_armor || def.is_artillery,
        destroyed: false,
        withdrawn: false,
    })
}

/// Distribute airframes across friendly airfields respecting facility capacity (30 airfield / 12 strip).
fn spawn_air_planes(
    ds: &CnaDataset,
    side: Side,
    planes: &[cna_data::ScenarioAirPlane],
    af_hexes: &[(usize, u16)],
    fallback_hex: usize,
    squadrons: &mut Vec<AirSquadron>,
    next_sq: &mut u32,
) {
    let mut used_cap: BTreeMap<usize, u16> = BTreeMap::new();
    for s in squadrons.iter() {
        if s.side == side {
            *used_cap.entry(s.hex).or_insert(0) += s.ready_planes + s.refit_planes;
        }
    }

    for (pi, pl) in planes.iter().enumerate() {
        let total = pl
            .available
            .or(pl.count)
            .or(pl.refitted)
            .or(pl.ready)
            .unwrap_or(0);
        if total == 0 {
            continue;
        }
        let ready_total = pl.ready.or(pl.refitted).unwrap_or(total).min(total);
        let refit_total = total.saturating_sub(ready_total);

        let ac_def = pl
            .aircraft_id
            .as_deref()
            .and_then(|id| ds.aircraft_defs.get(id))
            .or_else(|| {
                let hint = pl.plane_type.as_deref().unwrap_or("").to_lowercase();
                ds.aircraft_defs.values().find(|a| {
                    a.nation.side() == side && (!hint.is_empty() && a.name.to_lowercase().contains(&hint))
                })
            })
            .or_else(|| ds.aircraft_defs.values().find(|a| a.nation.side() == side));

        let Some(ac) = ac_def else {
            continue;
        };

        // Split into realistic squadron chunks (~12-24 planes) spread across available facilities!
        let mut rem_ready = ready_total;
        let mut rem_refit = refit_total;
        let mut chunk_idx = 0usize;
        while rem_ready + rem_refit > 0 {
            // Find least-filled friendly airfield with spare capacity
            let (chosen_hex, room) = af_hexes
                .iter()
                .filter_map(|&(h, cap)| {
                    let used = *used_cap.get(&h).unwrap_or(&0);
                    let free = cap.saturating_sub(used);
                    if free > 0 { Some((h, free)) } else { None }
                })
                .max_by_key(|&(_, free)| free)
                .unwrap_or_else(|| {
                    let h = if af_hexes.is_empty() {
                        fallback_hex
                    } else {
                        af_hexes[(pi + chunk_idx) % af_hexes.len()].0
                    };
                    (h, 24)
                });

            let chunk_cap = room.min(24).max(12);
            let take_ready = rem_ready.min(chunk_cap);
            let take_refit = rem_refit.min(chunk_cap.saturating_sub(take_ready));
            let take_total = take_ready + take_refit;
            if take_total == 0 {
                break;
            }
            rem_ready -= take_ready;
            rem_refit -= take_refit;
            *used_cap.entry(chosen_hex).or_insert(0) += take_total;

            squadrons.push(AirSquadron {
                id: *next_sq,
                side,
                nation: ac.nation,
                aircraft_id: ac.id.clone(),
                aircraft_name: ac.name.clone(),
                is_fighter: ac.is_fighter,
                hex: chosen_hex,
                ready_planes: take_ready,
                refit_planes: take_refit,
                range: ac.range,
                tac_air: ac.tac_air,
                maneuver: ac.maneuver,
                bomb: ac.bomb,
                fuel_per_plane: ac.fuel,
            });
            *next_sq += 1;
            chunk_idx += 1;
        }
    }
}

impl GameState {
    pub fn from_scenario(ds: &CnaDataset, map: &HexMap, scenario_slug: &str) -> Result<Self> {
        let scen = ds
            .scenarios
            .get(scenario_slug)
            .with_context(|| format!("unknown scenario {scenario_slug}"))?;
        let base_scen = scen
            .extends
            .as_deref()
            .and_then(|ext| ext.strip_prefix("scenario:"))
            .and_then(|slug| ds.scenarios.get(slug))
            .unwrap_or(scen);

        let mut units = Vec::new();
        let mut dumps = Vec::new();
        let mut air_facilities = Vec::new();
        let mut squadrons = Vec::new();
        let mut next_uid = 1u32;
        let mut next_dump = 1u32;
        let mut next_af = 1u32;
        let mut next_sq = 1u32;
        let mut axis_log = SideLogistics {
            pilot_pool: 28,
            malta_commitment: 1,
            axis_convoy_level: "B".into(),
            ..Default::default()
        };
        let mut cw_log = SideLogistics {
            pilot_pool: 24,
            malta_commitment: 0,
            ..Default::default()
        };

        let mut spawned_defs: BTreeSet<String> = BTreeSet::new();

        for (side_str, side_data) in &base_scen.sides {
            let side = if side_str == "axis" {
                Side::Axis
            } else {
                Side::Cw
            };
            let log = if side == Side::Axis {
                &mut axis_log
            } else {
                &mut cw_log
            };

            // 1. Deploy individual OA counters (full 1:1 granularity — zero dropped deployments!)
            for (dep_idx, dep) in side_data.deployments.iter().enumerate() {
                for (k, &v) in &dep.trucks {
                    match k.as_str() {
                        "light" => log.trucks.light += v,
                        "medium" => log.trucks.medium += v,
                        "heavy" => log.trucks.heavy += v,
                        _ => {}
                    }
                }
                let Some(hex) = parse_placement_hex(&dep.placement, map, side, dep_idx) else {
                    continue;
                };
                for du in &dep.units {
                    let mut excluded: BTreeSet<String> = BTreeSet::new();
                    for ex in du.detached.iter().chain(du.less.iter()) {
                        excluded.insert(ex.clone());
                    }
                    let mut to_spawn: Vec<String> = Vec::new();
                    if let Some(u_id) = &du.unit {
                        collect_unit_tree(ds, u_id, du.alone, &excluded, &mut to_spawn);
                    } else if let Some(form_id) = &du.formation {
                        let mut f_units: Vec<String> = ds
                            .unit_defs
                            .values()
                            .filter(|d| &d.formation_id == form_id)
                            .map(|d| d.id.clone())
                            .collect();
                        f_units.sort();
                        for fid in f_units {
                            if !excluded.contains(&fid) {
                                to_spawn.push(fid);
                            }
                        }
                    }
                    for att in &du.attached {
                        collect_unit_tree(ds, att, false, &excluded, &mut to_spawn);
                    }

                    for def_id in to_spawn {
                        if spawned_defs.contains(&def_id) {
                            continue;
                        }
                        spawned_defs.insert(def_id.clone());
                        let place_hex = find_stackable_hex(map, &units, side, hex, 10);
                        if let Some(u) = spawn_single_unit(ds, &def_id, place_hex, &mut next_uid) {
                            units.push(u);
                        }
                    }
                }
            }

            // 1b. Ingest top-level scenario convoy truck pools (420 Axis + 195 CW trucks!)
            for tg in &side_data.trucks {
                for (k, &v) in &tg.trucks {
                    match k.as_str() {
                        "light" => log.trucks.light += v,
                        "medium" => log.trucks.medium += v,
                        "heavy" => log.trucks.heavy += v,
                        _ => {}
                    }
                }
            }

            // 2. Supply Dumps (skip dummy-dumps; properly initialize Tripoli/Alex/Cairo major depots & water!)
            for (sup_idx, sup) in side_data.supply.iter().enumerate() {
                if sup.kind.as_deref() == Some("dummy-dump") {
                    continue;
                }
                let Some(hex) = parse_placement_hex(&sup.placement, map, side, sup_idx) else {
                    continue;
                };
                let is_tripoli_box =
                    sup.placement.get("box").and_then(|v| v.as_str()) == Some("tripoli");
                let is_major = is_tripoli_box
                    || matches!(
                        sup.kind.as_deref(),
                        Some("major-supply-depot") | Some("unlimited")
                    );
                let name = if is_tripoli_box {
                    "Tripoli Major Depot".to_string()
                } else {
                    map.cells[hex]
                        .place_name
                        .clone()
                        .unwrap_or_else(|| format!("Dump {}", map.cells[hex].id))
                };
                let default_water = if is_major {
                    5000
                } else if map.cells[hex].is_port
                    || map.cells[hex].settlement.as_deref() == Some("major-city")
                {
                    400
                } else {
                    200
                };
                let default_stock = if is_major { 600 } else { 50 };
                dumps.push(SupplyDump {
                    id: next_dump,
                    side,
                    name,
                    hex,
                    is_major,
                    ammo_milli: sup.ammo.unwrap_or(default_stock) * MILLI,
                    fuel_milli: sup.fuel.unwrap_or(default_stock) * MILLI,
                    stores_milli: sup.stores.unwrap_or(default_stock) * MILLI,
                    water_milli: sup.water.unwrap_or(default_water) * MILLI,
                });
                next_dump += 1;
            }

            // 3. Air Facilities & Real Individual Aircraft Squadrons (Axis + CW North Africa + CW Malta!)
            let mut side_af_hexes: Vec<(usize, u16)> = Vec::new();
            if let Some(air) = &side_data.air {
                // Parse starting pilot pools if provided
                let pilot_sum: i32 = air.pilots.values().copied().sum();
                if pilot_sum > 0 {
                    log.pilot_pool = pilot_sum.max(12);
                }
                if let Some(na) = &air.north_africa {
                    let na_pilots: i32 = na.pilots.values().copied().sum();
                    let m_pilots: i32 = air
                        .malta
                        .as_ref()
                        .map(|m| m.pilots.values().copied().sum())
                        .unwrap_or(0);
                    if na_pilots + m_pilots > 0 {
                        log.pilot_pool = (na_pilots + m_pilots).max(12);
                    }
                }

                for af in &air.facilities {
                    let hex = af
                        .hex
                        .as_deref()
                        .and_then(|h| map.id_to_idx.get(h).copied())
                        .or_else(|| {
                            af.name.as_deref().and_then(|n| {
                                let slug = n.to_lowercase().replace(' ', "-");
                                map.place_to_idx.get(&slug).copied()
                            })
                        });
                    if let Some(h) = hex {
                        let cap = if af.kind == "airfield" { 30 } else { 12 };
                        side_af_hexes.push((h, cap));
                        air_facilities.push(AirFacility {
                            id: next_af,
                            side,
                            name: af
                                .name
                                .clone()
                                .unwrap_or_else(|| format!("Strip {}", map.cells[h].id)),
                            hex: h,
                            capacity: cap,
                            damaged: false,
                        });
                        next_af += 1;
                    }
                }

                // Ensure Axis has Libyan forward airfields (Benina/Benghazi, Derna, El Adem/Tobruk, Tmimi, Gambut)
                // and CW has Mersa Matruh / Fuka / Alexandria if scenario only listed fixed/optional strips!
                if side_af_hexes.len() < 6 {
                    let seed_places: &[(&str, &str, u16)] = if side == Side::Axis {
                        &[
                            ("el-adem", "El Adem Airfield", 30),
                            ("tobruk", "Tobruk Airfield", 30),
                            ("gambut", "Gambut Airfield", 30),
                            ("derna", "Derna Airfield", 30),
                            ("benina", "Benina Airfield", 30),
                            ("benghazi", "Benghazi Airfield", 30),
                            ("barce", "Barce Airfield", 30),
                            ("martuba", "Martuba Airfield", 30),
                            ("tmimi", "Tmimi Airfield", 30),
                            ("agedabia", "Agedabia Strip", 12),
                            ("el-agheila", "El Agheila Strip", 12),
                            ("nofilia", "Tripoli Forward Airfield", 30),
                        ]
                    } else {
                        &[
                            ("mersa-matruh", "Mersa Matruh Airfield", 30),
                            ("fuka", "Fuka Airfield", 30),
                            ("sidi-haneish", "Sidi Haneish Airfield", 30),
                            ("maaten-baggush", "Maaten Baggush Strip", 12),
                            ("alexandria-west", "Dekheila Airfield", 30),
                            ("cairo", "Cairo Airfield", 30),
                        ]
                    };
                    for &(slug, label, cap) in seed_places {
                        if let Some(&h) = map.place_to_idx.get(slug) {
                            if !side_af_hexes.iter().any(|&(eh, _)| eh == h) {
                                side_af_hexes.push((h, cap));
                                air_facilities.push(AirFacility {
                                    id: next_af,
                                    side,
                                    name: label.to_string(),
                                    hex: h,
                                    capacity: cap,
                                    damaged: false,
                                });
                                next_af += 1;
                            }
                        }
                    }
                }

                let default_hex = side_af_hexes.first().map(|&(h, _)| h).unwrap_or_else(|| {
                    if side == Side::Axis {
                        *map.place_to_idx.get("tobruk").unwrap_or(&0)
                    } else {
                        *map.place_to_idx.get("mersa-matruh").unwrap_or(&0)
                    }
                });

                // Top-level planes (Axis 394 Italian planes!)
                if !air.planes.is_empty() {
                    spawn_air_planes(
                        ds,
                        side,
                        &air.planes,
                        &side_af_hexes,
                        default_hex,
                        &mut squadrons,
                        &mut next_sq,
                    );
                }
                // CW North Africa planes (143 RAF planes!)
                if let Some(na) = &air.north_africa {
                    spawn_air_planes(
                        ds,
                        side,
                        &na.planes,
                        &side_af_hexes,
                        default_hex,
                        &mut squadrons,
                        &mut next_sq,
                    );
                }
                // CW Malta planes (31 RAF planes on Luqa & Takali on Sheet M!)
                if let Some(malta) = &air.malta {
                    let mut malta_afs: Vec<(usize, u16)> = Vec::new();
                    for &(slug, label) in &[("luqa", "Luqa (Malta)"), ("takali", "Takali (Malta)")] {
                        if let Some(&mh) = map.place_to_idx.get(slug) {
                            malta_afs.push((mh, 30));
                            if !air_facilities.iter().any(|af| af.hex == mh) {
                                air_facilities.push(AirFacility {
                                    id: next_af,
                                    side: Side::Cw,
                                    name: label.to_string(),
                                    hex: mh,
                                    capacity: 30,
                                    damaged: false,
                                });
                                next_af += 1;
                            }
                        }
                    }
                    let m_fallback = malta_afs.first().map(|&(h, _)| h).unwrap_or(default_hex);
                    spawn_air_planes(
                        ds,
                        side,
                        &malta.planes,
                        &malta_afs,
                        m_fallback,
                        &mut squadrons,
                        &mut next_sq,
                    );
                }
            }
        }

        // SPI Ruling R-151: San Giorgio blockship is in play in Tobruk in every GT 1 scenario!
        if !spawned_defs.contains("unit:it:the-san-giorgio") {
            if let Some(&tobruk_h) = map.place_to_idx.get("tobruk") {
                if let Some(sg) =
                    spawn_single_unit(ds, "unit:it:the-san-giorgio", tobruk_h, &mut next_uid)
                {
                    spawned_defs.insert("unit:it:the-san-giorgio".to_string());
                    units.push(sg);
                }
            }
        }

        // Ensure SPI §60.34 / §60.44 Major Unlimited Supply Depots exist at Tripoli, Alexandria, and Cairo!
        if !dumps.iter().any(|d| d.side == Side::Axis && d.is_major) {
            let tripoli_h = *map
                .place_to_idx
                .get("tripoli")
                .or_else(|| map.place_to_idx.get("nofilia"))
                .unwrap_or(&0);
            dumps.push(SupplyDump {
                id: next_dump,
                side: Side::Axis,
                name: "Tripoli Major Depot".into(),
                hex: tripoli_h,
                is_major: true,
                ammo_milli: 400 * MILLI,
                fuel_milli: 5000 * MILLI,
                stores_milli: 400 * MILLI,
                water_milli: 5000 * MILLI,
            });
            next_dump += 1;
        }
        for (slug, label) in [
            ("alexandria-west", "Alexandria Major Depot"),
            ("cairo", "Cairo Major Depot"),
        ] {
            if let Some(&h) = map.place_to_idx.get(slug) {
                if !dumps.iter().any(|d| d.side == Side::Cw && d.hex == h && d.is_major) {
                    dumps.push(SupplyDump {
                        id: next_dump,
                        side: Side::Cw,
                        name: label.into(),
                        hex: h,
                        is_major: true,
                        ammo_milli: 15000 * MILLI,
                        fuel_milli: 15000 * MILLI,
                        stores_milli: 15000 * MILLI,
                        water_milli: 15000 * MILLI,
                    });
                    next_dump += 1;
                }
            }
        }

        // Seed default squadrons ONLY if scenario file genuinely omitted aircraft (using REAL IDs!)
        if !squadrons.iter().any(|s| s.side == Side::Axis) {
            let h = *map.place_to_idx.get("tobruk").unwrap_or(&0);
            for (ac_id, cnt) in [
                ("aircraft:it:c-r-42-falco", 18u16),
                ("aircraft:it:sm-79-sparviero", 12u16),
            ] {
                if let Some(ac) = ds.aircraft_defs.get(ac_id) {
                    squadrons.push(AirSquadron {
                        id: next_sq,
                        side: Side::Axis,
                        nation: ac.nation,
                        aircraft_id: ac.id.clone(),
                        aircraft_name: ac.name.clone(),
                        is_fighter: ac.is_fighter,
                        hex: h,
                        ready_planes: cnt,
                        refit_planes: 0,
                        range: ac.range,
                        tac_air: ac.tac_air,
                        maneuver: ac.maneuver,
                        bomb: ac.bomb,
                        fuel_per_plane: ac.fuel,
                    });
                    next_sq += 1;
                }
            }
        }
        if !squadrons.iter().any(|s| s.side == Side::Cw) {
            let h = *map.place_to_idx.get("mersa-matruh").unwrap_or(&0);
            for (ac_id, cnt) in [
                ("aircraft:cw:hurricane-mk-i", 16u16),
                ("aircraft:cw:blenheim-iv", 12u16),
            ] {
                if let Some(ac) = ds.aircraft_defs.get(ac_id) {
                    squadrons.push(AirSquadron {
                        id: next_sq,
                        side: Side::Cw,
                        nation: ac.nation,
                        aircraft_id: ac.id.clone(),
                        aircraft_name: ac.name.clone(),
                        is_fighter: ac.is_fighter,
                        hex: h,
                        ready_planes: cnt,
                        refit_planes: 0,
                        range: ac.range,
                        tac_air: ac.tac_air,
                        maneuver: ac.maneuver,
                        bomb: ac.bomb,
                        fuel_per_plane: ac.fuel,
                    });
                    next_sq += 1;
                }
            }
        }

        // Seed CW Fleet schedule
        let mut cw_fleet = Vec::new();
        for ship in &ds.cw_fleet {
            let active = ship
                .arrival
                .as_ref()
                .map(|a| a.turn <= scen.start.game_turn)
                .unwrap_or(true);
            cw_fleet.push(FleetShip {
                name: ship.ship.clone(),
                ship_type: ship.ship_type.clone(),
                gun_rating: ship.gun_rating,
                aa_rating: ship.aa_rating,
                active,
            });
        }

        // Ensure baseline truck pools if scenario didn't populate any
        if axis_log.trucks.total() == 0 {
            axis_log.trucks = TruckPool {
                light: 40,
                medium: 60,
                heavy: 15,
            };
        }
        if cw_log.trucks.total() == 0 {
            cw_log.trucks = TruckPool {
                light: 35,
                medium: 55,
                heavy: 15,
            };
        }

        let railhead_hex = *map.place_to_idx.get("mersa-matruh").unwrap_or(&0);
        let date_label = format_turn_date(ds, scen.start.game_turn);

        let mut place_owner = BTreeMap::new();
        // Historical Sept 13, 1940 GT 1 regional control for map display (VP itself uses physical occupancy!)
        for p in &ds.places {
            if let Some(&h) = map.place_to_idx.get(&p.id) {
                let owner = if map.cells[h].gcol <= 86 {
                    Side::Axis
                } else {
                    Side::Cw
                };
                place_owner.insert(p.id.clone(), owner);
            }
        }
        let n_hex = map.cells.len();

        let mut st = Self {
            scenario_id: scen.id.clone(),
            scenario_name: scen.name.clone(),
            game_turn: scen.start.game_turn,
            max_turn: scen.end.game_turn,
            opstage: scen.start.opstage,
            date_label,
            season: "autumn".into(),
            weather: Weather::Normal,
            initiative: Side::Axis,
            axis_init_rating: 1,
            cw_init_rating: 3,
            rommel_on_map: false,
            rommel_arrived: false,
            axis_alexandria_cairo_turns: 0,
            place_owner,
            finished: false,
            victory: VictoryAssessment {
                axis_vp: 0,
                cw_vp: 0,
                ratio: 1.0,
                leader: "Draw".into(),
                level: "In Progress".into(),
                automatic_winner: None,
                reason: "Campaign underway".into(),
            },
            units,
            dumps,
            air_facilities,
            squadrons,
            cw_fleet,
            axis_log,
            cw_log,
            railhead_hex,
            next_uid,
            next_event_id: 1,
            events: Vec::new(),
            hex_axis_cnt: vec![0; n_hex],
            hex_cw_cnt: vec![0; n_hex],
            hex_axis_sp: vec![0; n_hex],
            hex_cw_sp: vec![0; n_hex],
            hex_axis_zoc: vec![0; n_hex],
            hex_cw_zoc: vec![0; n_hex],
        };
        st.rebuild_hex_index(map);
        st.compute_initiative_ratings(ds);
        st.victory = st.evaluate_victory(ds, map);
        st.push_event(
            "turn",
            None,
            None,
            None,
            format!(
                "SPI 1:1 Scenario '{}' ready: {} counters, {} dumps, {} airfields, {} squadrons ({} Ax / {} CW planes), {} RN ships",
                st.scenario_name,
                st.units.len(),
                st.dumps.len(),
                st.air_facilities.len(),
                st.squadrons.len(),
                st.squadrons.iter().filter(|s| s.side == Side::Axis).map(|s| (s.ready_planes + s.refit_planes) as u32).sum::<u32>(),
                st.squadrons.iter().filter(|s| s.side == Side::Cw).map(|s| (s.ready_planes + s.refit_planes) as u32).sum::<u32>(),
                st.cw_fleet.iter().filter(|s| s.active).count()
            ),
        );
        Ok(st)
    }

    pub fn push_event(
        &mut self,
        category: &str,
        side: Option<Side>,
        from_hex: Option<String>,
        to_hex: Option<String>,
        summary: String,
    ) {
        let id = self.next_event_id;
        self.next_event_id += 1;
        self.events.push(GameEvent {
            id,
            turn: self.game_turn,
            opstage: self.opstage,
            category: category.to_string(),
            side,
            from_hex,
            to_hex,
            summary,
        });
        if self.events.len() > 2500 {
            self.events.drain(0..500);
        }
    }

    pub fn side_log_mut(&mut self, side: Side) -> &mut SideLogistics {
        match side {
            Side::Axis => &mut self.axis_log,
            Side::Cw => &mut self.cw_log,
        }
    }

    /// Rebuild O(1) flat hex occupancy, stacking & ZOC lookup tables (56 KB, L1/L2 resident).
    pub fn rebuild_hex_index(&mut self, map: &HexMap) {
        let n = map.cells.len();
        if self.hex_axis_cnt.len() != n {
            self.hex_axis_cnt.resize(n, 0);
            self.hex_cw_cnt.resize(n, 0);
            self.hex_axis_sp.resize(n, 0);
            self.hex_cw_sp.resize(n, 0);
            self.hex_axis_zoc.resize(n, 0);
            self.hex_cw_zoc.resize(n, 0);
        } else {
            self.hex_axis_cnt.fill(0);
            self.hex_cw_cnt.fill(0);
            self.hex_axis_sp.fill(0);
            self.hex_cw_sp.fill(0);
            self.hex_axis_zoc.fill(0);
            self.hex_cw_zoc.fill(0);
        }
        for u in &self.units {
            if !u.alive() {
                continue;
            }
            let h = u.hex;
            let sp = if u.is_aa { 0 } else { u.stacking_tenths };
            let exerts_zoc = !u.is_hq && !u.is_commander && u.cur_toe >= 1;
            match u.side {
                Side::Axis => {
                    self.hex_axis_cnt[h] += 1;
                    self.hex_axis_sp[h] = self.hex_axis_sp[h].saturating_add(sp);
                    if exerts_zoc {
                        self.hex_axis_zoc[h] += 1;
                    }
                }
                Side::Cw => {
                    self.hex_cw_cnt[h] += 1;
                    self.hex_cw_sp[h] = self.hex_cw_sp[h].saturating_add(sp);
                    if exerts_zoc {
                        self.hex_cw_zoc[h] += 1;
                    }
                }
            }
            if let Some(pid) = &map.cells[h].place_id {
                self.place_owner.insert(pid.clone(), u.side);
            }
        }
    }

    #[inline]
    pub fn has_enemy_in_hex(&self, hex: usize, side: Side) -> bool {
        match side {
            Side::Axis => self.hex_cw_cnt[hex] > 0,
            Side::Cw => self.hex_axis_cnt[hex] > 0,
        }
    }

    /// SPI §9.3 Exact hex stacking check — O(1) flat array lookup!
    #[inline]
    pub fn hex_stacking_tenths(&self, hex: usize, side: Side) -> u16 {
        match side {
            Side::Axis => self.hex_axis_sp[hex],
            Side::Cw => self.hex_cw_sp[hex],
        }
    }

    #[inline]
    pub fn can_stack(&self, map: &HexMap, hex: usize, side: Side, add_tenths: u16) -> bool {
        if add_tenths == 0 {
            return true;
        }
        self.hex_stacking_tenths(hex, side) + add_tenths <= map.stacking_cap_tenths(hex)
    }

    /// SPI §10 Zone of Control — O(6) flat array lookups instead of O(6*N) scans!
    #[inline]
    pub fn in_enemy_zoc(&self, map: &HexMap, hex: usize, side: Side) -> bool {
        let opp_zoc = match side {
            Side::Axis => &self.hex_cw_zoc,
            Side::Cw => &self.hex_axis_zoc,
        };
        for nb in map.cells[hex].iter_neighbors() {
            if opp_zoc[nb.to] > 0 {
                return true;
            }
        }
        false
    }

    /// SPI §7.2 Exact Initiative Ratings (Axis: 1 Italian-only, 3 German w/o Rommel, 6 Rommel on map!).
    pub fn compute_initiative_ratings(&mut self, ds: &CnaDataset) {
        self.rommel_on_map = self
            .units
            .iter()
            .any(|u| u.alive() && u.is_commander && u.nation == Nation::De);
        let has_german_combat = self.units.iter().any(|u| {
            u.alive() && u.nation == Nation::De && !u.is_hq && !u.is_commander && !u.is_blockship
        });

        let mut cw_rating = 3;
        for row in &ds.initiative.commonwealth {
            if self.game_turn >= row.turns.from && self.game_turn <= row.turns.to {
                cw_rating = row.rating;
                break;
            }
        }
        let target_sit = if self.rommel_on_map {
            "rommel-on-map"
        } else if has_german_combat {
            "german-land-combat-units-no-rommel"
        } else {
            "no-german-combat-units"
        };
        let axis_rating = ds
            .initiative
            .axis
            .iter()
            .find(|r| r.situation == target_sit)
            .map(|r| r.rating)
            .unwrap_or(if self.rommel_on_map {
                6
            } else if has_german_combat {
                3
            } else {
                1
            });

        self.cw_init_rating = cw_rating;
        self.axis_init_rating = axis_rating;
    }

    /// SPI §4.43 & §20: Process historical reinforcements, withdrawals, air arrivals/withdrawals, fleet & replacements.
    pub fn process_reinforcements(&mut self, ds: &CnaDataset, map: &HexMap, rng: &mut SimRng) {
        let gt = self.game_turn;
        let op = self.opstage;

        // 1. Land Reinforcements & Withdrawals (all 278 rows + E-035 errata!)
        let axis_entry = *map
            .place_to_idx
            .get("tripoli")
            .or_else(|| map.place_to_idx.get("benghazi"))
            .unwrap_or(&0);
        let cw_entry = *map
            .place_to_idx
            .get("alexandria-west")
            .or_else(|| map.place_to_idx.get("cairo"))
            .unwrap_or(&0);

        let mut spawned_count = 0usize;
        let mut withdrawn_count = 0usize;
        let existing_defs: BTreeSet<String> = self.units.iter().map(|u| u.def_id.clone()).collect();

        for row in &ds.reinforcements {
            if row.game_turn != gt || row.opstage != op {
                continue;
            }
            let side = if row.side == "axis" {
                Side::Axis
            } else {
                Side::Cw
            };
            let entry = if side == Side::Axis {
                axis_entry
            } else {
                cw_entry
            };

            if row.kind == "arrives" {
                let log = self.side_log_mut(side);
                for (k, &v) in &row.trucks {
                    match k.as_str() {
                        "light" => log.trucks.light += v,
                        "medium" => log.trucks.medium += v,
                        "heavy" => log.trucks.heavy += v,
                        _ => {}
                    }
                }
                let excluded = BTreeSet::new();
                for uid_str in &row.units {
                    let mut tree = Vec::new();
                    collect_unit_tree(ds, uid_str, false, &excluded, &mut tree);
                    for def_id in tree {
                        if existing_defs.contains(&def_id)
                            || self.units.iter().any(|u| u.def_id == def_id)
                        {
                            continue;
                        }
                        let hex = find_stackable_hex(map, &self.units, side, entry, 10);
                        if let Some(u) = spawn_single_unit(ds, &def_id, hex, &mut self.next_uid) {
                            if u.is_commander {
                                self.rommel_arrived = true;
                                self.push_event(
                                    "reinforcement",
                                    Some(Side::Axis),
                                    None,
                                    Some(map.cells[hex].id.clone()),
                                    format!("HISTORICAL ARRIVAL: {} enters North Africa! Axis Initiative Rating jumps to 6 (§7.2)!", u.name),
                                );
                            }
                            self.units.push(u);
                            spawned_count += 1;
                        }
                    }
                }
            } else if row.kind == "withdraws" {
                // SPI §64.75: Mandatory historical schedule withdrawals earn 0 VP (only optional Cairo/Alex voluntary withdrawals earn 0.5/wk)!
                for uid_str in &row.units {
                    for u in &mut self.units {
                        if u.def_id == *uid_str && u.alive() {
                            u.withdrawn = true;
                            withdrawn_count += 1;
                        }
                    }
                }
            }
        }

        if spawned_count > 0 || withdrawn_count > 0 {
            self.rebuild_hex_index(map);
            self.push_event(
                "reinforcement",
                None,
                None,
                None,
                format!(
                    "GT {gt}/Op{op} Reinforcement Schedule (§4.43): +{spawned_count} counter(s) arrived, -{withdrawn_count} withdrawn"
                ),
            );
        }

        // 2. Air Reinforcements & Withdrawals (OpStage 1, spread evenly over month per §34.84!)
        if op == 1 {
            let mut next_sq = self.squadrons.iter().map(|s| s.id).max().unwrap_or(0) + 1;
            for (side, schedule) in [(Side::Cw, &ds.cw_air_reinf), (Side::Axis, &ds.axis_air_reinf)]
            {
                // Eligible North Africa (non-Malta) friendly undamaged airfields
                let mut af_list: Vec<(usize, u16)> = self
                    .air_facilities
                    .iter()
                    .filter(|af| af.side == side && !af.damaged && map.cells[af.hex].sheet != "M")
                    .map(|af| (af.hex, af.capacity))
                    .collect();
                if af_list.is_empty() {
                    af_list.push((if side == Side::Axis { axis_entry } else { cw_entry }, 30));
                }

                // Track current airframe load per airfield hex
                let mut used_cap: BTreeMap<usize, u16> = BTreeMap::new();
                for s in &self.squadrons {
                    if s.side == side && map.cells[s.hex].sheet != "M" {
                        *used_cap.entry(s.hex).or_insert(0) += s.ready_planes + s.refit_planes;
                    }
                }

                for row in schedule {
                    // 2a. Process CW Squadron Withdrawals at start of month!
                    if row.game_turns.from == gt && !row.withdrawals.is_empty() {
                        for wd in &row.withdrawals {
                            let mut to_remove = wd.squadrons.saturating_mul(12);
                            let mark_low = wd.mark.as_deref().unwrap_or("").to_lowercase();
                            for sq in &mut self.squadrons {
                                if to_remove == 0 || sq.side != side {
                                    continue;
                                }
                                let role_ok = match wd.role.as_str() {
                                    "cap" => sq.is_fighter,
                                    "bombing" => !sq.is_fighter && sq.bomb >= 4,
                                    "recon" => sq.bomb <= 5,
                                    _ => true,
                                };
                                let mark_ok = if mark_low.contains("beaufighter") {
                                    sq.aircraft_name.to_lowercase().contains("beaufighter")
                                } else if mark_low.contains("bomb") {
                                    sq.bomb >= 9
                                } else {
                                    true
                                };
                                if role_ok && mark_ok {
                                    let avail = sq.ready_planes + sq.refit_planes;
                                    let take = avail.min(to_remove);
                                    let from_refit = take.min(sq.refit_planes);
                                    sq.refit_planes -= from_refit;
                                    let from_ready = (take - from_refit).min(sq.ready_planes);
                                    sq.ready_planes -= from_ready;
                                    to_remove -= take;
                                }
                            }
                            // Fallback if specific mark didn't satisfy full withdrawal
                            if to_remove > 0 {
                                for sq in &mut self.squadrons {
                                    if to_remove == 0 || sq.side != side {
                                        continue;
                                    }
                                    let avail = sq.ready_planes + sq.refit_planes;
                                    let take = avail.min(to_remove);
                                    let from_refit = take.min(sq.refit_planes);
                                    sq.refit_planes -= from_refit;
                                    let from_ready = (take - from_refit).min(sq.ready_planes);
                                    sq.ready_planes -= from_ready;
                                    to_remove -= take;
                                }
                            }
                        }
                    }

                    // 2b. Spread monthly air arrivals across from..=to turns (§34.84) respecting airfield capacity!
                    if gt >= row.game_turns.from && gt <= row.game_turns.to {
                        let span = (row.game_turns.to - row.game_turns.from + 1).max(1);
                        let offset = gt - row.game_turns.from;
                        for item in &row.arrivals {
                            let total_cnt = item.count.unwrap_or(8);
                            let per_turn = total_cnt / span
                                + if offset < (total_cnt % span) { 1 } else { 0 };
                            if per_turn == 0 {
                                continue;
                            }
                            let ac = item
                                .aircraft_id
                                .as_deref()
                                .and_then(|id| ds.aircraft_defs.get(id))
                                .or_else(|| {
                                    ds.aircraft_defs.values().find(|a| {
                                        a.nation.side() == side
                                            && a.name
                                                .to_lowercase()
                                                .contains(&item.aircraft.to_lowercase())
                                    })
                                });
                            let Some(ac) = ac else {
                                continue;
                            };

                            // Cap theater active airframes to realistic airfield + pilot operational limits
                            // (excess airframes replace worn-out obsolete squadrons or sit in rear reserve).
                            let total_af_cap: u32 = af_list.iter().map(|&(_, c)| c as u32).sum();
                            let current_theater_planes: u32 = self
                                .squadrons
                                .iter()
                                .filter(|s| s.side == side && map.cells[s.hex].sheet != "M")
                                .map(|s| (s.ready_planes + s.refit_planes) as u32)
                                .sum();
                            let max_theater = (total_af_cap.max(360) * 2).min(900);
                            if current_theater_planes >= max_theater {
                                // Upgrade oldest/weakest squadron with new aircraft instead of infinitely bloating count!
                                if let Some(weak) = self
                                    .squadrons
                                    .iter_mut()
                                    .filter(|s| {
                                        s.side == side
                                            && s.is_fighter == ac.is_fighter
                                            && map.cells[s.hex].sheet != "M"
                                            && (s.tac_air + s.bomb) < (ac.tac_air + ac.bomb)
                                    })
                                    .min_by_key(|s| s.tac_air + s.bomb)
                                {
                                    weak.aircraft_id = ac.id.clone();
                                    weak.aircraft_name = ac.name.clone();
                                    weak.nation = ac.nation;
                                    weak.range = ac.range;
                                    weak.tac_air = ac.tac_air;
                                    weak.maneuver = ac.maneuver;
                                    weak.bomb = ac.bomb;
                                    weak.fuel_per_plane = ac.fuel;
                                    weak.ready_planes =
                                        (weak.ready_planes + per_turn).min(24);
                                }
                                continue;
                            }

                            // Prefer an existing squadron of this type that still has room (<24 planes)
                            if let Some(existing) = self.squadrons.iter_mut().find(|s| {
                                s.side == side
                                    && s.aircraft_id == ac.id
                                    && map.cells[s.hex].sheet != "M"
                                    && s.ready_planes + s.refit_planes + per_turn <= 24
                            }) {
                                existing.ready_planes += per_turn;
                                *used_cap.entry(existing.hex).or_insert(0) += per_turn;
                            } else {
                                // Place at least-occupied friendly airfield with spare capacity
                                let chosen_hex = af_list
                                    .iter()
                                    .filter_map(|&(h, cap)| {
                                        let u = *used_cap.get(&h).unwrap_or(&0);
                                        let free = cap.saturating_sub(u);
                                        if free > 0 { Some((h, free)) } else { None }
                                    })
                                    .max_by_key(|&(_, free)| free)
                                    .map(|(h, _)| h)
                                    .unwrap_or(af_list[0].0);
                                *used_cap.entry(chosen_hex).or_insert(0) += per_turn;
                                self.squadrons.push(AirSquadron {
                                    id: next_sq,
                                    side,
                                    nation: ac.nation,
                                    aircraft_id: ac.id.clone(),
                                    aircraft_name: ac.name.clone(),
                                    is_fighter: ac.is_fighter,
                                    hex: chosen_hex,
                                    ready_planes: per_turn,
                                    refit_planes: 0,
                                    range: ac.range,
                                    tac_air: ac.tac_air,
                                    maneuver: ac.maneuver,
                                    bomb: ac.bomb,
                                    fuel_per_plane: ac.fuel,
                                });
                                next_sq += 1;
                            }
                        }
                    }
                }
            }
            // Prune completely empty squadrons (0 ready + 0 refit after withdrawals/losses)
            self.squadrons
                .retain(|s| s.ready_planes + s.refit_planes > 0);

            // 3. Commonwealth Fleet arrivals/withdrawals (§30)
            for (ship, raw) in self.cw_fleet.iter_mut().zip(ds.cw_fleet.iter()) {
                if let Some(arr) = &raw.arrival {
                    if arr.turn == gt {
                        ship.active = true;
                    }
                }
                if let Some(wd) = &raw.withdrawal {
                    if wd.turn == gt {
                        ship.active = false;
                    }
                }
            }

            // 4. Monthly Replacement Pools & Tiger Convoy (GT 32, §20.66 / §20.78)
            if gt % 4 == 1 {
                self.axis_log.unused_inf_replacements += 3;
                self.axis_log.unused_armour_replacements += if gt >= 21 { 3 } else { 1 };
                self.cw_log.unused_inf_replacements += 4;
                self.cw_log.unused_armour_replacements += if gt == 32 { 12 } else { 3 }; // GT 32 Tiger Convoy!
                self.axis_log.pilot_pool = (self.axis_log.pilot_pool + 4).min(80);
                self.cw_log.pilot_pool = (self.cw_log.pilot_pool + 4).min(80);
                // Keep Malta air garrison periodically reinforced if depleted
                let malta_planes: u16 = self
                    .squadrons
                    .iter()
                    .filter(|s| s.side == Side::Cw && map.cells[s.hex].sheet == "M")
                    .map(|s| s.ready_planes + s.refit_planes)
                    .sum();
                if malta_planes < 24 {
                    if let Some(msq) = self
                        .squadrons
                        .iter_mut()
                        .find(|s| s.side == Side::Cw && map.cells[s.hex].sheet == "M")
                    {
                        msq.ready_planes += 6;
                    }
                }
                // Apply replacements to damaged units in supply
                self.apply_replacements(Side::Axis, rng);
                self.apply_replacements(Side::Cw, rng);
            }
        }
    }

    fn apply_replacements(&mut self, side: Side, _rng: &mut SimRng) {
        let (mut inf_pool, mut arm_pool) = {
            let l = self.side_log_mut(side);
            let a = l.unused_inf_replacements / 2; // save half for reserves/VP or commit half
            let b = l.unused_armour_replacements / 2;
            (a, b)
        };
        let mut inf_used = 0;
        let mut arm_used = 0;
        for u in &mut self.units {
            if !u.alive() || u.side != side || u.supply_status == SupplyStatus::OutOfSupply {
                continue;
            }
            if u.cur_toe < u.max_toe {
                if u.is_armor && arm_pool > 0 {
                    u.cur_toe += 1;
                    arm_pool -= 1;
                    arm_used += 1;
                } else if !u.is_armor && inf_pool > 0 {
                    u.cur_toe += 1;
                    inf_pool -= 1;
                    inf_used += 1;
                }
            }
        }
        let l = self.side_log_mut(side);
        l.unused_inf_replacements = (l.unused_inf_replacements - inf_used).max(0);
        l.unused_armour_replacements = (l.unused_armour_replacements - arm_used).max(0);
    }

    /// Roll SPI §29 Weather (with Errata E-025 seasons); Rainstorms refill all depleted wells (§52.15).
    pub fn roll_weather(&mut self, ds: &CnaDataset, map: &mut HexMap, rng: &mut SimRng) {
        let mut weather = Weather::Normal;
        let mut season_name = "autumn".to_string();
        let d66 = rng.d66();
        'outer: for row in &ds.weather_rows {
            if row
                .turns
                .iter()
                .any(|tr| self.game_turn >= tr.from && self.game_turn <= tr.to)
            {
                season_name = row.season.clone();
                for (wname, range_opt) in &row.weather {
                    if let Some(r) = range_opt {
                        if r.contains(d66) {
                            weather = match wname.as_str() {
                                "hot" => Weather::Hot,
                                "sandstorm" => Weather::Sandstorm,
                                "rainstorm" => Weather::Rainstorm,
                                _ => Weather::Normal,
                            };
                            break 'outer;
                        }
                    }
                }
                break;
            }
        }
        self.season = season_name;
        self.weather = weather;
        if weather == Weather::Rainstorm {
            // SPI §52.15: Rainstorms refill all depleted wells across the theater!
            for c in &mut map.cells {
                c.water_depleted = false;
            }
        }
    }

    /// SPI §29 Weather (with Errata E-025 seasons), §7.2 Initiative, §55-56 Convoys & Malta,
    /// §49.3 Fuel & §52.44 Water Evaporation, §52.6 Pasta Rule, §22.8/§22.44 Repair!
    pub fn start_game_turn(&mut self, ds: &CnaDataset, map: &mut HexMap, rng: &mut SimRng) {
        self.date_label = format_turn_date(ds, self.game_turn);

        // 1. Season & Weather (§29 + Errata E-025 + §52.15 well refill on Rainstorm)
        self.roll_weather(ds, map, rng);

        // 2. Initiative (§7.2 exact ratings, §60.6 GT 1 locked to Axis, §7.15 ties re-rolled!)
        self.compute_initiative_ratings(ds);
        if self.game_turn == 1 {
            self.initiative = Side::Axis;
        } else {
            let mut ax_roll = 0;
            let mut cw_roll = 0;
            for _ in 0..24 {
                ax_roll = rng.d6() as i32 + self.axis_init_rating;
                cw_roll = rng.d6() as i32 + self.cw_init_rating;
                if ax_roll != cw_roll {
                    break;
                }
            }
            self.initiative = if ax_roll > cw_roll {
                Side::Axis
            } else {
                Side::Cw
            };
        }

        // 3. Axis Convoy System (§55-56) + Inverted Malta Suppression (§44) + CW Supply Delivery
        self.resolve_axis_convoys_and_malta(ds, map, rng);
        self.resolve_cw_supply_inflow(map);

        // 4. SPI §49.3 Exact Fuel Evaporation & §52.44 Water Evaporation:
        //    6% std / 9% CW GT 1-46 (Aug IV 1941 = GT 46!) / +5% Hot on dumps (R-040 vehicle tanks exempt from hot +5%)
        let hot_bonus = if self.weather == Weather::Hot {
            ds.fuel_evap_hot_pct as i64
        } else {
            0
        };
        let mut ax_evap = 0i64;
        let mut cw_evap = 0i64;
        let mut ax_wevap = 0i64;
        let mut cw_wevap = 0i64;
        for d in &mut self.dumps {
            if d.is_major {
                continue; // Unlimited/off-map homeland depots (Cairo, Alexandria, Tripoli box)
            }
            let base = if d.side == Side::Cw && self.game_turn <= 46 {
                ds.fuel_evap_cw_early_pct as i64
            } else {
                ds.fuel_evap_standard_pct as i64
            };
            let pct = base + hot_bonus;
            let floss = (d.fuel_milli * pct) / 100;
            d.fuel_milli = (d.fuel_milli - floss).max(0);
            // SPI §52.44: Water in dumps evaporates at the same rate as fuel!
            let wloss = (d.water_milli * pct) / 100;
            d.water_milli = (d.water_milli - wloss).max(0);
            if d.side == Side::Axis {
                ax_evap += floss;
                ax_wevap += wloss;
            } else {
                cw_evap += floss;
                cw_wevap += wloss;
            }
        }
        // R-040: Unit tank fuel suffers base rate (6% / 9% CW GT 1-46), NOT the +5% hot-weather dump penalty
        for u in &mut self.units {
            if !u.alive() {
                continue;
            }
            let base = if u.side == Side::Cw && self.game_turn <= 46 {
                ds.fuel_evap_cw_early_pct as i64
            } else {
                ds.fuel_evap_standard_pct as i64
            };
            let floss = (u.fuel_milli * base) / 100;
            u.fuel_milli = (u.fuel_milli - floss).max(0);
            let wloss = (u.water_milli * base) / 100;
            u.water_milli = (u.water_milli - wloss).max(0);
            if u.side == Side::Axis {
                ax_evap += floss;
                ax_wevap += wloss;
            } else {
                cw_evap += floss;
                cw_wevap += wloss;
            }
        }
        self.axis_log.fuel_evaporated_milli += ax_evap;
        self.cw_log.fuel_evaporated_milli += cw_evap;
        self.axis_log.water_evaporated_milli += ax_wevap;
        self.cw_log.water_evaporated_milli += cw_wevap;

        // 5. Once-per-Game-Turn Stores Upkeep & SPI §52.6 Italian Pasta Rule (R-060: Italian battalions only!)
        let mut pasta_milli_turn = 0i64;
        let mut pasta_short_turn = 0u32;

        for u in &mut self.units {
            if !u.alive() {
                continue;
            }
            // Refill local unlimited water if in a major city / oasis / CW rail hex before pasta check
            if has_unlimited_water(map, u.hex, u.side, self.railhead_hex) {
                let cap = (u.max_toe as i64 * 4 + 12) * MILLI;
                u.water_milli = u.water_milli.max(cap);
            }

            let stores_need = ((u.cur_toe.max(1) as i64) * MILLI) / 2;
            let mut status = if u.supply_status == SupplyStatus::WaterShort {
                SupplyStatus::WaterShort
            } else {
                SupplyStatus::InSupply
            };

            if u.stores_milli >= stores_need {
                u.stores_milli -= stores_need;
            } else {
                u.stores_milli = 0;
                if status == SupplyStatus::InSupply {
                    status = SupplyStatus::OutOfSupply;
                    u.cohesion = (u.cohesion - 1).max(-26);
                }
            }

            // SPI §52.6 + R-060: +1 water per Italian battalion-equivalent combat unit per Game-Turn!
            let is_it_battalion = u.nation == Nation::It
                && !u.is_hq
                && !u.is_commander
                && !u.is_blockship
                && u.stacking_tenths >= 10;
            if is_it_battalion {
                if u.water_milli >= MILLI {
                    u.water_milli -= MILLI;
                    pasta_milli_turn += MILLI;
                    self.axis_log.water_consumed_milli += MILLI;
                    u.no_overspend = false;
                    // Restore pre-collapse cohesion if pasta water finally arrived!
                    if let Some(prev) = u.pre_pasta_cohesion.take() {
                        u.cohesion = prev.max(u.cohesion);
                    }
                } else {
                    // Actual SPI §52.6 penalty: cannot overspend CPA; if cohesion <= -10, collapse to -26 Disorganized!
                    u.no_overspend = true;
                    pasta_short_turn += 1;
                    if status == SupplyStatus::InSupply {
                        status = SupplyStatus::PastaShort;
                    }
                    if u.cohesion <= -10 && u.pre_pasta_cohesion.is_none() {
                        u.pre_pasta_cohesion = Some(u.cohesion);
                        u.cohesion = -26;
                    }
                }
            }

            // Gradual cohesion recovery when in supply and not disorganized
            if status == SupplyStatus::InSupply && u.cohesion < 0 && u.cohesion > -26 {
                u.cohesion += 1;
            } else if status == SupplyStatus::InSupply && u.cohesion == -26 {
                u.cohesion = -16; // Rally out of Disorganization once resupplied
            }
            u.supply_status = status;
        }
        self.axis_log.pasta_water_milli += pasta_milli_turn;
        self.axis_log.pasta_shortages += pasta_short_turn;

        // 6. SPI §22.8 Vehicle Repair & §22.44 Destroyed Tank Repair (mutably decrements map destroyed_tanks!)
        self.resolve_vehicle_and_tank_repairs(ds, map, rng);

        // 7. Aircraft Refit (§36)
        for sq in &mut self.squadrons {
            if sq.refit_planes > 0 {
                let recovered = (sq.refit_planes + 1) / 2;
                sq.refit_planes -= recovered;
                sq.ready_planes += recovered;
            }
        }

        // 8. Refresh Victory Display (auto-victory full-turn counter checked once per GT at end of OpStage 3)
        self.victory = self.evaluate_victory(ds, map);
        if self.victory.automatic_winner.is_some() {
            self.finished = true;
        }

        self.push_event(
            "turn",
            Some(self.initiative),
            None,
            None,
            format!(
                "GT {} ({}, {}) | Weather: {} | Init: {} (Axis {}+d6 vs CW {}+d6) | Evap: Axis -{:.1}f/-{:.1}w CW -{:.1}f/-{:.1}w | Pasta: {:.1}w ({} short) | Malta supp: {}% | VP: Axis {} vs CW {}",
                self.game_turn,
                self.date_label,
                self.season,
                self.weather.label(),
                self.initiative.label(),
                self.axis_init_rating,
                self.cw_init_rating,
                ax_evap as f64 / MILLI as f64,
                ax_wevap as f64 / MILLI as f64,
                cw_evap as f64 / MILLI as f64,
                cw_wevap as f64 / MILLI as f64,
                pasta_milli_turn as f64 / MILLI as f64,
                pasta_short_turn,
                self.axis_log.malta_suppression_pct,
                self.victory.axis_vp,
                self.victory.cw_vp,
            ),
        );
    }

    /// SPI §55–56 Axis Convoy Level/Capacity, INVERTED §44.41-44.42 Malta Suppression,
    /// §55.3 Port Capacities (with R-027 Tobruk 2/5 cap), and §54.5 Equivalent Weights!
    fn resolve_axis_convoys_and_malta(&mut self, ds: &CnaDataset, map: &HexMap, rng: &mut SimRng) {
        let cal = ds.calendar.get(&self.game_turn);
        let year_str = cal
            .map(|c| c.year.to_string())
            .unwrap_or_else(|| "1940".into());
        let month_idx = cal.map(|c| (c.month.saturating_sub(1)) as usize).unwrap_or(8);

        let level = ds
            .axis_convoy_levels
            .get(&year_str)
            .and_then(|v| v.get(month_idx))
            .and_then(|o| o.as_deref())
            .unwrap_or("B")
            .to_string();
        self.axis_log.axis_convoy_level = level.clone();

        let cap_row = ds.axis_convoy_caps.get(&level);
        let raw_tons = cap_row
            .map(|c| c.fixed_tons + (rng.d6() as i64) * c.tons_per_pip)
            .unwrap_or(10000);
        // SPI §56.5: round up to nearest 1,000 tons
        let base_tons = ((raw_tons + 999) / 1000) * 1000;

        // SPI §44.41: Enforce Campaign Game Malta commitment turn budgets ([unlimited, 25, 12, 12])!
        let limits = self.malta_commitment_limits(ds);
        let requested_lvl = self.axis_log.malta_commitment.min(4);
        let mut effective_lvl = requested_lvl;
        while effective_lvl >= 1 {
            let idx = (effective_lvl - 1) as usize;
            let allowed = limits[idx];
            if allowed.map(|lim| self.axis_log.malta_level_turns_used[idx] < lim).unwrap_or(true) {
                break;
            }
            effective_lvl -= 1;
        }

        // SPI §44.42: Higher Axis Malta commitment -> MORE Axis bombing raids on Malta -> LOWER CW convoy interdiction!
        let mut suppression_pct = 0i64;
        if effective_lvl >= 1 {
            let idx = (effective_lvl - 1) as usize;
            self.axis_log.malta_level_turns_used[idx] =
                self.axis_log.malta_level_turns_used[idx].saturating_add(1);
            let malta_roll = rng.two_d6();
            if let Some(entry) = ds
                .malta_availability
                .iter()
                .find(|r| r.dice == malta_roll)
                .and_then(|r| r.levels.get(idx))
                .and_then(|o| o.as_ref())
            {
                // Axis theater (in_play) + Sicily strategic bombers suppress Malta air facilities!
                suppression_pct = ((entry.in_play + entry.strategic) as i64).clamp(0, 85);
            }
        }
        self.axis_log.malta_suppression_pct = suppression_pct as i32;

        // Suppress Malta RAF squadrons when Axis blitzes Malta heavily
        if suppression_pct >= 30 {
            let hit = if suppression_pct >= 60 { 2u16 } else { 1u16 };
            if let Some(msq) = self
                .squadrons
                .iter_mut()
                .find(|s| s.side == Side::Cw && map.cells[s.hex].sheet == "M" && s.ready_planes > 0)
            {
                let dmg = hit.min(msq.ready_planes);
                msq.ready_planes -= dmg;
                msq.refit_planes += dmg.saturating_sub(1);
            }
        }

        // Base CW interdiction from Malta RAF planes + RN warships + forward CW airbase bonus (§32.66)
        let malta_ready: i64 = self
            .squadrons
            .iter()
            .filter(|s| s.side == Side::Cw && map.cells[s.hex].sheet == "M")
            .map(|s| s.ready_planes as i64)
            .sum();
        let base_malta_threat = ((malta_ready.min(50) * 7) / 10).max(8); // up to 35% threat when unsuppressed
        let suppressed_malta_threat = (base_malta_threat * (100 - suppression_pct)) / 100;

        let active_rn = self.cw_fleet.iter().filter(|s| s.active).count() as i64;
        let rn_threat = (active_rn / 4) * 3; // ~9-18% RN submarine/surface interdiction
        let cw_holds_benghazi_or_tobruk =
            self.place_owner.get("benghazi") == Some(&Side::Cw)
                || self.place_owner.get("tobruk") == Some(&Side::Cw);
        let forward_raf_bonus = if cw_holds_benghazi_or_tobruk { 8 } else { 0 };

        let loss_pct = (suppressed_malta_threat + rn_threat + forward_raf_bonus).clamp(4, 65);
        let sunk_tons = (base_tons * loss_pct) / 100;
        let landed_tons = (base_tons - sunk_tons).max(150);

        self.axis_log.convoy_tons_delivered += landed_tons;
        self.axis_log.convoy_tons_sunk += sunk_tons;

        // Distribute landed tons across Axis-controlled ports respecting SPI §55.3 port-capacity.json (max_tons * 3/GT)!
        // Prefer forward ports (Tobruk/Benghazi/Derna/Bardia) up to cap, overflow to Tripoli Major Depot!
        let mut axis_ports: Vec<(usize, i64, i32)> = self
            .dumps
            .iter()
            .enumerate()
            .filter(|(_, d)| d.side == Side::Axis && (d.is_major || map.cells[d.hex].is_port))
            .map(|(i, d)| {
                let cap_gt = self.port_gt_ton_cap(ds, map, d);
                (i, cap_gt, map.cells[d.hex].gcol)
            })
            .collect();
        // Sort easternmost (forward) first so forward ports unload up to their cap, Tripoli absorbs overflow
        axis_ports.sort_by(|a, b| b.2.cmp(&a.2));

        let eq = &ds.equivalent_weights;
        let mut rem_tons = landed_tons;
        for (idx, cap_gt, _) in axis_ports {
            if rem_tons <= 0 {
                break;
            }
            let take_tons = rem_tons.min(cap_gt);
            rem_tons -= take_tons;

            // SPI §54.5 Equivalent Weights: Fuel = 1/8 t/pt (8 pts/ton!), Ammo = 4 t/pt, Stores = 1 t/pt!
            // (~55% of convoy hold carries reinforcement troops/tanks/trucks/civilians; ~45% is supply cargo:
            //   5% fuel, 25% ammo, 15% stores — Axis does NOT ship water by sea!)
            let fuel_pts = ((take_tons as f64 * 0.05) / eq.fuel_tons_per_pt).round() as i64;
            let ammo_pts = ((take_tons as f64 * 0.25) / eq.ammo_tons_per_pt).round() as i64;
            let stores_pts = ((take_tons as f64 * 0.15) / eq.stores_tons_per_pt).round() as i64;

            let d = &mut self.dumps[idx];
            let port_cap_milli = if d.is_major { 40_000 * MILLI } else { 12_000 * MILLI };
            d.fuel_milli = (d.fuel_milli + fuel_pts * MILLI).min(port_cap_milli);
            d.ammo_milli = (d.ammo_milli + ammo_pts * MILLI).min(port_cap_milli);
            d.stores_milli = (d.stores_milli + stores_pts * MILLI).min(port_cap_milli);
            // Major coastal ports draw local unlimited well water into depot buffer
            if d.is_major || map.cells[d.hex].settlement.as_deref() == Some("major-city") {
                d.water_milli = (d.water_milli + 300 * MILLI).min(8000 * MILLI);
            }
        }
    }

    fn malta_commitment_limits(&self, ds: &CnaDataset) -> [Option<u16>; 4] {
        let mut out = [None, Some(25), Some(12), Some(12)];
        if let Some(row) = ds
            .malta_commitments
            .iter()
            .find(|r| r.scenarios.iter().any(|s| s == &self.scenario_id))
            .or_else(|| ds.malta_commitments.first())
        {
            for i in 0..4 {
                out[i] = match row.levels.get(i).and_then(|o| o.as_ref()) {
                    Some(Value::String(s)) if s == "unlimited" => None,
                    Some(Value::Number(n)) => Some(n.as_u64().unwrap_or(0) as u16),
                    None => Some(0),
                    _ => Some(0),
                };
            }
        }
        out
    }

    /// SPI §55.3 Port Capacity per Game-Turn (3 OpStages × max_tons, with R-027 Tobruk 2/5 efficiency cap!).
    fn port_gt_ton_cap(&self, ds: &CnaDataset, map: &HexMap, d: &SupplyDump) -> i64 {
        if d.is_major && d.name.contains("Tripoli") {
            let per_op = ds
                .port_capacities
                .get("tripoli")
                .map(|p| p.max_tons)
                .unwrap_or(15000);
            return per_op * 3;
        }
        let pid = map.cells[d.hex].place_id.as_deref().unwrap_or("");
        if let Some(pc) = ds.port_capacities.get(pid) {
            if pid == "tobruk" {
                // Ruling R-027: San Giorgio wreck caps Tobruk at efficiency 2/5 (680 tons/OpStage = 2,040t/GT)!
                let san_giorgio_blocks = self
                    .units
                    .iter()
                    .any(|u| u.is_blockship && u.hex == d.hex);
                let per_op = if san_giorgio_blocks {
                    (pc.max_tons * 2) / 5
                } else {
                    pc.max_tons
                };
                return per_op * 3;
            }
            return pc.max_tons * 3;
        }
        1200
    }

    /// SPI §60.44 CW Supply Inflow: Cairo & Alexandria hold UNLIMITED supply; Mersa Matruh railhead fed by rail!
    fn resolve_cw_supply_inflow(&mut self, map: &HexMap) {
        let eq_unlimited = 20_000 * MILLI;
        for d in &mut self.dumps {
            if d.side != Side::Cw {
                continue;
            }
            if d.is_major {
                d.fuel_milli = d.fuel_milli.max(eq_unlimited);
                d.ammo_milli = d.ammo_milli.max(eq_unlimited);
                d.stores_milli = d.stores_milli.max(eq_unlimited);
                d.water_milli = d.water_milli.max(eq_unlimited);
            } else if d.hex == self.railhead_hex || map.cells[d.hex].is_port {
                // Rail / coastal supply line into Mersa Matruh / captured ports
                d.fuel_milli = (d.fuel_milli + 300 * MILLI).min(4000 * MILLI);
                d.ammo_milli = (d.ammo_milli + 150 * MILLI).min(2000 * MILLI);
                d.stores_milli = (d.stores_milli + 180 * MILLI).min(2000 * MILLI);
                d.water_milli = (d.water_milli + 300 * MILLI).min(4000 * MILLI);
            }
        }
    }

    /// SPI §22.8 Vehicle Repair & §22.44 Destroyed Tank Recovery/Repair (mutably decrements destroyed_tanks!).
    fn resolve_vehicle_and_tank_repairs(
        &mut self,
        ds: &CnaDataset,
        map: &mut HexMap,
        rng: &mut SimRng,
    ) {
        for u in &mut self.units {
            if !u.alive() || u.broken_toe <= 0 || u.supply_status == SupplyStatus::OutOfSupply {
                continue;
            }
            let roll = rng.d6();
            let pct = ds
                .vehicle_repair_rows
                .iter()
                .find(|r| r.die.contains(roll))
                .and_then(|r| {
                    if map.cells[u.hex].settlement.as_deref() == Some("major-city") {
                        r.major_facility_percent
                    } else {
                        r.field_tank_percent
                    }
                })
                .unwrap_or(20);
            if pct > 0 {
                let fixed = ((u.broken_toe * pct + 99) / 100).min(u.broken_toe);
                u.broken_toe -= fixed;
                u.cur_toe = (u.cur_toe + fixed).min(u.max_toe);
                if u.side == Side::Axis {
                    self.axis_log.vehicles_repaired += fixed as u32;
                } else {
                    self.cw_log.vehicles_repaired += fixed as u32;
                }
            }
        }

        // §22.44 Destroyed Tank Recovery in hexes controlled by friendly armor/engineers
        let mut recovered_hexes: Vec<(usize, Side)> = Vec::new();
        for c in &map.cells {
            if c.destroyed_tanks == 0 {
                continue;
            }
            if let Some(u) = self
                .units
                .iter()
                .find(|u| u.alive() && u.hex == c.idx && (u.is_armor || u.is_engineer))
            {
                recovered_hexes.push((c.idx, u.side));
            }
        }
        for (h, side) in recovered_hexes {
            if map.cells[h].destroyed_tanks == 0 {
                continue;
            }
            let roll = rng.d6();
            let outcome = ds
                .destroyed_tank_repair_rows
                .iter()
                .find(|r| r.die.contains(roll))
                .and_then(|r| r.field.as_deref())
                .unwrap_or("salvaged");
            match outcome {
                "repaired" => {
                    if let Some(u) = self
                        .units
                        .iter_mut()
                        .find(|u| u.alive() && u.side == side && u.is_armor && u.cur_toe < u.max_toe)
                    {
                        u.cur_toe += 1;
                        map.cells[h].destroyed_tanks = map.cells[h].destroyed_tanks.saturating_sub(1);
                        if side == Side::Axis {
                            self.axis_log.tanks_recovered += 1;
                        } else {
                            self.cw_log.tanks_recovered += 1;
                        }
                    }
                }
                "scrapped" => {
                    // Wreck permanently scrapped and cleared from map!
                    map.cells[h].destroyed_tanks = map.cells[h].destroyed_tanks.saturating_sub(1);
                }
                _ => {}
            }
        }
    }

    pub fn begin_opstage(&mut self) {
        for u in &mut self.units {
            u.cp_used = 0;
            u.cp_half_used = 0;
            u.moved_this_stage = false;
            u.pinned = false;
        }
    }

    /// SPI §52.41-52.43 Per-OpStage Water Consumption, §52.7 Water Availability (with secret depletion!),
    /// §29.1 OpStage Weather Check (OpStages 2-3), and §64.71 End-of-Turn Auto-Victory Tick!
    pub fn end_opstage_logistics(&mut self, ds: &CnaDataset, map: &mut HexMap, rng: &mut SimRng) {
        // OpStages 2 & 3 roll fresh weather (§29.1) — Hot triggers +5% dump evap, Rainstorm refills wells!
        if self.opstage >= 2 {
            self.roll_weather(ds, map, rng);
            if self.weather == Weather::Hot {
                let hot_pct = ds.fuel_evap_hot_pct as i64;
                for d in &mut self.dumps {
                    if d.is_major {
                        continue;
                    }
                    let fl = (d.fuel_milli * hot_pct) / 100;
                    let wl = (d.water_milli * hot_pct) / 100;
                    d.fuel_milli = (d.fuel_milli - fl).max(0);
                    d.water_milli = (d.water_milli - wl).max(0);
                    if d.side == Side::Axis {
                        self.axis_log.fuel_evaporated_milli += fl;
                        self.axis_log.water_evaporated_milli += wl;
                    } else {
                        self.cw_log.fuel_evaporated_milli += fl;
                        self.cw_log.water_evaporated_milli += wl;
                    }
                }
            }
        }

        // SPI §52.7 Water Availability + §52.41-52.43 Per-OpStage Water Expenditure!
        let water_mult: i64 = if self.weather == Weather::Hot { 2 } else { 1 };
        let mut drawn_wells: BTreeMap<usize, i64> = BTreeMap::new();

        for u in &mut self.units {
            if !u.alive() || u.is_blockship {
                continue;
            }
            let h = u.hex;
            // Unlimited sources: major-city, oasis, or CW rail line up to railhead (§52.11, §52.3)
            if has_unlimited_water(map, h, u.side, self.railhead_hex) {
                let cap = (u.max_toe as i64 * 4 + 12) * MILLI;
                u.water_milli = u.water_milli.max(cap);
            } else if !map.cells[h].water_depleted {
                // Village/town or bir: draw once per OpStage on water-availability.json + secret 1-on-d6 depletion!
                let source_key = match map.cells[h].settlement.as_deref() {
                    Some("town") | Some("village") | Some("port") => Some("town"),
                    Some("bir") => Some("bir"),
                    _ => None,
                };
                if let Some(src) = source_key {
                    let pool = drawn_wells.entry(h).or_insert_with(|| {
                        let roll = rng.d6();
                        let res = ds
                            .water_availability
                            .iter()
                            .find(|r| r.source == src)
                            .and_then(|r| r.results.iter().find(|x| x.die == roll));
                        if let Some(r) = res {
                            if r.depletion_check && rng.d6() == 1 {
                                map.cells[h].water_depleted = true;
                            }
                            r.points * MILLI
                        } else {
                            100 * MILLI
                        }
                    });
                    let cap = (u.max_toe as i64 * 4 + 12) * MILLI;
                    let want = (cap - u.water_milli).max(0);
                    let take = want.min(*pool);
                    *pool -= take;
                    u.water_milli += take;
                }
            }

            // §52.41 Foot infantry = 1 water/battalion regardless of TOE;
            // §52.42 Vehicles/motorized = cur_toe water ONLY when CP expended (0 radiator water when stationary!)
            let need_pts: i64 = if u.is_hq || u.is_commander {
                if u.moved_this_stage { 1 } else { 0 }
            } else if !u.is_motorized() {
                1 // Foot battalion: 1 water/OpStage regardless of TOE
            } else if u.moved_this_stage {
                u.cur_toe.max(1) as i64 // Motorized moving: radiator + personnel = cur_toe
            } else {
                0 // Stationary motorized unit expends 0 vehicle water (§52.42)!
            };
            let water_need = need_pts * MILLI * water_mult;

            if water_need == 0 {
                if u.supply_status == SupplyStatus::WaterShort && u.water_milli >= MILLI {
                    u.supply_status = SupplyStatus::InSupply;
                    u.dry_stages = 0;
                }
                continue;
            }

            if u.water_milli >= water_need {
                u.water_milli -= water_need;
                u.dry_stages = 0;
                if u.supply_status == SupplyStatus::WaterShort {
                    u.supply_status = SupplyStatus::InSupply;
                }
            } else {
                u.water_milli = 0;
                u.supply_status = SupplyStatus::WaterShort;
                u.dry_stages = u.dry_stages.saturating_add(1);
                u.cohesion = (u.cohesion - 2).max(-26);
                // §52.52: Consecutive dry OpStages inflict dehydration TOE losses on foot/trapped troops
                if u.dry_stages >= 3 && u.cur_toe > 1 {
                    u.cur_toe -= 1;
                }
            }

            if u.side == Side::Axis {
                self.axis_log.water_consumed_milli += water_need;
            } else {
                self.cw_log.water_consumed_milli += water_need;
            }
        }

        // SPI §64.71: Check once per full Game-Turn (end of OpStage 3) whether Axis held BOTH Alexandria & Cairo in supply!
        if self.opstage == 3 {
            if self.axis_occupies_alexandria_and_cairo_in_supply(map) {
                self.axis_alexandria_cairo_turns = self.axis_alexandria_cairo_turns.saturating_add(1);
            } else {
                self.axis_alexandria_cairo_turns = 0;
            }
        }
    }

    /// SPI §6–10 Movement (exact half-CPs for 0.5 CP road & E-031 tracks) + §21.38 Breakdown + §49.13 5-CP Block Fuel Burn!
    pub fn move_unit_one_hex(
        &mut self,
        ds: &CnaDataset,
        map: &HexMap,
        uid: u32,
        to_hex: usize,
        rng: &mut SimRng,
    ) -> bool {
        let Some(pos) = self.units.iter().position(|u| u.uid == uid) else {
            return false;
        };
        if !self.units[pos].alive() || self.units[pos].is_blockship {
            return false;
        }
        let eff_cpa_half = self.units[pos].eff_cpa_half(self.weather);
        if eff_cpa_half == 0 {
            return false;
        }
        if self.units[pos].engaged {
            // SPI §8.6 Breaking Off costs +4 CP (8 half-CPs)
            if self.units[pos].cp_half_used + 8 > eff_cpa_half {
                return false;
            }
            self.units[pos].cp_half_used += 8;
            self.units[pos].cp_used = ((self.units[pos].cp_half_used + 1) / 2).min(255) as u8;
            self.units[pos].engaged = false;
        }

        let from = self.units[pos].hex;
        let side = self.units[pos].side;
        let stacking_tenths = self.units[pos].stacking_tenths;
        let motorized = self.units[pos].is_motorized();
        let nb = match map.cells[from].iter_neighbors().find(|n| n.to == to_hex) {
            Some(n) => *n,
            None => return false,
        };
        let Some(mut half_cost) = map.move_cost_half(from, &nb, motorized) else {
            return false;
        };
        // SPI §10.3 Entering enemy ZOC costs +2 CP (4 half-CPs)
        if self.in_enemy_zoc(map, to_hex, side) {
            half_cost = half_cost.saturating_add(4);
        }
        if self.has_enemy_in_hex(to_hex, side) {
            return false;
        }
        let add_sp = if self.units[pos].is_aa { 0 } else { stacking_tenths };
        if !self.can_stack(map, to_hex, side, add_sp) {
            return false;
        }

        let prev_half = self.units[pos].cp_half_used;
        let new_half = prev_half.saturating_add(half_cost as u16);
        if new_half > eff_cpa_half {
            return false;
        }

        // SPI §49.13 / R-041: Fuel charged per 5-CP (10 half-CP) ceiling block crossed, scaled by cur_toe/max_toe!
        let prev_blocks = (prev_half + 9) / 10;
        let new_blocks = (new_half + 9) / 10;
        let blocks_crossed = new_blocks.saturating_sub(prev_blocks) as i64;
        let fuel_cost = if motorized && blocks_crossed > 0 {
            self.units[pos].eff_fuel_rate_milli() * blocks_crossed
        } else {
            0
        };
        if motorized && self.units[pos].fuel_milli < fuel_cost {
            return false;
        }

        let exerts_zoc =
            !self.units[pos].is_hq && !self.units[pos].is_commander && self.units[pos].cur_toe >= 1;

        self.units[pos].fuel_milli = (self.units[pos].fuel_milli - fuel_cost).max(0);
        self.units[pos].cp_half_used = new_half;
        self.units[pos].cp_used = ((new_half + 1) / 2).min(255) as u8;
        self.units[pos].moved_this_stage = true;
        self.units[pos].hex = to_hex;

        // O(1) incremental hex index update!
        match side {
            Side::Axis => {
                self.hex_axis_cnt[from] = self.hex_axis_cnt[from].saturating_sub(1);
                self.hex_axis_cnt[to_hex] += 1;
                self.hex_axis_sp[from] = self.hex_axis_sp[from].saturating_sub(add_sp);
                self.hex_axis_sp[to_hex] = self.hex_axis_sp[to_hex].saturating_add(add_sp);
                if exerts_zoc {
                    self.hex_axis_zoc[from] = self.hex_axis_zoc[from].saturating_sub(1);
                    self.hex_axis_zoc[to_hex] += 1;
                }
            }
            Side::Cw => {
                self.hex_cw_cnt[from] = self.hex_cw_cnt[from].saturating_sub(1);
                self.hex_cw_cnt[to_hex] += 1;
                self.hex_cw_sp[from] = self.hex_cw_sp[from].saturating_sub(add_sp);
                self.hex_cw_sp[to_hex] = self.hex_cw_sp[to_hex].saturating_add(add_sp);
                if exerts_zoc {
                    self.hex_cw_zoc[from] = self.hex_cw_zoc[from].saturating_sub(1);
                    self.hex_cw_zoc[to_hex] += 1;
                }
            }
        }
        if let Some(pid) = &map.cells[to_hex].place_id {
            self.place_owner.insert(pid.clone(), side);
        }

        // SPI §21.38 Breakdown Points accumulation & resolution for motorized/armour units
        if motorized {
            let bd_add = map.breakdown_cost(to_hex, &nb);
            self.units[pos].breakdown_pts = self.units[pos].breakdown_pts.saturating_add(bd_add);
            if self.units[pos].breakdown_pts >= 8 && self.units[pos].cur_toe > 1 {
                let bp = self.units[pos].breakdown_pts as i32;
                let bar = self.units[pos].bar_shift;
                self.units[pos].breakdown_pts = 0;
                let loss_pct = lookup_breakdown(ds, bp, bar, rng.d66());
                if loss_pct > 0 {
                    let lost = ((self.units[pos].cur_toe * loss_pct + 99) / 100)
                        .min(self.units[pos].cur_toe - 1);
                    if lost > 0 {
                        self.units[pos].cur_toe -= lost;
                        self.units[pos].broken_toe += lost;
                        if side == Side::Axis {
                            self.axis_log.breakdown_losses += lost as u32;
                        } else {
                            self.cw_log.breakdown_losses += lost as u32;
                        }
                    }
                }
            }
        }

        // Capture undefended enemy supply dumps or airfields!
        for d in &mut self.dumps {
            if d.hex == to_hex && d.side != side && !d.is_major {
                d.side = side;
            }
        }
        for af in &mut self.air_facilities {
            if af.hex == to_hex && af.side != side {
                af.side = side;
            }
        }

        true
    }

    /// SPI §11–18 Full Multi-Unit Combined-Stack Combat:
    /// Barrage (§12.6 + ammo §50.2) -> Retreat Before Assault (§13) -> Anti-Armour (§14.4/§14.6 + destroyed tanks)
    /// -> Close Assault (§15.5-15.7 + E-008 + Assault Size Shift §15.53 + Cohesion Morale §17.4 + 2d6 sums + Prisoners §15.89).
    pub fn resolve_hex_combat(
        &mut self,
        ds: &CnaDataset,
        map: &mut HexMap,
        attacker_side: Side,
        target_hex: usize,
        rng: &mut SimRng,
    ) -> bool {
        let def_side = attacker_side.opposite();

        // Collect all adjacent live attacking units with remaining CP (not pinned, not WaterShort, not Disorganized)
        let atk_indices: Vec<usize> = self
            .units
            .iter()
            .enumerate()
            .filter(|(_, u)| {
                u.alive()
                    && u.side == attacker_side
                    && !u.is_hq
                    && !u.is_commander
                    && !u.is_blockship
                    && !u.pinned
                    && u.cohesion > -26
                    && u.supply_status != SupplyStatus::WaterShort
                    && map.cells[u.hex]
                        .iter_neighbors()
                        .any(|n| n.to == target_hex)
                    && u.cp_half_used + 6 <= u.eff_cpa_half(self.weather)
            })
            .map(|(i, _)| i)
            .collect();

        let def_indices: Vec<usize> = self
            .units
            .iter()
            .enumerate()
            .filter(|(_, u)| u.alive() && u.side == def_side && u.hex == target_hex)
            .map(|(i, _)| i)
            .collect();

        if atk_indices.is_empty() || def_indices.is_empty() {
            return false;
        }

        // Spend Combat CP (4 CP = 8 half-CPs per SPI §11) and mark moved_this_stage (§52.42)
        for &i in &atk_indices {
            let max_h = self.units[i].eff_cpa_half(self.weather);
            self.units[i].cp_half_used = (self.units[i].cp_half_used + 8).min(max_h);
            self.units[i].cp_used = ((self.units[i].cp_half_used + 1) / 2).min(255) as u8;
            self.units[i].moved_this_stage = true;
        }

        let fort_lvl = (map.cells[target_hex].fort_level as usize).min(3);
        let terrain_bar_shift = map.cells[target_hex].barrage_shift as i32
            + ds.fort_barrage_shift[fort_lvl] as i32;
        let terrain_aa_shift =
            map.cells[target_hex].aa_shift as i32 + ds.fort_aa_shift[fort_lvl] as i32;
        let terrain_ca_shift =
            map.cells[target_hex].ca_shift as i32 + ds.fort_ca_shift[fort_lvl] as i32;

        // 1. SPI §12.6 Barrage Phase (sum RAW barrage across stack -> divide by 10 -> real target class & results!)
        let mut atk_raw_barrage: i32 = atk_indices
            .iter()
            .map(|&i| {
                let u = &mut self.units[i];
                let raw = u.eff_raw_barrage();
                let ammo_need = ds.ammo_barrage as i64 * MILLI;
                if raw > 0 && u.ammo_milli >= ammo_need {
                    u.ammo_milli -= ammo_need;
                    raw
                } else {
                    0
                }
            })
            .sum();

        // CW Fleet Coastal Bombardment (§30.3) if target is coastal!
        if attacker_side == Side::Cw && map.cells[target_hex].coastal {
            let rn_guns: i32 = self
                .cw_fleet
                .iter()
                .filter(|s| s.active)
                .map(|s| s.gun_rating)
                .sum();
            atk_raw_barrage += (rn_guns * 3).min(120);
        }

        let atk_actual_barrage = raw_to_actual(atk_raw_barrage);
        let mut barrage_pins = 0i32;
        let mut barrage_hits = 0i32;
        if atk_actual_barrage > 0 {
            // Determine primary target class in defending stack ("armor", "gun", or "infantry")
            let target_class = if def_indices
                .iter()
                .any(|&i| self.units[i].alive() && self.units[i].is_armor)
            {
                "armor"
            } else if def_indices
                .iter()
                .all(|&i| self.units[i].is_artillery || self.units[i].is_aa)
            {
                "gun"
            } else {
                "infantry"
            };
            let res = lookup_barrage(ds, target_class, atk_actual_barrage, terrain_bar_shift, rng.d66());
            match res.as_str() {
                "pinned" => {
                    barrage_pins += 1;
                    for &i in &def_indices {
                        if self.units[i].alive() {
                            self.units[i].pinned = true;
                        }
                    }
                }
                "lose-1" => {
                    barrage_pins += 1;
                    barrage_hits += 1;
                    apply_stack_toe_loss(&mut self.units, &def_indices, 1);
                    for &i in &def_indices {
                        if self.units[i].alive() {
                            self.units[i].pinned = true;
                        }
                    }
                }
                "lose-2" => {
                    barrage_pins += 2;
                    barrage_hits += 2;
                    apply_stack_toe_loss(&mut self.units, &def_indices, 2);
                    for &i in &def_indices {
                        if self.units[i].alive() {
                            self.units[i].pinned = true;
                        }
                    }
                }
                _ => {}
            }
        }

        // 2. SPI §13 Retreat Before Assault if defender is unpinned, heavily outgunned & mobile
        let total_atk_raw_ca: i32 = atk_indices.iter().map(|&i| self.units[i].eff_raw_ca_off()).sum();
        let total_def_raw_ca: i32 = def_indices.iter().map(|&i| self.units[i].eff_raw_ca_def()).sum();
        if total_atk_raw_ca >= total_def_raw_ca * 3
            && total_def_raw_ca > 0
            && map.cells[target_hex].fort_level == 0
        {
            let can_rba = def_indices.iter().all(|&i| {
                !self.units[i].alive()
                    || (!self.units[i].is_blockship
                        && !self.units[i].pinned
                        && self.units[i].is_motorized()
                        && self.units[i].supply_status != SupplyStatus::WaterShort)
            });
            if can_rba {
                if let Some(retreat_hex) = find_retreat_hex(map, &self.units, target_hex, def_side) {
                    for &i in &def_indices {
                        if self.units[i].alive() {
                            self.units[i].hex = retreat_hex;
                        }
                    }
                    self.rebuild_hex_index(map);
                    self.push_event(
                        "combat",
                        Some(attacker_side),
                        Some(map.cells[self.units[atk_indices[0]].hex].id.clone()),
                        Some(map.cells[target_hex].id.clone()),
                        format!(
                            "§13 Retreat Before Assault at {}: defenders withdrew to {}",
                            map.cells[target_hex].id, map.cells[retreat_hex].id
                        ),
                    );
                    return true;
                }
            }
        }

        // 3. SPI §14.4/§14.6 Simultaneous Anti-Armour Phase:
        //    Sum RAW AA -> convert to actual col ("0".."16+") -> look up Damage Points on odd d66 pairs
        //    -> target armor absorbs Damage Points with its Armour Protection Rating (§14.4)!
        let mut atk_raw_aa = 0i32;
        for &i in &atk_indices {
            let raw = self.units[i].eff_raw_anti_armour();
            let need = ds.ammo_anti_armour as i64 * MILLI;
            if raw > 0 && self.units[i].ammo_milli >= need {
                atk_raw_aa += raw;
            }
        }
        let mut def_raw_aa = 0i32;
        for &i in &def_indices {
            let raw = self.units[i].eff_raw_anti_armour();
            let need = ds.ammo_anti_armour as i64 * MILLI;
            if raw > 0 && self.units[i].ammo_milli >= need {
                def_raw_aa += raw;
            }
        }

        let def_has_armor = def_indices
            .iter()
            .any(|&i| self.units[i].is_armor && self.units[i].alive());
        let atk_has_armor = atk_indices
            .iter()
            .any(|&i| self.units[i].is_armor && self.units[i].alive());

        let mut tanks_knocked_out = 0u16;
        if atk_raw_aa > 0 && def_has_armor {
            // Deduct anti-armour ammo from firing attackers (§50.2)
            for &i in &atk_indices {
                if self.units[i].eff_raw_anti_armour() > 0 {
                    let need = ds.ammo_anti_armour as i64 * MILLI;
                    self.units[i].ammo_milli = (self.units[i].ammo_milli - need).max(0);
                }
            }
            let dmg_pts = lookup_anti_armour(ds, atk_raw_aa, terrain_aa_shift, true, rng.d66());
            let ko = apply_armor_damage(&mut self.units, &def_indices, dmg_pts);
            if ko > 0 {
                map.cells[target_hex].destroyed_tanks += ko;
                tanks_knocked_out += ko;
            }
        }
        if def_raw_aa > 0 && atk_has_armor {
            for &i in &def_indices {
                if self.units[i].eff_raw_anti_armour() > 0 {
                    let need = ds.ammo_anti_armour as i64 * MILLI;
                    self.units[i].ammo_milli = (self.units[i].ammo_milli - need).max(0);
                }
            }
            let dmg_pts = lookup_anti_armour(ds, def_raw_aa, 0, false, rng.d66());
            let ko = apply_armor_damage(&mut self.units, &atk_indices, dmg_pts);
            if ko > 0 {
                let ah = self.units[atk_indices[0]].hex;
                map.cells[ah].destroyed_tanks += ko;
                tanks_knocked_out += ko;
            }
        }

        // 4. SPI §15.5–15.7 Close Assault:
        //    Sum RAW CA across stack -> divide by 10 once (§11.32; if BOTH <10 raw, compare raw directly §11.34!)
        let atk_raw: i32 = atk_indices
            .iter()
            .filter(|&&i| self.units[i].alive())
            .map(|&i| self.units[i].eff_raw_ca_off())
            .sum();
        let def_raw: i32 = def_indices
            .iter()
            .filter(|&&i| self.units[i].alive())
            .map(|&i| self.units[i].eff_raw_ca_def())
            .sum();

        if atk_raw <= 0 || def_raw <= 0 {
            self.rebuild_hex_index(map);
            return true;
        }

        let (atk_str, def_str) = if atk_raw < 10 && def_raw < 10 {
            (atk_raw, def_raw) // SPI §11.34 small-skirmish raw comparison
        } else {
            (raw_to_actual(atk_raw), raw_to_actual(def_raw))
        };

        // Consume CA ammo (§50.2)
        for &i in atk_indices.iter().chain(def_indices.iter()) {
            let need = ds.ammo_close_assault as i64 * MILLI;
            self.units[i].ammo_milli = (self.units[i].ammo_milli - need).max(0);
        }

        // SPI §17.4 Morale: Basic Morale differential + Cohesion-entered Morale Modifier Table!
        let atk_lead = atk_indices
            .iter()
            .filter(|&&i| self.units[i].alive())
            .max_by_key(|&&i| (self.units[i].stacking_tenths, self.units[i].cur_toe))
            .copied()
            .unwrap_or(atk_indices[0]);
        let def_lead = def_indices
            .iter()
            .filter(|&&i| self.units[i].alive())
            .max_by_key(|&&i| (self.units[i].stacking_tenths, self.units[i].cur_toe))
            .copied()
            .unwrap_or(def_indices[0]);

        let atk_basic_morale = self.units[atk_lead].morale;
        let def_basic_morale = self.units[def_lead].morale;
        let atk_cohesion = self.units[atk_lead].cohesion as i32;
        let def_cohesion = self.units[def_lead].cohesion as i32;

        let (atk_coh_mod, atk_surrender) = lookup_morale_modifier(ds, atk_cohesion, rng.d66());
        let (def_coh_mod, def_surrender) = lookup_morale_modifier(ds, def_cohesion, rng.d66());

        let rommel_shift = if attacker_side == Side::Axis && self.rommel_on_map {
            1
        } else {
            0
        };
        // SPI §15.51 Double Raw Strength shift (±2 columns)
        let double_shift = if atk_raw >= def_raw * 2 {
            2
        } else if def_raw >= atk_raw * 2 {
            -2
        } else {
            0
        };
        // SPI §15.53 Exact Assault Size Shift from assault-size-shifts.json!
        let size_shift = compute_assault_size_shift(ds, &self.units, &atk_indices, &def_indices);

        let raw_diff = (atk_str - def_str)
            + terrain_ca_shift
            + barrage_pins
            + (atk_basic_morale - def_basic_morale)
            + (atk_coh_mod - def_coh_mod)
            + rommel_shift
            + double_shift
            + size_shift;
        let col_id = close_assault_column_id(ds, raw_diff);

        let d1 = rng.d6();
        let d2 = rng.d6();
        let d66 = d1 * 10 + d2;
        let sum2 = d1 + d2;

        let atk_loss_pct = if atk_surrender {
            100
        } else {
            lookup_ca_loss_pct(ds, "attacker", &col_id, d66)
        };
        let def_loss_pct = if def_surrender {
            100
        } else {
            lookup_ca_loss_pct(ds, "defender", &col_id, d66)
        };

        let atk_toe_total: i32 = atk_indices.iter().map(|&i| self.units[i].cur_toe).sum();
        let def_toe_total: i32 = def_indices.iter().map(|&i| self.units[i].cur_toe).sum();
        let atk_lost = (atk_toe_total * atk_loss_pct + 50) / 100;
        let def_lost = (def_toe_total * def_loss_pct + 50) / 100;

        apply_stack_toe_loss(&mut self.units, &atk_indices, atk_lost);
        apply_stack_toe_loss(&mut self.units, &def_indices, def_lost);

        // Combat cohesion drop for taking casualties (allowing down to -26 Disorganized!)
        if atk_lost > 0 {
            for &i in &atk_indices {
                if self.units[i].alive() {
                    self.units[i].cohesion = (self.units[i].cohesion - 1).max(-26);
                }
            }
        }
        if def_lost > 0 {
            for &i in &def_indices {
                if self.units[i].alive() {
                    self.units[i].cohesion = (self.units[i].cohesion - 1).max(-26);
                }
            }
        }

        // SPI §15.7 2d6 Sums — FIXED transposed lookup: sums[event_name][col_id]!
        let mut outcome_tag = "Hold".to_string();
        let mut captured_prisoners = 0i32;

        let in_sum = |event: &str| {
            ds.close_assault_table
                .sums
                .get(event)
                .and_then(|col_map| col_map.get(&col_id))
                .and_then(|o| o.as_ref())
                .map(|v| v.contains(&sum2))
                .unwrap_or(false)
        };

        if def_surrender || in_sum("capture_defender") {
            outcome_tag = "CAPTURE DEFENDER".into();
            let p_pct = lookup_prisoners_pct(ds, rng.d6());
            captured_prisoners = ((def_toe_total * p_pct + 50) / 100).max(1);
            for &i in &def_indices {
                self.units[i].cur_toe = 0;
                self.units[i].destroyed = true;
            }
            self.side_log_mut(attacker_side).prisoners_held += captured_prisoners;
        } else if atk_surrender || in_sum("capture_attacker") {
            outcome_tag = "CAPTURE ATTACKER".into();
            let p_pct = lookup_prisoners_pct(ds, rng.d6());
            captured_prisoners = ((atk_toe_total * p_pct + 50) / 100).max(1);
            apply_stack_toe_loss(&mut self.units, &atk_indices, captured_prisoners);
            self.side_log_mut(def_side).prisoners_held += captured_prisoners;
        } else if in_sum("engaged") {
            outcome_tag = "ENGAGED (ET)".into();
            for &i in atk_indices.iter().chain(def_indices.iter()) {
                if self.units[i].alive() {
                    self.units[i].engaged = true;
                }
            }
        } else if in_sum("retreat_3") || in_sum("retreat_2") || in_sum("retreat_1") {
            let steps = if in_sum("retreat_3") {
                3
            } else if in_sum("retreat_2") {
                2
            } else {
                1
            };
            outcome_tag = format!("RETREAT {steps}");
            for _ in 0..steps {
                let cur_hex = def_indices
                    .iter()
                    .find(|&&i| self.units[i].alive() && !self.units[i].is_blockship)
                    .map(|&i| self.units[i].hex);
                if let Some(ch) = cur_hex {
                    if let Some(rh) = find_retreat_hex(map, &self.units, ch, def_side) {
                        for &i in &def_indices {
                            if self.units[i].alive() && !self.units[i].is_blockship {
                                self.units[i].hex = rh;
                                self.units[i].cohesion = (self.units[i].cohesion - 1).max(-26);
                            }
                        }
                    }
                }
            }
        }

        // Clear barrage pins at end of combat resolution
        for &i in &def_indices {
            self.units[i].pinned = false;
        }

        // Advance after combat if hex cleared!
        let hex_cleared = !self
            .units
            .iter()
            .any(|u| u.alive() && u.side == def_side && u.hex == target_hex);
        if hex_cleared {
            for &i in &atk_indices {
                if self.units[i].alive()
                    && self.can_stack(
                        map,
                        target_hex,
                        attacker_side,
                        self.units[i].stacking_tenths,
                    )
                {
                    self.units[i].hex = target_hex;
                    self.units[i].engaged = false;
                }
            }
            for d in &mut self.dumps {
                if d.hex == target_hex && d.side != attacker_side && !d.is_major {
                    d.side = attacker_side;
                }
            }
            for af in &mut self.air_facilities {
                if af.hex == target_hex && af.side != attacker_side {
                    af.side = attacker_side;
                }
            }
        }

        // Rebuild O(1) hex index after combat losses/retreats/advances
        self.rebuild_hex_index(map);

        let from_id = map.cells[self.units[atk_indices[0]].hex].id.clone();
        let to_id = map.cells[target_hex].id.clone();
        let place_label = map.cells[target_hex]
            .place_name
            .clone()
            .unwrap_or_else(|| to_id.clone());

        self.push_event(
            "combat",
            Some(attacker_side),
            Some(from_id),
            Some(to_id),
            format!(
                "§15.7 Combat @ {} [col {} d66={} sum={} {}]: {} atk({}) -{}% vs def({}) -{}% | Bar={} KO tanks={} POWs={}",
                place_label,
                col_id,
                d66,
                sum2,
                outcome_tag,
                attacker_side.label(),
                atk_str,
                atk_loss_pct,
                def_str,
                def_loss_pct,
                barrage_hits,
                tanks_knocked_out,
                captured_prisoners
            ),
        );
        true
    }

    /// SPI §33–47 Full Air Mission Resolution (ground_support / interdiction / air_superiority):
    /// Grounded in Sandstorm & Rainstorm (§29.51) -> Pilot & Fuel check (§49.14)
    /// -> Scramble & Real A2A (maneuver-adjustment.json + tacair-kill.json §45.4-45.5)
    /// -> Flak (anti-aircraft-results.json) -> Mission Effect -> Refit!
    pub fn resolve_air_mission(
        &mut self,
        ds: &CnaDataset,
        map: &HexMap,
        side: Side,
        target_hex: usize,
        rng: &mut SimRng,
    ) -> bool {
        self.resolve_air_mission_focused(ds, map, side, target_hex, "ground_support", rng)
    }

    pub fn resolve_air_mission_focused(
        &mut self,
        ds: &CnaDataset,
        map: &HexMap,
        side: Side,
        target_hex: usize,
        mission_focus: &str,
        rng: &mut SimRng,
    ) -> bool {
        // SPI §29.51: BOTH Sandstorms AND Rainstorms ground all aircraft!
        if matches!(self.weather, Weather::Sandstorm | Weather::Rainstorm) {
            return false;
        }
        // Require at least 1 pilot in theater pool
        let pilots_avail = match side {
            Side::Axis => self.axis_log.pilot_pool,
            Side::Cw => self.cw_log.pilot_pool,
        };
        if pilots_avail <= 0 {
            return false;
        }

        // Choose squadron matching mission_focus (prefer fighters for air_superiority, bombers for interdiction)
        let want_fighter = mission_focus == "air_superiority";
        let want_bomber = mission_focus == "interdiction";
        let sq_idx = self
            .squadrons
            .iter()
            .position(|s| {
                s.side == side
                    && map.cells[s.hex].sheet != "M"
                    && s.ready_planes >= 2
                    && map.hex_dist(s.hex, target_hex) <= s.range as i32
                    && ((want_fighter && s.is_fighter)
                        || (want_bomber && !s.is_fighter)
                        || (!want_fighter && !want_bomber))
            })
            .or_else(|| {
                self.squadrons.iter().position(|s| {
                    s.side == side
                        && map.cells[s.hex].sheet != "M"
                        && s.ready_planes >= 2
                        && map.hex_dist(s.hex, target_hex) <= s.range as i32
                })
            });
        let Some(sq_idx) = sq_idx else {
            return false;
        };

        let planes = self.squadrons[sq_idx].ready_planes.min(6);
        let sq_hex = self.squadrons[sq_idx].hex;
        let sq_name = self.squadrons[sq_idx].aircraft_name.clone();
        let sq_is_fighter = self.squadrons[sq_idx].is_fighter;
        let sq_maneuver = self.squadrons[sq_idx].maneuver;
        let sq_tac = self.squadrons[sq_idx].tac_air;
        let sq_bomb = self.squadrons[sq_idx].bomb;
        let fuel_need = (planes as i64 * self.squadrons[sq_idx].fuel_per_plane.max(1) as i64 * MILLI) / 4;

        // SPI §49.14 Draw aircraft fuel from nearest friendly dump with stock (must have fuel to fly!)
        let dump_idx = self
            .dumps
            .iter()
            .enumerate()
            .filter(|(_, d)| d.side == side && d.fuel_milli >= fuel_need)
            .min_by_key(|(_, d)| map.hex_dist(d.hex, sq_hex))
            .map(|(i, _)| i);
        let Some(didx) = dump_idx else {
            return false;
        };
        if !self.dumps[didx].is_major {
            self.dumps[didx].fuel_milli -= fuel_need;
        }

        // Commit planes (go to refit afterward)
        self.squadrons[sq_idx].ready_planes -= planes;
        let mut surviving = planes;
        let mut enemy_shot_down = 0u16;
        let mut own_lost = 0u16;

        // 1. Enemy Scramble & Real SPI §45.4-45.5 Air-to-Air (maneuver-adjustment.json + tacair-kill.json!)
        let opp = side.opposite();
        if let Some(int_idx) = self.squadrons.iter().position(|s| {
            s.side == opp
                && map.cells[s.hex].sheet != "M"
                && s.is_fighter
                && s.ready_planes >= 2
                && map.hex_dist(s.hex, target_hex) <= s.range as i32
        }) {
            let int_planes = self.squadrons[int_idx].ready_planes.min(4);
            self.squadrons[int_idx].ready_planes -= int_planes;
            let int_maneuver = self.squadrons[int_idx].maneuver;
            let int_tac = self.squadrons[int_idx].tac_air;

            let man_adj = lookup_maneuver_adj(ds, (sq_maneuver - int_maneuver).abs());
            let atk_diff = (sq_tac - int_tac)
                + if sq_maneuver > int_maneuver {
                    man_adj
                } else if int_maneuver > sq_maneuver {
                    -man_adj
                } else {
                    0
                };
            let def_diff = -atk_diff;

            let atk_kill_max = lookup_tacair_kill_max(ds, atk_diff);
            let def_kill_max = lookup_tacair_kill_max(ds, def_diff);

            // Up to 2 individual dogfight passes per scramble
            let passes = surviving.min(int_planes).min(2);
            let mut int_surviving = int_planes;
            for _ in 0..passes {
                if surviving == 0 || int_surviving == 0 {
                    break;
                }
                if atk_kill_max > 0 && rng.d66() <= atk_kill_max {
                    enemy_shot_down += 1;
                    int_surviving -= 1;
                }
                if def_kill_max > 0 && rng.d66() <= def_kill_max {
                    own_lost += 1;
                    surviving -= 1;
                }
            }
            self.squadrons[int_idx].refit_planes += int_surviving;
        }

        // 2. Anti-Aircraft Flak (§42, anti-aircraft-results.json — AA is NOT divided by 10!)
        let aa_points: i32 = self
            .units
            .iter()
            .filter(|u| u.alive() && u.side == opp && u.hex == target_hex)
            .map(|u| u.anti_air)
            .sum();
        if aa_points > 0 && surviving > 0 {
            let aa_hits = lookup_aa_hits(ds, aa_points, rng.d66());
            if aa_hits > 0 {
                let k = (aa_hits as u16).min(surviving);
                own_lost += k;
                surviving -= k;
            }
        }

        // 3. Mission-specific Air Effect (ground_support / interdiction / air_superiority)
        let mut ground_hits = 0i32;
        let mut effect_note = String::new();
        if surviving > 0 {
            match mission_focus {
                "interdiction" => {
                    // Strike enemy supply dump at/near target_hex!
                    let bomb_str = (surviving as i32 * sq_bomb.max(sq_tac).max(3)).max(1);
                    ground_hits = lookup_strafing_hits(ds, bomb_str, rng.d66());
                    if ground_hits > 0 {
                        if let Some(d) = self.dumps.iter_mut().find(|d| {
                            d.side == opp && !d.is_major && map.hex_dist(d.hex, target_hex) <= 3
                        }) {
                            let pct = (ground_hits as i64 * 12).min(40);
                            d.fuel_milli = (d.fuel_milli * (100 - pct)) / 100;
                            d.ammo_milli = (d.ammo_milli * (100 - pct)) / 100;
                            d.stores_milli = (d.stores_milli * (100 - pct)) / 100;
                            effect_note = format!("Dump {} -{}%", d.name, pct);
                        } else {
                            // Fall back to strafing units at target_hex
                            let target_units: Vec<usize> = self
                                .units
                                .iter()
                                .enumerate()
                                .filter(|(_, u)| u.alive() && u.side == opp && u.hex == target_hex)
                                .map(|(i, _)| i)
                                .collect();
                            apply_stack_toe_loss(&mut self.units, &target_units, ground_hits.min(2));
                            effect_note = format!("Interdiction hits={ground_hits}");
                        }
                    }
                }
                "air_superiority" => {
                    // Sweep enemy airfield near target_hex, destroying/damaging parked planes!
                    let sweep_str = (surviving as i32 * sq_tac.max(3)).max(1);
                    ground_hits = lookup_strafing_hits(ds, sweep_str, rng.d66());
                    if ground_hits > 0 {
                        if let Some(esq) = self.squadrons.iter_mut().find(|s| {
                            s.side == opp
                                && map.cells[s.hex].sheet != "M"
                                && (s.ready_planes + s.refit_planes) > 0
                                && map.hex_dist(s.hex, target_hex) <= 12
                        }) {
                            let k = (ground_hits as u16).min(2).min(esq.ready_planes + esq.refit_planes);
                            let from_ready = k.min(esq.ready_planes);
                            esq.ready_planes -= from_ready;
                            esq.refit_planes = esq.refit_planes.saturating_sub(k - from_ready);
                            enemy_shot_down += k;
                            effect_note = format!("Airfield strafe -{k} parked");
                        }
                    }
                }
                _ => {
                    // Ground support: strafe/bomb enemy ground units at target_hex (§40 / §41)
                    let strength = if sq_is_fighter {
                        (surviving as i32 * sq_tac.max(2)).max(1)
                    } else {
                        (surviving as i32 * sq_bomb.max(3)).max(1)
                    };
                    ground_hits = lookup_strafing_hits(ds, strength, rng.d66());
                    if ground_hits > 0 {
                        let target_units: Vec<usize> = self
                            .units
                            .iter()
                            .enumerate()
                            .filter(|(_, u)| u.alive() && u.side == opp && u.hex == target_hex)
                            .map(|(i, _)| i)
                            .collect();
                        apply_stack_toe_loss(&mut self.units, &target_units, ground_hits.min(2));
                        for &ti in &target_units {
                            self.units[ti].cohesion = (self.units[ti].cohesion - 1).max(-26);
                        }
                        effect_note = format!("Ground hits={ground_hits}");
                    }
                }
            }
        }

        self.squadrons[sq_idx].refit_planes += surviving;
        {
            let log = self.side_log_mut(side);
            log.air_sorties += 1;
            log.air_kills += enemy_shot_down as u32;
            log.air_losses += own_lost as u32;
            log.pilot_pool = (log.pilot_pool - (own_lost as i32 / 2)).max(1);
        }
        {
            let opp_log = self.side_log_mut(opp);
            opp_log.air_losses += enemy_shot_down as u32;
            opp_log.air_kills += own_lost as u32;
            opp_log.pilot_pool = (opp_log.pilot_pool - (enemy_shot_down as i32 / 2)).max(1);
        }

        self.push_event(
            "air",
            Some(side),
            Some(map.cells[sq_hex].id.clone()),
            Some(map.cells[target_hex].id.clone()),
            format!(
                "§40 Air [{}]: {}x {} vs {} | A2A kills={} Lost={} {}",
                mission_focus,
                planes,
                sq_name,
                map.cells[target_hex].id,
                enemy_shot_down,
                own_lost,
                if effect_note.is_empty() {
                    format!("Ground hits={ground_hits}")
                } else {
                    effect_note
                }
            ),
        );
        true
    }

    /// Check SPI §64.71 condition: Axis combat units in supply physically occupy BOTH Alexandria-East,
    /// Alexandria-West, AND Cairo with a supply link to an Axis dump!
    fn axis_occupies_alexandria_and_cairo_in_supply(&self, map: &HexMap) -> bool {
        let required = ["alexandria-east", "alexandria-west", "cairo"];
        let has_axis_dump = self
            .dumps
            .iter()
            .any(|d| d.side == Side::Axis && (d.fuel_milli > 0 || d.stores_milli > 0));
        if !has_axis_dump {
            return false;
        }
        required.iter().all(|slug| {
            map.place_to_idx
                .get(*slug)
                .map(|&h| {
                    self.units.iter().any(|u| {
                        u.alive()
                            && u.side == Side::Axis
                            && !u.is_hq
                            && !u.is_commander
                            && !u.is_blockship
                            && u.hex == h
                            && u.supply_status == SupplyStatus::InSupply
                    })
                })
                .unwrap_or(false)
        })
    }

    /// SPI §64.73: Determine whether a VP city is physically occupied by a supplied live combat unit!
    /// Empty cities return `None` (0 VP — no phantom persistent points!).
    pub fn vp_city_occupier(&self, map: &HexMap, place_id: &str) -> Option<Side> {
        let mut ax_ok = false;
        let mut cw_ok = false;
        for u in &self.units {
            if !u.alive() || u.is_hq || u.is_commander || u.is_blockship || u.cur_toe <= 0 {
                continue;
            }
            let pid = map.cells[u.hex].place_id.as_deref();
            let matches_city = if place_id == "alexandria" {
                matches!(pid, Some("alexandria-west" | "alexandria-east" | "alexandria"))
            } else {
                pid == Some(place_id)
            };
            if !matches_city {
                continue;
            }
            // SPI §64.73: Must be supplied (InSupply with water & stores; at end of campaign check ammo/fuel too)
            let supplied = u.supply_status == SupplyStatus::InSupply;
            if supplied {
                if u.side == Side::Axis {
                    ax_ok = true;
                } else {
                    cw_ok = true;
                }
            }
        }
        match (ax_ok, cw_ok) {
            (true, false) => Some(Side::Axis),
            (false, true) => Some(Side::Cw),
            _ => None,
        }
    }

    /// SPI §64.71–64.76 Exact Printed Campaign Game Victory Conditions!
    pub fn evaluate_victory(&mut self, ds: &CnaDataset, map: &HexMap) -> VictoryAssessment {
        // 1. Automatic Axis Victory (§64.71): Alexandria-East, Alexandria-West & Cairo held in supply for 1 full GT!
        if self.axis_alexandria_cairo_turns >= 1 {
            return VictoryAssessment {
                axis_vp: 999,
                cw_vp: 0,
                ratio: 99.0,
                leader: "Axis".into(),
                level: "Automatic Axis Victory (§64.71)".into(),
                automatic_winner: Some(Side::Axis),
                reason: "Axis occupied Alexandria (East & West) and Cairo in supply for a full Game-Turn!".into(),
            };
        }

        // 2. Automatic CW Victory (§64.72): From GT 35+, no Axis combat unit can trace supply within 60 hexes!
        if self.game_turn >= 35 {
            let axis_supplied_combat = self.units.iter().any(|u| {
                u.alive()
                    && u.side == Side::Axis
                    && !u.is_hq
                    && !u.is_commander
                    && !u.is_blockship
                    && u.supply_status != SupplyStatus::OutOfSupply
                    && self
                        .dumps
                        .iter()
                        .any(|d| d.side == Side::Axis && map.hex_dist(u.hex, d.hex) <= 60)
            });
            if !axis_supplied_combat {
                return VictoryAssessment {
                    axis_vp: 0,
                    cw_vp: 999,
                    ratio: 99.0,
                    leader: "Commonwealth".into(),
                    level: "Automatic CW Victory (§64.72)".into(),
                    automatic_winner: Some(Side::Cw),
                    reason: "No Axis combat unit in supply within 60 hexes after GT 35!".into(),
                };
            }
        }

        // 3. SPI §64.73 Occupation Points — ONLY physically occupied by a supplied combat unit!
        let mut axis_vp = 0i32;
        let mut cw_vp = 0i32;
        for vp in &ds.campaign_vp_places {
            match self.vp_city_occupier(map, &vp.place) {
                Some(Side::Axis) => axis_vp += vp.axis,
                Some(Side::Cw) => cw_vp += vp.cw,
                None => {}
            }
        }

        // 4. SPI §64.74 Unused Replacement Points (Axis: inf + armour; CW: ARMOUR ONLY!) & §64.75 Voluntary Withdrawals
        axis_vp += self.axis_log.unused_inf_replacements + self.axis_log.unused_armour_replacements;
        cw_vp += self.cw_log.unused_armour_replacements + self.cw_log.withdrawal_vp;

        // 5. SPI §64.76 + Ruling R-109 Ratio & Zero-VP Handling!
        if axis_vp <= 0 && cw_vp <= 0 {
            return VictoryAssessment {
                axis_vp,
                cw_vp,
                ratio: 1.0,
                leader: "Draw".into(),
                level: "Draw".into(),
                automatic_winner: None,
                reason: "§64.76 Draw (no occupied VP cities or unused replacements)".into(),
            };
        }
        if axis_vp > 0 && cw_vp <= 0 {
            return VictoryAssessment {
                axis_vp,
                cw_vp,
                ratio: 99.0,
                leader: "Axis".into(),
                level: "Axis Smashing Victory".into(),
                automatic_winner: None,
                reason: "§64.76 / R-109 Smashing Victory (opponent scored 0 VP)".into(),
            };
        }
        if cw_vp > 0 && axis_vp <= 0 {
            return VictoryAssessment {
                axis_vp,
                cw_vp,
                ratio: 99.0,
                leader: "Commonwealth".into(),
                level: "Commonwealth Smashing Victory".into(),
                automatic_winner: None,
                reason: "§64.76 / R-109 Smashing Victory (opponent scored 0 VP)".into(),
            };
        }

        let (leader, hi, lo) = if axis_vp >= cw_vp {
            ("Axis", axis_vp as f64, cw_vp as f64)
        } else {
            ("Commonwealth", cw_vp as f64, axis_vp as f64)
        };
        let ratio = hi / lo;
        let mut level = "Draw".to_string();
        for r in &ds.campaign_vp_ratios {
            if ratio > r.over {
                level = format!("{} {}", leader, r.printed);
                break;
            }
        }

        VictoryAssessment {
            axis_vp,
            cw_vp,
            ratio: (ratio * 100.0).round() / 100.0,
            leader: leader.into(),
            level,
            automatic_winner: None,
            reason: format!("§64.76 Ratio {:.2}:1 ({leader})", ratio),
        }
    }

    pub fn hex_controller(&self, hex: usize) -> Option<Side> {
        let mut ax = 0;
        let mut cw = 0;
        for u in &self.units {
            if u.alive() && u.hex == hex {
                if u.side == Side::Axis {
                    ax += u.cur_toe;
                } else {
                    cw += u.cur_toe;
                }
            }
        }
        if ax > 0 && cw == 0 {
            return Some(Side::Axis);
        }
        if cw > 0 && ax == 0 {
            return Some(Side::Cw);
        }
        None
    }
}

// ---------------------------------------------------------------------------
// Exact SPI Table Lookup Functions
// ---------------------------------------------------------------------------

fn has_unlimited_water(map: &HexMap, hex: usize, side: Side, railhead_hex: usize) -> bool {
    let c = &map.cells[hex];
    if c.settlement.as_deref() == Some("major-city") || c.is_oasis {
        return true;
    }
    // SPI §52.11: CW units on or east of Mersa Matruh railhead along the coastal rail get unlimited water
    if side == Side::Cw && c.gcol >= map.cells[railhead_hex].gcol && c.coastal {
        return true;
    }
    false
}

fn format_turn_date(ds: &CnaDataset, gt: u16) -> String {
    if let Some(c) = ds.calendar.get(&gt) {
        let m = match c.month {
            1 => "Jan",
            2 => "Feb",
            3 => "Mar",
            4 => "Apr",
            5 => "May",
            6 => "Jun",
            7 => "Jul",
            8 => "Aug",
            9 => "Sep",
            10 => "Oct",
            11 => "Nov",
            _ => "Dec",
        };
        format!("{m} {} Wk{}", c.year, c.week)
    } else {
        format!("GT {gt}")
    }
}

fn find_stackable_hex(
    map: &HexMap,
    units: &[Unit],
    side: Side,
    center: usize,
    add_tenths: u16,
) -> usize {
    let cur_sp: u16 = units
        .iter()
        .filter(|u| u.alive() && u.side == side && u.hex == center)
        .map(|u| u.stacking_tenths)
        .sum();
    if cur_sp + add_tenths <= map.stacking_cap_tenths(center) {
        return center;
    }
    for nb in map.cells[center].iter_neighbors() {
        let t = &map.cells[nb.to].terrain;
        if t == "sea" || t == "salt-marsh" || t == "qattara" || t == "swamp" {
            continue;
        }
        let enemy = units
            .iter()
            .any(|u| u.alive() && u.side != side && u.hex == nb.to);
        if enemy {
            continue;
        }
        let nb_sp: u16 = units
            .iter()
            .filter(|u| u.alive() && u.side == side && u.hex == nb.to)
            .map(|u| u.stacking_tenths)
            .sum();
        if nb_sp + add_tenths <= map.stacking_cap_tenths(nb.to) {
            return nb.to;
        }
    }
    center
}

fn find_retreat_hex(map: &HexMap, units: &[Unit], from: usize, side: Side) -> Option<usize> {
    let retreat_dir = if side == Side::Axis { -1 } else { 1 }; // Axis retreats West, CW East
    let mut best: Option<(i32, usize)> = None;
    for nb in map.cells[from].iter_neighbors() {
        let c = &map.cells[nb.to];
        if c.impassable
            || (c.terrain == "swamp" && !(nb.road || nb.railroad))
            || (c.terrain == "salt-marsh" && !(nb.road || nb.track))
        {
            continue;
        }
        if units
            .iter()
            .any(|u| u.alive() && u.side != side && u.hex == nb.to)
        {
            continue;
        }
        let score = (c.gcol - map.cells[from].gcol) * retreat_dir * 10
            + if nb.road { 3 } else { 0 };
        if best.map(|(bs, _)| score > bs).unwrap_or(true) {
            best = Some((score, nb.to));
        }
    }
    best.map(|(_, h)| h)
}

fn apply_stack_toe_loss(units: &mut [Unit], indices: &[usize], mut total_loss: i32) {
    if total_loss <= 0 || indices.is_empty() {
        return;
    }
    let mut guard = 0;
    while total_loss > 0 && guard < 100 {
        guard += 1;
        let mut applied_any = false;
        for &i in indices {
            if total_loss <= 0 {
                break;
            }
            if units[i].alive() && !units[i].is_commander {
                units[i].cur_toe -= 1;
                if units[i].cur_toe <= 0 {
                    units[i].cur_toe = 0;
                    units[i].destroyed = true;
                }
                total_loss -= 1;
                applied_any = true;
            }
        }
        if !applied_any {
            break;
        }
    }
}

/// SPI §14.4 Armour Damage Absorption: each knocked-out tank TOE point absorbs `armour_protection` damage points!
/// Returns exact count of tank TOE points knocked out.
fn apply_armor_damage(units: &mut [Unit], indices: &[usize], mut damage_pts: i32) -> u16 {
    if damage_pts <= 0 {
        return 0;
    }
    // Sort armor targets by lowest armour protection first (light tanks/armoured cars hit first or mixed screen)
    let mut armor_idx: Vec<usize> = indices
        .iter()
        .copied()
        .filter(|&i| units[i].alive() && units[i].is_armor)
        .collect();
    armor_idx.sort_by_key(|&i| (units[i].armour_protection.max(1), units[i].uid));

    let mut ko: u16 = 0;
    for i in armor_idx {
        let ap = units[i].armour_protection.max(1);
        while units[i].alive() && damage_pts >= ap {
            damage_pts -= ap;
            units[i].cur_toe -= 1;
            if units[i].cur_toe <= 0 {
                units[i].cur_toe = 0;
                units[i].destroyed = true;
            }
            ko += 1;
        }
    }
    ko
}

fn stack_size_rank(units: &[Unit], indices: &[usize]) -> (&'static str, u8) {
    let total_sp: u16 = indices
        .iter()
        .filter(|&&i| units[i].alive())
        .map(|&i| units[i].stacking_tenths)
        .sum();
    let max_unit_sp: u16 = indices
        .iter()
        .filter(|&&i| units[i].alive())
        .map(|&i| units[i].stacking_tenths)
        .max()
        .unwrap_or(0);
    if total_sp >= 50 || max_unit_sp >= 50 {
        ("division", 4)
    } else if total_sp >= 30 || max_unit_sp >= 30 {
        ("brigade-3", 3)
    } else if total_sp >= 20 || max_unit_sp >= 20 {
        ("brigade-2", 2)
    } else if max_unit_sp >= 10 || total_sp >= 10 {
        ("battalion", 1)
    } else {
        ("company", 0)
    }
}

/// SPI §15.53 Exact Assault Size Shift from `assault-size-shifts.json`!
fn compute_assault_size_shift(
    ds: &CnaDataset,
    units: &[Unit],
    atk_indices: &[usize],
    def_indices: &[usize],
) -> i32 {
    let (atk_sz, atk_r) = stack_size_rank(units, atk_indices);
    let (def_sz, def_r) = stack_size_rank(units, def_indices);
    if atk_r == def_r {
        return 0;
    }
    let (larger, smaller, sign) = if atk_r > def_r {
        (atk_sz, def_sz, 1)
    } else {
        (def_sz, atk_sz, -1)
    };
    let shift = ds
        .assault_size_shifts
        .iter()
        .find(|r| {
            let l_ok = r.larger == larger
                || (r.larger == "brigade" && (larger == "brigade-3" || larger == "brigade-2"));
            let s_ok = r.smaller == smaller
                || (r.smaller == "brigade" && (smaller == "brigade-3" || smaller == "brigade-2"));
            l_ok && s_ok
        })
        .map(|r| r.shift)
        .unwrap_or(0);
    shift * sign
}

/// SPI §12.6 Exact Barrage Table Lookup (`infantry` | `armor` | `gun` | `truck`, returns `no-effect` | `pinned` | `lose-1` | `lose-2`).
pub fn lookup_barrage(
    ds: &CnaDataset,
    target_class: &str,
    actual_bp: i32,
    col_shift: i32,
    d66: u8,
) -> String {
    if actual_bp <= 0 || ds.barrage_table.columns.is_empty() {
        return "no-effect".into();
    }
    let base_idx = ds
        .barrage_table
        .columns
        .iter()
        .position(|c| actual_bp >= c.min && c.max.map(|m| actual_bp <= m).unwrap_or(true))
        .unwrap_or(ds.barrage_table.columns.len() - 1);
    let shifted_i = base_idx as i32 + col_shift;
    if shifted_i < 0 {
        return "no-effect".into();
    }
    let shifted = (shifted_i as usize).min(ds.barrage_table.columns.len() - 1);
    let col_id = &ds.barrage_table.columns[shifted].id;
    for r in &ds.barrage_table.rows {
        if r.class == target_class && r.column == *col_id && r.dice.contains(d66) {
            return r.result.clone();
        }
    }
    "no-effect".into()
}

/// SPI §14.6 Exact Anti-Armour Table Lookup:
/// - `raw_aa` in 1..=4 uses column `"0"`, >=5 uses `(raw_aa + 5) / 10` (`"1"`..`"15"`, `"16+"`).
/// - Rows are 18 odd d66 pairs (`"11"`, `"13"`, `"15"`, ..., `"65"`); phasing player reads 1 row lower!
/// - Returns Damage Points (to be absorbed by target `armour_protection` per §14.4).
pub fn lookup_anti_armour(
    ds: &CnaDataset,
    raw_aa: i32,
    col_shift: i32,
    is_phasing: bool,
    d66: u8,
) -> i32 {
    if raw_aa <= 0 || ds.anti_armour_table.rows.is_empty() {
        return 0;
    }
    let base_col = if raw_aa <= 4 { 0 } else { raw_to_actual(raw_aa) };
    let shifted_col = base_col + col_shift;
    if shifted_col < 0 {
        return 0;
    }
    let col_key = if shifted_col >= 16 {
        "16+".to_string()
    } else {
        shifted_col.to_string()
    };

    let tens = ((d66 / 10) as i32).clamp(1, 6);
    let ones = ((d66 % 10) as i32).clamp(1, 6);
    let mut row_idx = ((tens - 1) * 3 + (ones - 1) / 2) as usize;
    if is_phasing {
        row_idx = row_idx.saturating_sub(1);
    }
    row_idx = row_idx.min(ds.anti_armour_table.rows.len() - 1);

    ds.anti_armour_table.rows[row_idx]
        .damage
        .get(&col_key)
        .and_then(|o| *o)
        .unwrap_or(0)
}

pub fn close_assault_column_id(ds: &CnaDataset, diff: i32) -> String {
    for c in &ds.close_assault_table.columns {
        let min_ok = c.min.map(|m| diff >= m).unwrap_or(true);
        let max_ok = c.max.map(|m| diff <= m).unwrap_or(true);
        if min_ok && max_ok {
            return c.id.clone();
        }
    }
    "0".into()
}

pub fn lookup_ca_loss_pct(ds: &CnaDataset, target: &str, col_id: &str, d66: u8) -> i32 {
    // Ruling R-023: Printed defender +2 omits 34..=36 between 5% and 10%; resolve as 10%!
    if target == "defender" && col_id == "+2" && (34..=36).contains(&d66) {
        return 10;
    }
    if let Some(side_map) = ds.close_assault_table.losses.get(target) {
        for (pct_str, col_map) in side_map {
            if let Some(Some(r)) = col_map.get(col_id) {
                if r.contains(d66) {
                    return pct_str.parse::<i32>().unwrap_or(0);
                }
            }
        }
    }
    0
}

pub fn lookup_breakdown(ds: &CnaDataset, bp: i32, bar_shift: i8, d66: u8) -> i32 {
    let base_idx = ds
        .breakdown_table
        .columns
        .iter()
        .position(|c| bp >= c.min && c.max.map(|m| bp <= m).unwrap_or(true))
        .unwrap_or(0);
    let shifted = (base_idx as i32 + bar_shift as i32)
        .clamp(0, (ds.breakdown_table.columns.len().saturating_sub(1)) as i32)
        as usize;
    let col_id = &ds.breakdown_table.columns[shifted].id;
    for r in &ds.breakdown_table.rows {
        if r.column == *col_id && r.dice.contains(d66) {
            return r.percent;
        }
    }
    0
}

/// SPI §17.4 Exact Morale Modifier Table entered with COHESION LEVEL (-17..=+8)!
/// Handles Ruling R-024 gap (level -4, roll 56 -> -2).
pub fn lookup_morale_modifier(ds: &CnaDataset, cohesion: i32, d66: u8) -> (i32, bool) {
    let clamped = cohesion.clamp(-17, 8);
    if clamped == -4 && d66 == 56 {
        return (-2, false);
    }
    if let Some(row) = ds.morale_rows.iter().find(|r| r.level == clamped) {
        for (k, range_opt) in &row.modifier {
            if let Some(r) = range_opt {
                if r.contains(d66) {
                    if k == "S" || k == "surrender" {
                        return (-4, true);
                    }
                    return (k.parse::<i32>().unwrap_or(0), false);
                }
            }
        }
    }
    (0, false)
}

pub fn lookup_prisoners_pct(ds: &CnaDataset, d6: u8) -> i32 {
    ds.prisoners_rows
        .iter()
        .find(|r| r.die.contains(d6))
        .map(|r| r.percent)
        .unwrap_or(20)
}

pub fn lookup_aa_hits(ds: &CnaDataset, aa_pts: i32, d66: u8) -> i32 {
    let col_idx = ds
        .aa_table
        .columns
        .iter()
        .position(|c| aa_pts >= c.from && c.to.map(|t| aa_pts <= t).unwrap_or(true))
        .unwrap_or(0);
    for r in &ds.aa_table.fighter_missions {
        if let Some(Some(range)) = r.dice.get(col_idx) {
            if range.contains(d66) {
                return r.result;
            }
        }
    }
    0
}

pub fn lookup_strafing_hits(ds: &CnaDataset, strength: i32, d66: u8) -> i32 {
    let col_idx = ds
        .strafing_table
        .columns
        .iter()
        .position(|c| strength >= c.from && c.to.map(|t| strength <= t).unwrap_or(true))
        .unwrap_or(0);
    for r in &ds.strafing_table.rows {
        if let Some(Some(range)) = r.dice.get(col_idx) {
            if range.contains(d66) {
                return r.result;
            }
        }
    }
    0
}

/// SPI §45.4 Air-to-Air Maneuver Adjustment Chart.
pub fn lookup_maneuver_adj(ds: &CnaDataset, abs_diff: i32) -> i32 {
    let d = abs_diff.max(0) as u8;
    ds.maneuver_adj_rows
        .iter()
        .find(|r| r.differential.contains(d))
        .map(|r| r.adjustment)
        .unwrap_or(0)
}

/// SPI §45.5 TacAir Kill Chart: returns maximum d66 roll that scores an air-to-air kill (0 = no kill possible).
pub fn lookup_tacair_kill_max(ds: &CnaDataset, diff: i32) -> u8 {
    for r in &ds.tacair_kill_rows {
        match &r.differential {
            Value::Number(n) => {
                if n.as_i64() == Some(diff as i64) {
                    return r.kill_max.unwrap_or(0);
                }
            }
            Value::Object(obj) => {
                let from = obj.get("from").and_then(|v| v.as_i64());
                let to = obj.get("to").and_then(|v| v.as_i64());
                let min_ok = from.map(|f| (diff as i64) >= f).unwrap_or(true);
                let max_ok = to.map(|t| (diff as i64) <= t).unwrap_or(true);
                if min_ok && max_ok {
                    return r.kill_max.unwrap_or(0);
                }
            }
            Value::String(s) => {
                if s.ends_with('+') {
                    if let Ok(min) = s.trim_end_matches('+').parse::<i32>() {
                        if diff >= min {
                            return r.kill_max.unwrap_or(0);
                        }
                    }
                } else if s.ends_with('-') {
                    if let Ok(max) = s.trim_end_matches('-').parse::<i32>() {
                        if diff <= max {
                            return r.kill_max.unwrap_or(0);
                        }
                    }
                } else if let Ok(exact) = s.parse::<i32>() {
                    if diff == exact {
                        return r.kill_max.unwrap_or(0);
                    }
                }
            }
            _ => {}
        }
    }
    0
}

// ---------------------------------------------------------------------------
// SPI Case-Numbered 1:1 Verification Unit Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn load_ds() -> (CnaDataset, HexMap) {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/cna-upstream/data");
        let ds = CnaDataset::load_from_dir(&dir).expect("load SPI 1979 dataset");
        let map = HexMap::build(&ds);
        (ds, map)
    }

    #[test]
    fn spi_errata_and_dataset_authenticity() {
        let (ds, _map) = load_ds();
        let checks = ds.verify_authenticity().expect("authenticity verification");
        assert!(checks.len() >= 5);
        // E-008 Close Assault defender +4 10% row = 34..45
        assert_eq!(lookup_ca_loss_pct(&ds, "defender", "+4", 36), 10);
        // R-023 Defender +2 roll 35 -> 10%
        assert_eq!(lookup_ca_loss_pct(&ds, "defender", "+2", 35), 10);
        // E-031 Track halves hex terrain CP cost
        assert!(ds.track_halves_terrain);
        // OA weapon lookup coverage >= 99% (only Italian "vv" has no weapon row)
        assert!(
            ds.weapon_lookup_hits >= 500 && ds.weapon_lookup_misses <= 2,
            "OA weapon lookup hits={}, misses={}",
            ds.weapon_lookup_hits,
            ds.weapon_lookup_misses
        );
    }

    #[test]
    fn spi_combat_tables_actually_resolve() {
        let (ds, _map) = load_ds();
        // Barrage: infantry & armor columns return real pinned/lose-1/lose-2
        assert_eq!(lookup_barrage(&ds, "infantry", 20, 0, 66), "lose-2");
        assert_eq!(lookup_barrage(&ds, "armor", 15, 0, 66), "lose-1");
        assert_eq!(lookup_barrage(&ds, "infantry", 2, 0, 11), "no-effect");

        // Anti-Armour: odd d66 pairs & real Damage Points!
        let dmg = lookup_anti_armour(&ds, 80, 0, false, 66);
        assert!(dmg >= 8, "8 actual AA on d66=66 must deal >=8 damage pts, got {dmg}");
        let dmg_zero_col = lookup_anti_armour(&ds, 3, 0, false, 66);
        assert!(dmg_zero_col >= 1, "raw 1..=4 uses col '0' and can score damage on 66");

        // Close Assault transposed sums lookup: col +11 sum 2 captures defender, sum 11 retreats 3!
        let cap_def = ds
            .close_assault_table
            .sums
            .get("capture_defender")
            .and_then(|m| m.get("+11"))
            .and_then(|o| o.as_ref())
            .map(|v| v.contains(&2))
            .unwrap_or(false);
        assert!(cap_def, "Close Assault sums['capture_defender']['+11'] must include 2");
        let ret_3 = ds
            .close_assault_table
            .sums
            .get("retreat_3")
            .and_then(|m| m.get("+11"))
            .and_then(|o| o.as_ref())
            .map(|v| v.contains(&11))
            .unwrap_or(false);
        assert!(ret_3, "Close Assault sums['retreat_3']['+11'] must include 11");

        // Morale Modifier entered with Cohesion Level (-17 surrenders; R-024 level -4 roll 56 -> -2)
        let (_, surr) = lookup_morale_modifier(&ds, -17, 33);
        assert!(surr, "Cohesion -17 must trigger surrender");
        assert_eq!(lookup_morale_modifier(&ds, -4, 56), (-2, false));

        // Air-to-Air Maneuver Adjustment & TacAir Kill (SPI §45.4-45.5 exact values!)
        assert_eq!(lookup_maneuver_adj(&ds, 5), 2);
        assert_eq!(lookup_tacair_kill_max(&ds, 5), 26);
        assert_eq!(lookup_tacair_kill_max(&ds, 12), 56);
        assert_eq!(lookup_tacair_kill_max(&ds, -13), 0);
    }

    #[test]
    fn spi_22_44_destroyed_tank_recovery_decrements_wreck_and_29_51_rainstorm_grounds_air() {
        let (ds, mut map) = load_ds();
        let mut st = GameState::from_scenario(&ds, &map, "campaign-game").expect("spawn");
        // Verify Rainstorm grounds all aircraft (§29.51)
        st.weather = Weather::Rainstorm;
        let mut rng = SimRng::new(99);
        let tobruk = *map.place_to_idx.get("tobruk").unwrap();
        assert!(
            !st.resolve_air_mission(&ds, &map, Side::Axis, tobruk, &mut rng),
            "SPI §29.51 Rainstorm must ground all aircraft"
        );

        // Verify §22.44 Destroyed Tank Recovery mutably decrements map.cells[h].destroyed_tanks!
        let armor_u = st
            .units
            .iter_mut()
            .find(|u| u.alive() && u.is_armor && u.max_toe >= 2)
            .expect("armor unit");
        armor_u.cur_toe = armor_u.max_toe - 1;
        let h = armor_u.hex;
        map.cells[h].destroyed_tanks = 1;
        for _ in 0..30 {
            if map.cells[h].destroyed_tanks == 0 {
                break;
            }
            st.resolve_vehicle_and_tank_repairs(&ds, &mut map, &mut rng);
        }
        assert_eq!(
            map.cells[h].destroyed_tanks, 0,
            "SPI §22.44 wreck must be decremented on repair or scrap (no infinite tank factory!)"
        );
    }

    #[test]
    fn spi_gt1_full_setup_air_trucks_depots() {
        let (ds, map) = load_ds();
        let st = GameState::from_scenario(&ds, &map, "campaign-game").expect("spawn campaign");
        assert!(
            st.units.len() >= 190,
            "expected >=190 individual GT 1 counters (including Tripoli/Cairo/Egypt), got {}",
            st.units.len()
        );
        // San Giorgio in Tobruk (R-151)
        assert!(st.units.iter().any(|u| u.is_blockship));
        // Real weapon stats loaded (M11/39, A9/A10/A13, Matilda, L3/35 tankettes, 25-pdr, 2-pdr, 75/27!)
        let armor_with_ap = st
            .units
            .iter()
            .filter(|u| u.is_armor && u.armour_protection > 0)
            .count();
        let gun_tanks = st
            .units
            .iter()
            .filter(|u| u.is_armor && u.anti_armour > 0 && u.armour_protection > 0)
            .count();
        assert!(
            armor_with_ap >= 12 && gun_tanks >= 6,
            "expected >=12 GT 1 armor units with AP and >=6 gun-armed tank units, got ap={armor_with_ap}, gun={gun_tanks}"
        );
        // Real GT 1 airforces: Axis ~394 planes, CW ~143 NA + 31 Malta = ~174 planes!
        let ax_planes: u32 = st
            .squadrons
            .iter()
            .filter(|s| s.side == Side::Axis)
            .map(|s| (s.ready_planes + s.refit_planes) as u32)
            .sum();
        let cw_planes: u32 = st
            .squadrons
            .iter()
            .filter(|s| s.side == Side::Cw)
            .map(|s| (s.ready_planes + s.refit_planes) as u32)
            .sum();
        assert!(ax_planes >= 350, "expected >=350 GT 1 Axis planes, got {ax_planes}");
        assert!(cw_planes >= 150, "expected >=150 GT 1 CW planes (NA + Malta), got {cw_planes}");
        // Major depots at Tripoli, Alexandria, Cairo!
        assert!(st.dumps.iter().filter(|d| d.is_major).count() >= 3);
        // Scenario convoy trucks loaded (420+ Axis, 195+ CW)
        assert!(st.axis_log.trucks.total() >= 400);
        assert!(st.cw_log.trucks.total() >= 190);
    }

    #[test]
    fn spi_44_malta_higher_commitment_reduces_axis_losses() {
        let (ds, mut map) = load_ds();
        let mut st_low = GameState::from_scenario(&ds, &map, "campaign-game").expect("spawn");
        let mut st_high = st_low.clone();
        st_low.axis_log.malta_commitment = 0;
        st_high.axis_log.malta_commitment = 4;

        let mut rng_low = SimRng::new(101);
        let mut rng_high = SimRng::new(101);
        for gt in 1..=10 {
            st_low.game_turn = gt;
            st_high.game_turn = gt;
            st_low.resolve_axis_convoys_and_malta(&ds, &map, &mut rng_low);
            st_high.resolve_axis_convoys_and_malta(&ds, &map, &mut rng_high);
        }
        let _ = &mut map;
        let low_pct = st_low.axis_log.convoy_tons_sunk as f64
            / (st_low.axis_log.convoy_tons_delivered + st_low.axis_log.convoy_tons_sunk) as f64;
        let high_pct = st_high.axis_log.convoy_tons_sunk as f64
            / (st_high.axis_log.convoy_tons_delivered + st_high.axis_log.convoy_tons_sunk) as f64;
        assert!(
            high_pct < low_pct,
            "Higher Axis Malta bombing MUST reduce Axis convoy sink rate: lvl4={:.1}% vs lvl0={:.1}%",
            high_pct * 100.0,
            low_pct * 100.0
        );
    }

    #[test]
    fn spi_49_3_fuel_evaporation_and_52_6_pasta_rule() {
        let (ds, mut map) = load_ds();
        let mut st = GameState::from_scenario(&ds, &map, "campaign-game").expect("spawn");
        let mut rng = SimRng::new(42);
        st.start_game_turn(&ds, &mut map, &mut rng);
        st.end_opstage_logistics(&ds, &mut map, &mut rng);
        assert!(st.axis_log.fuel_evaporated_milli > 0);
        assert!(st.cw_log.fuel_evaporated_milli > 0);
        assert!(st.axis_log.water_evaporated_milli > 0);
        assert!(
            st.axis_log.pasta_water_milli > 0,
            "SPI §52.6 Italian pasta water must be consumed on turn 1"
        );
        // GT 1 initiative locked to Axis (§60.6)
        assert_eq!(st.initiative, Side::Axis);
    }

    #[test]
    fn spi_7_2_rommel_arrival_raises_axis_initiative_to_6() {
        let (ds, map) = load_ds();
        let mut st = GameState::from_scenario(&ds, &map, "campaign-game").expect("spawn");
        let mut rng = SimRng::new(7);
        st.compute_initiative_ratings(&ds);
        assert_eq!(
            st.axis_init_rating, 1,
            "SPI §7.2 Italian-only Axis initiative must be 1 (not 2!)"
        );

        // Advance to GT 21 OpStage 3 (Rommel & 5th Light Panzer Div arrival!)
        for gt in 1..=25 {
            st.game_turn = gt;
            for op in 1..=3 {
                st.opstage = op;
                st.process_reinforcements(&ds, &map, &mut rng);
            }
        }
        st.compute_initiative_ratings(&ds);
        assert!(st.rommel_on_map, "Rommel must arrive by GT 25");
        assert_eq!(
            st.axis_init_rating, 6,
            "SPI §7.2 Axis initiative with Rommel on map must be 6"
        );
    }

    #[test]
    fn spi_64_7_victory_requires_physical_occupation_and_excludes_cw_inf_repl() {
        let (ds, map) = load_ds();
        let mut st = GameState::from_scenario(&ds, &map, "campaign-game").expect("spawn");
        // Clear all units from map: empty cities must score 0 VP!
        for u in &mut st.units {
            u.destroyed = true;
        }
        st.cw_log.unused_inf_replacements = 50;
        st.cw_log.unused_armour_replacements = 3;
        st.axis_log.unused_inf_replacements = 4;
        st.axis_log.unused_armour_replacements = 2;
        let vic = st.evaluate_victory(&ds, &map);
        assert_eq!(vic.axis_vp, 6, "Axis VP with empty map = inf(4) + arm(2) = 6");
        assert_eq!(
            vic.cw_vp, 3,
            "CW VP with empty map = armour ONLY (3), excluding 50 inf replacements!"
        );
    }
}

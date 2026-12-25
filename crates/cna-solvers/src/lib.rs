use cna_core::{GameState, HexMap, MILLI, Posture, SimRng, SupplyStatus};
use cna_data::{CnaDataset, Nation, Side};
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::{BTreeSet, BinaryHeap};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StrategicDirective {
    pub stance: String, // "offensive" | "defensive" | "mobile_defense" | "reorganize"
    pub primary_target: String,
    pub secondary_target: String,
    pub risk_tolerance: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogisticsDirective {
    pub supply_priority: String, // "fuel" | "water" | "ammo" | "balanced" | "pasta"
    pub forward_dump_place: String,
    pub ration_policy: String, // "full" | "conserve" | "emergency"
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RearAreaDirective {
    pub garrison_place: String,
    pub fortify_place: String,
    pub reserve_policy: String, // "hold" | "commit_forward" | "patrol"
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AirDirective {
    pub mission_focus: String, // "ground_support" | "interdiction" | "air_superiority" | "malta"
    pub target_place: String,
    pub malta_commitment: u8, // 0..4 (SPI §44)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FrontlineDirective {
    pub tactical_posture: String, // "assault" | "probe" | "hold" | "counterattack" | "withdraw"
    pub focus_place: String,
    pub armor_role: String, // "spearhead" | "flank" | "reserve"
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SideOrders {
    pub strategic: StrategicDirective,
    pub logistics: LogisticsDirective,
    pub rear: RearAreaDirective,
    pub air: AirDirective,
    pub frontline: FrontlineDirective,
}

impl SideOrders {
    pub fn default_for(side: Side) -> Self {
        match side {
            Side::Axis => Self {
                strategic: StrategicDirective {
                    stance: "offensive".into(),
                    primary_target: "sidi-barrani".into(),
                    secondary_target: "mersa-matruh".into(),
                    risk_tolerance: "medium".into(),
                },
                logistics: LogisticsDirective {
                    supply_priority: "pasta".into(),
                    forward_dump_place: "bardia".into(),
                    ration_policy: "full".into(),
                },
                rear: RearAreaDirective {
                    garrison_place: "tobruk".into(),
                    fortify_place: "bardia".into(),
                    reserve_policy: "commit_forward".into(),
                },
                air: AirDirective {
                    mission_focus: "ground_support".into(),
                    target_place: "mersa-matruh".into(),
                    malta_commitment: 1,
                },
                frontline: FrontlineDirective {
                    tactical_posture: "assault".into(),
                    focus_place: "sidi-barrani".into(),
                    armor_role: "spearhead".into(),
                },
            },
            Side::Cw => Self {
                strategic: StrategicDirective {
                    stance: "mobile_defense".into(),
                    primary_target: "bardia".into(),
                    secondary_target: "tobruk".into(),
                    risk_tolerance: "medium".into(),
                },
                logistics: LogisticsDirective {
                    supply_priority: "fuel".into(),
                    forward_dump_place: "mersa-matruh".into(),
                    ration_policy: "full".into(),
                },
                rear: RearAreaDirective {
                    garrison_place: "alexandria".into(),
                    fortify_place: "mersa-matruh".into(),
                    reserve_policy: "commit_forward".into(),
                },
                air: AirDirective {
                    mission_focus: "ground_support".into(),
                    target_place: "bardia".into(),
                    malta_commitment: 0,
                },
                frontline: FrontlineDirective {
                    tactical_posture: "counterattack".into(),
                    focus_place: "sidi-barrani".into(),
                    armor_role: "flank".into(),
                },
            },
        }
    }
}

/// Zero-allocation reusable L2-cache-friendly A* scratch buffer (generation-stamped).
pub struct PathfinderScratch {
    stamp: u32,
    seen_gen: Vec<u32>,
    g_score: Vec<u32>,
    came_from: Vec<usize>,
    heap: BinaryHeap<Reverse<(u32, usize)>>,
}

impl PathfinderScratch {
    pub fn new(num_hexes: usize) -> Self {
        Self {
            stamp: 0,
            seen_gen: vec![0; num_hexes],
            g_score: vec![u32::MAX; num_hexes],
            came_from: vec![usize::MAX; num_hexes],
            heap: BinaryHeap::with_capacity(512),
        }
    }

    /// Returns the next immediate adjacent hex step toward `goal` using exact SPI §8.37 + E-031 HALF-CP costs.
    /// Uses flat O(1) enemy occupancy slice instead of HashSet!
    pub fn next_step(
        &mut self,
        map: &HexMap,
        start: usize,
        goal: usize,
        motorized: bool,
        enemy_cnt: &[u16],
        max_expansions: usize,
    ) -> Option<usize> {
        if start == goal {
            return None;
        }
        // Fast greedy shortcut if already adjacent to goal
        for nb in map.cells[start].iter_neighbors() {
            if nb.to == goal
                && enemy_cnt[nb.to] == 0
                && map.move_cost_half(start, nb, motorized).is_some()
            {
                return Some(nb.to);
            }
        }

        self.stamp = self.stamp.wrapping_add(1);
        if self.stamp == 0 {
            self.seen_gen.fill(0);
            self.stamp = 1;
        }
        let g = self.stamp;
        self.heap.clear();

        self.seen_gen[start] = g;
        self.g_score[start] = 0;
        self.came_from[start] = start;
        self.heap
            .push(Reverse((map.hex_dist(start, goal).max(0) as u32, start)));

        let mut best_node = start;
        let mut best_dist = map.hex_dist(start, goal);
        let mut expanded = 0usize;

        while let Some(Reverse((_, cur))) = self.heap.pop() {
            if cur == goal {
                best_node = cur;
                break;
            }
            expanded += 1;
            if expanded > max_expansions {
                break;
            }
            let d_cur = map.hex_dist(cur, goal);
            if d_cur < best_dist {
                best_dist = d_cur;
                best_node = cur;
            }
            let cur_g = self.g_score[cur];

            for nb in map.cells[cur].iter_neighbors() {
                if nb.to != goal && enemy_cnt[nb.to] > 0 {
                    continue;
                }
                let Some(step_cost) = map.move_cost_half(cur, nb, motorized) else {
                    continue;
                };
                let tent_g = cur_g + step_cost as u32;
                let better = if self.seen_gen[nb.to] != g {
                    true
                } else {
                    tent_g < self.g_score[nb.to]
                };
                if better {
                    self.seen_gen[nb.to] = g;
                    self.g_score[nb.to] = tent_g;
                    self.came_from[nb.to] = cur;
                    // Min half-CP cost per hex (motorized road = 1 half-CP) -> hex_dist is 100% admissible!
                    let h = map.hex_dist(nb.to, goal).max(0) as u32;
                    self.heap.push(Reverse((tent_g + h, nb.to)));
                }
            }
        }

        if best_node == start {
            return None;
        }
        let mut cur = best_node;
        while self.came_from[cur] != start && self.came_from[cur] != usize::MAX {
            cur = self.came_from[cur];
        }
        if cur != start && enemy_cnt[cur] == 0 {
            Some(cur)
        } else {
            None
        }
    }
}

pub fn resolve_place_hex(map: &HexMap, name: &str, fallback_side: Side) -> usize {
    let norm = name.trim().to_lowercase().replace(' ', "-");
    if let Some(&idx) = map.place_to_idx.get(&norm) {
        return idx;
    }
    for (k, &idx) in &map.place_to_idx {
        if k.contains(&norm) || norm.contains(k) {
            return idx;
        }
    }
    let fb = if fallback_side == Side::Axis {
        "mersa-matruh"
    } else {
        "tobruk"
    };
    *map.place_to_idx.get(fb).unwrap_or(&0)
}

/// SPI §48–58 Full Logistics & §26 Construction Solver (uses real truck-characteristics.json & live major depots!)
pub fn run_supply_and_construction(
    state: &mut GameState,
    ds: &CnaDataset,
    map: &mut HexMap,
    side: Side,
    orders: &SideOrders,
) {
    let truck_sp_cap = match side {
        Side::Axis => state.axis_log.trucks.carry_supply_points(ds, "fuel"),
        Side::Cw => state.cw_log.trucks.carry_supply_points(ds, "fuel"),
    };
    let max_sp_dispatch = (truck_sp_cap / 2).max(200) * MILLI;
    let mut dispatched = 0i64;

    // 1. Push supply forward from major depots (Tripoli / Cairo / Alexandria) to designated forward dump!
    let fwd_hex = resolve_place_hex(map, &orders.logistics.forward_dump_place, side);
    let major_idx = state
        .dumps
        .iter()
        .enumerate()
        .filter(|(_, d)| d.side == side && d.is_major)
        .min_by_key(|(_, d)| map.hex_dist(d.hex, fwd_hex))
        .map(|(i, _)| i);
    let fwd_idx = state
        .dumps
        .iter()
        .enumerate()
        .filter(|(_, d)| d.side == side && !d.is_major)
        .min_by_key(|(_, d)| map.hex_dist(d.hex, fwd_hex))
        .map(|(i, _)| i);

    if let (Some(mi), Some(fi)) = (major_idx, fwd_idx) {
        let prio = orders.logistics.supply_priority.as_str();
        let convoy_scale = (truck_sp_cap / 400).clamp(1, 5);
        let fuel_push = (if prio == "fuel" { 180 } else { 90 }) * convoy_scale * MILLI;
        let water_push =
            (if matches!(prio, "water" | "pasta") { 160 } else { 80 }) * convoy_scale * MILLI;
        let ammo_push = (if prio == "ammo" { 120 } else { 60 }) * convoy_scale * MILLI;
        let stores_push = 80 * convoy_scale * MILLI;

        let tf = state.dumps[mi].fuel_milli.min(fuel_push);
        let tw = state.dumps[mi].water_milli.min(water_push);
        let ta = state.dumps[mi].ammo_milli.min(ammo_push);
        let ts = state.dumps[mi].stores_milli.min(stores_push);

        state.dumps[mi].fuel_milli -= tf;
        state.dumps[mi].water_milli -= tw;
        state.dumps[mi].ammo_milli -= ta;
        state.dumps[mi].stores_milli -= ts;

        state.dumps[fi].fuel_milli += tf;
        state.dumps[fi].water_milli += tw;
        state.dumps[fi].ammo_milli += ta;
        state.dumps[fi].stores_milli += ts;
        dispatched += tf + tw + ta + ts;
    }

    // 2. Resupply individual units ordered by Logistics Commander's `supply_priority`!
    let ration_mult: i64 = match orders.logistics.ration_policy.as_str() {
        "conserve" => 75,
        "emergency" => 50,
        _ => 100,
    };
    let dump_positions: Vec<(usize, usize)> = state
        .dumps
        .iter()
        .enumerate()
        .filter(|(_, d)| d.side == side)
        .map(|(i, d)| (i, d.hex))
        .collect();

    let prio_str = orders.logistics.supply_priority.as_str();
    let mut unit_order: Vec<(i32, usize)> = state
        .units
        .iter()
        .enumerate()
        .filter(|(_, u)| u.alive() && u.side == side)
        .map(|(idx, u)| {
            let score = match prio_str {
                "fuel" => if u.is_armor { 0 } else if u.is_motorized() { 1 } else { 2 },
                "pasta" => if u.nation == Nation::It { 0 } else { 1 },
                "water" => {
                    if u.supply_status == SupplyStatus::WaterShort {
                        0
                    } else if u.water_milli < 4 * MILLI {
                        1
                    } else {
                        2
                    }
                }
                "ammo" => if u.is_artillery || u.is_armor { 0 } else { 1 },
                _ => if u.supply_status != SupplyStatus::InSupply { 0 } else { 1 },
            };
            (score, idx)
        })
        .collect();
    unit_order.sort_by_key(|&(s, idx)| (s, state.units[idx].uid));

    for (_, uidx) in unit_order {
        if dispatched >= max_sp_dispatch {
            break;
        }
        let u_hex = state.units[uidx].hex;
        let nearest = dump_positions
            .iter()
            .map(|&(di, dh)| (di, map.hex_dist(u_hex, dh)))
            .min_by_key(|&(_, dist)| dist);
        let Some((di, dist)) = nearest else {
            continue;
        };
        if dist > 40 {
            continue;
        }
        let u = &mut state.units[uidx];
        let fuel_boost = if prio_str == "fuel" { 125 } else { 100 };
        let water_boost = if matches!(prio_str, "water" | "pasta") { 125 } else { 100 };
        let ammo_boost = if prio_str == "ammo" { 125 } else { 100 };

        let target_fuel =
            ((u.fuel_rate as i64 * 10 + 10) * MILLI * ration_mult * fuel_boost) / 10000;
        let pasta_pad = if u.nation == Nation::It { 4 * MILLI } else { 0 };
        let target_water =
            ((u.cur_toe as i64 * 5 + 10) * MILLI * ration_mult * water_boost) / 10000 + pasta_pad;
        let target_ammo =
            ((u.cur_toe as i64 * 8 + 12) * MILLI * ration_mult * ammo_boost) / 10000;
        let target_stores = ((u.cur_toe as i64 * 6 + 8) * MILLI * ration_mult) / 100;

        let d = &mut state.dumps[di];
        let nf = (target_fuel - u.fuel_milli).max(0).min(d.fuel_milli);
        let nw = (target_water - u.water_milli).max(0).min(d.water_milli);
        let na = (target_ammo - u.ammo_milli).max(0).min(d.ammo_milli);
        let ns = (target_stores - u.stores_milli).max(0).min(d.stores_milli);

        if !d.is_major {
            d.fuel_milli -= nf;
            d.water_milli -= nw;
            d.ammo_milli -= na;
            d.stores_milli -= ns;
        }

        u.fuel_milli += nf;
        u.water_milli += nw;
        u.ammo_milli += na;
        u.stores_milli += ns;
        dispatched += nf + nw + na + ns;
    }

    // 3. SPI §26 Fortification Construction: requires an ENGINEER (or HQ) within 1 hex AND 10 stores from a friendly dump!
    let fort_hex = resolve_place_hex(map, &orders.rear.fortify_place, side);
    if map.cells[fort_hex].fort_level < 3 {
        let has_eng_or_hq = state.units.iter().any(|u| {
            u.alive()
                && u.side == side
                && (u.is_engineer || u.is_hq)
                && map.hex_dist(u.hex, fort_hex) <= 1
        });
        if has_eng_or_hq {
            let store_cost = 10 * MILLI;
            if let Some(di) = state
                .dumps
                .iter()
                .enumerate()
                .filter(|(_, d)| {
                    d.side == side
                        && d.stores_milli >= store_cost
                        && map.hex_dist(d.hex, fort_hex) <= 10
                })
                .min_by_key(|(_, d)| map.hex_dist(d.hex, fort_hex))
                .map(|(i, _)| i)
            {
                if !state.dumps[di].is_major {
                    state.dumps[di].stores_milli -= store_cost;
                }
                map.cells[fort_hex].fort_level += 1;
            }
        }
    }

    // 4. Apply Axis Malta Commitment level from Axis Air Commander (§44.41 — Axis only!)
    if side == Side::Axis {
        let mut lvl = orders.air.malta_commitment.min(4);
        if orders.air.mission_focus == "malta" {
            lvl = (lvl + 1).min(4);
        }
        state.axis_log.malta_commitment = lvl;
    } else {
        state.cw_log.malta_commitment = 0;
    }
}

/// SPI §33–47 Air Operations Solver (uses Air Commander's `mission_focus` & real squadrons!)
pub fn run_air_ops(
    state: &mut GameState,
    ds: &CnaDataset,
    map: &HexMap,
    side: Side,
    orders: &SideOrders,
    rng: &mut SimRng,
) {
    let target_anchor = resolve_place_hex(map, &orders.air.target_place, side);
    let opp = side.opposite();
    let focus = orders.air.mission_focus.as_str();
    let max_sorties = if focus == "malta" { 2 } else { 3 };

    let mut targets: Vec<(i32, usize)> = match focus {
        "interdiction" => state
            .dumps
            .iter()
            .filter(|d| d.side == opp && !d.is_major)
            .map(|d| (map.hex_dist(d.hex, target_anchor), d.hex))
            .collect(),
        "air_superiority" => state
            .air_facilities
            .iter()
            .filter(|af| af.side == opp && map.cells[af.hex].sheet != "M")
            .map(|af| (map.hex_dist(af.hex, target_anchor), af.hex))
            .collect(),
        _ => Vec::new(),
    };

    // Always append enemy combat stacks as primary or fallback targets
    if targets.is_empty() || focus == "ground_support" || focus == "malta" {
        for u in &state.units {
            if u.alive() && u.side == opp && !u.is_commander {
                targets.push((map.hex_dist(u.hex, target_anchor), u.hex));
            }
        }
    }
    targets.sort_by_key(|&(d, h)| (d, h));
    targets.dedup_by_key(|&mut (_, h)| h);

    for &(_, target_hex) in targets.iter().take(max_sorties) {
        let effective_focus = if focus == "malta" { "ground_support" } else { focus };
        state.resolve_air_mission_focused(ds, map, side, target_hex, effective_focus, rng);
    }
}

/// SPI §6–18 Full OpStage Land Movement, ZOC, Patrols, Reserves & Multi-Unit Combined-Stack Assaults.
/// Wires ALL 16 SideOrders fields (stance, secondary_target, risk_tolerance, reserve_policy, tactical_posture, armor_role)!
pub fn run_opstage_side(
    state: &mut GameState,
    ds: &CnaDataset,
    map: &mut HexMap,
    side: Side,
    orders: &SideOrders,
    scratch: &mut PathfinderScratch,
    rng: &mut SimRng,
) {
    let primary_hex = resolve_place_hex(map, &orders.strategic.primary_target, side);
    let secondary_hex = resolve_place_hex(map, &orders.strategic.secondary_target, side);
    let frontline_hex = resolve_place_hex(map, &orders.frontline.focus_place, side);
    let garrison_hex = resolve_place_hex(map, &orders.rear.garrison_place, side);
    let fwd_dump_hex = resolve_place_hex(map, &orders.logistics.forward_dump_place, side);
    let opp = side.opposite();

    let stance = orders.strategic.stance.as_str();
    let posture = orders.frontline.tactical_posture.as_str();
    let armor_role = orders.frontline.armor_role.as_str();
    let reserve_policy = orders.rear.reserve_policy.as_str();
    let risk = orders.strategic.risk_tolerance.as_str();

    let allow_offensive_combat = posture != "hold"
        && posture != "withdraw"
        && stance != "reorganize"
        && (matches!(posture, "assault" | "counterattack" | "probe")
            || matches!(stance, "offensive" | "mobile_defense"));

    let garrison_cap: usize = match reserve_policy {
        "hold" => 5,
        "commit_forward" => 2,
        "patrol" => 2,
        _ => 3,
    };

    // Build set of VP city hexes so we NEVER strip the last combat garrison off an occupied VP city!
    let vp_city_hexes: BTreeSet<usize> = ds
        .campaign_vp_places
        .iter()
        .flat_map(|vp| {
            let mut hs = Vec::new();
            if vp.place == "alexandria" {
                if let Some(&h) = map.place_to_idx.get("alexandria-west") {
                    hs.push(h);
                }
                if let Some(&h) = map.place_to_idx.get("alexandria-east") {
                    hs.push(h);
                }
            } else if let Some(&h) = map.place_to_idx.get(&vp.place) {
                hs.push(h);
            }
            hs
        })
        .collect();

    // Find closest enemy spearhead to friendly cities for "counterattack" posture!
    let counterattack_hex = state
        .units
        .iter()
        .filter(|u| u.alive() && u.side == opp && !u.is_commander)
        .min_by_key(|u| map.hex_dist(u.hex, garrison_hex))
        .map(|u| u.hex)
        .unwrap_or(frontline_hex);

    // Find unoccupied / secondary VP city for "patrol" reserve_policy!
    let patrol_hex = ds
        .campaign_vp_places
        .iter()
        .filter_map(|vp| {
            let h = resolve_place_hex(map, &vp.place, side);
            if state.vp_city_occupier(map, &vp.place).is_none() {
                Some((map.hex_dist(h, frontline_hex), h))
            } else {
                None
            }
        })
        .min_by_key(|&(d, h)| (d, h))
        .map(|(_, h)| h)
        .unwrap_or(secondary_hex);

    // Order unit indices deterministically (armor/recce first, then infantry, artillery, HQs)
    let mut order_indices: Vec<(u8, usize, u32)> = state
        .units
        .iter()
        .enumerate()
        .filter(|(_, u)| u.alive() && u.side == side && !u.is_blockship)
        .map(|(idx, u)| {
            let prio = if u.is_armor || u.is_recce {
                0
            } else if !u.is_hq && !u.is_artillery {
                1
            } else if u.is_artillery {
                2
            } else {
                3
            };
            (prio, idx, u.uid)
        })
        .collect();
    order_indices.sort_by_key(|&(p, _, id)| (p, id));

    let mut garrison_assigned = 0usize;
    let mut combat_targets: BTreeSet<usize> = BTreeSet::new();

    for (ord_num, (_, pos, uid)) in order_indices.into_iter().enumerate() {
        if !state.units[pos].alive() {
            continue;
        }
        let u_hex = state.units[pos].hex;
        let is_hq = state.units[pos].is_hq;
        let is_commander = state.units[pos].is_commander;
        let is_armor = state.units[pos].is_armor;
        let is_recce = state.units[pos].is_recce;
        let motorized = state.units[pos].is_motorized();
        let supply_ok = !matches!(
            state.units[pos].supply_status,
            SupplyStatus::OutOfSupply | SupplyStatus::WaterShort
        );
        let needs_reorg = stance == "reorganize"
            && (state.units[pos].cur_toe * 2 <= state.units[pos].max_toe
                || state.units[pos].cohesion <= -4);

        // Protect the LAST friendly combat unit occupying any VP city (unless explicitly withdrawing!)
        if posture != "withdraw"
            && !is_hq
            && !is_commander
            && !is_armor
            && vp_city_hexes.contains(&u_hex)
        {
            let friendly_combat_in_city = state
                .units
                .iter()
                .filter(|u| {
                    u.alive()
                        && u.side == side
                        && u.hex == u_hex
                        && !u.is_hq
                        && !u.is_commander
                        && !u.is_blockship
                })
                .count();
            if friendly_combat_in_city <= 1 {
                state.units[pos].posture = Posture::Defend;
                // Still engage adjacent enemies if allowed
                if allow_offensive_combat {
                    let enemy_cnt = match side {
                        Side::Axis => &state.hex_cw_cnt,
                        Side::Cw => &state.hex_axis_cnt,
                    };
                    for nb in map.cells[u_hex].iter_neighbors() {
                        if enemy_cnt[nb.to] > 0 {
                            combat_targets.insert(nb.to);
                            break;
                        }
                    }
                }
                continue;
            }
        }

        let goal = if posture == "withdraw" || !supply_ok || needs_reorg {
            state.units[pos].posture = Posture::Reserve;
            if needs_reorg || !supply_ok {
                fwd_dump_hex
            } else {
                garrison_hex
            }
        } else if !is_armor
            && !is_commander
            && garrison_assigned < garrison_cap
            && map.hex_dist(u_hex, garrison_hex) <= 6
        {
            garrison_assigned += 1;
            state.units[pos].posture = Posture::Defend;
            garrison_hex
        } else if is_recce && reserve_policy == "patrol" {
            state.units[pos].posture = Posture::Patrol;
            patrol_hex
        } else if is_armor {
            match armor_role {
                "flank" => {
                    state.units[pos].posture = Posture::Attack;
                    secondary_hex
                }
                "reserve" => {
                    state.units[pos].posture = Posture::Reserve;
                    if posture == "counterattack" {
                        counterattack_hex
                    } else {
                        fwd_dump_hex
                    }
                }
                _ => {
                    // "spearhead"
                    state.units[pos].posture = Posture::Attack;
                    if posture == "counterattack" {
                        counterattack_hex
                    } else {
                        frontline_hex
                    }
                }
            }
        } else if is_commander {
            state.units[pos].posture = Posture::Attack;
            frontline_hex
        } else if stance == "defensive" || posture == "hold" {
            state.units[pos].posture = Posture::Defend;
            if ord_num % 3 == 0 {
                garrison_hex
            } else {
                frontline_hex
            }
        } else if stance == "mobile_defense" && !motorized {
            state.units[pos].posture = Posture::Defend;
            if ord_num % 2 == 0 {
                garrison_hex
            } else {
                frontline_hex
            }
        } else if allow_offensive_combat {
            state.units[pos].posture = Posture::Attack;
            if posture == "counterattack" {
                counterattack_hex
            } else if ord_num % 3 == 2 {
                secondary_hex
            } else {
                primary_hex
            }
        } else {
            state.units[pos].posture = Posture::Defend;
            frontline_hex
        };

        // Lift hardcoded 4-hex cap! Move up to full real CPA (safety cap 24 hexes for road sprints)
        let step_limit = if posture == "probe" && !is_recce && !is_armor {
            6
        } else {
            24
        };
        for _ in 0..step_limit {
            let cur_hex = state.units[pos].hex;
            if cur_hex == goal {
                break;
            }
            let enemy_cnt = match side {
                Side::Axis => &state.hex_cw_cnt,
                Side::Cw => &state.hex_axis_cnt,
            };
            let adj_enemy = map.cells[cur_hex]
                .iter_neighbors()
                .find(|nb| enemy_cnt[nb.to] > 0)
                .map(|nb| nb.to);
            if let Some(eh) = adj_enemy {
                if !is_hq && !is_commander && allow_offensive_combat {
                    combat_targets.insert(eh);
                }
                break;
            }

            let Some(next_h) = scratch.next_step(map, cur_hex, goal, motorized, enemy_cnt, 180)
            else {
                break;
            };
            if !state.move_unit_one_hex(ds, map, uid, next_h, rng) {
                break;
            }
        }

        let end_hex = state.units[pos].hex;
        if !is_hq && !is_commander && allow_offensive_combat {
            let enemy_cnt = match side {
                Side::Axis => &state.hex_cw_cnt,
                Side::Cw => &state.hex_axis_cnt,
            };
            for nb in map.cells[end_hex].iter_neighbors() {
                if enemy_cnt[nb.to] > 0 {
                    combat_targets.insert(nb.to);
                    break;
                }
            }
        }
    }

    // Resolve Combined-Stack Multi-Unit Land Combats (§11–18), modulated by `risk_tolerance` & `tactical_posture`!
    let max_battles: usize = match (risk, posture) {
        ("high", "assault") => 6,
        ("high", _) => 5,
        ("low", _) => 2,
        (_, "probe") => 2,
        _ => 4,
    };

    let mut targets: Vec<usize> = combat_targets.into_iter().collect();
    targets.sort_by_key(|&h| (map.hex_dist(h, frontline_hex), h));

    let mut resolved = 0usize;
    for target_hex in targets {
        if resolved >= max_battles {
            break;
        }
        // Check local odds threshold according to `risk_tolerance` & `tactical_posture`
        let atk_raw: i32 = state
            .units
            .iter()
            .filter(|u| {
                u.alive()
                    && u.side == side
                    && !u.is_hq
                    && !u.is_commander
                    && map.cells[u.hex].iter_neighbors().any(|n| n.to == target_hex)
            })
            .map(|u| u.eff_raw_ca_off())
            .sum();
        let def_raw: i32 = state
            .units
            .iter()
            .filter(|u| u.alive() && u.side == opp && u.hex == target_hex)
            .map(|u| u.eff_raw_ca_def())
            .sum();

        let odds_ok = match risk {
            "low" => atk_raw >= def_raw,
            "high" => atk_raw * 2 >= def_raw,
            _ => atk_raw * 10 >= def_raw * 7,
        };
        if !odds_ok {
            continue;
        }

        if state.resolve_hex_combat(ds, map, side, target_hex, rng) {
            resolved += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::time::Instant;

    fn run_deterministic_campaign(seed: u64, turns: u16) -> GameState {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/cna-upstream/data");
        let ds = CnaDataset::load_from_dir(&dir).expect("load dataset");
        let mut map = HexMap::build(&ds);
        let mut state =
            GameState::from_scenario(&ds, &map, "campaign-game").expect("init campaign");
        let mut rng = SimRng::new(seed);
        let mut scratch = PathfinderScratch::new(map.cells.len());
        let ax_orders = SideOrders::default_for(Side::Axis);
        let cw_orders = SideOrders::default_for(Side::Cw);

        for gt in 1..=turns {
            state.game_turn = gt;
            state.opstage = 1;
            state.start_game_turn(&ds, &mut map, &mut rng);
            if state.finished {
                break;
            }
            run_supply_and_construction(&mut state, &ds, &mut map, Side::Axis, &ax_orders);
            run_supply_and_construction(&mut state, &ds, &mut map, Side::Cw, &cw_orders);
            for op in 1..=3 {
                state.opstage = op;
                state.begin_opstage();
                state.process_reinforcements(&ds, &map, &mut rng);
                let (first, second) = if state.initiative == Side::Axis {
                    (Side::Axis, Side::Cw)
                } else {
                    (Side::Cw, Side::Axis)
                };
                for s in [first, second] {
                    let ord = if s == Side::Axis {
                        &ax_orders
                    } else {
                        &cw_orders
                    };
                    run_air_ops(&mut state, &ds, &map, s, ord, &mut rng);
                    run_opstage_side(&mut state, &ds, &mut map, s, ord, &mut scratch, &mut rng);
                }
                state.end_opstage_logistics(&ds, &mut map, &mut rng);
            }
        }
        state.victory = state.evaluate_victory(&ds, &map);
        state
    }

    /// Verify bit-exact seeded determinism across two independent runs!
    #[test]
    fn bit_exact_seeded_determinism() {
        let s1 = run_deterministic_campaign(19400913, 15);
        let s2 = run_deterministic_campaign(19400913, 15);
        assert_eq!(s1.victory.axis_vp, s2.victory.axis_vp);
        assert_eq!(s1.victory.cw_vp, s2.victory.cw_vp);
        assert_eq!(s1.axis_log.convoy_tons_delivered, s2.axis_log.convoy_tons_delivered);
        assert_eq!(s1.axis_log.convoy_tons_sunk, s2.axis_log.convoy_tons_sunk);
        assert_eq!(s1.axis_log.fuel_evaporated_milli, s2.axis_log.fuel_evaporated_milli);
        assert_eq!(s1.axis_log.prisoners_held, s2.axis_log.prisoners_held);
        assert_eq!(s1.cw_log.prisoners_held, s2.cw_log.prisoners_held);
        assert_eq!(s1.next_event_id, s2.next_event_id);
        assert_eq!(s1.units.len(), s2.units.len());
        for (a, b) in s1.units.iter().zip(s2.units.iter()) {
            assert_eq!((a.uid, a.hex, a.cur_toe, a.cohesion), (b.uid, b.hex, b.cur_toe, b.cohesion));
        }
    }

    /// Deterministic 111-turn full SPI 1:1 Campaign Game stress/fuzz test (pure Rust)!
    #[test]
    fn full_111_turn_campaign_game_completes_cleanly() {
        let t0 = Instant::now();
        let state = run_deterministic_campaign(19400913, 111);
        let elapsed = t0.elapsed();
        let final_vic = &state.victory;
        println!(
            "111-turn 1:1 Campaign Game completed in {:?} | Final GT={} | {} (Axis {} vs CW {}) | Pasta={:.1}w | Evap Axis={:.1} CW={:.1} | POWs Ax={} CW={} | TanksRec={}/{}",
            elapsed,
            state.game_turn,
            final_vic.level,
            final_vic.axis_vp,
            final_vic.cw_vp,
            state.axis_log.pasta_water_milli as f64 / MILLI as f64,
            state.axis_log.fuel_evaporated_milli as f64 / MILLI as f64,
            state.cw_log.fuel_evaporated_milli as f64 / MILLI as f64,
            state.axis_log.prisoners_held,
            state.cw_log.prisoners_held,
            state.axis_log.tanks_recovered,
            state.cw_log.tanks_recovered,
        );
        assert!(state.axis_log.fuel_evaporated_milli > 0);
        assert!(state.axis_log.pasta_water_milli > 0);
        assert!(state.axis_log.convoy_tons_delivered > 0);
        assert!(state.rommel_arrived || state.finished);
        assert!(
            final_vic.axis_vp + final_vic.cw_vp > 50,
            "SPI §64.73 physically occupied VP cities must score properly"
        );
    }
}

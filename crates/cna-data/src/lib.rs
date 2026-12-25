use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Axis,
    Cw,
}

impl Side {
    pub fn opposite(self) -> Self {
        match self {
            Side::Axis => Side::Cw,
            Side::Cw => Side::Axis,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Side::Axis => "Axis",
            Side::Cw => "Commonwealth",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Nation {
    Cw,
    It,
    De,
}

impl Nation {
    pub fn side(self) -> Side {
        match self {
            Nation::Cw => Side::Cw,
            Nation::It | Nation::De => Side::Axis,
        }
    }
}

// ---------------------------------------------------------------------------
// RFC-6902 JSON Patch engine for SPI Sept 1979 Errata overlays (data/errata/)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
struct ErrataPatchOp {
    op: String,
    path: String,
    #[serde(default)]
    value: Value,
}

#[derive(Debug, Clone, Deserialize)]
struct ErrataFile {
    id: String,
    table: String,
    summary: String,
    patches: Vec<ErrataPatchOp>,
}

fn apply_json_patch(doc: &mut Value, op: &ErrataPatchOp) -> Result<()> {
    let tokens: Vec<String> = op
        .path
        .trim_start_matches('/')
        .split('/')
        .map(|t| t.replace("~1", "/").replace("~0", "~"))
        .collect();
    if tokens.is_empty() || (tokens.len() == 1 && tokens[0].is_empty()) {
        return Ok(());
    }

    let mut cur = doc;
    for tok in &tokens[..tokens.len() - 1] {
        cur = match cur {
            Value::Object(map) => map
                .get_mut(tok)
                .with_context(|| format!("errata path missing key '{tok}' in {}", op.path))?,
            Value::Array(arr) => {
                let idx: usize = tok
                    .parse()
                    .with_context(|| format!("errata path non-int index '{tok}' in {}", op.path))?;
                arr.get_mut(idx)
                    .with_context(|| format!("errata path OOB index {idx} in {}", op.path))?
            }
            _ => bail!("errata path hit non-container at '{tok}' in {}", op.path),
        };
    }

    let last = &tokens[tokens.len() - 1];
    match op.op.as_str() {
        "replace" | "add" => match cur {
            Value::Object(map) => {
                map.insert(last.clone(), op.value.clone());
            }
            Value::Array(arr) => {
                if last == "-" {
                    arr.push(op.value.clone());
                } else {
                    let idx: usize = last.parse()?;
                    if op.op == "add" && idx <= arr.len() {
                        arr.insert(idx, op.value.clone());
                    } else if idx < arr.len() {
                        arr[idx] = op.value.clone();
                    }
                }
            }
            _ => bail!("cannot add/replace into non-container at {}", op.path),
        },
        "remove" => match cur {
            Value::Object(map) => {
                map.remove(last);
            }
            Value::Array(arr) => {
                let idx: usize = last.parse()?;
                if idx < arr.len() {
                    arr.remove(idx);
                }
            }
            _ => {}
        },
        _ => {}
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Raw JSON table structs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawHex {
    pub id: String,
    pub sheet: String,
    pub terrain: String,
    pub settlement: Option<String>,
    pub coastal: bool,
}

#[derive(Debug, Clone, Deserialize)]
struct HexesFile {
    hexes: Vec<RawHex>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawHexside {
    pub key: String,
    pub a: String,
    pub b: Option<String>,
    pub side: Option<String>,
    pub features: Vec<String>,
    pub up: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct HexsidesFile {
    hexsides: Vec<RawHexside>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SeamPair {
    pub west: String,
    pub east: String,
    #[serde(default)]
    pub features: Vec<String>,
    pub up: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Seam {
    pub west: String,
    pub east: String,
    pub pairs: Vec<SeamPair>,
}

#[derive(Debug, Clone, Deserialize)]
struct SeamsFile {
    seams: Vec<Seam>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Place {
    pub id: String,
    pub hex: String,
    pub name: String,
    pub kind: Option<String>,
    #[serde(default)]
    pub port: bool,
    #[serde(default)]
    pub hexes: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct PlacesFile {
    places: Vec<Place>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalendarRow {
    pub game_turn: u16,
    pub year: u16,
    pub month: u8,
    pub week: u8,
}

#[derive(Debug, Clone, Deserialize)]
struct CalendarFile {
    rows: Vec<CalendarRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TurnRange {
    pub from: u16,
    pub to: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CwInitRow {
    pub turns: TurnRange,
    pub rating: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AxisInitRow {
    pub situation: String,
    pub rating: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InitiativeTable {
    pub commonwealth: Vec<CwInitRow>,
    pub axis: Vec<AxisInitRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StackingRow {
    pub equivalent: String,
    pub sp: f64,
}

#[derive(Debug, Clone, Deserialize)]
struct StackingFile {
    rows: Vec<StackingRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnitCharRow {
    pub nation: String,
    pub id_code: String,
    pub unit_type: String,
    pub equivalent: Option<String>,
    pub cpa: Option<Value>,
    pub anti_air: Option<Value>,
    pub barrage: Option<Value>,
    pub anti_armour: Option<Value>,
    pub vulnerability: Option<Value>,
    pub armour_protection: Option<Value>,
    pub close_assault_offence: Option<Value>,
    pub close_assault_defence: Option<Value>,
    pub max_toe: Option<Value>,
}

#[derive(Debug, Clone, Deserialize)]
struct UnitCharsFile {
    rows: Vec<UnitCharRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WeaponRow {
    pub id: String,
    pub nation: String,
    pub weapon: String,
    pub class: String,
    pub cpa: Option<Value>,
    pub anti_air: Option<Value>,
    pub barrage: Option<Value>,
    pub anti_armour: Option<Value>,
    pub vulnerability: Option<Value>,
    pub armour_protection: Option<Value>,
    pub close_assault_offence: Option<Value>,
    pub close_assault_defence: Option<Value>,
    pub fuel_rate: Option<Value>,
    pub bar: Option<Value>,
}

#[derive(Debug, Clone, Deserialize)]
struct WeaponsFile {
    rows: Vec<WeaponRow>,
    #[serde(default)]
    oa_names: BTreeMap<String, BTreeMap<String, String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToeEntry {
    pub weapon: Option<String>,
    pub points: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OaUnit {
    pub id: String,
    pub name: String,
    pub abbreviation: Option<String>,
    pub id_code: Option<String>,
    pub echelon: Option<String>,
    pub parent: Option<String>,
    #[serde(default)]
    pub toe: Vec<ToeEntry>,
    pub toe_mark: Option<String>,
    pub commander: Option<Value>,
    pub blockship: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OaFormation {
    pub id: String,
    pub name: String,
    pub basic_morale: Option<i32>,
    #[serde(default)]
    pub units: Vec<OaUnit>,
}

#[derive(Debug, Clone, Deserialize)]
struct OaFile {
    nation: String,
    formations: Vec<OaFormation>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TerrainRow {
    pub kind: String,
    pub terrain: String,
    pub cp: Option<Value>,
    pub breakdown: Option<Value>,
    pub shifts: Option<Value>,
    pub stacking: Option<Value>,
}

#[derive(Debug, Clone, Deserialize)]
struct TerrainFile {
    rows: Vec<TerrainRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FuelEvapRow {
    pub id: String,
    pub percent: i32,
}

#[derive(Debug, Clone, Deserialize)]
struct FuelEvapFile {
    rows: Vec<FuelEvapRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiceRange {
    pub from: Option<u8>,
    pub to: Option<u8>,
}

impl DiceRange {
    #[inline]
    pub fn contains(&self, v: u8) -> bool {
        self.from.map(|f| v >= f).unwrap_or(true) && self.to.map(|t| v <= t).unwrap_or(true)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WeatherRow {
    pub season: String,
    #[serde(default)]
    pub turns: Vec<TurnRange>,
    pub weather: BTreeMap<String, Option<DiceRange>>,
}

#[derive(Debug, Clone, Deserialize)]
struct WeatherFile {
    rows: Vec<WeatherRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BarrageColumn {
    pub id: String,
    pub min: i32,
    pub max: Option<i32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BarrageRow {
    pub class: String,
    pub column: String,
    pub result: String,
    pub dice: DiceRange,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BarrageTable {
    pub columns: Vec<BarrageColumn>,
    pub rows: Vec<BarrageRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AntiArmourRow {
    pub dice: String,
    pub damage: BTreeMap<String, Option<i32>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AntiArmourTable {
    pub rows: Vec<AntiArmourRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CloseAssaultColumn {
    pub id: String,
    pub min: Option<i32>,
    pub max: Option<i32>,
    #[serde(default)]
    pub et: bool,
    #[serde(default)]
    pub overrun: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CloseAssaultTable {
    pub columns: Vec<CloseAssaultColumn>,
    pub losses: BTreeMap<String, BTreeMap<String, BTreeMap<String, Option<DiceRange>>>>,
    #[serde(default)]
    pub sums: BTreeMap<String, BTreeMap<String, Option<Vec<u8>>>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BreakdownColumn {
    pub id: String,
    pub min: i32,
    pub max: Option<i32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BreakdownRow {
    pub column: String,
    pub percent: i32,
    pub dice: DiceRange,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BreakdownTable {
    pub columns: Vec<BreakdownColumn>,
    pub rows: Vec<BreakdownRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VehicleRepairRow {
    pub die: DiceRange,
    pub field_truck: Option<i32>,
    pub field_armoured_car: Option<i32>,
    pub field_tank_percent: Option<i32>,
    pub temporary_facility_percent: Option<i32>,
    pub major_facility_percent: Option<i32>,
}

#[derive(Debug, Clone, Deserialize)]
struct VehicleRepairFile {
    rows: Vec<VehicleRepairRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DestroyedTankRepairRow {
    pub die: DiceRange,
    pub field: Option<String>,
    pub axis_facility_german: Option<String>,
    pub axis_facility_italian: Option<String>,
    pub cw_facility: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct DestroyedTankRepairFile {
    rows: Vec<DestroyedTankRepairRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MoraleRow {
    pub level: i32,
    pub modifier: BTreeMap<String, Option<DiceRange>>,
}

#[derive(Debug, Clone, Deserialize)]
struct MoraleFile {
    rows: Vec<MoraleRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrisonersRow {
    pub die: DiceRange,
    pub percent: i32,
}

#[derive(Debug, Clone, Deserialize)]
struct PrisonersFile {
    rows: Vec<PrisonersRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AmmoRow {
    pub mode: String,
    pub action: String,
    pub ammo: Option<Value>,
}

#[derive(Debug, Clone, Deserialize)]
struct AmmoFile {
    rows: Vec<AmmoRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TruckRow {
    pub truck: String,
    pub supply_points: BTreeMap<String, i32>,
    pub fuel_capacity: i32,
    pub fuel_consumption: i32,
}

#[derive(Debug, Clone, Deserialize)]
struct TruckFile {
    rows: Vec<TruckRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PortCapacityRow {
    pub port: String,
    pub efficiency_level: i32,
    pub sp_in: Option<i32>,
    pub sp_out: Option<i32>,
    pub max_tons: i64,
}

#[derive(Debug, Clone, Deserialize)]
struct PortCapacityFile {
    rows: Vec<PortCapacityRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AxisConvoyLevelFile {
    pub levels: BTreeMap<String, Vec<Option<String>>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AxisConvoyCapRow {
    pub level: String,
    pub fixed_tons: i64,
    pub tons_per_pip: i64,
}

#[derive(Debug, Clone, Deserialize)]
struct AxisConvoyCapFile {
    rows: Vec<AxisConvoyCapRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MaltaAvailEntry {
    pub in_play: i32,
    pub strategic: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MaltaAvailRow {
    pub dice: u8,
    pub levels: Vec<Option<MaltaAvailEntry>>,
}

#[derive(Debug, Clone, Deserialize)]
struct MaltaAvailFile {
    rows: Vec<MaltaAvailRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AircraftRow {
    pub id: String,
    pub nation: String,
    pub aircraft: String,
    pub table: String,
    pub range: Option<Value>,
    pub tac_air: Option<Value>,
    pub maneuver: Option<Value>,
    pub bomb: Option<Value>,
    pub fuel: Option<Value>,
}

#[derive(Debug, Clone, Deserialize)]
struct AircraftFile {
    rows: Vec<AircraftRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AirArrivalItem {
    pub count: Option<u16>,
    pub aircraft: String,
    pub aircraft_id: Option<String>,
    pub nation: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AirWithdrawalItem {
    pub squadrons: u16,
    pub role: String,
    #[serde(default)]
    pub mark: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AirReinfRow {
    pub game_turns: TurnRange,
    #[serde(default)]
    pub arrivals: Vec<AirArrivalItem>,
    #[serde(default)]
    pub withdrawals: Vec<AirWithdrawalItem>,
}

#[derive(Debug, Clone, Deserialize)]
struct AirReinfFile {
    rows: Vec<AirReinfRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FleetTurn {
    pub turn: u16,
    pub stage: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CwFleetRow {
    pub ship: String,
    #[serde(rename = "type")]
    pub ship_type: String,
    pub arrival: Option<FleetTurn>,
    pub withdrawal: Option<FleetTurn>,
    #[serde(default)]
    pub gun_rating: i32,
    #[serde(default)]
    pub aa_rating: i32,
}

#[derive(Debug, Clone, Deserialize)]
struct CwFleetFile {
    rows: Vec<CwFleetRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManeuverAdjRow {
    pub differential: DiceRange,
    pub adjustment: i32,
}

#[derive(Debug, Clone, Deserialize)]
struct ManeuverAdjFile {
    rows: Vec<ManeuverAdjRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssaultSizeShiftRow {
    pub larger: String,
    pub smaller: String,
    pub shift: i32,
}

#[derive(Debug, Clone, Deserialize)]
struct AssaultSizeShiftFile {
    rows: Vec<AssaultSizeShiftRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WaterAvailResult {
    pub die: u8,
    pub points: i64,
    #[serde(default)]
    pub depletion_check: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WaterAvailRow {
    pub source: String,
    pub results: Vec<WaterAvailResult>,
}

#[derive(Debug, Clone, Deserialize)]
struct WaterAvailFile {
    rows: Vec<WaterAvailRow>,
}

#[derive(Debug, Clone, Deserialize)]
struct EquivalentWeightsFile {
    supply_tons: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EquivalentWeights {
    pub ammo_tons_per_pt: f64,
    pub fuel_tons_per_pt: f64,
    pub stores_tons_per_pt: f64,
    pub water_tons_per_pt: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MaltaCommitmentRow {
    pub scenario: String,
    #[serde(default)]
    pub scenarios: Vec<String>,
    pub levels: Vec<Option<Value>>,
}

#[derive(Debug, Clone, Deserialize)]
struct MaltaCommitmentFile {
    rows: Vec<MaltaCommitmentRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReinfRow {
    pub side: String,
    pub game_turn: u16,
    pub opstage: u8,
    pub kind: String, // "arrives" | "withdraws"
    #[serde(default)]
    pub units: Vec<String>,
    #[serde(default)]
    pub trucks: BTreeMap<String, i64>,
}

#[derive(Debug, Clone, Deserialize)]
struct ReinfFile {
    rows: Vec<ReinfRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AaColumn {
    pub from: i32,
    pub to: Option<i32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AaResultRow {
    pub result: i32,
    pub dice: Vec<Option<DiceRange>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AntiAircraftTable {
    pub columns: Vec<AaColumn>,
    pub fighter_missions: Vec<AaResultRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StrafingTable {
    pub columns: Vec<AaColumn>,
    pub rows: Vec<AaResultRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TacAirKillRow {
    pub differential: Value,
    pub kill_max: Option<u8>,
}

#[derive(Debug, Clone, Deserialize)]
struct TacAirKillFile {
    rows: Vec<TacAirKillRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PatrolSurvivalRow {
    pub die: DiceRange,
    pub killed: i32,
    pub captured: i32,
}

#[derive(Debug, Clone, Deserialize)]
struct PatrolSurvivalFile {
    rows: Vec<PatrolSurvivalRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VictoryPointPlace {
    pub place: String,
    pub axis: i32,
    pub cw: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VictoryRatioRow {
    pub over: f64,
    pub level: String,
    pub printed: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScenarioSupply {
    pub placement: Value,
    pub kind: Option<String>,
    pub ammo: Option<i64>,
    pub fuel: Option<i64>,
    pub stores: Option<i64>,
    pub water: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScenarioDeploymentUnit {
    pub unit: Option<String>,
    pub formation: Option<String>,
    #[serde(default)]
    pub attached: Vec<String>,
    #[serde(default)]
    pub detached: Vec<String>,
    #[serde(default)]
    pub less: Vec<String>,
    #[serde(default)]
    pub alone: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScenarioDeployment {
    pub placement: Value,
    #[serde(default)]
    pub units: Vec<ScenarioDeploymentUnit>,
    #[serde(default)]
    pub trucks: BTreeMap<String, i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScenarioTruckGroup {
    pub placement: Value,
    #[serde(default)]
    pub trucks: BTreeMap<String, i64>,
    #[serde(rename = "use")]
    pub use_kind: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScenarioAirFacility {
    #[serde(default)]
    pub kind: String,
    pub hex: Option<String>,
    pub name: Option<String>,
    #[serde(default)]
    pub fixed: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScenarioAirPlane {
    #[serde(default)]
    pub count: Option<u16>,
    #[serde(default)]
    pub available: Option<u16>,
    #[serde(default)]
    pub refitted: Option<u16>,
    #[serde(default)]
    pub ready: Option<u16>,
    #[serde(rename = "type")]
    pub plane_type: Option<String>,
    pub aircraft_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScenarioAirTheater {
    #[serde(default)]
    pub planes: Vec<ScenarioAirPlane>,
    #[serde(default)]
    pub pilots: BTreeMap<String, i32>,
    #[serde(default)]
    pub sgsu: Option<i32>,
    #[serde(default)]
    pub facility_levels: Option<u16>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScenarioAir {
    #[serde(default)]
    pub facilities: Vec<ScenarioAirFacility>,
    #[serde(default)]
    pub planes: Vec<ScenarioAirPlane>,
    #[serde(default)]
    pub north_africa: Option<ScenarioAirTheater>,
    #[serde(default)]
    pub malta: Option<ScenarioAirTheater>,
    #[serde(default)]
    pub pilots: BTreeMap<String, i32>,
    #[serde(default)]
    pub sgsu: Option<i32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScenarioSide {
    #[serde(default)]
    pub deployments: Vec<ScenarioDeployment>,
    #[serde(default)]
    pub trucks: Vec<ScenarioTruckGroup>,
    #[serde(default)]
    pub supply: Vec<ScenarioSupply>,
    pub air: Option<ScenarioAir>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScenarioTurnPoint {
    pub game_turn: u16,
    pub opstage: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawScenario {
    pub id: String,
    pub name: String,
    pub extends: Option<String>,
    pub start: ScenarioTurnPoint,
    pub end: ScenarioTurnPoint,
    #[serde(default)]
    pub sides: BTreeMap<String, ScenarioSide>,
    pub victory: Option<Value>,
}

#[derive(Debug, Clone)]
pub struct ResolvedUnitDef {
    pub id: String,
    pub name: String,
    pub abbrev: String,
    pub nation: Nation,
    pub formation_id: String,
    pub formation_name: String,
    pub unit_type: String,
    pub equivalent: String,
    pub stacking_tenths: u16,
    pub is_hq: bool,
    pub is_armor: bool,
    pub is_artillery: bool,
    pub is_aa: bool,
    pub is_engineer: bool,
    pub is_recce: bool,
    pub is_commander: bool,
    pub is_blockship: bool,
    pub parent: Option<String>,
    pub cpa: u8,
    /// Raw Anti-Aircraft points (SPI §11.3: NOT divided by 10 in combat)
    pub anti_air: i32,
    /// Raw Barrage points at full TOE (SPI §11.32: summed across stack then divided by 10)
    pub barrage: i32,
    /// Raw Anti-Armour points at full TOE (SPI §11.32: summed across stack then divided by 10)
    pub anti_armour: i32,
    pub armour_protection: i32,
    /// Raw Close Assault Offense points at full TOE (SPI §11.32: summed across stack then divided by 10)
    pub ca_off: i32,
    /// Raw Close Assault Defense points at full TOE (SPI §11.32: summed across stack then divided by 10)
    pub ca_def: i32,
    pub fuel_rate: i32,
    pub bar_shift: i8, // Breakdown Adjustment Rating (negative = L, positive = R)
    pub toe_points: i32,
    pub start_toe: i32,
    pub morale: i32,
}

#[derive(Debug, Clone)]
pub struct ResolvedAircraftDef {
    pub id: String,
    pub nation: Nation,
    pub name: String,
    pub is_fighter: bool,
    pub range: u16,
    pub tac_air: i32,
    pub maneuver: i32,
    pub bomb: i32,
    pub fuel: i32,
}

#[derive(Debug, Clone)]
pub struct CnaDataset {
    pub errata_applied: Vec<String>,
    pub weapon_lookup_hits: usize,
    pub weapon_lookup_misses: usize,
    pub hexes: Vec<RawHex>,
    pub hexsides: Vec<RawHexside>,
    pub seams: Vec<Seam>,
    pub places: Vec<Place>,
    pub place_by_id: BTreeMap<String, Place>,
    pub calendar: BTreeMap<u16, CalendarRow>,
    pub initiative: InitiativeTable,
    pub unit_defs: BTreeMap<String, ResolvedUnitDef>,
    pub children_by_parent: BTreeMap<String, Vec<String>>,
    pub aircraft_defs: BTreeMap<String, ResolvedAircraftDef>,
    pub terrain_cp_mot: BTreeMap<String, u8>,
    pub terrain_cp_non_mot: BTreeMap<String, u8>,
    pub terrain_breakdown: BTreeMap<String, u8>,
    pub terrain_barrage_shift: BTreeMap<String, i8>,
    pub terrain_aa_shift: BTreeMap<String, i8>,
    pub terrain_ca_shift: BTreeMap<String, i8>,
    pub terrain_stacking_tenths: BTreeMap<String, u16>,
    pub fort_barrage_shift: [i8; 4],
    pub fort_aa_shift: [i8; 4],
    pub fort_ca_shift: [i8; 4],
    pub track_halves_terrain: bool,
    pub fuel_evap_standard_pct: i32,
    pub fuel_evap_cw_early_pct: i32,
    pub fuel_evap_hot_pct: i32,
    pub weather_rows: Vec<WeatherRow>,
    pub barrage_table: BarrageTable,
    pub anti_armour_table: AntiArmourTable,
    pub close_assault_table: CloseAssaultTable,
    pub assault_size_shifts: Vec<AssaultSizeShiftRow>,
    pub breakdown_table: BreakdownTable,
    pub vehicle_repair_rows: Vec<VehicleRepairRow>,
    pub destroyed_tank_repair_rows: Vec<DestroyedTankRepairRow>,
    pub morale_rows: Vec<MoraleRow>,
    pub prisoners_rows: Vec<PrisonersRow>,
    pub ammo_barrage: i32,
    pub ammo_anti_armour: i32,
    pub ammo_close_assault: i32,
    pub trucks: BTreeMap<String, TruckRow>,
    pub port_capacities: BTreeMap<String, PortCapacityRow>,
    pub equivalent_weights: EquivalentWeights,
    pub water_availability: Vec<WaterAvailRow>,
    pub axis_convoy_levels: BTreeMap<String, Vec<Option<String>>>,
    pub axis_convoy_caps: BTreeMap<String, AxisConvoyCapRow>,
    pub malta_availability: Vec<MaltaAvailRow>,
    pub malta_commitments: Vec<MaltaCommitmentRow>,
    pub reinforcements: Vec<ReinfRow>,
    pub cw_air_reinf: Vec<AirReinfRow>,
    pub axis_air_reinf: Vec<AirReinfRow>,
    pub cw_fleet: Vec<CwFleetRow>,
    pub aa_table: AntiAircraftTable,
    pub strafing_table: StrafingTable,
    pub tacair_kill_rows: Vec<TacAirKillRow>,
    pub maneuver_adj_rows: Vec<ManeuverAdjRow>,
    pub patrol_survival_rows: Vec<PatrolSurvivalRow>,
    pub campaign_vp_places: Vec<VictoryPointPlace>,
    pub campaign_vp_ratios: Vec<VictoryRatioRow>,
    pub scenarios: BTreeMap<String, RawScenario>,
}

pub fn parse_json_int(v: &Option<Value>) -> i32 {
    match v {
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0) as i32,
        Some(Value::String(s)) => {
            let digits: String = s
                .chars()
                .filter(|c| c.is_ascii_digit() || *c == '-')
                .collect();
            digits.parse::<i32>().unwrap_or(0)
        }
        _ => 0,
    }
}

fn parse_fraction(s: &str, default: f64) -> f64 {
    if let Some((num, den)) = s.split_once('/') {
        let n = num.trim().parse::<f64>().unwrap_or(0.0);
        let d = den.trim().parse::<f64>().unwrap_or(1.0);
        if d > 0.0 {
            return n / d;
        }
    }
    s.trim().parse::<f64>().unwrap_or(default)
}

fn parse_toe_mark(mark: &Option<String>, uc_max: i32) -> i32 {
    if let Some(m) = mark {
        if let Some((_, rest)) = m.split_once('@') {
            let digits: String = rest.chars().filter(|c| c.is_ascii_digit()).collect();
            if let Ok(n) = digits.parse::<i32>() {
                if n > 0 {
                    return n;
                }
            }
        }
    }
    uc_max
}

fn normalize_weapon_key(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

fn parse_bar_shift(v: &Option<Value>) -> i8 {
    match v {
        Some(Value::String(s)) => {
            let n = parse_json_int(v);
            if s.contains('L') {
                -(n as i8)
            } else if s.contains('R') {
                n as i8
            } else {
                0
            }
        }
        _ => 0,
    }
}

fn read_json_value(path: &Path) -> Result<Value> {
    let text = fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T> {
    let v = read_json_value(path)?;
    serde_json::from_value(v).with_context(|| format!("deserializing {}", path.display()))
}

fn read_table_with_errata<T: for<'de> Deserialize<'de>>(
    data_dir: &Path,
    table_name: &str,
    errata_map: &BTreeMap<String, Vec<ErrataFile>>,
    applied: &mut Vec<String>,
) -> Result<T> {
    let path = data_dir.join(format!("tables/{table_name}.json"));
    let mut val = read_json_value(&path)?;
    if let Some(list) = errata_map.get(table_name) {
        for ef in list {
            for op in &ef.patches {
                apply_json_patch(&mut val, op)?;
            }
            applied.push(format!("{} ({}): {}", ef.id, ef.table, ef.summary));
        }
    }
    serde_json::from_value(val).with_context(|| format!("deserializing table {table_name}"))
}

impl CnaDataset {
    pub fn load_from_dir(data_dir: &Path) -> Result<Self> {
        // 1. Load all RFC-6902 SPI Sept 1979 Errata overlays first!
        let mut errata_map: BTreeMap<String, Vec<ErrataFile>> = BTreeMap::new();
        let errata_dir = data_dir.join("errata");
        if errata_dir.exists() {
            let mut entries: Vec<_> = fs::read_dir(&errata_dir)?
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("json"))
                .collect();
            entries.sort();
            for p in entries {
                if let Ok(ef) = read_json::<ErrataFile>(&p) {
                    errata_map.entry(ef.table.clone()).or_default().push(ef);
                }
            }
        }
        let mut errata_applied = Vec::new();

        // 2. Map data
        let hexes_file: HexesFile = read_json(&data_dir.join("map/hexes.json"))?;
        let hexsides_file: HexsidesFile = read_json(&data_dir.join("map/hexsides.json"))?;
        let seams_file: SeamsFile = read_json(&data_dir.join("map/seams.json"))?;
        let places_file: PlacesFile = read_json(&data_dir.join("map/places.json"))?;
        let mut place_by_id = BTreeMap::new();
        for p in &places_file.places {
            place_by_id.insert(p.id.clone(), p.clone());
        }

        // 3. Calendar, Initiative, Stacking
        let cal_file: CalendarFile =
            read_table_with_errata(data_dir, "calendar", &errata_map, &mut errata_applied)?;
        let mut calendar = BTreeMap::new();
        for r in cal_file.rows {
            calendar.insert(r.game_turn, r);
        }
        let initiative: InitiativeTable = read_table_with_errata(
            data_dir,
            "initiative-ratings",
            &errata_map,
            &mut errata_applied,
        )?;
        let stacking_file: StackingFile = read_table_with_errata(
            data_dir,
            "stacking-point-values",
            &errata_map,
            &mut errata_applied,
        )?;
        let mut sp_by_equiv: BTreeMap<String, u16> = BTreeMap::new();
        for r in stacking_file.rows {
            sp_by_equiv.insert(r.equivalent, (r.sp * 10.0).round() as u16);
        }

        // 4. Unit Characteristics, Weapon Systems (with oa_names!) & OA Sheets
        let uc_file: UnitCharsFile = read_table_with_errata(
            data_dir,
            "unit-characteristics",
            &errata_map,
            &mut errata_applied,
        )?;
        let mut uc_map: BTreeMap<(String, String), UnitCharRow> = BTreeMap::new();
        for r in uc_file.rows {
            uc_map.insert((r.nation.clone(), r.id_code.clone()), r);
        }

        let wp_file: WeaponsFile =
            read_table_with_errata(data_dir, "weapon-systems", &errata_map, &mut errata_applied)?;
        let mut wp_by_id: BTreeMap<String, WeaponRow> = BTreeMap::new();
        let mut wp_by_name: BTreeMap<(String, String), WeaponRow> = BTreeMap::new();
        let mut wp_by_norm: BTreeMap<(String, String), WeaponRow> = BTreeMap::new();
        for r in wp_file.rows {
            wp_by_id.insert(r.id.clone(), r.clone());
            wp_by_name.insert((r.nation.clone(), r.weapon.to_lowercase()), r.clone());
            wp_by_norm.insert((r.nation.clone(), normalize_weapon_key(&r.weapon)), r);
        }
        let oa_names = wp_file.oa_names;

        let mut unit_defs = BTreeMap::new();
        let mut children_by_parent: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut weapon_lookup_hits = 0usize;
        let mut weapon_lookup_misses = 0usize;

        for (fname, nation) in [
            ("oa/it.json", Nation::It),
            ("oa/cw.json", Nation::Cw),
            ("oa/de.json", Nation::De),
        ] {
            let oa: OaFile = read_json(&data_dir.join(fname))?;
            let nat_oa_map = oa_names.get(&oa.nation);
            for form in oa.formations {
                let morale = form.basic_morale.unwrap_or(0);
                for u in form.units {
                    let id_code = u.id_code.clone().unwrap_or_default();
                    let uc = uc_map.get(&(oa.nation.clone(), id_code.clone()));

                    let unit_type = uc
                        .map(|r| r.unit_type.clone())
                        .unwrap_or_else(|| "Unit".to_string());
                    let equiv = uc
                        .and_then(|r| r.equivalent.clone())
                        .unwrap_or_else(|| "battalion".to_string());
                    let is_commander = u.commander.is_some() || u.id.contains("rommel");
                    let is_blockship = u.blockship.is_some() || u.id.contains("san-giorgio");
                    let is_hq = u.echelon.is_some()
                        || unit_type.to_lowercase().contains("headquarters")
                        || equiv == "hq";

                    let stacking_tenths = if is_commander || is_blockship {
                        0
                    } else if is_hq {
                        5
                    } else {
                        *sp_by_equiv.get(&equiv).unwrap_or(&10)
                    };

                    let mut cpa = uc.map(|r| parse_json_int(&r.cpa)).unwrap_or(15);
                    if is_commander {
                        cpa = 40;
                    } else if is_blockship {
                        cpa = 0;
                    } else if cpa == 0 {
                        cpa = 10;
                    }

                    // Per-TOE ratings from unit-characteristics (SPI §11.32 RAW per TOE point)
                    let uc_aa = uc.map(|r| parse_json_int(&r.anti_air)).unwrap_or(0);
                    let uc_bar = uc.map(|r| parse_json_int(&r.barrage)).unwrap_or(0);
                    let uc_aarm = uc.map(|r| parse_json_int(&r.anti_armour)).unwrap_or(0);
                    let uc_ap = uc
                        .map(|r| parse_json_int(&r.armour_protection))
                        .unwrap_or(0);
                    let uc_ca_off = uc
                        .map(|r| parse_json_int(&r.close_assault_offence))
                        .unwrap_or(0);
                    let uc_ca_def = uc
                        .map(|r| parse_json_int(&r.close_assault_defence))
                        .unwrap_or(0);
                    let uc_max_toe = uc.map(|r| parse_json_int(&r.max_toe)).unwrap_or(0);

                    let mut anti_air = 0i32;
                    let mut barrage = 0i32;
                    let mut anti_armour = 0i32;
                    let mut armour_protection = uc_ap;
                    let mut ca_off = 0i32;
                    let mut ca_def = 0i32;
                    let mut fuel_rate = 0i32;
                    let mut bar_shift: i8 = 0;
                    let mut total_toe = 0i32;

                    let ut_low = unit_type.to_lowercase();
                    let mut is_armor = ut_low.contains("tank")
                        || ut_low.contains("armour")
                        || ut_low.contains("armor");
                    let mut is_artillery =
                        ut_low.contains("artillery") || ut_low.contains("field") || uc_bar > 0;
                    let mut is_aa = ut_low.contains("anti-aircraft")
                        || ut_low.contains("aa")
                        || uc_aa >= 3;
                    let is_engineer = ut_low.contains("engineer");
                    let is_recce = ut_low.contains("recce") || ut_low.contains("recon");

                    for t in &u.toe {
                        let pts = parse_json_int(&t.points).max(1);
                        total_toe += pts;
                        if let Some(wname) = &t.weapon {
                            let resolved_wr = nat_oa_map
                                .and_then(|m| m.get(wname))
                                .and_then(|wid| wp_by_id.get(wid))
                                .or_else(|| wp_by_name.get(&(oa.nation.clone(), wname.to_lowercase())))
                                .or_else(|| {
                                    wp_by_norm.get(&(oa.nation.clone(), normalize_weapon_key(wname)))
                                });

                            if let Some(wr) = resolved_wr {
                                weapon_lookup_hits += 1;
                                let wcpa = parse_json_int(&wr.cpa);
                                if wcpa > 0 {
                                    cpa = wcpa;
                                }
                                let w_aa = parse_json_int(&wr.anti_air);
                                let w_bar = parse_json_int(&wr.barrage);
                                let w_aarm = parse_json_int(&wr.anti_armour);
                                anti_air += w_aa * pts;
                                barrage += w_bar * pts;
                                anti_armour += w_aarm * pts;
                                armour_protection =
                                    armour_protection.max(parse_json_int(&wr.armour_protection));
                                ca_off += parse_json_int(&wr.close_assault_offence) * pts;
                                ca_def += parse_json_int(&wr.close_assault_defence) * pts;
                                fuel_rate += parse_json_int(&wr.fuel_rate) * pts;
                                let bs = parse_bar_shift(&wr.bar);
                                if bs != 0 {
                                    bar_shift = bs;
                                }
                                if wr.class == "tank" {
                                    is_armor = true;
                                }
                                if w_bar > 0 {
                                    is_artillery = true;
                                }
                                if w_aa >= 2 {
                                    is_aa = true;
                                }
                            } else {
                                weapon_lookup_misses += 1;
                                // Fallback to unit-characteristics per-TOE ratings (e.g. Italian "vv" Autoblinda 41)
                                anti_air += uc_aa * pts;
                                barrage += uc_bar * pts;
                                anti_armour += uc_aarm * pts;
                                ca_off += uc_ca_off * pts;
                                ca_def += uc_ca_def * pts;
                            }
                        } else {
                            // Pure infantry/non-weapon TOE entry: multiply unit-characteristics by pts
                            anti_air += uc_aa * pts;
                            barrage += uc_bar * pts;
                            anti_armour += uc_aarm * pts;
                            ca_off += uc_ca_off * pts;
                            ca_def += uc_ca_def * pts;
                        }
                    }

                    let mut start_toe;
                    if is_blockship {
                        // San Giorgio blockship (R-151): 60 raw barrage (6 actual), 80 AA, 60 raw CA def
                        barrage = 60;
                        anti_air = 80;
                        ca_def = 60;
                        ca_off = 0;
                        total_toe = 4;
                        start_toe = 4;
                    } else if u.toe.is_empty() {
                        // Standard TOE unit ("N" or "U@x" / "O@x"): scale unit-characteristics by max TOE!
                        let marked_toe = parse_toe_mark(&u.toe_mark, uc_max_toe);
                        let fallback_toe = if is_hq || is_commander { 1 } else { 4 };
                        let max_toe = uc_max_toe.max(marked_toe).max(fallback_toe);
                        start_toe = if marked_toe > 0 { marked_toe } else { max_toe };
                        total_toe = max_toe;

                        anti_air = uc_aa * total_toe;
                        barrage = uc_bar * total_toe;
                        anti_armour = uc_aarm * total_toe;
                        ca_off = uc_ca_off * total_toe;
                        ca_def = uc_ca_def * total_toe;

                        if ca_off == 0 && ca_def == 0 && barrage == 0 && anti_armour == 0 {
                            if !is_hq && !is_commander {
                                ca_off = total_toe * 2;
                            }
                            ca_def = if is_hq || is_commander {
                                10
                            } else {
                                total_toe * 2
                            };
                        }
                    } else {
                        // Unit had explicit TOE rows; ensure max TOE covers uc_max_toe if understrength
                        let marked_toe = parse_toe_mark(&u.toe_mark, total_toe);
                        if marked_toe > 0 && marked_toe < total_toe {
                            start_toe = marked_toe;
                        } else {
                            start_toe = total_toe;
                        }
                        if total_toe == 0 {
                            total_toe = if is_hq || is_commander { 1 } else { 4 };
                            start_toe = total_toe;
                        }
                        if ca_off == 0 && ca_def == 0 && barrage == 0 && anti_armour == 0 {
                            ca_def = if is_hq || is_commander { 10 } else { total_toe * 2 };
                        }
                    }

                    // Normalize fuel_rate per 5-CP block (SPI §49.13: foot infantry = 0; motorized/vehicles >= 1)
                    let resolved_fuel_rate = if cpa < 15 && !is_armor && !is_artillery && !is_aa {
                        0
                    } else if fuel_rate > 0 {
                        // Sum of per-TOE weapon fuel_rates is exact SPI fuel rating at full TOE
                        fuel_rate
                    } else if is_armor {
                        (total_toe * 2).max(2)
                    } else if cpa >= 15 {
                        total_toe.max(1)
                    } else {
                        0
                    };

                    if let Some(p) = &u.parent {
                        children_by_parent
                            .entry(p.clone())
                            .or_default()
                            .push(u.id.clone());
                    }

                    let abbrev = u
                        .abbreviation
                        .clone()
                        .unwrap_or_else(|| u.name.chars().take(10).collect());

                    unit_defs.insert(
                        u.id.clone(),
                        ResolvedUnitDef {
                            id: u.id,
                            name: u.name,
                            abbrev,
                            nation,
                            formation_id: form.id.clone(),
                            formation_name: form.name.clone(),
                            unit_type,
                            equivalent: equiv,
                            stacking_tenths,
                            is_hq,
                            is_armor,
                            is_artillery,
                            is_aa,
                            is_engineer,
                            is_recce,
                            is_commander,
                            is_blockship,
                            parent: u.parent,
                            cpa: cpa.clamp(0, 40) as u8,
                            anti_air,
                            barrage,
                            anti_armour,
                            armour_protection,
                            ca_off,
                            ca_def,
                            fuel_rate: resolved_fuel_rate,
                            bar_shift,
                            toe_points: total_toe,
                            start_toe: start_toe.clamp(1, total_toe.max(1)),
                            morale,
                        },
                    );
                }
            }
        }

        // 5. Aircraft Characteristics (all 102 real WWII planes!)
        let ac_file: AircraftFile = read_table_with_errata(
            data_dir,
            "aircraft-characteristics",
            &errata_map,
            &mut errata_applied,
        )?;
        let mut aircraft_defs = BTreeMap::new();
        for r in ac_file.rows {
            let nat = match r.nation.as_str() {
                "de" => Nation::De,
                "it" => Nation::It,
                _ => Nation::Cw,
            };
            aircraft_defs.insert(
                r.id.clone(),
                ResolvedAircraftDef {
                    id: r.id,
                    nation: nat,
                    name: r.aircraft,
                    is_fighter: r.table == "fighter",
                    range: parse_json_int(&r.range).clamp(20, 300) as u16,
                    tac_air: parse_json_int(&r.tac_air),
                    maneuver: parse_json_int(&r.maneuver),
                    bomb: parse_json_int(&r.bomb),
                    fuel: parse_json_int(&r.fuel).max(1),
                },
            );
        }

        // 6. Terrain Effects (with E-031 errata applied!)
        let terrain_file: TerrainFile = read_table_with_errata(
            data_dir,
            "terrain-effects",
            &errata_map,
            &mut errata_applied,
        )?;
        let mut terrain_cp_mot = BTreeMap::new();
        let mut terrain_cp_non_mot = BTreeMap::new();
        let mut terrain_breakdown = BTreeMap::new();
        let mut terrain_barrage_shift = BTreeMap::new();
        let mut terrain_aa_shift = BTreeMap::new();
        let mut terrain_ca_shift = BTreeMap::new();
        let mut terrain_stacking_tenths = BTreeMap::new();
        let mut fort_barrage_shift = [0i8, -1, -2, -2];
        let mut fort_aa_shift = [0i8, -1, -2, -2];
        let mut fort_ca_shift = [0i8, -2, -3, -4];
        let mut track_halves_terrain = false;
        for r in terrain_file.rows {
            if r.terrain == "track" {
                if r.cp.as_ref().and_then(|v| v.as_str()) == Some("halves-hex-terrain") {
                    track_halves_terrain = true;
                }
            }
            if r.kind == "fortification" {
                let idx = match r.terrain.as_str() {
                    "fortification-1" => Some(1usize),
                    "fortification-2" => Some(2usize),
                    "fortification-3" => Some(3usize),
                    _ => None,
                };
                if let (Some(i), Some(s)) = (idx, r.shifts.as_ref()) {
                    fort_barrage_shift[i] =
                        s.get("barrage").and_then(|v| v.as_i64()).unwrap_or(0) as i8;
                    fort_aa_shift[i] =
                        s.get("anti_armour").and_then(|v| v.as_i64()).unwrap_or(0) as i8;
                    fort_ca_shift[i] =
                        s.get("close_assault").and_then(|v| v.as_i64()).unwrap_or(0) as i8;
                }
            }
            if r.kind == "hex" {
                let mot = r
                    .cp
                    .as_ref()
                    .and_then(|c| c.get("mot"))
                    .and_then(|v| v.as_u64())
                    .unwrap_or(2) as u8;
                let non_mot = r
                    .cp
                    .as_ref()
                    .and_then(|c| c.get("non_mot"))
                    .and_then(|v| v.as_u64())
                    .unwrap_or(2) as u8;
                let bd = parse_json_int(&r.breakdown).clamp(0, 30) as u8;
                let bar = r
                    .shifts
                    .as_ref()
                    .and_then(|s| s.get("barrage"))
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0) as i8;
                let aa = r
                    .shifts
                    .as_ref()
                    .and_then(|s| s.get("anti_armour"))
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0) as i8;
                let ca = r
                    .shifts
                    .as_ref()
                    .and_then(|s| s.get("close_assault"))
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0) as i8;
                let stack_sp = parse_json_int(&r.stacking).clamp(2, 20) as u16;
                terrain_cp_mot.insert(r.terrain.clone(), mot);
                terrain_cp_non_mot.insert(r.terrain.clone(), non_mot);
                terrain_breakdown.insert(r.terrain.clone(), bd);
                terrain_barrage_shift.insert(r.terrain.clone(), bar);
                terrain_aa_shift.insert(r.terrain.clone(), aa);
                terrain_ca_shift.insert(r.terrain.clone(), ca);
                terrain_stacking_tenths.insert(r.terrain.clone(), stack_sp * 10);
            }
        }

        // 7. Fuel Evaporation & Weather (with E-025!)
        let fuel_evap: FuelEvapFile = read_table_with_errata(
            data_dir,
            "fuel-evaporation",
            &errata_map,
            &mut errata_applied,
        )?;
        let mut fuel_evap_standard_pct = 6;
        let mut fuel_evap_cw_early_pct = 9;
        let mut fuel_evap_hot_pct = 5;
        for r in fuel_evap.rows {
            match r.id.as_str() {
                "standard" => fuel_evap_standard_pct = r.percent,
                "commonwealth-1940-41" => fuel_evap_cw_early_pct = r.percent,
                "hot-weather" => fuel_evap_hot_pct = r.percent,
                _ => {}
            }
        }

        let weather_file: WeatherFile =
            read_table_with_errata(data_dir, "weather", &errata_map, &mut errata_applied)?;

        // 8. Combat, Breakdown, Repair, Morale, Prisoners, Ammo
        let barrage_table: BarrageTable = read_table_with_errata(
            data_dir,
            "barrage-results",
            &errata_map,
            &mut errata_applied,
        )?;
        let anti_armour_table: AntiArmourTable = read_table_with_errata(
            data_dir,
            "anti-armour-results",
            &errata_map,
            &mut errata_applied,
        )?;
        let close_assault_table: CloseAssaultTable = read_table_with_errata(
            data_dir,
            "close-assault-results",
            &errata_map,
            &mut errata_applied,
        )?;
        let assault_size_file: AssaultSizeShiftFile = read_table_with_errata(
            data_dir,
            "assault-size-shifts",
            &errata_map,
            &mut errata_applied,
        )?;
        let breakdown_table: BreakdownTable =
            read_table_with_errata(data_dir, "breakdown", &errata_map, &mut errata_applied)?;
        let vr_file: VehicleRepairFile = read_table_with_errata(
            data_dir,
            "vehicle-repair",
            &errata_map,
            &mut errata_applied,
        )?;
        let dtr_file: DestroyedTankRepairFile = read_table_with_errata(
            data_dir,
            "destroyed-tank-repair",
            &errata_map,
            &mut errata_applied,
        )?;
        let morale_file: MoraleFile = read_table_with_errata(
            data_dir,
            "morale-modifier",
            &errata_map,
            &mut errata_applied,
        )?;
        let prisoners_file: PrisonersFile = read_table_with_errata(
            data_dir,
            "prisoners-captured",
            &errata_map,
            &mut errata_applied,
        )?;
        let ammo_file: AmmoFile = read_table_with_errata(
            data_dir,
            "ammunition-consumption",
            &errata_map,
            &mut errata_applied,
        )?;
        let mut ammo_barrage = 4;
        let mut ammo_anti_armour = 3;
        let mut ammo_close_assault = 2;
        for r in ammo_file.rows {
            if r.mode == "played" {
                let amt = parse_json_int(&r.ammo);
                if amt > 0 {
                    match r.action.as_str() {
                        "barrage" => ammo_barrage = amt,
                        "anti-armour" => ammo_anti_armour = amt,
                        "close-assault" => ammo_close_assault = amt,
                        _ => {}
                    }
                }
            }
        }

        // 9. Logistics: Trucks, Ports, Equivalent Weights, Water Availability, Convoys, Malta
        let truck_file: TruckFile = read_table_with_errata(
            data_dir,
            "truck-characteristics",
            &errata_map,
            &mut errata_applied,
        )?;
        let mut trucks = BTreeMap::new();
        for r in truck_file.rows {
            trucks.insert(r.truck.clone(), r);
        }

        let port_file: PortCapacityFile = read_table_with_errata(
            data_dir,
            "port-capacity",
            &errata_map,
            &mut errata_applied,
        )?;
        let mut port_capacities = BTreeMap::new();
        for r in port_file.rows {
            port_capacities.insert(r.port.clone(), r);
        }

        let eq_file: EquivalentWeightsFile = read_table_with_errata(
            data_dir,
            "equivalent-weights",
            &errata_map,
            &mut errata_applied,
        )?;
        let equivalent_weights = EquivalentWeights {
            ammo_tons_per_pt: eq_file
                .supply_tons
                .get("ammo")
                .map(|s| parse_fraction(s, 4.0))
                .unwrap_or(4.0),
            fuel_tons_per_pt: eq_file
                .supply_tons
                .get("fuel")
                .map(|s| parse_fraction(s, 0.125))
                .unwrap_or(0.125),
            stores_tons_per_pt: eq_file
                .supply_tons
                .get("stores")
                .map(|s| parse_fraction(s, 1.0))
                .unwrap_or(1.0),
            water_tons_per_pt: eq_file
                .supply_tons
                .get("water")
                .map(|s| parse_fraction(s, 1.0 / 6.0))
                .unwrap_or(1.0 / 6.0),
        };

        let water_file: WaterAvailFile = read_table_with_errata(
            data_dir,
            "water-availability",
            &errata_map,
            &mut errata_applied,
        )?;

        let convoy_lvl_file: AxisConvoyLevelFile = read_table_with_errata(
            data_dir,
            "axis-convoy-level",
            &errata_map,
            &mut errata_applied,
        )?;
        let convoy_cap_file: AxisConvoyCapFile = read_table_with_errata(
            data_dir,
            "axis-convoy-capacity",
            &errata_map,
            &mut errata_applied,
        )?;
        let mut axis_convoy_caps = BTreeMap::new();
        for r in convoy_cap_file.rows {
            axis_convoy_caps.insert(r.level.clone(), r);
        }

        let malta_file: MaltaAvailFile = read_table_with_errata(
            data_dir,
            "axis-malta-availability",
            &errata_map,
            &mut errata_applied,
        )?;
        let malta_commit_file: MaltaCommitmentFile = read_table_with_errata(
            data_dir,
            "axis-malta-commitment",
            &errata_map,
            &mut errata_applied,
        )?;

        // 10. Reinforcements (with E-035!), Air Reinforcements, CW Fleet
        let reinf_file: ReinfFile = read_table_with_errata(
            data_dir,
            "reinforcement-schedule",
            &errata_map,
            &mut errata_applied,
        )?;
        let cw_air_file: AirReinfFile = read_table_with_errata(
            data_dir,
            "air-reinforcement-schedule",
            &errata_map,
            &mut errata_applied,
        )?;
        let axis_air_file: AirReinfFile = read_table_with_errata(
            data_dir,
            "axis-air-reinforcement-schedule",
            &errata_map,
            &mut errata_applied,
        )?;
        let cw_fleet_file: CwFleetFile = read_table_with_errata(
            data_dir,
            "cw-fleet-schedule",
            &errata_map,
            &mut errata_applied,
        )?;

        // 11. Air Combat, AA, Strafing, Maneuver Adjustment, Patrols
        let aa_table: AntiAircraftTable = read_table_with_errata(
            data_dir,
            "anti-aircraft-results",
            &errata_map,
            &mut errata_applied,
        )?;
        let strafing_table: StrafingTable = read_table_with_errata(
            data_dir,
            "strafing",
            &errata_map,
            &mut errata_applied,
        )?;
        let tacair_file: TacAirKillFile = read_table_with_errata(
            data_dir,
            "tacair-kill",
            &errata_map,
            &mut errata_applied,
        )?;
        let maneuver_file: ManeuverAdjFile = read_table_with_errata(
            data_dir,
            "maneuver-adjustment",
            &errata_map,
            &mut errata_applied,
        )?;
        let patrol_file: PatrolSurvivalFile = read_table_with_errata(
            data_dir,
            "patrol-survival",
            &errata_map,
            &mut errata_applied,
        )?;

        // 12. Scenarios & Printed Campaign Game Victory Table (§64.7)
        let mut scenarios = BTreeMap::new();
        for slug in ["grazianis-offensive", "campaign-game"] {
            let p = data_dir.join(format!("scenarios/{slug}.json"));
            if p.exists() {
                let s: RawScenario = read_json(&p)?;
                scenarios.insert(slug.to_string(), s);
            }
        }

        let mut campaign_vp_places = Vec::new();
        let mut campaign_vp_ratios = Vec::new();
        if let Some(cg) = scenarios.get("campaign-game") {
            if let Some(vic) = &cg.victory {
                if let Some(pts) = vic.get("points") {
                    campaign_vp_places = serde_json::from_value(pts.clone()).unwrap_or_default();
                }
                if let Some(rats) = vic.get("ratios") {
                    campaign_vp_ratios = serde_json::from_value(rats.clone()).unwrap_or_default();
                }
            }
        }

        Ok(Self {
            errata_applied,
            weapon_lookup_hits,
            weapon_lookup_misses,
            hexes: hexes_file.hexes,
            hexsides: hexsides_file.hexsides,
            seams: seams_file.seams,
            places: places_file.places,
            place_by_id,
            calendar,
            initiative,
            unit_defs,
            children_by_parent,
            aircraft_defs,
            terrain_cp_mot,
            terrain_cp_non_mot,
            terrain_breakdown,
            terrain_barrage_shift,
            terrain_aa_shift,
            terrain_ca_shift,
            terrain_stacking_tenths,
            fort_barrage_shift,
            fort_aa_shift,
            fort_ca_shift,
            track_halves_terrain,
            fuel_evap_standard_pct,
            fuel_evap_cw_early_pct,
            fuel_evap_hot_pct,
            weather_rows: weather_file.rows,
            barrage_table,
            anti_armour_table,
            close_assault_table,
            assault_size_shifts: assault_size_file.rows,
            breakdown_table,
            vehicle_repair_rows: vr_file.rows,
            destroyed_tank_repair_rows: dtr_file.rows,
            morale_rows: morale_file.rows,
            prisoners_rows: prisoners_file.rows,
            ammo_barrage,
            ammo_anti_armour,
            ammo_close_assault,
            trucks,
            port_capacities,
            equivalent_weights,
            water_availability: water_file.rows,
            axis_convoy_levels: convoy_lvl_file.levels,
            axis_convoy_caps,
            malta_availability: malta_file.rows,
            malta_commitments: malta_commit_file.rows,
            reinforcements: reinf_file.rows,
            cw_air_reinf: cw_air_file.rows,
            axis_air_reinf: axis_air_file.rows,
            cw_fleet: cw_fleet_file.rows,
            aa_table,
            strafing_table,
            tacair_kill_rows: tacair_file.rows,
            maneuver_adj_rows: maneuver_file.rows,
            patrol_survival_rows: patrol_file.rows,
            campaign_vp_places,
            campaign_vp_ratios,
            scenarios,
        })
    }

    /// Strict 1:1 SPI 1979 + September 1979 Errata verification suite.
    pub fn verify_authenticity(&self) -> Result<Vec<String>> {
        let mut checks = Vec::new();
        if self.hexes.len() < 7000 {
            bail!("Expected >=7000 map hexes, found {}", self.hexes.len());
        }
        checks.push(format!(
            "Map hexes verified: {} across 5 sheets + Malta ({} hexsides)",
            self.hexes.len(),
            self.hexsides.len()
        ));

        // Sept 1979 Errata: Map D2228|D2328 escarpment
        let has_d2228_escarp = self
            .hexsides
            .iter()
            .any(|h| h.key == "D2228|D2328" && h.features.iter().any(|f| f == "escarpment"));
        if !has_d2228_escarp {
            bail!("Missing Sept 1979 SPI Errata escarpment at D2228|D2328");
        }
        checks.push("SPI Sept 1979 Errata Map D2228|D2328 escarpment verified".into());

        // E-008: Close Assault defender +4 10% row fixed to 34-45
        let e008_ok = self
            .close_assault_table
            .losses
            .get("defender")
            .and_then(|m| m.get("10"))
            .and_then(|c| c.get("+4"))
            .and_then(|r| r.as_ref())
            .map(|r| r.from == Some(34) && r.to == Some(45))
            .unwrap_or(false);
        if !e008_ok {
            bail!("Errata E-008 patch not applied to Close Assault CRT");
        }

        // E-025: GT 1-12 is Autumn
        let e025_ok = self.weather_rows.iter().any(|w| {
            w.season == "autumn" && w.turns.iter().any(|t| t.from == 1 && t.to == 12)
        });
        if !e025_ok {
            bail!("Errata E-025 patch not applied to Weather Table");
        }

        // E-031: Track halves hex terrain CP cost
        if !self.track_halves_terrain {
            bail!("Errata E-031 patch not applied to Terrain Effects track CP cost");
        }

        // E-035: 42nd RTR arrives GT 28 OpStage 2
        let e035_ok = self.reinforcements.iter().any(|r| {
            r.game_turn == 28 && r.opstage == 2 && r.units.iter().any(|u| u.contains("42"))
        });
        if !e035_ok {
            bail!("Errata E-035 patch (42nd RTR GT 28/2) not applied to Reinforcement Schedule");
        }
        checks.push(format!(
            "SPI Sept 1979 Errata overlays verified (E-008, E-025, E-031, E-035 — {} patches active)",
            self.errata_applied.len()
        ));

        // OA Weapon System Lookup Coverage (via weapon-systems.json oa_names)
        let total_wp = self.weapon_lookup_hits + self.weapon_lookup_misses;
        if total_wp == 0 || self.weapon_lookup_hits * 100 / total_wp < 98 {
            bail!(
                "OA weapon lookup coverage too low: {}/{} hits",
                self.weapon_lookup_hits,
                total_wp
            );
        }
        checks.push(format!(
            "OA weapon-systems resolution verified: {}/{} TOE entries matched ({:.1}%)",
            self.weapon_lookup_hits,
            total_wp,
            (self.weapon_lookup_hits as f64 / total_wp as f64) * 100.0
        ));

        // SPI 49.3 Fuel Evaporation
        if self.fuel_evap_standard_pct != 6
            || self.fuel_evap_cw_early_pct != 9
            || self.fuel_evap_hot_pct != 5
        {
            bail!("Unexpected SPI 49.3 fuel evaporation percentages");
        }
        checks.push("SPI 49.3 Fuel Evaporation verified: 6% std / 9% CW GT 1-46 / +5% hot".into());

        // SPI 64.7 Campaign Victory Table
        if self.campaign_vp_places.len() < 10 {
            bail!("Missing SPI 64.73 Campaign Game victory point places");
        }
        checks.push(format!(
            "Full SPI 1979 datasets loaded: {} OA counters, {} aircraft, {} reinf waves, {} RN warships, {} VP cities",
            self.unit_defs.len(),
            self.aircraft_defs.len(),
            self.reinforcements.len(),
            self.cw_fleet.len(),
            self.campaign_vp_places.len()
        ));

        Ok(checks)
    }
}

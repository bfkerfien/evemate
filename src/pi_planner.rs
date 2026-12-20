use chrono::{DateTime, Duration as ChronoDuration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::{BTreeMap, BTreeSet, HashMap}};
use thiserror::Error;

use crate::{AppSettings, AppStorage, EsiClient, MarketPrice, PiPlanetSnapshot, TypeMetadata};

const FACILITIES_PER_PLANET: u64 = 6;
const P2_INPUT_PER_FACILITY_PER_HOUR: u64 = 40;
const P2_OUTPUT_PER_FACILITY_PER_HOUR: u64 = 5;
const P2_CYCLE_SECONDS: u64 = 3600;
const MARKET_CACHE_SECONDS: i64 = 300;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct PiPlannerOption {
    pub key: String,
    pub character_id: u64,
    pub character_name: String,
    pub planet_id: u64,
    pub planet_type: String,
    pub schematic_id: u64,
    pub schematic_name: String,
    pub extracted_p1_type_id: u32,
    pub extracted_p1_name: String,
    pub purchased_p1_type_id: u32,
    pub purchased_p1_name: String,
    pub output_type_id: u32,
    pub output_name: String,
    pub cycle_time_seconds: u64,
    pub facilities_assigned: u64,
    pub output_per_hour_per_facility: u64,
    pub purchased_input_per_hour_per_facility: u64,
    /// Local extracted P1 available to this recipe, before allocating AIFs.
    pub extracted_p1_supply_per_hour: u64,
    pub output_per_hour: u64,
    pub purchased_input_per_hour: u64,
    pub jita_output_buy_price: Option<f64>,
    pub jita_input_sell_price: Option<f64>,
    pub estimated_revenue_per_hour_isk: Option<f64>,
    pub estimated_input_cost_per_hour_isk: Option<f64>,
    pub estimated_profit_per_hour_isk: Option<f64>,
    pub selected: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct PiShoppingLine {
    pub character_id: u64,
    pub character_name: String,
    pub planet_id: u64,
    pub planet_type: String,
    pub type_id: u32,
    pub type_name: String,
    pub quantity_per_hour: u64,
    pub jita_sell_price: Option<f64>,
    pub estimated_cost_per_hour_isk: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct PiExtraction {
    pub character_id: u64,
    pub character_name: String,
    pub planet_id: u64,
    pub planet_type: String,
    pub type_id: u32,
    pub type_name: String,
    pub quantity_per_hour: u64,
    pub expiry_time: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct PiPlannerResult {
    pub facilities_per_planet: u64,
    pub options: Vec<PiPlannerOption>,
    pub extractions: Vec<PiExtraction>,
    pub shopping_list: Vec<PiShoppingLine>,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct Schematic {
    #[serde(rename = "_key", alias = "schematicID", alias = "schematicId")]
    schematic_id: u64,
    #[serde(rename = "name")]
    schematic_name: Option<Value>,
    #[serde(rename = "cycleTime")]
    cycle_time: Option<u64>,
    #[serde(rename = "types")]
    types: Vec<SchematicType>,
}

#[derive(Debug, Clone, Deserialize)]
struct SchematicType {
    #[serde(rename = "_key", alias = "typeID", alias = "typeId")]
    type_id: u32,
    quantity: Option<u64>,
    #[serde(rename = "isInput")]
    is_input: Option<Value>,
}

#[derive(Debug, Error)]
enum PlannerError {
    #[error("storage: {0}")]
    Storage(#[from] crate::StorageError),
    #[error("ESI/SDE: {0}")]
    Esi(#[from] crate::EsiError),
}

pub async fn build_pi_planner(storage: &AppStorage) -> Result<PiPlannerResult, String> {
    build_inner(storage).await.map_err(|error| error.to_string())
}

async fn build_inner(storage: &AppStorage) -> Result<PiPlannerResult, PlannerError> {
    let settings: AppSettings = storage.read("settings.json")?;
    let planets: Vec<PiPlanetSnapshot> = storage.read("pi_planets.json").unwrap_or_default();
    if planets.is_empty() {
        return Ok(PiPlannerResult { facilities_per_planet: FACILITIES_PER_PLANET, ..PiPlannerResult::default() });
    }
    let selected: Vec<String> = storage.read("pi_selected_options.json").unwrap_or_default();
    let selected: BTreeSet<String> = selected.into_iter().collect();
    let esi = EsiClient::public(&settings.esi_user_agent)?;

    let mut schematic_values: Vec<Value> = storage.read("pi_sde_schematics.json").unwrap_or_default();
    let cache_updated: Option<DateTime<Utc>> = storage.read("pi_sde_cache_updated.json").unwrap_or(None);
    let cache_stale = cache_updated
        .is_none_or(|updated| Utc::now().signed_duration_since(updated) >= ChronoDuration::hours(24));
    if cache_stale || schematic_values.is_empty() {
        match esi.sde_table_jsonl("planetSchematics").await {
            Ok(new_schematics) => {
                schematic_values = new_schematics;
                storage.write("pi_sde_schematics.json", &schematic_values)?;
                storage.write("pi_sde_cache_updated.json", &Some(Utc::now()))?;
            }
            Err(_error) if !schematic_values.is_empty() => {
                // Keep the last known-good flatfile catalogue during a temporary SDE outage.
            }
            Err(error) => return Err(PlannerError::Esi(error)),
        }
    }
    // Never silently discard malformed SDE rows: doing so can leave the
    // planner with an empty catalogue and an unexplained empty production table.
    let schematic_rows_total = schematic_values.len();
    let mut rejected_schematic_rows = 0usize;
    let schematics: Vec<Schematic> = schematic_values.into_iter()
        .filter_map(|value| match serde_json::from_value(value) {
            Ok(schematic) => Some(schematic),
            Err(_) => {
                rejected_schematic_rows += 1;
                None
            }
        }).collect();

    let mut candidates: Vec<PiPlannerOption> = Vec::new();
    let mut relevant_type_ids = BTreeSet::new();
    let mut market_type_ids = BTreeSet::new();
    let mut extractions = Vec::new();
    for planet in &planets {
        let planet_extractions = extractor_rows(planet);
        extractions.extend(planet_extractions.clone());
        if planet_extractions.is_empty() { continue; }

        // ESI extractor pins produce P0 raw materials, never P1. Convert each
        // extracted P0 through its one-input P1 schematic to determine the
        // actual P1 supply available to the planet's P2 Advanced Industry Facilities.
        let mut local_p1_supply: BTreeMap<u32, (u64, u64)> = BTreeMap::new();
        for extraction in &planet_extractions {
            relevant_type_ids.insert(extraction.type_id);
            for p1_schematic in &schematics {
                let rows = &p1_schematic.types;
                let inputs: Vec<&SchematicType> = rows.iter().filter(|row| is_input(row.is_input.as_ref())).collect();
                let outputs: Vec<&SchematicType> = rows.iter().filter(|row| !is_input(row.is_input.as_ref())).collect();
                if inputs.len() != 1 || outputs.len() != 1 { continue; }
                let p0_input = inputs[0];
                let p1_output = outputs[0];
                if p0_input.type_id != extraction.type_id { continue; }
                let (Some(p0_qty), Some(p1_qty)) = (p0_input.quantity.filter(|v| *v > 0), p1_output.quantity.filter(|v| *v > 0)) else { continue; };
                let p1_per_hour = ((extraction.quantity_per_hour as f64 / p0_qty as f64) * p1_qty as f64).floor() as u64;
                if p1_per_hour == 0 { continue; }
                let entry = local_p1_supply.entry(p1_output.type_id).or_insert((0, p0_input.type_id as u64));
                entry.0 = entry.0.saturating_add(p1_per_hour);
                relevant_type_ids.insert(p1_output.type_id);
            }
        }

        if local_p1_supply.is_empty() { continue; }
        for schematic in &schematics {
            // P1→P2 recipes are a fixed game mechanic: 40 units of each
            // P1 input produce 5 P2 in one 60-minute AIF cycle. Do not derive
            // hourly production by dividing a planet-wide capped total by six.
            if schematic.cycle_time != Some(P2_CYCLE_SECONDS) { continue; }
            let rows = &schematic.types;
            let inputs: Vec<&SchematicType> = rows.iter().filter(|row| is_input(row.is_input.as_ref())).collect();
            let outputs: Vec<&SchematicType> = rows.iter().filter(|row| !is_input(row.is_input.as_ref())).collect();
            if inputs.len() != 2 || outputs.len() != 1 { continue; }
            if inputs.iter().any(|row| row.quantity != Some(P2_INPUT_PER_FACILITY_PER_HOUR)) { continue; }
            let output = outputs[0];
            if output.quantity != Some(P2_OUTPUT_PER_FACILITY_PER_HOUR) { continue; }

            for extracted_p1 in &inputs {
                let Some((p1_supply_per_hour, _p0_type_id)) = local_p1_supply.get(&extracted_p1.type_id) else { continue; };
                let Some(purchased_row) = inputs.iter().find(|row| row.type_id != extracted_p1.type_id) else { continue; };
                let (Some(extracted_p1_qty), Some(purchased_qty)) = (extracted_p1.quantity, purchased_row.quantity) else { continue; };
                if extracted_p1_qty != P2_INPUT_PER_FACILITY_PER_HOUR || purchased_qty != P2_INPUT_PER_FACILITY_PER_HOUR { continue; }

                let (output_per_hour, purchased_per_hour) =
                    p2_hourly_production(*p1_supply_per_hour, FACILITIES_PER_PLANET);
                let output_per_facility = P2_OUTPUT_PER_FACILITY_PER_HOUR;
                let purchased_per_facility = P2_INPUT_PER_FACILITY_PER_HOUR;
                let key = format!("{}:{}:{}:{}", planet.character_id, planet.planet_id, schematic.schematic_id, extracted_p1.type_id);
                relevant_type_ids.insert(purchased_row.type_id);
                relevant_type_ids.insert(output.type_id);
                market_type_ids.insert(purchased_row.type_id);
                market_type_ids.insert(output.type_id);
                candidates.push(PiPlannerOption {
                    key,
                    character_id: planet.character_id,
                    character_name: planet.character_name.clone(),
                    planet_id: planet.planet_id,
                    planet_type: planet.planet_type.clone(),
                    schematic_id: schematic.schematic_id,
                    schematic_name: schematic.schematic_name.as_ref().and_then(localized_text).unwrap_or_default(),
                    extracted_p1_type_id: extracted_p1.type_id,
                    purchased_p1_type_id: purchased_row.type_id,
                    output_type_id: output.type_id,
                    cycle_time_seconds: P2_CYCLE_SECONDS,
                    facilities_assigned: FACILITIES_PER_PLANET,
                    output_per_hour_per_facility: output_per_facility,
                    purchased_input_per_hour_per_facility: purchased_per_facility,
                    extracted_p1_supply_per_hour: *p1_supply_per_hour,
                    output_per_hour,
                    purchased_input_per_hour: purchased_per_hour,
                    selected: false,
                    ..PiPlannerOption::default()
                });
            }
        }
    }

    // The six AIFs are a per-planet total. When several selected recipes share a
    // planet, divide those six facilities evenly across the selected options.
    let mut selected_by_planet: BTreeMap<(u64, u64), Vec<usize>> = BTreeMap::new();
    for (index, option) in candidates.iter().enumerate() {
        if selected.contains(&option.key) {
            selected_by_planet.entry((option.character_id, option.planet_id)).or_default().push(index);
        }
    }
    for indices in selected_by_planet.values() {
        let base = FACILITIES_PER_PLANET / indices.len() as u64;
        let remainder = FACILITIES_PER_PLANET % indices.len() as u64;
        // Multiple selected P2 recipes may consume the same locally produced
        // P1. Share that planet's hourly P1 pool rather than counting it once
        // for every candidate recipe.
        let mut remaining_p1: BTreeMap<u32, u64> = BTreeMap::new();
        for index in indices {
            let option = &candidates[*index];
            remaining_p1.entry(option.extracted_p1_type_id)
                .and_modify(|supply| *supply = (*supply).max(option.extracted_p1_supply_per_hour))
                .or_insert(option.extracted_p1_supply_per_hour);
        }
        for (position, index) in indices.iter().enumerate() {
            let facilities = base + if (position as u64) < remainder { 1 } else { 0 };
            let option = &mut candidates[*index];
            option.facilities_assigned = facilities;
            let available = remaining_p1.entry(option.extracted_p1_type_id).or_default();
            let (output, purchased) = p2_hourly_production(*available, facilities);
            *available = available.saturating_sub(purchased);
            option.output_per_hour = output;
            option.purchased_input_per_hour = purchased;
        }
    }

    storage.write("pi_market_type_ids.json", &market_type_ids.iter().copied().collect::<Vec<_>>())?;
    let mut metadata: Vec<TypeMetadata> = storage.read("type_names.json").unwrap_or_default();
    let mut type_names: HashMap<u32, String> = metadata.iter()
        .map(|item| (item.type_id, item.name.clone())).collect();
    // Resolve all missing EVE type names before assigning display names to
    // extractor rows. Doing this afterward left newly discovered products as
    // "Type <id>" for the current planner render.
    for type_id in &relevant_type_ids {
        if type_names.contains_key(type_id) { continue; }
        if let Ok(info) = esi.universe_type_info(*type_id).await {
            type_names.insert(*type_id, info.name.clone());
            metadata.push(TypeMetadata {
                type_id: *type_id,
                name: info.name,
                volume_m3: info.volume,
                updated_at: Some(Utc::now()),
            });
        }
    }
    for extraction in &mut extractions {
        extraction.type_name = type_names.get(&extraction.type_id).cloned()
            .unwrap_or_else(|| format!("Type {}", extraction.type_id));
    }
    storage.write("type_names.json", &metadata)?;

    let mut prices: Vec<MarketPrice> = storage.read("market_prices.json").unwrap_or_default();
    let now = Utc::now();
    for type_id in &market_type_ids {
        let fresh = prices.iter().find(|price| price.type_id == *type_id)
            .and_then(|price| price.updated_at.as_ref())
            .is_some_and(|updated| now.timestamp() - updated.timestamp() < MARKET_CACHE_SECONDS);
        if fresh { continue; }
        if let Ok(quote) = esi.jita_market_quote(*type_id).await {
            let name = type_names.get(type_id).cloned().unwrap_or_else(|| format!("Type {type_id}"));
            let updated = MarketPrice {
                type_id: *type_id,
                type_name: name,
                buy_price_isk: quote.best_buy_isk,
                sell_price_isk: quote.best_sell_isk,
                region_id: Some(quote.region_id),
                updated_at: Some(quote.fetched_at),
            };
            if let Some(existing) = prices.iter_mut().find(|price| price.type_id == *type_id) {
                *existing = updated;
            } else {
                prices.push(updated);
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    }
    storage.write("market_prices.json", &prices)?;

    let mut options = Vec::new();
    for mut option in candidates {
        option.extracted_p1_name = type_names.get(&option.extracted_p1_type_id)
            .cloned().unwrap_or_else(|| format!("Type {}", option.extracted_p1_type_id));
        option.purchased_p1_name = type_names.get(&option.purchased_p1_type_id)
            .cloned().unwrap_or_else(|| format!("Type {}", option.purchased_p1_type_id));
        option.output_name = type_names.get(&option.output_type_id)
            .cloned().unwrap_or_else(|| format!("Type {}", option.output_type_id));
        option.selected = selected.contains(&option.key);

        let output_price = prices.iter().find(|price| price.type_id == option.output_type_id)
            .and_then(|price| price.buy_price_isk);
        let input_price = prices.iter().find(|price| price.type_id == option.purchased_p1_type_id)
            .and_then(|price| price.sell_price_isk);
        option.jita_output_buy_price = output_price;
        option.jita_input_sell_price = input_price;
        option.estimated_revenue_per_hour_isk = output_price.map(|price| price * option.output_per_hour as f64);
        option.estimated_input_cost_per_hour_isk = input_price.map(|price| price * option.purchased_input_per_hour as f64);
        option.estimated_profit_per_hour_isk = match (option.estimated_revenue_per_hour_isk, option.estimated_input_cost_per_hour_isk) {
            (Some(revenue), Some(cost)) => Some(revenue - cost),
            _ => None,
        };
        options.push(option);
    }
    options.sort_by(|left, right| {
        right.estimated_profit_per_hour_isk.unwrap_or(f64::NEG_INFINITY)
            .total_cmp(&left.estimated_profit_per_hour_isk.unwrap_or(f64::NEG_INFINITY))
    });

    // Explain why the production table is empty instead of showing a generic
    // "no options" message. ESI makes extractor yield fields optional; when
    // CCP omits qty_per_cycle, a trustworthy hourly P1 supply cannot be derived.
    let planner_diagnostic = if options.is_empty() {
        let extractor_count = extractions.len();
        let missing_yield_count = extractions.iter().filter(|row| row.quantity_per_hour == 0).count();
        if schematic_rows_total == 0 || schematics.is_empty() {
            Some(format!(
                "PI planner could not load the SDE schematic catalogue ({} rows received, {} parsed, {} rejected). Sync PI again while online; if this persists, the SDE response/cache is invalid.",
                schematic_rows_total, schematics.len(), rejected_schematic_rows
            ))
        } else if extractor_count == 0 {
            Some("ESI returned no extractor pins with product_type_id for these colonies. Open each planet in EVE, submit its extractor program, then run SYNC PI again.".to_string())
        } else if missing_yield_count == extractor_count {
            Some(format!(
                "ESI returned {} extractor product(s), but none included a usable qty_per_cycle. EVE does not expose an hourly extraction yield in this snapshot, so the planner cannot safely calculate local P1 supply. Open each extractor program in EVE, submit/update it, then SYNC PI again.",
                extractor_count
            ))
        } else {
            Some(format!(
                "Loaded {} SDE schematics ({} rejected) and {} extractor rows ({} with no hourly yield), but no local P0→P1→P2 recipe matched. The planner is withholding unsupported production estimates.",
                schematics.len(), rejected_schematic_rows, extractor_count, missing_yield_count
            ))
        }
    } else {
        None
    };

    let mut shopping: BTreeMap<(u64, u64, u32), PiShoppingLine> = BTreeMap::new();
    for option in options.iter().filter(|option| option.selected) {
        let key = (option.character_id, option.planet_id, option.purchased_p1_type_id);
        let line = shopping.entry(key).or_insert_with(|| PiShoppingLine {
            character_id: option.character_id,
            character_name: option.character_name.clone(),
            planet_id: option.planet_id,
            planet_type: option.planet_type.clone(),
            type_id: option.purchased_p1_type_id,
            type_name: option.purchased_p1_name.clone(),
            jita_sell_price: option.jita_input_sell_price,
            ..PiShoppingLine::default()
        });
        line.quantity_per_hour = line.quantity_per_hour.saturating_add(option.purchased_input_per_hour);
    }
    for line in shopping.values_mut() {
        line.estimated_cost_per_hour_isk = line.jita_sell_price.map(|price| price * line.quantity_per_hour as f64);
    }

    Ok(PiPlannerResult {
        facilities_per_planet: FACILITIES_PER_PLANET,
        options,
        extractions,
        shopping_list: shopping.into_values().collect(),
        last_error: planner_diagnostic,
    })
}

/// Returns P2 output and purchased P1 required per hour for the assigned
/// AIF count, capped by this planet's locally produced first P1 input.
fn p2_hourly_production(local_p1_supply_per_hour: u64, facilities: u64) -> (u64, u64) {
    let facility_cycles = facilities;
    let p1_limited_cycles = local_p1_supply_per_hour / P2_INPUT_PER_FACILITY_PER_HOUR;
    let cycles = facility_cycles.min(p1_limited_cycles);
    (
        cycles * P2_OUTPUT_PER_FACILITY_PER_HOUR,
        cycles * P2_INPUT_PER_FACILITY_PER_HOUR,
    )
}

fn localized_text(value: &Value) -> Option<String> {
    value.as_str().map(str::to_string).or_else(|| {
        ["en", "en-us", "en-US"].iter()
            .find_map(|locale| value.get(*locale).and_then(Value::as_str))
            .map(str::to_string)
    })
}

fn is_input(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(value)) => *value,
        Some(Value::Number(value)) => value.as_i64().unwrap_or_default() != 0,
        Some(Value::String(value)) => value == "1" || value.eq_ignore_ascii_case("true"),
        _ => false,
    }
}

fn json_u64(value: Option<&Value>) -> Option<u64> {
    match value? {
        Value::Number(number) => number.as_u64(),
        Value::String(text) => text.trim().parse::<u64>().ok(),
        _ => None,
    }
}

fn first_value<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    keys.iter().find_map(|key| value.get(*key).filter(|candidate| !candidate.is_null()))
}

fn extractor_rows(planet: &PiPlanetSnapshot) -> Vec<PiExtraction> {
    let mut rows = Vec::new();
    let Some(pins) = planet.detail.get("pins").and_then(Value::as_array) else { return rows; };
    for pin in pins {
        // Accept CCP's snake_case response plus camelCase and numeric-string variants
        // so cached PI snapshots are not silently discarded by strict JSON accessors.
        let Some(extractor) = first_value(pin, &["extractor_details", "extractorDetails"]) else { continue; };
        let type_id = json_u64(first_value(extractor, &["product_type_id", "productTypeID"])
                .or_else(|| first_value(pin, &["product_type_id", "productTypeID"])))
            .and_then(|id| u32::try_from(id).ok());
        let Some(type_id) = type_id else { continue; };
        let qty = json_u64(first_value(extractor, &["qty_per_cycle", "qtyPerCycle"])
                .or_else(|| first_value(pin, &["qty_per_cycle", "qtyPerCycle"])))
            .unwrap_or_default();
        let cycle = json_u64(first_value(extractor, &["cycle_time", "cycleTime"])
                .or_else(|| first_value(pin, &["cycle_time", "cycleTime"])))
            .filter(|value| *value > 0).unwrap_or(3600);
        let quantity_per_hour = ((qty as f64 * 3600.0) / cycle as f64).floor() as u64;
        let expiry_time = first_value(pin, &["expiry_time", "expiryTime"])
            .or_else(|| first_value(extractor, &["expiry_time", "expiryTime"]))
            .and_then(Value::as_str).map(str::to_string);
        rows.push(PiExtraction {
            character_id: planet.character_id,
            character_name: planet.character_name.clone(),
            planet_id: planet.planet_id,
            planet_type: planet.planet_type.clone(),
            type_id,
            quantity_per_hour,
            expiry_time,
            ..PiExtraction::default()
        });
    }
    rows
}


#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn six_aifs_produce_thirty_p2_when_local_supply_is_240() {
        assert_eq!(p2_hourly_production(240, 6), (30, 240));
    }

    #[test]
    fn production_is_limited_by_local_extracted_p1() {
        assert_eq!(p2_hourly_production(80, 6), (10, 80));
    }

    #[test]
    fn selected_facility_count_scales_exactly() {
        assert_eq!(p2_hourly_production(240, 2), (10, 80));
    }

    #[test]
    fn parses_ccp_nested_planet_schematic_record() {
        let value = json!({
            "_key": 65,
            "cycleTime": 3600,
            "name": {"en": "Superconductors"},
            "pins": [2469, 2470],
            "types": [
                {"_key": 2393, "isInput": true, "quantity": 40},
                {"_key": 2396, "isInput": true, "quantity": 40},
                {"_key": 2389, "isInput": false, "quantity": 5}
            ]
        });
        let schematic: Schematic = serde_json::from_value(value).unwrap();
        assert_eq!(schematic.schematic_id, 65);
        assert_eq!(schematic.cycle_time, Some(3600));
        assert_eq!(localized_text(schematic.schematic_name.as_ref().unwrap()).as_deref(), Some("Superconductors"));
        assert_eq!(schematic.types.len(), 3);
        assert_eq!(schematic.types.iter().filter(|row| is_input(row.is_input.as_ref())).count(), 2);
    }

    #[test]
    fn parses_current_sde_named_keys_as_well_as_legacy_keys() {
        let value = json!({
            "schematicID": 65,
            "cycleTime": 3600,
            "name": {"en": "Test P1"},
            "pins": [2469, 2470],
            "types": [
                {"typeID": 2393, "isInput": true, "quantity": 40},
                {"typeID": 2396, "isInput": false, "quantity": 5}
            ]
        });
        let schematic: Schematic = serde_json::from_value(value).unwrap();
        assert_eq!(schematic.schematic_id, 65);
        assert_eq!(schematic.types[0].type_id, 2393);
        assert_eq!(schematic.types[1].type_id, 2396);
    }

    #[test]
    fn extracts_product_when_esi_numeric_fields_are_strings_and_camel_case() {
        let planet = PiPlanetSnapshot {
            character_id: 123,
            character_name: "Test".into(),
            planet_id: 456,
            planet_type: "Barren".into(),
            detail: json!({"pins":[{
                "expiryTime":"2026-12-21T00:00:00Z",
                "extractorDetails":{"productTypeID":"2393","qtyPerCycle":"120","cycleTime":"1800"}
            }]}),
            ..PiPlanetSnapshot::default()
        };
        let rows = extractor_rows(&planet);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].type_id, 2393);
        assert_eq!(rows[0].quantity_per_hour, 240);
        assert_eq!(rows[0].expiry_time.as_deref(), Some("2026-12-21T00:00:00Z"));
    }

    #[test]
    fn extracts_product_and_hourly_yield_from_esi_pin() {
        let planet = PiPlanetSnapshot {
            character_id: 123,
            character_name: "Test".into(),
            planet_id: 456,
            planet_type: "Barren".into(),
            detail: json!({"pins":[{
                "expiry_time":"2026-12-21T00:00:00Z",
                "extractor_details":{"product_type_id":2393,"qty_per_cycle":120,"cycle_time":1800}
            }]}),
            ..PiPlanetSnapshot::default()
        };
        let rows = extractor_rows(&planet);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].type_id, 2393);
        assert_eq!(rows[0].quantity_per_hour, 240);
        assert_eq!(rows[0].expiry_time.as_deref(), Some("2026-12-21T00:00:00Z"));
    }
}

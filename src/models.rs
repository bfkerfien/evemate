use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub schema_version: u32,
    pub tracked_character_ids: Vec<u64>,
    pub corporation_id: Option<u64>,
    pub telemetry_type_id: u32,
    pub telemetry_unit_value_isk: i64,
    pub telemetry_units_per_site: u32,
    pub payout_per_character_isk: i64,
    pub market_refresh_seconds: u64,
    pub finance_period_start_at: Option<DateTime<Utc>>,
    pub telemetry_baseline_quantity: u64,
    pub esi_client_id: Option<String>,
    pub esi_user_agent: String,
    pub timer_reset_at: Option<DateTime<Utc>>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            schema_version: 1,
            tracked_character_ids: Vec::new(),
            corporation_id: None,
            telemetry_type_id: 89_219,
            telemetry_unit_value_isk: 300_000,
            telemetry_units_per_site: 60,
            payout_per_character_isk: 9_000_000,
            market_refresh_seconds: 300,
            finance_period_start_at: None,
            telemetry_baseline_quantity: 0,
            esi_client_id: None,
            esi_user_agent: "EVE Mate (configure contact details in Settings)".to_string(),
            timer_reset_at: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CharacterRecord {
    pub character_id: u64,
    pub name: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CorporationRecord {
    pub corporation_id: u64,
    pub name: String,
    pub director_character_id: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct PortfolioCharacterRecord {
    pub character_id: u64,
    pub name: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct WalletEntry {
    pub id: String,
    pub owner_id: u64,
    pub owner_kind: String,
    pub source_type: String,
    pub wallet_division: Option<u8>,
    pub date: Option<DateTime<Utc>>,
    pub amount_isk: i64,
    pub balance_isk: i64,
    pub reference_type: String,
    pub description: String,
    pub first_party_id: Option<u64>,
    pub second_party_id: Option<u64>,
    pub context_id: Option<u64>,
    pub context_id_type: Option<String>,
    pub is_operational_expense: bool,
    pub source_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SiteEvent {
    pub id: String,
    pub occurred_at: Option<DateTime<Utc>>,
    pub site_count: u32,
    pub telemetry_units: u32,
    pub revenue_isk: i64,
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AssetRecord {
    pub item_id: i64,
    pub owner_id: u64,
    pub owner_kind: String,
    pub owner_name: String,
    pub type_id: u32,
    pub type_name: String,
    pub quantity: i64,
    pub location_id: i64,
    pub parent_item_id: Option<i64>,
    pub location_type: String,
    pub location_name: String,
    pub location_flag: String,
    pub root_location_id: Option<i64>,
    pub root_location_name: String,
    pub root_region_id: Option<u64>,
    pub volume_m3: f64,
    pub updated_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct PiManualStock {
    pub character_id: u64,
    pub planet_id: u64,
    pub type_id: u32,
    pub type_name: String,
    pub quantity: u64,
    pub updated_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct MarketPrice {
    pub type_id: u32,
    pub type_name: String,
    pub buy_price_isk: Option<f64>,
    pub sell_price_isk: Option<f64>,
    pub region_id: Option<u64>,
    pub updated_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct IskHourSession {
    pub id: String,
    pub character_ids: Vec<u64>,
    pub ship_type_id: Option<u32>,
    pub ship_name: String,
    pub started_at: Option<DateTime<Utc>>,
    pub stopped_at: Option<DateTime<Utc>>,
    pub telemetry_units: u32,
    pub corp_ticks_count: u32,
    pub payout_isk: i64,
    pub telemetry_value_isk: i64,
    pub expenses_isk: i64,
    pub net_isk: i64,
    pub duration_seconds: i64,
    pub isk_per_hour: f64,
    pub reconciled_at: Option<DateTime<Utc>>,
    pub reconciliation_complete: bool,
    pub next_reconciliation_at: Option<DateTime<Utc>>,
    pub reconciliation_deadline: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct TypeMetadata {
    pub type_id: u32,
    pub name: String,
    pub volume_m3: Option<f64>,
    pub updated_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct DailyNetWorthSnapshot {
    pub date: String,
    pub total_isk: i64,
    pub character_assets_isk: i64,
    pub character_wallets_isk: i64,
    pub corporation_assets_isk: i64,
    pub corporation_wallets_isk: i64,
    pub recorded_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct WorkerState {
    pub worker_name: String,
    pub last_success_at: Option<DateTime<Utc>>,
    pub last_cursor: Option<String>,
    pub last_error: Option<String>,
}

use chrono::Utc;
use evemate::{
    corporation_telemetry_quantity, AppSettings, AppStorage, CharacterRecord,
    CorporationRecord, EsiSyncService, FinanceDashboard, FinanceService, IskHourSession,
    MarketPrice, SessionTotals, WalletEntry, WorkerState,
};
use serde::Serialize;
use std::sync::Arc;
use tauri::State;

#[derive(Debug, Serialize)]
pub struct StopSessionResult {
    pub session: IskHourSession,
    pub totals: SessionTotals,
}

#[tauri::command]
pub fn get_dashboard(storage: State<'_, Arc<AppStorage>>) -> Result<FinanceDashboard, String> {
    let assets = storage.read::<Vec<evemate::AssetRecord>>("assets.json").map_err(err)?;
    let corporation = storage.read::<Option<CorporationRecord>>("corporation.json").map_err(err)?;
    let telemetry = corporation
        .map(|corp| corporation_telemetry_quantity(&assets, corp.corporation_id))
        .unwrap_or_default();
    FinanceService::new(storage.inner())
        .dashboard(telemetry, Utc::now())
        .map_err(err)
}

#[tauri::command]
pub fn get_wallet_entries(storage: State<'_, Arc<AppStorage>>) -> Result<Vec<WalletEntry>, String> {
    let mut entries = storage.read::<Vec<WalletEntry>>("wallet_entries.json").map_err(err)?;
    entries.sort_by(|left, right| right.date.cmp(&left.date));
    entries.truncate(100);
    Ok(entries)
}

#[tauri::command]
pub fn get_sessions(storage: State<'_, Arc<AppStorage>>) -> Result<Vec<IskHourSession>, String> {
    let mut sessions = storage.read::<Vec<IskHourSession>>("isk_hour_sessions.json").map_err(err)?;
    sessions.sort_by(|left, right| right.started_at.cmp(&left.started_at));
    Ok(sessions)
}

#[tauri::command]
pub fn get_characters(storage: State<'_, Arc<AppStorage>>) -> Result<Vec<CharacterRecord>, String> {
    storage.read("characters.json").map_err(err)
}

#[tauri::command]
pub fn get_corporation(storage: State<'_, Arc<AppStorage>>) -> Result<Option<CorporationRecord>, String> {
    storage.read("corporation.json").map_err(err)
}

#[tauri::command]
pub fn get_settings(storage: State<'_, Arc<AppStorage>>) -> Result<AppSettings, String> {
    storage.read("settings.json").map_err(err)
}

#[tauri::command]
pub fn get_worker_states(storage: State<'_, Arc<AppStorage>>) -> Result<Vec<WorkerState>, String> {
    storage.read("worker_state.json").map_err(err)
}

#[tauri::command]
pub fn save_characters(
    characters: Vec<CharacterRecord>,
    storage: State<'_, Arc<AppStorage>>,
) -> Result<(), String> {
    let mut ids = std::collections::HashSet::new();
    for character in &characters {
        if character.character_id == 0 || !ids.insert(character.character_id) {
            return Err("Character IDs must be valid and unique.".into());
        }
    }
    if characters.len() > 3 {
        return Err("Potchven Finance is configured for exactly three tracked characters.".into());
    }
    storage.write("characters.json", &characters).map_err(err)
}

#[tauri::command]
pub fn save_corporation(
    corporation: Option<CorporationRecord>,
    storage: State<'_, Arc<AppStorage>>,
) -> Result<(), String> {
    if corporation.as_ref().is_some_and(|corp| corp.corporation_id == 0) {
        return Err("Corporation ID must be valid.".into());
    }
    storage.write("corporation.json", &corporation).map_err(err)
}

#[tauri::command]
pub fn save_settings(
    settings: AppSettings,
    storage: State<'_, Arc<AppStorage>>,
) -> Result<(), String> {
    if settings.telemetry_units_per_site == 0 || settings.telemetry_unit_value_isk < 0 {
        return Err("Telemetry settings are invalid.".into());
    }
    storage.write("settings.json", &settings).map_err(err)
}

#[tauri::command]
pub fn start_session(
    ship_type_id: Option<u32>,
    ship_name: String,
    storage: State<'_, Arc<AppStorage>>,
) -> Result<IskHourSession, String> {
    FinanceService::new(storage.inner())
        .start_session(ship_type_id, ship_name, Utc::now())
        .map_err(err)
}

#[tauri::command]
pub fn stop_session(
    telemetry_units: u32,
    storage: State<'_, Arc<AppStorage>>,
) -> Result<StopSessionResult, String> {
    let (session, totals) = FinanceService::new(storage.inner())
        .stop_active_session(telemetry_units, Utc::now())
        .map_err(err)?;
    Ok(StopSessionResult { session, totals })
}

#[tauri::command]
pub async fn sync_now(storage: State<'_, Arc<AppStorage>>) -> Result<String, String> {
    let service = EsiSyncService::new(Arc::clone(storage.inner())).map_err(err)?;
    let summary = service.sync_finance_and_assets_once().await.map_err(err)?;
    Ok(format!(
        "Sync complete: {} character journal entries, {} corporation journal entries, {} character assets, {} corporation assets.",
        summary.character_wallet_entries,
        summary.corporation_wallet_entries,
        summary.character_assets,
        summary.corporation_assets
    ))
}

#[tauri::command]
pub async fn refresh_market_prices(storage: State<'_, Arc<AppStorage>>) -> Result<String, String> {
    let service = EsiSyncService::new(Arc::clone(storage.inner())).map_err(err)?;
    let count = service.refresh_market_prices_once().await.map_err(err)?;
    Ok(format!("Refreshed {count} Jita market price quotes."))
}

#[tauri::command]
pub fn reset_financial_period(storage: State<'_, Arc<AppStorage>>) -> Result<(), String> {
    let assets = storage.read::<Vec<evemate::AssetRecord>>("assets.json").map_err(err)?;
    let corporation = storage.read::<Option<CorporationRecord>>("corporation.json").map_err(err)?;
    let telemetry = corporation
        .map(|corp| corporation_telemetry_quantity(&assets, corp.corporation_id))
        .unwrap_or_default();
    let mut settings: AppSettings = storage.read("settings.json").map_err(err)?;
    settings.finance_period_start_at = Some(Utc::now());
    settings.telemetry_baseline_quantity = telemetry;
    storage.write("settings.json", &settings).map_err(err)
}

#[tauri::command]
pub fn reset_180_day_timer(storage: State<'_, Arc<AppStorage>>) -> Result<(), String> {
    let mut settings: AppSettings = storage.read("settings.json").map_err(err)?;
    settings.timer_reset_at = Some(Utc::now());
    storage.write("settings.json", &settings).map_err(err)
}

fn err(error: impl std::fmt::Display) -> String {
    error.to_string()
}

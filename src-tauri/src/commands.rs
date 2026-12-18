use chrono::Utc;
use evemate::{
    corporation_telemetry_quantity, AppSettings, AppStorage, CharacterRecord,
    CorporationRecord, EsiClient, EsiOAuthClient, EsiSyncService, EsiTokenIdentity,
    EsiTokenSet, EsiTokenVault, FinanceDashboard, FinanceService, IskHourSession,
    LocalOAuthCallbackListener, SessionTotals, ShipPerformance, SiteEvent, WalletEntry, WorkerState,
};
use serde::Serialize;
use std::sync::Arc;
use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;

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
pub fn get_ship_performance(storage: State<'_, Arc<AppStorage>>) -> Result<Vec<ShipPerformance>, String> {
    let sessions: Vec<IskHourSession> = storage.read("isk_hour_sessions.json").map_err(err)?;
    Ok(evemate::calculate_ship_performance(&sessions))
}

#[tauri::command]
pub fn get_site_events(storage: State<'_, Arc<AppStorage>>) -> Result<Vec<SiteEvent>, String> {
    let mut events = storage.read::<Vec<SiteEvent>>("site_events.json").map_err(err)?;
    events.sort_by(|left, right| right.occurred_at.cmp(&left.occurred_at));
    events.truncate(100);
    Ok(events)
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


#[tauri::command]
pub async fn connect_character(
    app: AppHandle,
    character_id: u64,
    storage: State<'_, Arc<AppStorage>>,
) -> Result<String, String> {
    if character_id == 0 {
        return Err("Enter a valid character ID first.".into());
    }
    let settings: AppSettings = storage.read("settings.json").map_err(err)?;
    let client_id = settings.esi_client_id.as_deref().ok_or("Set the EVE SSO Client ID in Settings first.")?;
    let mut characters: Vec<CharacterRecord> = storage.read("characters.json").map_err(err)?;
    if !characters.iter().any(|character| character.character_id == character_id) && characters.len() >= 3 {
        return Err("EVE Mate tracks exactly three Potchven finance characters. Remove a character before adding another.".into());
    }

    let requested_scopes = [
        "esi-wallet.read_character_wallet.v1",
        "esi-assets.read_assets.v1",
        "esi-universe.read_structures.v1",
    ];
    let required_scopes = [
        "esi-wallet.read_character_wallet.v1",
        "esi-assets.read_assets.v1",
    ];
    let (tokens, identity) =
        authenticate_with_eve_sso(&app, client_id, &requested_scopes, &required_scopes).await?;
    if identity.character_id != character_id {
        return Err(format!(
            "You authenticated as {}, but the requested character ID is {}. No token was saved.",
            identity.character_name, character_id
        ));
    }
    EsiTokenVault::store("character", character_id, &tokens).map_err(err)?;

    if let Some(existing) = characters.iter_mut().find(|character| character.character_id == character_id) {
        existing.name = identity.character_name.clone();
        existing.enabled = true;
    } else {
        characters.push(CharacterRecord {
            character_id,
            name: identity.character_name.clone(),
            enabled: true,
        });
    }
    storage.write("characters.json", &characters).map_err(err)?;
    Ok(format!("Connected {}. Its ESI token is stored in Windows Credential Manager.", identity.character_name))
}

#[tauri::command]
pub async fn connect_corporation(
    app: AppHandle,
    director_character_id: u64,
    storage: State<'_, Arc<AppStorage>>,
) -> Result<String, String> {
    let settings: AppSettings = storage.read("settings.json").map_err(err)?;
    let client_id = settings.esi_client_id.as_deref().ok_or("Set the EVE SSO Client ID in Settings first.")?;
    let corporation: Option<CorporationRecord> = storage.read("corporation.json").map_err(err)?;
    let corporation = corporation.ok_or("Save the corporation ID before connecting its ESI token.")?;

    let requested_scopes = [
        "esi-wallet.read_corporation_wallets.v1",
        "esi-assets.read_corporation_assets.v1",
        "esi-universe.read_structures.v1",
    ];
    let required_scopes = [
        "esi-wallet.read_corporation_wallets.v1",
        "esi-assets.read_corporation_assets.v1",
    ];
    let (tokens, identity) =
        authenticate_with_eve_sso(&app, client_id, &requested_scopes, &required_scopes).await?;
    if identity.character_id != director_character_id {
        return Err(format!(
            "You authenticated as {}, not the director character ID entered. No corporation token was saved.",
            identity.character_name
        ));
    }
    let esi = EsiClient::new(&tokens.access_token, &settings.esi_user_agent).map_err(err)?;
    let character_info = esi.character_info(director_character_id).await.map_err(err)?;
    if character_info.corporation_id != corporation.corporation_id {
        return Err(format!(
            "{} belongs to corporation {}, but the configured corporation ID is {}. No token was saved.",
            identity.character_name, character_info.corporation_id, corporation.corporation_id
        ));
    }
    EsiTokenVault::store("corporation", corporation.corporation_id, &tokens).map_err(err)?;
    Ok(format!(
        "Connected corporation {} using director character {}. Token stored in Windows Credential Manager.",
        corporation.name, identity.character_name
    ))
}

async fn authenticate_with_eve_sso(
    app: &AppHandle,
    client_id: &str,
    requested_scopes: &[&str],
    required_scopes: &[&str],
) -> Result<(EsiTokenSet, EsiTokenIdentity), String> {
    const REDIRECT_URI: &str = "http://127.0.0.1:49152/callback";
    let request = EsiOAuthClient::begin_authorization(client_id, REDIRECT_URI, requested_scopes).map_err(err)?;
    // Bind before opening the browser so the SSO redirect cannot race the listener.
    let listener = LocalOAuthCallbackListener::bind(49_152).await.map_err(err)?;
    app.opener()
        .open_url(request.authorization_url.as_str(), None::<&str>)
        .map_err(err)?;
    let (code, returned_state) = tokio::time::timeout(std::time::Duration::from_secs(300), listener.receive())
        .await
        .map_err(|_| "EVE SSO authorization timed out after five minutes.".to_string())?
        .map_err(err)?;
    EsiOAuthClient::verify_state(&request, &returned_state).map_err(err)?;

    let oauth = EsiOAuthClient::new().map_err(err)?;
    let tokens = oauth
        .exchange_authorization_code(client_id, REDIRECT_URI, &code, &request.code_verifier)
        .await
        .map_err(err)?;
    let identity = oauth.verify_access_token(&tokens.access_token, client_id).await.map_err(err)?;
    for required in required_scopes {
        if !identity.scopes.iter().any(|scope| scope.as_str() == *required) {
            return Err(format!("EVE SSO did not grant required scope: {required}"));
        }
    }
    Ok((tokens, identity))
}

fn err(error: impl std::fmt::Display) -> String {
    error.to_string()
}

use chrono::Utc;
use evemate::{toggle_explored, ExplorationSignature, ExplorationSystem, CynoInfrastructure};
use evemate::{
    corporation_telemetry_quantity, AppSettings, AppStorage, CharacterRecord,
    CorporationRecord, EsiClient, EsiOAuthClient, EsiSyncService, EsiTokenIdentity,
    EsiTokenSet, EsiTokenVault, FinanceDashboard, FinanceService, IskHourSession, PortfolioCharacterRecord,
    LocalOAuthCallbackListener, PiPlanetSnapshot, PiPlannerResult, PiService, PiSyncState, SessionTotals, ShipPerformance, SiteEvent, WalletEntry, WorkerState, PiManualStock,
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
#[derive(Debug, Serialize)]
pub struct AssetSyncDiagnostics {
    pub total_assets: usize,
    pub assets_with_region: usize,
    pub pochven_assets: usize,
    pub assets_without_region: usize,
    pub last_success_at: Option<String>,
    pub last_error: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct AssetManagerData {
    pub assets: Vec<evemate::AssetRecord>,
    pub market_prices: Vec<evemate::MarketPrice>,
}

#[tauri::command]
pub fn get_asset_manager_data(storage: State<'_, Arc<AppStorage>>) -> Result<AssetManagerData, String> {
    let mut assets: Vec<evemate::AssetRecord> = storage.read("assets.json").map_err(err)?;
    assets.sort_by(|a, b| a.owner_name.cmp(&b.owner_name)
        .then_with(|| a.root_location_name.cmp(&b.root_location_name))
        .then_with(|| a.type_name.cmp(&b.type_name)));
    let market_prices: Vec<evemate::MarketPrice> = storage.read("market_prices.json").map_err(err)?;
    Ok(AssetManagerData { assets, market_prices })
}

#[tauri::command]
pub fn get_asset_sync_diagnostics(storage: State<'_, Arc<AppStorage>>) -> Result<AssetSyncDiagnostics, String> {
    let assets: Vec<evemate::AssetRecord> = storage.read("assets.json").map_err(err)?;
    let states: Vec<WorkerState> = storage.read("worker_state.json").map_err(err)?;
    let worker = states.iter().find(|state| state.worker_name == "finance_and_assets");
    let with_region = assets.iter().filter(|asset| asset.root_region_id.is_some()).count();
    let pochven = assets.iter().filter(|asset| asset.root_region_id == Some(10_000_070)).count();
    Ok(AssetSyncDiagnostics {
        total_assets: assets.len(),
        assets_with_region: with_region,
        pochven_assets: pochven,
        assets_without_region: assets.len().saturating_sub(with_region),
        last_success_at: worker.and_then(|state| state.last_success_at.as_ref().map(|value| value.to_rfc3339())),
        last_error: worker.and_then(|state| state.last_error.clone()),
    })
}

#[tauri::command]
pub fn save_characters(
    characters: Vec<CharacterRecord>,
    storage: State<'_, Arc<AppStorage>>,
) -> Result<(), String> {
    if characters.len() > 4 {
        return Err("Potchven Finance supports its separate four-character configuration. Add additional characters under PI Characters.".into());
    }
    let mut ids = std::collections::HashSet::new();
    for character in &characters {
        if character.character_id == 0 || !ids.insert(character.character_id) {
            return Err("Character IDs must be valid and unique.".into());
        }
    }
    storage.write("characters.json", &characters).map_err(err)
}

#[tauri::command]
pub fn get_pi_characters(storage: State<'_, Arc<AppStorage>>) -> Result<Vec<CharacterRecord>, String> {
    let pi_characters: Vec<CharacterRecord> = storage.read("pi_characters.json").map_err(err)?;
    if pi_characters.is_empty() {
        storage.read("characters.json").map_err(err)
    } else {
        Ok(pi_characters)
    }
}

#[tauri::command]
pub fn save_pi_characters(
    characters: Vec<CharacterRecord>,
    storage: State<'_, Arc<AppStorage>>,
) -> Result<(), String> {
    if characters.len() > 15 {
        return Err("PI supports up to 15 characters. Potchven Finance remains limited to its separate four-character configuration.".into());
    }
    let mut ids = std::collections::HashSet::new();
    for character in &characters {
        if character.character_id == 0 || !ids.insert(character.character_id) {
            return Err("PI character IDs must be valid and unique.".into());
        }
    }
    storage.write("pi_characters.json", &characters).map_err(err)
}

#[tauri::command]
pub async fn connect_pi_character(
    app: AppHandle,
    character_id: u64,
    storage: State<'_, Arc<AppStorage>>,
) -> Result<String, String> {
    if character_id == 0 {
        return Err("Enter a valid character ID first.".into());
    }
    let settings: AppSettings = storage.read("settings.json").map_err(err)?;
    let client_id = settings.esi_client_id.as_deref().ok_or("Set the EVE SSO Client ID in Settings first.")?;
    let mut characters: Vec<CharacterRecord> = storage.read("pi_characters.json").map_err(err)?;
    if characters.is_empty() {
        characters = storage.read("characters.json").map_err(err)?;
    }
    if !characters.iter().any(|character| character.character_id == character_id) && characters.len() >= 15 {
        return Err("PI supports up to 15 characters.".into());
    }
    let scopes = [
        "esi-wallet.read_character_wallet.v1",
        "esi-assets.read_assets.v1",
        "esi-universe.read_structures.v1",
        "esi-planets.manage_planets.v1",
    ];
    let (tokens, identity) = authenticate_with_eve_sso(&app, client_id, &scopes, &scopes).await?;
    if identity.character_id != character_id {
        return Err(format!("Authenticated as {}, but requested character ID {}. No token was saved.", identity.character_name, character_id));
    }
    EsiTokenVault::store("character", character_id, &tokens).map_err(err)?;
    if let Some(existing) = characters.iter_mut().find(|character| character.character_id == character_id) {
        existing.name = identity.character_name.clone();
        existing.enabled = true;
    } else {
        characters.push(CharacterRecord { character_id, name: identity.character_name.clone(), enabled: true });
    }
    storage.write("pi_characters.json", &characters).map_err(err)?;
    Ok(format!("Connected {} to PI tracking. Potchven Finance character settings were not changed.", identity.character_name))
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
    storage: State<'_, Arc<AppStorage>>,
) -> Result<IskHourSession, String> {
    FinanceService::new(storage.inner())
        .start_session(Utc::now())
        .map_err(err)
}

#[tauri::command]
pub fn force_reconcile_all(
    storage: State<'_, Arc<AppStorage>>,
) -> Result<usize, String> {
    FinanceService::new(storage.inner())
        .force_reconcile_all(Utc::now())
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
    let states: Vec<WorkerState> = storage.read("worker_state.json").map_err(err)?;
    let worker = states.iter().find(|state| state.worker_name == "finance_and_assets");
    let counts = format!(
        "{} character journal entries, {} corporation journal entries, {} character assets, {} corporation assets.",
        summary.character_wallet_entries,
        summary.corporation_wallet_entries,
        summary.character_assets,
        summary.corporation_assets
    );
    if let Some(error) = worker.and_then(|state| state.last_error.as_deref()) {
        Ok(format!("Sync finished with issues. {counts} ESI details: {error}"))
    } else {
        Ok(format!("Sync completed successfully. {counts}"))
    }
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
    if !characters.iter().any(|character| character.character_id == character_id) && characters.len() >= 4 {
        return Err("Potchven Finance supports up to four tracked characters. Add additional characters under PI Characters.".into());
    }

    let requested_scopes = [
        "esi-wallet.read_character_wallet.v1",
        "esi-assets.read_assets.v1",
        "esi-universe.read_structures.v1",
        "esi-planets.manage_planets.v1",
    ];
    let required_scopes = [
        "esi-wallet.read_character_wallet.v1",
        "esi-assets.read_assets.v1",
        "esi-universe.read_structures.v1",
        "esi-planets.manage_planets.v1",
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


#[derive(Debug, Serialize)]
pub struct PortfolioCharacterSummary {
    pub character_id: u64,
    pub name: String,
    pub assets_isk: i64,
    pub wallet_isk: i64,
    pub net_worth_isk: i64,
}

#[derive(Debug, Serialize)]
pub struct PortfolioDashboard {
    pub portfolio: evemate::PortfolioTotals,
    pub character_summaries: Vec<PortfolioCharacterSummary>,
    pub wallet_entries: Vec<WalletEntry>,
    pub characters: Vec<PortfolioCharacterRecord>,
    pub daily_snapshots: Vec<evemate::DailyNetWorthSnapshot>,
    pub monthly_start_isk: i64,
    pub monthly_change_isk: i64,
    pub monthly_change_percent: f64,
}

#[tauri::command]
pub fn get_portfolio_characters(storage: State<'_, Arc<AppStorage>>) -> Result<Vec<PortfolioCharacterRecord>, String> {
    storage.read("portfolio_characters.json").map_err(err)
}

#[tauri::command]
pub fn save_portfolio_characters(
    characters: Vec<PortfolioCharacterRecord>,
    storage: State<'_, Arc<AppStorage>>,
) -> Result<(), String> {
    if characters.len() > 15 { return Err("The consolidated financial module supports up to 15 characters.".into()); }
    let mut ids = std::collections::HashSet::new();
    for character in &characters {
        if character.character_id == 0 || !ids.insert(character.character_id) {
            return Err("Portfolio character IDs must be valid and unique.".into());
        }
    }
    storage.write("portfolio_characters.json", &characters).map_err(err)
}

#[tauri::command]
pub fn get_portfolio_dashboard(storage: State<'_, Arc<AppStorage>>) -> Result<PortfolioDashboard, String> {
    let characters: Vec<PortfolioCharacterRecord> = storage.read("portfolio_characters.json").map_err(err)?;
    let ids: Vec<u64> = characters.iter().filter(|c| c.enabled).map(|c| c.character_id).collect();
    let assets: Vec<evemate::AssetRecord> = storage.read("assets.json").map_err(err)?;
    let prices: Vec<evemate::MarketPrice> = storage.read("market_prices.json").map_err(err)?;
    let entries: Vec<WalletEntry> = storage.read("wallet_entries.json").map_err(err)?;
    let corporation: Option<CorporationRecord> = storage.read("corporation.json").map_err(err)?;
    let corp_id = corporation.map(|c| c.corporation_id);
    let portfolio = evemate::calculate_portfolio_totals(&assets, &prices, &entries, &ids, corp_id);
    let mut portfolio_entries: Vec<WalletEntry> = entries.iter().filter(|entry| (entry.owner_kind == "character" && ids.contains(&entry.owner_id)) || (entry.owner_kind == "corporation" && corp_id == Some(entry.owner_id))).cloned().collect();
    portfolio_entries.sort_by(|a,b| b.date.cmp(&a.date));
    portfolio_entries.truncate(100);
    let character_summaries = characters.iter().filter(|c| c.enabled).map(|c| {
        let totals = evemate::calculate_portfolio_totals(&assets, &prices, &entries, &[c.character_id], None);
        PortfolioCharacterSummary { character_id: c.character_id, name: c.name.clone(), assets_isk: totals.character_assets_isk, wallet_isk: totals.character_cash_isk, net_worth_isk: totals.character_net_worth_isk }
    }).collect();
    let now = Utc::now();
    let today = now.date_naive().to_string();
    let mut snapshots: Vec<evemate::DailyNetWorthSnapshot> = storage.read("portfolio_daily_net_worth.json").map_err(err)?;
    let snapshot = evemate::DailyNetWorthSnapshot {
        date: today.clone(),
        total_isk: portfolio.grand_total_isk,
        character_assets_isk: portfolio.character_assets_isk,
        character_wallets_isk: portfolio.character_cash_isk,
        corporation_assets_isk: portfolio.corporation_assets_isk,
        corporation_wallets_isk: portfolio.corporation_cash_isk,
        recorded_at: Some(now),
    };
    if snapshots.last().is_some_and(|s| s.date == today) { *snapshots.last_mut().unwrap() = snapshot; }
    else { snapshots.push(snapshot); }
    storage.write("portfolio_daily_net_worth.json", &snapshots).map_err(err)?;
    let month_prefix = now.format("%Y-%m").to_string();
    let monthly_start_isk = snapshots.iter().find(|s| s.date.starts_with(&month_prefix))
        .map(|s| s.total_isk).unwrap_or(portfolio.grand_total_isk);
    let monthly_change_isk = portfolio.grand_total_isk.saturating_sub(monthly_start_isk);
    let monthly_change_percent = if monthly_start_isk > 0 { monthly_change_isk as f64 * 100.0 / monthly_start_isk as f64 } else { 0.0 };
    Ok(PortfolioDashboard { portfolio, character_summaries, wallet_entries: portfolio_entries, characters, daily_snapshots: snapshots, monthly_start_isk, monthly_change_isk, monthly_change_percent })
}

#[tauri::command]
pub async fn connect_portfolio_character(
    app: AppHandle,
    character_id: u64,
    storage: State<'_, Arc<AppStorage>>,
) -> Result<String, String> {
    if character_id == 0 { return Err("Enter a valid character ID first.".into()); }
    let settings: AppSettings = storage.read("settings.json").map_err(err)?;
    let client_id = settings.esi_client_id.as_deref().ok_or("Set the EVE SSO Client ID in Settings first.")?;
    let mut characters: Vec<PortfolioCharacterRecord> = storage.read("portfolio_characters.json").map_err(err)?;
    if !characters.iter().any(|c| c.character_id == character_id) && characters.len() >= 15 {
        return Err("The consolidated financial module supports up to 15 characters.".into());
    }
    let scopes = ["esi-wallet.read_character_wallet.v1", "esi-assets.read_assets.v1", "esi-universe.read_structures.v1"];
    let (tokens, identity) = authenticate_with_eve_sso(&app, client_id, &scopes, &scopes).await?;
    if identity.character_id != character_id {
        return Err(format!("Authenticated as {}, but requested character ID {}. No token was saved.", identity.character_name, character_id));
    }
    EsiTokenVault::store("character", character_id, &tokens).map_err(err)?;
    if let Some(existing) = characters.iter_mut().find(|c| c.character_id == character_id) {
        existing.name = identity.character_name.clone(); existing.enabled = true;
    } else {
        characters.push(PortfolioCharacterRecord { character_id, name: identity.character_name.clone(), enabled: true });
    }
    storage.write("portfolio_characters.json", &characters).map_err(err)?;
    Ok(format!("Connected {} to consolidated financial tracking.", identity.character_name))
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
        "esi-universe.read_structures.v1",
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


#[derive(Debug, Serialize)]
pub struct AppUpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub available: bool,
    pub release_url: String,
    pub installer_url: Option<String>,
}

#[derive(serde::Deserialize)]
struct GithubRelease {
    tag_name: String,
    html_url: String,
    assets: Vec<GithubReleaseAsset>,
}

#[derive(serde::Deserialize)]
struct GithubReleaseAsset {
    name: String,
    browser_download_url: String,
}

#[tauri::command]
pub async fn check_for_app_update() -> Result<AppUpdateInfo, String> {
    let current_version = env!("CARGO_PKG_VERSION").to_string();
    let client = reqwest::Client::builder()
        .user_agent("EVE-Mate-Updater")
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(err)?;
    let release: GithubRelease = client
        .get("https://api.github.com/repos/bfkerfien/evemate/releases/latest")
        .send().await.map_err(err)?
        .error_for_status().map_err(err)?
        .json().await.map_err(err)?;
    let latest_version = release.tag_name.trim_start_matches('v').to_string();
    let available = latest_version != current_version;
    let installer_url = if available {
        release.assets.iter()
            .find(|asset| asset.name.ends_with("_x64-setup.exe") && (asset.name.starts_with("EVE Mate_") || asset.name.starts_with("EVE.Mate_")))
            .map(|asset| asset.browser_download_url.clone())
    } else { None };
    Ok(AppUpdateInfo {
        current_version,
        latest_version,
        available,
        release_url: release.html_url,
        installer_url,
    })
}

#[tauri::command]
pub async fn download_and_start_app_update(
    installer_url: String,
    version: String,
) -> Result<String, String> {
    if !installer_url.starts_with("https://github.com/") ||
        !installer_url.contains("/bfkerfien/evemate/releases/download/") ||
        !installer_url.ends_with("_x64-setup.exe") {
        return Err("The published installer URL is not a recognized EVE Mate GitHub release asset.".into());
    }
    if version.is_empty() || !version.chars().all(|ch| ch.is_ascii_digit() || ch == '.') {
        return Err("The published version string is invalid.".into());
    }

    let client = reqwest::Client::builder()
        .user_agent("EVE-Mate-Version-Checker")
        .timeout(std::time::Duration::from_secs(300))
        .build()
        .map_err(err)?;
    let response = client.get(&installer_url).send().await.map_err(err)?
        .error_for_status().map_err(err)?;
    let bytes = response.bytes().await.map_err(err)?;
    if bytes.len() < 1_000_000 {
        return Err("The downloaded installer is unexpectedly small; it will not be launched.".into());
    }

    let installer_path = std::env::temp_dir().join(format!("EVE-Mate-v{version}-setup.exe"));
    tokio::fs::write(&installer_path, &bytes).await.map_err(err)?;

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        std::process::Command::new(&installer_path)
            .creation_flags(0x00000008 | 0x00000200)
            .spawn()
            .map_err(|error| format!("Installer downloaded to {}, but Windows could not start it: {error}", installer_path.display()))?;
        Ok(format!("EVE Mate v{version} installer downloaded and started. Complete the installer to update the app."))
    }
    #[cfg(not(windows))]
    {
        let _ = installer_path;
        Err("The published Windows installer was downloaded, but can only be started on Windows.".into())
    }
}

#[tauri::command]
pub fn get_pi_manual_stock(storage: State<'_, Arc<AppStorage>>) -> Result<Vec<PiManualStock>, String> {
    storage.read("pi_manual_stock.json").map_err(err)
}

#[tauri::command]
pub fn set_pi_manual_stock(
    character_id: u64, planet_id: u64, type_id: u32, type_name: String, quantity: u64,
    storage: State<'_, Arc<AppStorage>>,
) -> Result<Vec<PiManualStock>, String> {
    if type_id == 0 || type_name.trim().is_empty() || type_name.len() > 120 || quantity > 1_000_000_000_000 {
        return Err("Enter a valid PI item and quantity.".into());
    }
    let planets: Vec<PiPlanetSnapshot> = storage.read("pi_planets.json").map_err(err)?;
    if !planets.iter().any(|p| p.character_id == character_id && p.planet_id == planet_id) {
        return Err("That planet is not present in the current PI snapshot. Synchronize PI and try again.".into());
    }
    let mut stock: Vec<PiManualStock> = storage.read("pi_manual_stock.json").unwrap_or_default();
    stock.retain(|row| !(row.character_id == character_id && row.planet_id == planet_id && row.type_id == type_id));
    if quantity > 0 {
        stock.push(PiManualStock { character_id, planet_id, type_id, type_name: type_name.trim().to_string(), quantity, updated_at: Some(Utc::now()) });
    }
    storage.write("pi_manual_stock.json", &stock).map_err(err)?;
    Ok(stock)
}

#[tauri::command]
pub fn get_pi_planets(storage: State<'_, Arc<AppStorage>>) -> Result<Vec<PiPlanetSnapshot>, String> {
    PiService::new(Arc::clone(storage.inner())).map_err(err)?.planets().map_err(err)
}

#[tauri::command]
pub fn get_pi_sync_state(storage: State<'_, Arc<AppStorage>>) -> Result<PiSyncState, String> {
    PiService::new(Arc::clone(storage.inner())).map_err(err)?.state().map_err(err)
}

#[tauri::command]
pub async fn get_pi_planner(storage: State<'_, Arc<AppStorage>>) -> Result<PiPlannerResult, String> {
    evemate::build_pi_planner(storage.inner()).await
}

#[tauri::command]
pub fn set_pi_option_selected(
    key: String,
    selected: bool,
    storage: State<'_, Arc<AppStorage>>,
) -> Result<(), String> {
    if key.split(':').count() != 4 || key.len() > 160 {
        return Err("Invalid PI production option key.".into());
    }
    let mut selections: Vec<String> = storage.read("pi_selected_options.json").unwrap_or_default();
    if selected {
        if !selections.iter().any(|existing| existing == &key) {
            let parts: Vec<&str> = key.split(':').collect();
            let planet_prefix = format!("{}:{}:", parts[0], parts[1]);
            let selected_for_planet = selections.iter()
                .filter(|existing| existing.starts_with(&planet_prefix))
                .count();
            if selected_for_planet >= 6 {
                return Err("A planet has six Advanced Industry Facilities. Select no more than six production options on that planet.".into());
            }
            selections.push(key);
        }
    } else {
        selections.retain(|existing| existing != &key);
    }
    storage.write("pi_selected_options.json", &selections).map_err(err)
}

#[tauri::command]
pub async fn sync_pi_now(
    service: State<'_, Arc<PiService>>,
    storage: State<'_, Arc<AppStorage>>,
) -> Result<String, String> {
    // Preserve the user's selected recipe keys across a manual/background PI
    // refresh. The sync updates ESI snapshots only; selections remain local.
    let selected_before: Vec<String> = storage.read("pi_selected_options.json").unwrap_or_default();
    let count = service.sync_once().await.map_err(err)?;
    storage.write("pi_selected_options.json", &selected_before).map_err(err)?;
    let state = service.state().map_err(err)?;
    match state.last_error {
        Some(error) => Ok(format!("PI sync finished with issues. {count} planet(s) currently cached. {error}")),
        None => Ok(format!("PI sync completed successfully. {count} planet(s) found.")),
    }
}

#[tauri::command]
pub fn get_exploration_layout(region: String) -> Result<serde_json::Value, String> {
    const COMPRESSED_LAYOUTS: &[u8] = include_bytes!("../resources/exploration-layouts.json.gz");
    if !["Branch", "Tenal", "Venal"].contains(&region.as_str()) {
        return Err("No authored regional layout exists for this region.".into());
    }
    let mut decoder = flate2::read::GzDecoder::new(COMPRESSED_LAYOUTS);
    let mut json = String::new();
    std::io::Read::read_to_string(&mut decoder, &mut json).map_err(err)?;
    let layouts: serde_json::Value = serde_json::from_str(&json).map_err(err)?;
    layouts.get(&region).cloned().ok_or_else(|| format!("Regional geometry for {region} is missing."))
}

#[tauri::command]
pub fn get_exploration_systems(storage: State<'_, Arc<AppStorage>>) -> Result<Vec<ExplorationSystem>, String> {
    storage.read("exploration_systems.json").map_err(err)
}

#[tauri::command]
pub fn save_exploration_systems(systems: Vec<ExplorationSystem>, storage: State<'_, Arc<AppStorage>>) -> Result<(), String> {
    if systems.len() > 5000 { return Err("Too many exploration systems.".into()); }
    storage.write("exploration_systems.json", &systems).map_err(err)
}

#[tauri::command]
pub fn toggle_exploration_system(system_id: u32, storage: State<'_, Arc<AppStorage>>) -> Result<Vec<ExplorationSystem>, String> {
    let mut systems: Vec<ExplorationSystem> = storage.read("exploration_systems.json").map_err(err)?;
    if !toggle_explored(&mut systems, system_id) { return Err("System not found. Import regional system data first.".into()); }
    storage.write("exploration_systems.json", &systems).map_err(err)?;
    Ok(systems)
}

#[tauri::command]
pub fn get_exploration_signatures(storage: State<'_, Arc<AppStorage>>) -> Result<Vec<ExplorationSignature>, String> {
    storage.read("exploration_signatures.json").map_err(err)
}

#[tauri::command]
pub fn save_exploration_signatures(rows: Vec<ExplorationSignature>, storage: State<'_, Arc<AppStorage>>) -> Result<(), String> {
    if rows.len() > 20000 { return Err("Too many signatures.".into()); }
    storage.write("exploration_signatures.json", &rows).map_err(err)
}

#[tauri::command]
pub fn get_exploration_cyno(storage: State<'_, Arc<AppStorage>>) -> Result<Vec<CynoInfrastructure>, String> {
    storage.read("exploration_cyno.json").map_err(err)
}

#[tauri::command]
pub fn save_exploration_cyno(rows: Vec<CynoInfrastructure>, storage: State<'_, Arc<AppStorage>>) -> Result<(), String> {
    storage.write("exploration_cyno.json", &rows).map_err(err)
}

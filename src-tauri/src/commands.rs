use chrono::Utc;
use evemate::{toggle_explored, ExplorationSignature, ExplorationSystem, CynoInfrastructure};
use evemate::{
    corporation_telemetry_quantity, AppSettings, AppStorage, CharacterRecord,
    CorporationRecord, EsiClient, EsiOAuthClient, EsiSyncService, EsiTokenIdentity,
    EsiTokenSet, EsiTokenVault, FinanceDashboard, FinanceService, IskHourSession,
    LocalOAuthCallbackListener, PiPlanetSnapshot, PiPlannerResult, PiService, PiSyncState, SessionTotals, ShipPerformance, SiteEvent, WalletEntry, WorkerState,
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
    let mut ids = std::collections::HashSet::new();
    for character in &characters {
        if character.character_id == 0 || !ids.insert(character.character_id) {
            return Err("Character IDs must be valid and unique.".into());
        }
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
        return Err("EVE Mate supports up to four tracked finance and PI characters.".into());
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

fn version_is_newer(latest: &str, current: &str) -> bool {
    fn parts(value: &str) -> Vec<u64> {
        value.trim_start_matches('v').split('.')
            .map(|part| part.split('-').next().unwrap_or("0").parse::<u64>().unwrap_or(0))
            .collect()
    }
    let mut left = parts(latest);
    let mut right = parts(current);
    let width = left.len().max(right.len());
    left.resize(width, 0);
    right.resize(width, 0);
    left > right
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
    let available = version_is_newer(&latest_version, &current_version);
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
pub async fn install_app_update(app: AppHandle, installer_url: String) -> Result<(), String> {
    if !installer_url.starts_with("https://github.com/") {
        return Err("The update installer URL is not a trusted GitHub release URL.".into());
    }
    if !installer_url.contains("/bfkerfien/evemate/releases/download/") ||
        !installer_url.ends_with("_x64-setup.exe") {
        return Err("The update installer is not a recognized EVE Mate release package.".into());
    }

    let client = reqwest::Client::builder()
        .user_agent("EVE-Mate-Updater")
        .timeout(std::time::Duration::from_secs(300))
        .build().map_err(err)?;
    let response = client.get(&installer_url).send().await.map_err(err)?
        .error_for_status().map_err(err)?;
    let bytes = response.bytes().await.map_err(err)?;
    if bytes.len() < 1_000_000 {
        return Err("The downloaded installer is unexpectedly small; update cancelled.".into());
    }

    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(err)?.as_secs();
    let installer_path = std::env::temp_dir().join(format!("EVE-Mate-update-{stamp}.exe"));
    tokio::fs::write(&installer_path, &bytes).await.map_err(err)?;

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;

        // A detached helper waits for EVE Mate to exit, installs the update,
        // and relaunches the same executable path after a successful install.
        let app_path = std::env::current_exe().map_err(err)?;
        let helper_path = std::env::temp_dir().join(format!("EVE-Mate-update-{stamp}.ps1"));
        let helper = r#"
param(
    [Parameter(Mandatory=$true)][int]$AppPid,
    [Parameter(Mandatory=$true)][string]$InstallerPath,
    [Parameter(Mandatory=$true)][string]$AppPath
)
$ErrorActionPreference = 'Stop'
$updateSucceeded = $false
$logDir = Join-Path $env:LOCALAPPDATA 'EVE Mate'
$logPath = Join-Path $logDir 'update.log'
try {
    New-Item -ItemType Directory -Force -Path $logDir | Out-Null
    "Updater started: $(Get-Date -Format o)" | Add-Content -LiteralPath $logPath -Encoding UTF8
    "Installer: $InstallerPath" | Add-Content -LiteralPath $logPath -Encoding UTF8
    "App: $AppPath; PID: $AppPid" | Add-Content -LiteralPath $logPath -Encoding UTF8

    # Wait for Tauri to close before touching the installed executable.
    # The app requests a normal exit after this detached helper is launched.
    $deadline = (Get-Date).AddSeconds(120)
    while ((Get-Process -Id $AppPid -ErrorAction SilentlyContinue) -and (Get-Date) -lt $deadline) {
        Start-Sleep -Milliseconds 250
    }
    if (Get-Process -Id $AppPid -ErrorAction SilentlyContinue) {
        "App did not exit within 120 seconds; stopping only original PID $AppPid." | Add-Content -LiteralPath $logPath -Encoding UTF8
        Stop-Process -Id $AppPid -Force -ErrorAction Stop
        Start-Sleep -Seconds 2
    }
    if (-not (Test-Path -LiteralPath $InstallerPath)) {
        throw "Downloaded installer not found: $InstallerPath"
    }

    "Launching silent NSIS installer..." | Add-Content -LiteralPath $logPath -Encoding UTF8
    # Force NSIS to update the exact directory from which this copy is running.
    # Without /D, NSIS can choose a different default directory and leave the old
    # executable untouched (the updater then appears to have done nothing).
    $installDir = Split-Path -Parent $AppPath
    "Installing into existing directory: $installDir" | Add-Content -LiteralPath $logPath -Encoding UTF8
    $installer = Start-Process -FilePath $InstallerPath -ArgumentList @('/S', "/D=$installDir") -Wait -PassThru
    "Installer exit code: $($installer.ExitCode)" | Add-Content -LiteralPath $logPath -Encoding UTF8
    if ($installer.ExitCode -ne 0) {
        throw "EVE Mate installer failed with exit code $($installer.ExitCode). Installer retained at $InstallerPath."
    }

    $verifyDeadline = (Get-Date).AddSeconds(30)
    while (-not (Test-Path -LiteralPath $AppPath) -and (Get-Date) -lt $verifyDeadline) {
        Start-Sleep -Milliseconds 500
    }
    if (-not (Test-Path -LiteralPath $AppPath)) {
        throw "Installer returned success, but the application executable was not found at $AppPath. Installer retained at $InstallerPath."
    }
    "Installer completed; launching $AppPath." | Add-Content -LiteralPath $logPath -Encoding UTF8
    $launched = Start-Process -FilePath $AppPath -PassThru
    "Relaunch succeeded; new PID: $($launched.Id)" | Add-Content -LiteralPath $logPath -Encoding UTF8
    $updateSucceeded = $true
} catch {
    try {
        "UPDATE FAILED: $(Get-Date -Format o)" | Add-Content -LiteralPath $logPath -Encoding UTF8
        ($_ | Out-String) | Add-Content -LiteralPath $logPath -Encoding UTF8
    } catch {}
} finally {
    if ($updateSucceeded) {
        Remove-Item -LiteralPath $InstallerPath -Force -ErrorAction SilentlyContinue
    } else {
        "Installer/helper retained for diagnosis. Installer: $InstallerPath; helper: $PSCommandPath" | Add-Content -LiteralPath $logPath -Encoding UTF8
    }
}
"#;
        tokio::fs::write(&helper_path, helper).await.map_err(err)?;
        // Write diagnostics before launching the detached helper so failures
        // in process creation cannot leave the user without an update log.
        let log_dir = std::env::var_os("LOCALAPPDATA")
            .map(std::path::PathBuf::from)
            .ok_or("Windows LOCALAPPDATA environment variable is missing.")?
            .join("EVE Mate");
        tokio::fs::create_dir_all(&log_dir).await.map_err(err)?;
        let log_path = log_dir.join("update.log");
        tokio::fs::write(
            &log_path,
            format!("Update handoff prepared: {}\
Installer: {}\
App: {}\
", stamp, installer_path.display(), app_path.display()),
        ).await.map_err(err)?;

        let powershell = std::env::var_os("SystemRoot")
            .map(std::path::PathBuf::from)
            .map(|root| root.join("System32").join("WindowsPowerShell").join("v1.0").join("powershell.exe"))
            .filter(|path| path.exists())
            .unwrap_or_else(|| std::path::PathBuf::from("powershell.exe"));
        let mut command = std::process::Command::new(powershell);
        command.args([
            "-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden",
            "-ExecutionPolicy", "Bypass", "-File",
        ])
        .arg(&helper_path)
        .arg("-AppPid")
        .arg(std::process::id().to_string())
        .arg("-InstallerPath")
        .arg(&installer_path)
        .arg("-AppPath")
        .arg(&app_path)
        // Detached process flags keep the updater alive after EVE Mate exits.
        .creation_flags(0x00000008 | 0x00000200 | 0x08000000);
        command.spawn().map_err(|error| {
            format!("Could not launch the Windows update helper. Diagnostic log: {}. Error: {}", log_path.display(), error)
        })?;
        app.exit(0);
    }
    #[cfg(not(windows))]
    {
        let _ = app;
        let _ = installer_path;
        return Err("Automatic installation is currently supported on Windows only.".into());
    }
    Ok(())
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

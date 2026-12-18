#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;

use std::sync::Arc;
use evemate::{AppSettings, AppStorage, CharacterRecord, CorporationRecord, EsiSyncService, EsiTokenVault, FinanceService};
use std::time::Duration;

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let storage = Arc::new(
                AppStorage::open_default()
                    .map_err(|error| std::io::Error::other(error.to_string()))?,
            );
            app.manage(Arc::clone(&storage));

            // Reconcile recently stopped ISK/hour sessions every 15 minutes,
            // even before the user has connected ESI credentials.
            let reconciliation_storage = Arc::clone(&storage);
            tauri::async_runtime::spawn(async move {
                let mut timer = tokio::time::interval(Duration::from_secs(15 * 60));
                loop {
                    timer.tick().await;
                    let _ = FinanceService::new(&reconciliation_storage)
                        .reconcile_due_sessions(chrono::Utc::now());
                }
            });

            // Start local ESI workers automatically only after all three finance
            // characters and the corporation have valid secure-store credentials.
            let settings: AppSettings = storage
                .read("settings.json")
                .map_err(|error| std::io::Error::other(error.to_string()))?;
            let characters: Vec<CharacterRecord> = storage
                .read("characters.json")
                .map_err(|error| std::io::Error::other(error.to_string()))?;
            let corporation: Option<CorporationRecord> = storage
                .read("corporation.json")
                .map_err(|error| std::io::Error::other(error.to_string()))?;
            let active: Vec<&CharacterRecord> =
                characters.iter().filter(|character| character.enabled).collect();

            let credentials_ready = settings.esi_client_id.is_some()
                && active.len() == 3
                && active.iter().all(|character| {
                    EsiTokenVault::load("character", character.character_id).is_ok()
                })
                && corporation.as_ref().is_some_and(|corp| {
                    EsiTokenVault::load("corporation", corp.corporation_id).is_ok()
                });

            if credentials_ready {
                let service = Arc::new(
                    EsiSyncService::new(Arc::clone(&storage))
                        .map_err(|error| std::io::Error::other(error.to_string()))?,
                );
                tauri::async_runtime::spawn(async move {
                    service.run_background_workers().await;
                });
            }

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_dashboard,
            commands::get_wallet_entries,
            commands::get_site_events,
            commands::get_sessions,
            commands::get_characters,
            commands::get_corporation,
            commands::get_settings,
            commands::get_worker_states,
            commands::save_characters,
            commands::save_corporation,
            commands::save_settings,
            commands::start_session,
            commands::stop_session,
            commands::sync_now,
            commands::refresh_market_prices,
            commands::reset_financial_period,
            commands::reset_180_day_timer,
            commands::connect_character,
            commands::connect_corporation
        ])
        .run(tauri::generate_context!())
        .expect("error while running EVE Mate");
}

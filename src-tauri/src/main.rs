#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;

use evemate::{AppStorage, EsiSyncService, FinanceService, PiService};
use std::{sync::Arc, time::Duration};
use tauri::Manager;

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let storage = Arc::new(
                AppStorage::open_default()
                    .map_err(|error| std::io::Error::other(error.to_string()))?,
            );
            app.manage(Arc::clone(&storage));

            // Finance reconciliation runs even before ESI is configured.
            let reconciliation_storage = Arc::clone(&storage);
            tauri::async_runtime::spawn(async move {
                let mut timer = tokio::time::interval(Duration::from_secs(15 * 60));
                loop {
                    timer.tick().await;
                    let _ = FinanceService::new(&reconciliation_storage)
                        .reconcile_due_sessions(chrono::Utc::now());
                }
            });

            // PI uses its own independent flatfile-backed worker.
            let pi_service = Arc::new(
                PiService::new(Arc::clone(&storage))
                    .map_err(|error| std::io::Error::other(error.to_string()))?,
            );
            app.manage(Arc::clone(&pi_service));
            tauri::async_runtime::spawn(async move { pi_service.run_worker().await; });

            // The workers remain alive and wait quietly until all three character
            // tokens and the corporation token have been connected in Settings.
            let sync_service = Arc::new(
                EsiSyncService::new(Arc::clone(&storage))
                    .map_err(|error| std::io::Error::other(error.to_string()))?,
            );
            tauri::async_runtime::spawn(async move {
                sync_service.run_background_workers().await;
            });

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_dashboard,
            commands::get_wallet_entries,
            commands::get_site_events,
            commands::get_sessions,
            commands::get_ship_performance,
            commands::get_characters,
            commands::get_portfolio_characters,
            commands::save_portfolio_characters,
            commands::get_portfolio_dashboard,
            commands::connect_portfolio_character,
            commands::get_corporation,
            commands::get_settings,
            commands::get_worker_states,
            commands::get_asset_sync_diagnostics,
            commands::get_asset_manager_data,
            commands::save_characters,
            commands::get_pi_characters,
            commands::save_pi_characters,
            commands::connect_pi_character,
            commands::save_corporation,
            commands::save_settings,
            commands::start_session,
            commands::stop_session,
            commands::force_reconcile_all,
            commands::sync_now,
            commands::refresh_market_prices,
            commands::reset_financial_period,
            commands::reset_180_day_timer,
            commands::connect_character,
            commands::connect_corporation,
            commands::check_for_app_update,
            commands::download_and_start_app_update,
            commands::get_pi_planets,
            commands::get_pi_manual_stock,
            commands::set_pi_manual_stock,
            commands::get_pi_sync_state,
            commands::get_pi_planner,
            commands::set_pi_option_selected,
            commands::sync_pi_now,
            commands::get_exploration_layout,
            commands::get_exploration_systems,
            commands::save_exploration_systems,
            commands::toggle_exploration_system,
            commands::get_exploration_signatures,
            commands::save_exploration_signatures,
            commands::get_exploration_cyno,
            commands::save_exploration_cyno
        ])
        .run(tauri::generate_context!())
        .expect("error while running EVE Mate");
}

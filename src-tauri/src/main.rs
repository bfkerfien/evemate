#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;

use std::sync::Arc;
use evemate::AppStorage;

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let storage = AppStorage::open_default()
                .map_err(|error| std::io::Error::other(error.to_string()))?;
            app.manage(Arc::new(storage));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_dashboard,
            commands::get_wallet_entries,
            commands::get_sessions,
            commands::get_characters,
            commands::get_corporation,
            commands::get_settings,
            commands::get_worker_states,
            commands::connect_character,
            commands::connect_corporation,
            commands::save_characters,
            commands::save_corporation,
            commands::save_settings,
            commands::start_session,
            commands::stop_session,
            commands::sync_now,
            commands::refresh_market_prices,
            commands::reset_financial_period,
            commands::reset_180_day_timer
        ])
        .run(tauri::generate_context!())
        .expect("error while running EVE Mate");
}

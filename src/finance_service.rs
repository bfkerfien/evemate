use chrono::{DateTime, Datelike, TimeZone, Utc};
use serde::Serialize;
use thiserror::Error;
use uuid::Uuid;

use crate::finance::{
    apply_session_totals, calculate_period_totals, calculate_session_totals, reconciliation_due,
    calculate_pochven_asset_totals, calculate_portfolio_totals, schedule_next_reconciliation,
    stop_session, PeriodTotals, PochvenAssetTotals, PortfolioTotals, SessionTotals,
};
use crate::{
    AppSettings, AppStorage, CharacterRecord, IskHourSession, StorageError, WalletEntry,
};

#[derive(Debug, Error)]
pub enum FinanceServiceError {
    #[error("storage error: {0}")]
    Storage(#[from] StorageError),
    #[error("exactly four enabled Potchven finance characters are required; found {0}")]
    CharacterCount(usize),
    #[error("an ISK/hour session is already active")]
    SessionAlreadyRunning,
    #[error("no active ISK/hour session exists")]
    NoActiveSession,
    #[error("session not found: {0}")]
    SessionNotFound(String),
    #[error("invalid session state: {0}")]
    InvalidSession(&'static str),
}

#[derive(Debug, Clone, Serialize)]
pub struct FinanceDashboard {
    pub period_start: DateTime<Utc>,
    pub telemetry_quantity: u64,
    pub totals: PeriodTotals,
    pub assets: PochvenAssetTotals,
    pub portfolio: PortfolioTotals,
    pub daily_snapshots: Vec<crate::DailyNetWorthSnapshot>,
    pub daily_change_isk: i64,
    pub daily_change_percent: f64,
    pub timer_days_remaining: i64,
}

pub struct FinanceService<'a> {
    storage: &'a AppStorage,
}

impl<'a> FinanceService<'a> {
    pub fn new(storage: &'a AppStorage) -> Self {
        Self { storage }
    }

    pub fn start_session(
        &self,
        now: DateTime<Utc>,
    ) -> Result<IskHourSession, FinanceServiceError> {
        let characters: Vec<CharacterRecord> = self.storage.read("characters.json")?;
        let active_ids: Vec<u64> = characters
            .iter()
            .filter(|character| character.enabled)
            .map(|character| character.character_id)
            .collect();

        if active_ids.len() != 4 {
            return Err(FinanceServiceError::CharacterCount(active_ids.len()));
        }

        let session = IskHourSession {
            id: Uuid::new_v4().to_string(),
            character_ids: active_ids,
            telemetry_units: 0,
            started_at: Some(now),
            ..IskHourSession::default()
        };
        let result = self.storage.update(
            "isk_hour_sessions.json",
            Vec::<IskHourSession>::new(),
            |sessions| {
                if sessions.iter().any(|existing| existing.stopped_at.is_none()) {
                    return Err(FinanceServiceError::SessionAlreadyRunning);
                }
                sessions.push(session.clone());
                Ok(session)
            },
        )?;
        result
    }

    pub fn stop_active_session(
        &self,
        telemetry_units: u32,
        now: DateTime<Utc>,
    ) -> Result<(IskHourSession, SessionTotals), FinanceServiceError> {
        let entries: Vec<WalletEntry> = self.storage.read("wallet_entries.json")?;
        let result = self.storage.update(
            "isk_hour_sessions.json",
            Vec::<IskHourSession>::new(),
            |sessions| {
                let session = sessions
                    .iter_mut()
                    .rev()
                    .find(|session| session.stopped_at.is_none())
                    .ok_or(FinanceServiceError::NoActiveSession)?;
                stop_session(session, now, telemetry_units)
                    .map_err(FinanceServiceError::InvalidSession)?;
                let totals = calculate_session_totals(session, &entries);
                apply_session_totals(session, totals);
                Ok((session.clone(), totals))
            },
        )?;
        result
    }

    pub fn reconcile_due_sessions(
        &self,
        now: DateTime<Utc>,
    ) -> Result<usize, FinanceServiceError> {
        let entries: Vec<WalletEntry> = self.storage.read("wallet_entries.json")?;
        let mut sessions: Vec<IskHourSession> = self.storage.read("isk_hour_sessions.json")?;
        let mut changed = 0;

        for session in sessions.iter_mut().filter(|session| session.stopped_at.is_some()) {
            let deadline_passed = session
                .reconciliation_deadline
                .as_ref()
                .is_some_and(|deadline| now > *deadline);

            if deadline_passed {
                session.reconciliation_complete = true;
                session.next_reconciliation_at = None;
                continue;
            }

            if reconciliation_due(session, now) {
                let totals = calculate_session_totals(session, &entries);
                crate::apply_session_totals(session, totals);
                schedule_next_reconciliation(session, now);
                changed += 1;
            }
        }

        if changed > 0 || sessions.iter().any(|s| s.stopped_at.is_some() && s.reconciliation_complete) {
            self.storage.write("isk_hour_sessions.json", &sessions)?;
        }
        Ok(changed)
    }

    pub fn force_reconcile_all(&self, now: DateTime<Utc>) -> Result<usize, FinanceServiceError> {
        let entries: Vec<WalletEntry> = self.storage.read("wallet_entries.json")?;
        let mut sessions: Vec<IskHourSession> = self.storage.read("isk_hour_sessions.json")?;
        let mut changed = 0;
        for session in sessions.iter_mut().filter(|session| session.stopped_at.is_some()) {
            let totals = calculate_session_totals(session, &entries);
            apply_session_totals(session, totals);
            if session.reconciliation_deadline.is_some_and(|deadline| now >= deadline) {
                session.reconciliation_complete = true;
                session.next_reconciliation_at = None;
            }
            changed += 1;
        }
        self.storage.write("isk_hour_sessions.json", &sessions)?;
        Ok(changed)
    }

    pub fn dashboard(
        &self,
        telemetry_quantity_now: u64,
        now: DateTime<Utc>,
    ) -> Result<FinanceDashboard, FinanceServiceError> {
        let mut settings: AppSettings = self.storage.read("settings.json")?;
        if settings.finance_period_start_at.is_none() {
            settings.finance_period_start_at = Some(
                Utc.with_ymd_and_hms(now.year(), now.month(), 1, 0, 0, 0)
                    .single()
                    .expect("valid first day of month"),
            );
            settings.telemetry_baseline_quantity = telemetry_quantity_now;
            settings.timer_reset_at = Some(now);
            self.storage.write("settings.json", &settings)?;
        }

        if settings.timer_reset_at.is_none() {
            settings.timer_reset_at = Some(now);
            self.storage.write("settings.json", &settings)?;
        }
        let period_start = settings.finance_period_start_at.unwrap_or(now);
        let entries: Vec<WalletEntry> = self.storage.read("wallet_entries.json")?;
        let totals = calculate_period_totals(
            telemetry_quantity_now,
            settings.telemetry_baseline_quantity,
            &entries,
            period_start,
        );
        let asset_records: Vec<crate::AssetRecord> = self.storage.read("assets.json")?;
        let prices: Vec<crate::MarketPrice> = self.storage.read("market_prices.json")?;
        let characters: Vec<CharacterRecord> = self.storage.read("characters.json")?;
        let corporation: Option<crate::CorporationRecord> = self.storage.read("corporation.json")?;
        let tracked_ids: Vec<u64> = characters
            .iter()
            .filter(|character| character.enabled)
            .map(|character| character.character_id)
            .collect();
        let corporation_id = corporation.map(|record| record.corporation_id);
        let assets = calculate_pochven_asset_totals(
            &asset_records,
            &prices,
            &tracked_ids,
            corporation_id,
        );
        let portfolio = calculate_portfolio_totals(
            &asset_records,
            &prices,
            &entries,
            &tracked_ids,
            corporation_id,
        );
        let mut daily_snapshots: Vec<crate::DailyNetWorthSnapshot> =
            self.storage.read("daily_net_worth.json")?;
        let today = now.date_naive().to_string();
        if daily_snapshots.last().is_none_or(|snapshot| snapshot.date != today) {
            daily_snapshots.push(crate::DailyNetWorthSnapshot {
                date: today.clone(),
                total_isk: portfolio.grand_total_isk,
                character_assets_isk: portfolio.character_assets_isk,
                character_wallets_isk: portfolio.character_cash_isk,
                corporation_assets_isk: portfolio.corporation_assets_isk,
                corporation_wallets_isk: portfolio.corporation_cash_isk,
                recorded_at: Some(now),
            });
        } else if let Some(snapshot) = daily_snapshots.last_mut() {
            // Refresh today's mark as ESI and Jita prices change; keep one close-to-current mark per day.
            snapshot.total_isk = portfolio.grand_total_isk;
            snapshot.character_assets_isk = portfolio.character_assets_isk;
            snapshot.character_wallets_isk = portfolio.character_cash_isk;
            snapshot.corporation_assets_isk = portfolio.corporation_assets_isk;
            snapshot.corporation_wallets_isk = portfolio.corporation_cash_isk;
            snapshot.recorded_at = Some(now);
        }
        self.storage.write("daily_net_worth.json", &daily_snapshots)?;
        let previous = daily_snapshots.iter().rev().nth(1).map(|snapshot| snapshot.total_isk).unwrap_or(portfolio.grand_total_isk);
        let daily_change_isk = portfolio.grand_total_isk.saturating_sub(previous);
        let daily_change_percent = if previous > 0 { daily_change_isk as f64 * 100.0 / previous as f64 } else { 0.0 };
        let timer_reset = settings.timer_reset_at.unwrap_or(now);
        let elapsed_days = (now.date_naive() - timer_reset.date_naive()).num_days().max(0);
        let timer_days_remaining = (180 - elapsed_days).max(0);

        Ok(FinanceDashboard {
            period_start,
            telemetry_quantity: telemetry_quantity_now,
            totals,
            assets,
            portfolio,
            daily_snapshots,
            daily_change_isk,
            daily_change_percent,
            timer_days_remaining,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use tempfile::tempdir;

    #[test]
    fn session_lifecycle_persists_to_json_files() {
        let dir = tempdir().unwrap();
        let storage = AppStorage::open(dir.path()).unwrap();
        let characters = vec![
            CharacterRecord { character_id: 11, name: "One".into(), enabled: true },
            CharacterRecord { character_id: 22, name: "Two".into(), enabled: true },
            CharacterRecord { character_id: 33, name: "Three".into(), enabled: true },
            CharacterRecord { character_id: 44, name: "Four".into(), enabled: true },
        ];
        storage.write("characters.json", &characters).unwrap();

        let service = FinanceService::new(&storage);
        let start = Utc.with_ymd_and_hms(2026, 12, 18, 10, 0, 0).unwrap();
        let session = service.start_session(start).unwrap();
        let (stopped, totals) = service
            .stop_active_session(60, start + chrono::Duration::hours(1))
            .unwrap();

        assert_eq!(stopped.id, session.id);
        assert_eq!(stopped.telemetry_units, 60);
        assert_eq!(totals.telemetry_value_isk, 18_000_000);
        assert!(stopped.next_reconciliation_at.is_some());
    }
}

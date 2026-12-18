use chrono::{DateTime, Duration, Utc};

use crate::models::{IskHourSession, WalletEntry};

pub const SITE_REVENUE_ISK: i64 = 27_000_000;
pub const TELEMETRY_TYPE_ID: u32 = 89_219;
pub const TELEMETRY_UNIT_VALUE_ISK: i64 = 300_000;
pub const TELEMETRY_UNITS_PER_SITE: u32 = 60;
pub const CORPORATE_PAYOUT_ISK: i64 = 9_000_000;
pub const RECONCILIATION_INTERVAL_MINUTES: i64 = 15;
pub const RECONCILIATION_WINDOW_MINUTES: i64 = 90;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SessionTotals {
    pub corp_ticks_count: u32,
    pub corp_ticks_isk: i64,
    pub telemetry_value_isk: i64,
    pub character_expenses_isk: i64,
    pub net_isk: i64,
    pub duration_seconds: i64,
    pub isk_per_hour: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PeriodTotals {
    pub telemetry_added: u64,
    pub sites_completed: u64,
    pub telemetry_remainder: u64,
    pub site_revenue_isk: i64,
    pub character_expenses_isk: i64,
}

pub fn calculate_session_totals(
    session: &IskHourSession,
    entries: &[WalletEntry],
) -> SessionTotals {
    let (Some(start), Some(stop)) = (session.started_at.as_ref(), session.stopped_at.as_ref()) else {
        return SessionTotals::default();
    };

    let mut payout_count: u32 = 0;
    let mut character_expenses: i64 = 0;

    for entry in entries {
        let Some(occurred_at) = entry.date.as_ref() else { continue };
        if occurred_at < start || occurred_at > stop {
            continue;
        }

        let reference = entry.reference_type.trim().to_ascii_lowercase();
        let owner_kind = entry.owner_kind.trim().to_ascii_lowercase();
        let source_type = entry.source_type.trim().to_ascii_lowercase();

        if owner_kind == "corporation"
            && source_type == "journal_division_1"
            && entry.wallet_division.unwrap_or(1) == 1
            && reference == "corporate_reward_payout"
        {
            payout_count = payout_count.saturating_add(1);
        }

        if owner_kind == "character"
            && source_type == "journal"
            && entry.amount_isk < 0
            && entry.is_operational_expense
            && reference != "corporation_tax"
        {
            character_expenses = character_expenses.saturating_add(entry.amount_isk.saturating_abs());
        }
    }

    let ticks_isk = i64::from(payout_count) * CORPORATE_PAYOUT_ISK;
    let telemetry_value = i64::from(session.telemetry_units) * TELEMETRY_UNIT_VALUE_ISK;
    let duration = (stop.clone() - start.clone()).num_seconds().max(1);
    let net = ticks_isk + telemetry_value - character_expenses;
    let hourly = ((net as f64) * 3600.0 / duration as f64).round() as i64;

    SessionTotals {
        corp_ticks_count: payout_count,
        corp_ticks_isk: ticks_isk,
        telemetry_value_isk: telemetry_value,
        character_expenses_isk: character_expenses,
        net_isk: net,
        duration_seconds: duration,
        isk_per_hour: hourly,
    }
}

pub fn apply_session_totals(session: &mut IskHourSession, totals: SessionTotals) {
    session.payout_isk = totals.corp_ticks_isk;
    session.expenses_isk = totals.character_expenses_isk;
    session.net_isk = totals.net_isk;
    session.isk_per_hour = totals.isk_per_hour as f64;
    session.reconciled_at = Some(Utc::now());
}

pub fn reconciliation_due(session: &IskHourSession, now: DateTime<Utc>) -> bool {
    let (Some(stopped), Some(next)) = (session.stopped_at.as_ref(), session.next_reconciliation_at.as_ref()) else {
        return false;
    };
    !session.reconciliation_complete
        && now >= next.clone()
        && now <= stopped.clone() + Duration::minutes(RECONCILIATION_WINDOW_MINUTES)
}

pub fn schedule_next_reconciliation(session: &mut IskHourSession, now: DateTime<Utc>) {
    let Some(stopped) = session.stopped_at.clone() else { return };
    let deadline = stopped + Duration::minutes(RECONCILIATION_WINDOW_MINUTES);
    session.reconciliation_deadline = Some(deadline);
    let next = now + Duration::minutes(RECONCILIATION_INTERVAL_MINUTES);
    if next <= deadline {
        session.next_reconciliation_at = Some(next);
        session.reconciliation_complete = false;
    } else {
        session.next_reconciliation_at = None;
        session.reconciliation_complete = true;
    }
}

pub fn stop_session(
    session: &mut IskHourSession,
    stopped_at: DateTime<Utc>,
    telemetry_units: u32,
) -> Result<(), &'static str> {
    if session.stopped_at.is_some() {
        return Err("session has already been stopped");
    }
    if session.started_at.is_none() {
        return Err("session has no start timestamp");
    }
    session.stopped_at = Some(stopped_at.clone());
    session.telemetry_units = telemetry_units;
    session.reconciliation_deadline =
        Some(stopped_at.clone() + Duration::minutes(RECONCILIATION_WINDOW_MINUTES));
    // Initial calculation is immediate; the first follow-up runs 15 minutes later.
    session.next_reconciliation_at =
        Some(stopped_at + Duration::minutes(RECONCILIATION_INTERVAL_MINUTES));
    session.reconciliation_complete = false;
    Ok(())
}

pub fn calculate_period_totals(
    telemetry_quantity_now: u64,
    telemetry_baseline: u64,
    entries: &[WalletEntry],
    period_start: DateTime<Utc>,
) -> PeriodTotals {
    let added = telemetry_quantity_now.saturating_sub(telemetry_baseline);
    let mut expenses = 0_i64;

    for entry in entries {
        let Some(occurred_at) = entry.date.as_ref() else { continue };
        if occurred_at < &period_start
            || entry.owner_kind.trim().eq_ignore_ascii_case("character") == false
            || entry.amount_isk >= 0
            || !entry.is_operational_expense
            || entry.reference_type.trim().eq_ignore_ascii_case("corporation_tax")
        {
            continue;
        }
        expenses = expenses.saturating_add(entry.amount_isk.saturating_abs());
    }

    let sites = added / u64::from(TELEMETRY_UNITS_PER_SITE);
    PeriodTotals {
        telemetry_added: added,
        sites_completed: sites,
        telemetry_remainder: added % u64::from(TELEMETRY_UNITS_PER_SITE),
        site_revenue_isk: (sites as i64) * SITE_REVENUE_ISK,
        character_expenses_isk: expenses,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn wallet(
        owner_kind: &str,
        source_type: &str,
        reference_type: &str,
        amount_isk: i64,
        operational: bool,
        at: DateTime<Utc>,
        division: Option<u8>,
    ) -> WalletEntry {
        WalletEntry {
            owner_kind: owner_kind.into(),
            source_type: source_type.into(),
            reference_type: reference_type.into(),
            amount_isk,
            is_operational_expense: operational,
            date: Some(at),
            wallet_division: division,
            ..WalletEntry::default()
        }
    }

    #[test]
    fn session_counts_division_one_ticks_telemetry_and_eligible_character_costs() {
        let start = Utc.with_ymd_and_hms(2026, 12, 18, 10, 0, 0).unwrap();
        let stop = start + Duration::hours(2);
        let mut session = IskHourSession {
            started_at: Some(start),
            stopped_at: Some(stop),
            telemetry_units: 60,
            ..IskHourSession::default()
        };
        let entries = vec![
            wallet("corporation", "journal_division_1", "corporate_reward_payout", 9_000_000, false, start, Some(1)),
            wallet("corporation", "journal_division_2", "corporate_reward_payout", 9_000_000, false, start, Some(2)),
            wallet("character", "journal", "market_transaction", -2_000_000, true, stop, None),
            wallet("character", "journal", "corporation_tax", -500_000, true, stop, None),
            wallet("character", "journal", "market_transaction", -800_000, false, stop, None),
        ];

        let totals = calculate_session_totals(&session, &entries);
        assert_eq!(totals.corp_ticks_count, 1);
        assert_eq!(totals.corp_ticks_isk, 9_000_000);
        assert_eq!(totals.telemetry_value_isk, 18_000_000);
        assert_eq!(totals.character_expenses_isk, 2_000_000);
        assert_eq!(totals.net_isk, 25_000_000);
        assert_eq!(totals.duration_seconds, 7200);
        assert_eq!(totals.isk_per_hour, 12_500_000);

        apply_session_totals(&mut session, totals);
        assert_eq!(session.net_isk, 25_000_000);
    }

    #[test]
    fn period_totals_use_incremental_telemetry_and_ignore_tax() {
        let start = Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap();
        let entries = vec![
            wallet("character", "journal", "market_transaction", -1_000_000, true, start, None),
            wallet("character", "journal", "corporation_tax", -250_000, true, start, None),
        ];
        let totals = calculate_period_totals(190, 70, &entries, start);
        assert_eq!(totals.telemetry_added, 120);
        assert_eq!(totals.sites_completed, 2);
        assert_eq!(totals.telemetry_remainder, 0);
        assert_eq!(totals.site_revenue_isk, 54_000_000);
        assert_eq!(totals.character_expenses_isk, 1_000_000);
    }

    #[test]
    fn stopped_session_reconciles_on_fifteen_minute_intervals_until_ninety_minutes() {
        let stopped = Utc.with_ymd_and_hms(2026, 12, 18, 12, 0, 0).unwrap();
        let mut session = IskHourSession {
            started_at: Some(stopped - Duration::hours(1)),
            ..IskHourSession::default()
        };
        stop_session(&mut session, stopped, 60).unwrap();
        assert!(!reconciliation_due(&session, stopped));
        assert!(reconciliation_due(&session, stopped + Duration::minutes(15)));
        schedule_next_reconciliation(&mut session, stopped + Duration::minutes(15));
        assert_eq!(session.next_reconciliation_at, Some(stopped + Duration::minutes(30)));
        schedule_next_reconciliation(&mut session, stopped + Duration::minutes(75));
        assert_eq!(session.next_reconciliation_at, None);
        assert!(session.reconciliation_complete);
    }
}

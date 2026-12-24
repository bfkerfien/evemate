use chrono::{DateTime, Duration, Utc};
use serde::Serialize;

use crate::models::{IskHourSession, WalletEntry};

pub const SITE_REVENUE_ISK: i64 = 27_000_000;
pub const TELEMETRY_TYPE_ID: u32 = 89_219;
pub const TELEMETRY_UNIT_VALUE_ISK: i64 = 300_000;
pub const TELEMETRY_UNITS_PER_SITE: u32 = 60;
pub const CORPORATE_PAYOUT_ISK: i64 = 9_000_000;
pub const RECONCILIATION_INTERVAL_MINUTES: i64 = 15;
pub const RECONCILIATION_WINDOW_MINUTES: i64 = 90;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub struct SessionTotals {
    pub corp_ticks_count: u32,
    pub corp_ticks_isk: i64,
    pub telemetry_value_isk: i64,
    pub character_expenses_isk: i64,
    pub net_isk: i64,
    pub duration_seconds: i64,
    pub isk_per_hour: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub struct PeriodTotals {
    pub telemetry_added: u64,
    pub sites_completed: u64,
    pub telemetry_remainder: u64,
    pub site_revenue_isk: i64,
    pub character_expenses_isk: i64,
}


#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AssetValuationLine {
    pub owner_id: u64,
    pub owner_kind: String,
    pub owner_name: String,
    pub item_id: i64,
    pub type_id: u32,
    pub type_name: String,
    pub quantity: i64,
    pub unit_price_isk: i64,
    pub price_available: bool,
    pub total_value_isk: i64,
    pub location_name: String,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct PochvenAssetTotals {
    pub character_assets_isk: i64,
    pub corporation_assets_isk: i64,
    pub grand_total_isk: i64,
    pub lines: Vec<AssetValuationLine>,
}



#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ShipPerformance {
    pub ship_type_id: Option<u32>,
    pub ship_name: String,
    pub session_count: u32,
    pub total_hours: f64,
    pub total_net_isk: i64,
    pub average_isk_per_hour: i64,
}

pub fn calculate_ship_performance(sessions: &[IskHourSession]) -> Vec<ShipPerformance> {
    use std::collections::HashMap;

    let mut totals: HashMap<(Option<u32>, String), (u32, i64, i64)> = HashMap::new();
    for session in sessions.iter().filter(|session| session.stopped_at.is_some()) {
        let (Some(start), Some(stop)) = (session.started_at.as_ref(), session.stopped_at.as_ref()) else {
            continue;
        };
        let seconds = (*stop - *start).num_seconds().max(0);
        if seconds == 0 {
            continue;
        }
        let key = (session.ship_type_id, session.ship_name.clone());
        let entry = totals.entry(key).or_insert((0, 0, 0));
        entry.0 = entry.0.saturating_add(1);
        entry.1 = entry.1.saturating_add(seconds);
        entry.2 = entry.2.saturating_add(session.net_isk);
    }

    let mut result: Vec<ShipPerformance> = totals
        .into_iter()
        .map(|((ship_type_id, ship_name), (session_count, total_seconds, total_net_isk))| {
            let total_hours = total_seconds as f64 / 3600.0;
            let average_isk_per_hour = if total_hours > 0.0 {
                (total_net_isk as f64 / total_hours).round() as i64
            } else {
                0
            };
            ShipPerformance {
                ship_type_id,
                ship_name,
                session_count,
                total_hours,
                total_net_isk,
                average_isk_per_hour,
            }
        })
        .collect();
    result.sort_by_key(|item| std::cmp::Reverse(item.average_isk_per_hour));
    result
}


pub const CHARACTER_WALLET_RESERVE_ISK: i64 = 90_000_000;

#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct PortfolioTotals {
    pub corporation_hangar6_assets_isk: i64,
    pub corporation_assets_isk: i64,
    pub character_assets_isk: i64,
    pub character_cash_isk: i64,
    pub corporation_cash_isk: i64,
    pub character_net_worth_isk: i64,
    pub grand_total_isk: i64,
}

pub fn calculate_portfolio_totals(
    assets: &[crate::models::AssetRecord],
    prices: &[crate::models::MarketPrice],
    wallet_entries: &[WalletEntry],
    tracked_character_ids: &[u64],
    corporation_id: Option<u64>,
) -> PortfolioTotals {
    use std::collections::HashMap;

    let buy_prices: HashMap<u32, i64> = prices
        .iter()
        .filter(|price| price.region_id == Some(10_000_002))
        .filter_map(|price| price.buy_price_isk.map(|value| (price.type_id, value.round() as i64)))
        .collect();
    let by_owner_item: HashMap<(String, u64, i64), &crate::models::AssetRecord> = assets
        .iter()
        .map(|asset| ((asset.owner_kind.clone(), asset.owner_id, asset.item_id), asset))
        .collect();

    let mut totals = PortfolioTotals::default();
    for asset in assets {
        if asset.quantity <= 0 {
            continue;
        }
        let unit_price = if asset.type_id == TELEMETRY_TYPE_ID {
            TELEMETRY_UNIT_VALUE_ISK
        } else {
            let Some(price) = buy_prices.get(&asset.type_id) else { continue };
            *price
        };
        let value = unit_price.saturating_mul(asset.quantity);

        if asset.owner_kind == "character" && tracked_character_ids.contains(&asset.owner_id) {
            totals.character_assets_isk = totals.character_assets_isk.saturating_add(value);
        } else if asset.owner_kind == "corporation"
            && corporation_id == Some(asset.owner_id)
        {
            totals.corporation_assets_isk = totals.corporation_assets_isk.saturating_add(value);
            if asset_has_ancestor_flag(asset, "CorpSAG6", &by_owner_item) {
                totals.corporation_hangar6_assets_isk =
                    totals.corporation_hangar6_assets_isk.saturating_add(value);
            }
        }
    }

    // Keep the latest balance independently for each character and each corporation division.
    let mut latest_balances: HashMap<(String, u64, u8), (DateTime<Utc>, i64)> = HashMap::new();
    for entry in wallet_entries.iter().filter(|entry| {
        (entry.owner_kind == "character" && tracked_character_ids.contains(&entry.owner_id))
            || (entry.owner_kind == "corporation" && corporation_id == Some(entry.owner_id))
    }) {
        let Some(date) = entry.date else { continue };
        let division = entry.wallet_division.unwrap_or(0);
        let key = (entry.owner_kind.clone(), entry.owner_id, division);
        let replace = latest_balances.get(&key).is_none_or(|(latest_date, _)| date >= *latest_date);
        if replace { latest_balances.insert(key, (date, entry.balance_isk)); }
    }
    for ((kind, _, _), (_, balance)) in latest_balances {
        if kind == "character" {
            totals.character_cash_isk = totals.character_cash_isk.saturating_add(balance);
        } else {
            totals.corporation_cash_isk = totals.corporation_cash_isk.saturating_add(balance);
        }
    }
    totals.character_net_worth_isk = totals.character_assets_isk.saturating_add(totals.character_cash_isk);
    totals.grand_total_isk = totals.character_net_worth_isk
        .saturating_add(totals.corporation_assets_isk)
        .saturating_add(totals.corporation_cash_isk);
    totals
}

fn asset_has_ancestor_flag(
    asset: &crate::models::AssetRecord,
    flag: &str,
    by_owner_item: &std::collections::HashMap<
        (String, u64, i64),
        &crate::models::AssetRecord,
    >,
) -> bool {
    use std::collections::HashSet;

    let mut current = asset;
    let mut visited = HashSet::new();
    for _ in 0..100 {
        if !visited.insert(current.item_id) {
            return false;
        }
        if current.location_flag.eq_ignore_ascii_case(flag) {
            return true;
        }
        let Some(parent_id) = current.parent_item_id else { return false };
        let key = (current.owner_kind.clone(), current.owner_id, parent_id);
        let Some(parent) = by_owner_item.get(&key) else { return false };
        current = *parent;
    }
    false
}

pub fn corporation_telemetry_quantity(
    assets: &[crate::models::AssetRecord],
    corporation_id: u64,
) -> u64 {
    use std::collections::{HashMap, HashSet};

    let by_item: HashMap<i64, &crate::models::AssetRecord> = assets
        .iter()
        .filter(|asset| asset.owner_kind == "corporation" && asset.owner_id == corporation_id)
        .map(|asset| (asset.item_id, asset))
        .collect();

    assets
        .iter()
        .filter(|asset| {
            asset.owner_kind == "corporation"
                && asset.owner_id == corporation_id
                && asset.type_id == TELEMETRY_TYPE_ID
        })
        .filter(|asset| {
            let mut current = *asset;
            let mut visited = HashSet::new();
            for _ in 0..100 {
                if !visited.insert(current.item_id) {
                    return false;
                }
                if current.location_flag.eq_ignore_ascii_case("CorpSAG3") {
                    return true;
                }
                let Some(parent_id) = current.parent_item_id else { return false };
                let Some(parent) = by_item.get(&parent_id) else { return false };
                current = *parent;
            }
            false
        })
        .map(|asset| asset.quantity.max(0) as u64)
        .sum()
}

pub fn calculate_pochven_asset_totals(
    assets: &[crate::models::AssetRecord],
    prices: &[crate::models::MarketPrice],
    tracked_character_ids: &[u64],
    corporation_id: Option<u64>,
) -> PochvenAssetTotals {
    use std::collections::{HashMap, HashSet};

    let buy_prices: HashMap<u32, i64> = prices
        .iter()
        .filter(|price| price.region_id == Some(10_000_002))
        .filter_map(|price| price.buy_price_isk.map(|value| (price.type_id, value.round() as i64)))
        .collect();

    let by_owner_item: HashMap<(String, u64, i64), &crate::models::AssetRecord> = assets
        .iter()
        .map(|asset| ((asset.owner_kind.clone(), asset.owner_id, asset.item_id), asset))
        .collect();

    let mut totals = PochvenAssetTotals::default();
    for asset in assets {
        let is_tracked_character = asset.owner_kind == "character"
            && tracked_character_ids.contains(&asset.owner_id);
        let is_tracked_corporation = asset.owner_kind == "corporation"
            && corporation_id == Some(asset.owner_id);
        if !is_tracked_character && !is_tracked_corporation {
            continue;
        }
        if asset.root_region_id != Some(10000070) {
            continue;
        }

        if is_tracked_corporation {
            let mut current = asset;
            let mut visited = HashSet::new();
            let mut excluded = false;
            for _ in 0..100 {
                if !visited.insert(current.item_id) {
                    excluded = true;
                    break;
                }
                if current.location_flag.eq_ignore_ascii_case("CorpSAG3") {
                    excluded = true;
                    break;
                }
                let Some(parent_id) = current.parent_item_id else { break };
                let key = (current.owner_kind.clone(), current.owner_id, parent_id);
                let Some(parent) = by_owner_item.get(&key) else { break };
                current = *parent;
            }
            if excluded {
                continue;
            }
        }

        if asset.quantity <= 0 {
            continue;
        }
        let (unit_price, price_available) = if asset.type_id == TELEMETRY_TYPE_ID {
            (TELEMETRY_UNIT_VALUE_ISK, true)
        } else if let Some(price) = buy_prices.get(&asset.type_id) {
            (*price, true)
        } else {
            (0, false)
        };

        let line_value = unit_price.saturating_mul(asset.quantity);
        if is_tracked_character {
            totals.character_assets_isk = totals.character_assets_isk.saturating_add(line_value);
        } else {
            totals.corporation_assets_isk = totals.corporation_assets_isk.saturating_add(line_value);
        }
        totals.lines.push(AssetValuationLine {
            owner_id: asset.owner_id,
            owner_kind: asset.owner_kind.clone(),
            owner_name: asset.owner_name.clone(),
            item_id: asset.item_id,
            type_id: asset.type_id,
            type_name: asset.type_name.clone(),
            quantity: asset.quantity,
            unit_price_isk: unit_price,
            price_available,
            total_value_isk: line_value,
            location_name: asset.root_location_name.clone(),
        });
    }

    totals.grand_total_isk = totals.character_assets_isk.saturating_add(totals.corporation_assets_isk);
    totals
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
            && occurred_at <= stop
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
    let duration = (*stop - *start).num_seconds().max(1);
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
    session.corp_ticks_count = totals.corp_ticks_count;
    session.payout_isk = totals.corp_ticks_isk;
    session.telemetry_value_isk = totals.telemetry_value_isk;
    session.expenses_isk = totals.character_expenses_isk;
    session.net_isk = totals.net_isk;
    session.duration_seconds = totals.duration_seconds;
    session.isk_per_hour = totals.isk_per_hour as f64;
    session.reconciled_at = Some(Utc::now());
}

pub fn reconciliation_due(session: &IskHourSession, now: DateTime<Utc>) -> bool {
    let (Some(stopped), Some(next)) = (session.stopped_at.as_ref(), session.next_reconciliation_at.as_ref()) else {
        return false;
    };
    !session.reconciliation_complete
        && now >= *next
        && now <= *stopped + Duration::minutes(RECONCILIATION_WINDOW_MINUTES)
}

pub fn schedule_next_reconciliation(session: &mut IskHourSession, now: DateTime<Utc>) {
    let Some(stopped) = session.stopped_at else { return };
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
    session.stopped_at = Some(stopped_at);
    session.telemetry_units = telemetry_units;
    session.reconciliation_deadline =
        Some(stopped_at + Duration::minutes(RECONCILIATION_WINDOW_MINUTES));
    // Match the website: initial totals are calculated at stop; refresh every 15 minutes for 90 minutes.
    session.next_reconciliation_at = Some(stopped_at + Duration::minutes(RECONCILIATION_INTERVAL_MINUTES));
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
        if *occurred_at < period_start
            || !entry.owner_kind.trim().eq_ignore_ascii_case("character")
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
    fn portfolio_summary_uses_corp_hangar_six_and_character_cash_reserve() {
        use crate::models::{AssetRecord, MarketPrice, WalletEntry};
        let assets = vec![
            AssetRecord {
                item_id: 1, owner_id: 10, owner_kind: "character".into(), type_id: 34,
                quantity: 100, ..AssetRecord::default()
            },
            AssetRecord {
                item_id: 2, owner_id: 20, owner_kind: "corporation".into(), type_id: 34,
                quantity: 50, location_flag: "CorpSAG6".into(), ..AssetRecord::default()
            },
            AssetRecord {
                item_id: 3, owner_id: 20, owner_kind: "corporation".into(), type_id: 34,
                quantity: 500, location_flag: "CorpSAG3".into(), ..AssetRecord::default()
            },
        ];
        let prices = vec![MarketPrice {
            type_id: 34, buy_price_isk: Some(5.0), region_id: Some(10_000_002),
            ..MarketPrice::default()
        }];
        let date = Utc.with_ymd_and_hms(2026, 12, 18, 12, 0, 0).unwrap();
        let wallets = vec![WalletEntry {
            owner_id: 10, owner_kind: "character".into(), date: Some(date),
            balance_isk: 100_000_000, ..WalletEntry::default()
        }];
        let totals = calculate_portfolio_totals(&assets, &prices, &wallets, &[10], Some(20));
        assert_eq!(totals.character_assets_isk, 500);
        assert_eq!(totals.corporation_hangar6_assets_isk, 250);
        assert_eq!(totals.character_cash_isk, 100_000_000);
        assert_eq!(totals.character_net_worth_isk, 100_000_500);
    }

    #[test]
    fn ship_performance_aggregates_hours_and_isk_per_hour() {
        let start = Utc.with_ymd_and_hms(2026, 12, 18, 10, 0, 0).unwrap();
        let sessions = vec![
            IskHourSession {
                ship_type_id: Some(587),
                ship_name: "Rattlesnake".into(),
                started_at: Some(start),
                stopped_at: Some(start + Duration::hours(2)),
                net_isk: 20_000_000,
                ..IskHourSession::default()
            },
            IskHourSession {
                ship_type_id: Some(587),
                ship_name: "Rattlesnake".into(),
                started_at: Some(start + Duration::hours(3)),
                stopped_at: Some(start + Duration::hours(4)),
                net_isk: 10_000_000,
                ..IskHourSession::default()
            },
            IskHourSession {
                ship_type_id: Some(621),
                ship_name: "Caracal".into(),
                started_at: Some(start),
                stopped_at: None,
                net_isk: 99_000_000,
                ..IskHourSession::default()
            },
        ];

        let performance = calculate_ship_performance(&sessions);
        assert_eq!(performance.len(), 1);
        assert_eq!(performance[0].ship_name, "Rattlesnake");
        assert_eq!(performance[0].session_count, 2);
        assert_eq!(performance[0].total_hours, 3.0);
        assert_eq!(performance[0].average_isk_per_hour, 10_000_000);
    }

    #[test]
    fn pochven_assets_use_jita_buy_and_exclude_corporation_hangar_three() {
        use crate::models::{AssetRecord, MarketPrice};

        let assets = vec![
            AssetRecord {
                item_id: 1, owner_id: 10, owner_kind: "character".into(), type_id: 34,
                type_name: "Tritanium".into(), quantity: 100, root_region_id: Some(10000070),
                root_location_name: "Pochven Station".into(), ..AssetRecord::default()
            },
            AssetRecord {
                item_id: 2, owner_id: 20, owner_kind: "corporation".into(), type_id: 34,
                type_name: "Tritanium".into(), quantity: 50, location_flag: "CorpSAG2".into(),
                root_region_id: Some(10000070), root_location_name: "Pochven Station".into(),
                ..AssetRecord::default()
            },
            AssetRecord {
                item_id: 3, owner_id: 20, owner_kind: "corporation".into(), type_id: 34,
                type_name: "Tritanium".into(), quantity: 500, location_flag: "CorpSAG3".into(),
                root_region_id: Some(10000070), root_location_name: "Pochven Station".into(),
                ..AssetRecord::default()
            },
            AssetRecord {
                item_id: 4, owner_id: 20, owner_kind: "corporation".into(), type_id: 89219,
                type_name: "CorpSAG3 telemetry".into(), quantity: 60, location_flag: "CorpSAG3".into(),
                root_region_id: Some(10000070), root_location_name: "Pochven Station".into(),
                ..AssetRecord::default()
            },
            AssetRecord {
                item_id: 5, owner_id: 99, owner_kind: "character".into(), type_id: 34,
                type_name: "Tritanium".into(), quantity: 999, root_region_id: Some(10000070),
                ..AssetRecord::default()
            },
            AssetRecord {
                item_id: 6, owner_id: 10, owner_kind: "character".into(), type_id: 34,
                type_name: "Tritanium".into(), quantity: 999, root_region_id: Some(10000002),
                ..AssetRecord::default()
            },
            AssetRecord {
                item_id: 7, owner_id: 10, owner_kind: "character".into(), type_id: 999,
                type_name: "Unpriced item".into(), quantity: 1, root_region_id: Some(10000070),
                ..AssetRecord::default()
            },
        ];
        let prices = vec![MarketPrice {
            type_id: 34,
            buy_price_isk: Some(5.0),
            region_id: Some(10_000_002),
            ..MarketPrice::default()
        }];

        let totals = calculate_pochven_asset_totals(&assets, &prices, &[10], Some(20));
        assert_eq!(totals.character_assets_isk, 500);
        assert_eq!(totals.corporation_assets_isk, 250);
        assert_eq!(totals.grand_total_isk, 750);
        assert_eq!(totals.lines.len(), 3);
        assert!(totals.lines.iter().any(|line| !line.price_available));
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
        for minute in [15, 30, 45, 60, 75] {
            let check_time = stopped + Duration::minutes(minute);
            assert!(reconciliation_due(&session, check_time));
            schedule_next_reconciliation(&mut session, check_time);
        }
        assert_eq!(session.next_reconciliation_at, Some(stopped + Duration::minutes(90)));
        assert!(reconciliation_due(&session, stopped + Duration::minutes(90)));
        schedule_next_reconciliation(&mut session, stopped + Duration::minutes(90));
        assert_eq!(session.next_reconciliation_at, None);
        assert!(session.reconciliation_complete);
    }
}

use chrono::{DateTime, Utc};
use std::{collections::HashMap, sync::Arc, time::Duration};
use thiserror::Error;
use tokio::time::{interval, MissedTickBehavior};

use crate::{
    AssetRecord, AppSettings, AppStorage, CorporationRecord, EsiAuthError, EsiClient, EsiError,
    EsiOAuthClient, EsiTokenSet, EsiTokenVault, MarketPrice, TypeMetadata, WorkerState,
    WalletEntry,
};

#[derive(Debug, Error)]
pub enum SyncError {
    #[error("storage error: {0}")]
    Storage(#[from] crate::StorageError),
    #[error("ESI request error: {0}")]
    Esi(#[from] EsiError),
    #[error("EVE SSO authentication error: {0}")]
    Auth(#[from] EsiAuthError),
    #[error("EVE SSO client ID is not configured")]
    MissingClientId,
    #[error("no corporation has been configured")]
    MissingCorporation,
}

#[derive(Debug, Clone, Default)]
pub struct SyncSummary {
    pub character_wallet_entries: usize,
    pub corporation_wallet_entries: usize,
    pub character_assets: usize,
    pub corporation_assets: usize,
}

pub struct EsiSyncService {
    storage: Arc<AppStorage>,
    oauth: EsiOAuthClient,
}

impl EsiSyncService {
    pub fn new(storage: Arc<AppStorage>) -> Result<Self, EsiAuthError> {
        Ok(Self {
            storage,
            oauth: EsiOAuthClient::new()?,
        })
    }

    pub async fn sync_finance_and_assets_once(&self) -> Result<SyncSummary, SyncError> {
        let settings: AppSettings = self.storage.read("settings.json")?;
        let client_id = settings.esi_client_id.as_deref().ok_or(SyncError::MissingClientId)?;
        let characters: Vec<crate::CharacterRecord> = self.storage.read("characters.json")?;
        let portfolio_characters: Vec<crate::PortfolioCharacterRecord> = self.storage.read("portfolio_characters.json")?;
        let portfolio_ids: Vec<u64> = portfolio_characters.iter().filter(|character| character.enabled).map(|character| character.character_id).collect();
        let corporation: Option<CorporationRecord> = self.storage.read("corporation.json")?;
        let portfolio_corporation_id = corporation.as_ref().map(|record| record.corporation_id);
        let mut wallet_entries: Vec<WalletEntry> = self.storage.read("wallet_entries.json")?;
        let mut assets: Vec<AssetRecord> = self.storage.read("assets.json")?;
        let mut summary = SyncSummary::default();
        let mut failures: Vec<String> = Vec::new();

        // Each owner and each data family is isolated. A missing wallet scope or
        // a journal outage must never prevent the asset endpoint from running.
        let mut sync_characters: Vec<crate::CharacterRecord> = characters;
        for character in portfolio_characters.into_iter().filter(|character| character.enabled) {
            if let Some(existing) = sync_characters.iter_mut().find(|existing| existing.character_id == character.character_id) {
                existing.enabled = true;
            } else {
                sync_characters.push(crate::CharacterRecord { character_id: character.character_id, name: character.name, enabled: true });
            }
        }
        for character in sync_characters.iter().filter(|character| character.enabled) {
            let tokens = match self.usable_token("character", character.character_id, client_id).await {
                Ok(tokens) => tokens,
                Err(error) => {
                    failures.push(format!("{} authentication: {error}", character.name));
                    continue;
                }
            };
            let mut esi = match EsiClient::new(&tokens.access_token, &settings.esi_user_agent) {
                Ok(esi) => esi,
                Err(error) => {
                    failures.push(format!("{} ESI client: {error}", character.name));
                    continue;
                }
            };

            let last_id = newest_source_id(&wallet_entries, character.character_id, "character", "journal");
            let journal_result = match esi.character_wallet_journal_since(character.character_id, last_id).await {
                Err(error) if is_unauthorized(&error) => {
                    match self.refresh_owner_client("character", character.character_id, client_id, &settings.esi_user_agent).await {
                        Ok(refreshed) => {
                            esi = refreshed;
                            esi.character_wallet_journal_since(character.character_id, last_id).await
                        }
                        Err(refresh_error) => Err(EsiError::InvalidResponse(refresh_error.to_string())),
                    }
                }
                result => result,
            };
            match journal_result {
                Ok(journal) => {
                    let mapped = EsiClient::map_wallet_journal(
                        &journal, character.character_id, "character", "journal", None,
                    );
                    summary.character_wallet_entries += mapped.len();
                    merge_wallet_entries(&mut wallet_entries, mapped);
                }
                Err(error) => failures.push(format!("{} wallet journal: {error}", character.name)),
            }

            let asset_result = match esi.character_assets(character.character_id).await {
                Err(error) if is_unauthorized(&error) => {
                    match self.refresh_owner_client("character", character.character_id, client_id, &settings.esi_user_agent).await {
                        Ok(refreshed) => {
                            esi = refreshed;
                            esi.character_assets(character.character_id).await
                        }
                        Err(refresh_error) => Err(EsiError::InvalidResponse(refresh_error.to_string())),
                    }
                }
                result => result,
            };
            match asset_result {
                Ok(remote_assets) => {
                    let mut mapped = EsiClient::map_assets(
                        &remote_assets, character.character_id, "character", Utc::now(),
                    );
                    for asset in &mut mapped {
                        asset.owner_name = character.name.clone();
                    }
                    // Metadata enrichment is optional; keep the raw ESI asset rows
                    // even if type or location lookups fail.
                    if let Err(error) = self.hydrate_asset_type_names(&esi, &mut mapped).await {
                        failures.push(format!("{} asset type enrichment: {error}", character.name));
                    }
                    match self.hydrate_asset_roots(&esi, &mut mapped).await {
                        Ok(unresolved) if unresolved > 0 => failures.push(format!(
                            "{}: {unresolved} asset rows still have no resolved root solar system/region; check ESI structure access and missing parent-container rows",
                            character.name
                        )),
                        Err(error) => failures.push(format!("{} asset location enrichment: {error}", character.name)),
                        _ => {}
                    }
                    // ESI can temporarily deny structure lookups or omit parent
                    // containers. Retain a previously resolved location for the same
                    // asset instead of making known Pochven assets disappear.
                    preserve_asset_root_metadata(&assets, &mut mapped, character.character_id, "character");
                    summary.character_assets += mapped.len();
                    replace_owner_assets(&mut assets, character.character_id, "character", mapped);
                }
                Err(error) => failures.push(format!("{} assets: {error}", character.name)),
            }
        }

        if let Some(corporation) = corporation.filter(|corp| corp.corporation_id > 0) {
            let tokens = match self.usable_token("corporation", corporation.corporation_id, client_id).await {
                Ok(tokens) => Some(tokens),
                Err(error) => {
                    failures.push(format!("{} corporation authentication: {error}", corporation.name));
                    None
                }
            };
            if let Some(tokens) = tokens {
                match EsiClient::new(&tokens.access_token, &settings.esi_user_agent) {
                    Ok(mut esi) => {
                        for division in 1_u8..=7 {
                            let source_type = format!("journal_division_{division}");
                            let last_id = newest_source_id(
                                &wallet_entries, corporation.corporation_id, "corporation", &source_type,
                            );
                            let journal_result = match esi.corporation_wallet_journal_since(corporation.corporation_id, division, last_id).await {
                                Err(error) if is_unauthorized(&error) => {
                                    match self.refresh_owner_client("corporation", corporation.corporation_id, client_id, &settings.esi_user_agent).await {
                                        Ok(refreshed) => {
                                            esi = refreshed;
                                            esi.corporation_wallet_journal_since(corporation.corporation_id, division, last_id).await
                                        }
                                        Err(refresh_error) => Err(EsiError::InvalidResponse(refresh_error.to_string())),
                                    }
                                }
                                result => result,
                            };
                            match journal_result {
                                Ok(journal) => {
                                    let mapped = EsiClient::map_wallet_journal(
                                        &journal, corporation.corporation_id, "corporation",
                                        &source_type, Some(division),
                                    );
                                    summary.corporation_wallet_entries += mapped.len();
                                    merge_wallet_entries(&mut wallet_entries, mapped);
                                }
                                Err(error) => failures.push(format!("{} wallet division {division}: {error}", corporation.name)),
                            }
                        }

                        let asset_result = match esi.corporation_assets(corporation.corporation_id).await {
                            Err(error) if is_unauthorized(&error) => {
                                match self.refresh_owner_client("corporation", corporation.corporation_id, client_id, &settings.esi_user_agent).await {
                                    Ok(refreshed) => {
                                        esi = refreshed;
                                        esi.corporation_assets(corporation.corporation_id).await
                                    }
                                    Err(refresh_error) => Err(EsiError::InvalidResponse(refresh_error.to_string())),
                                }
                            }
                            result => result,
                        };
                        match asset_result {
                            Ok(remote_assets) => {
                                let mut mapped = EsiClient::map_assets(
                                    &remote_assets, corporation.corporation_id, "corporation", Utc::now(),
                                );
                                for asset in &mut mapped {
                                    asset.owner_name = corporation.name.clone();
                                }
                                if let Err(error) = self.hydrate_asset_type_names(&esi, &mut mapped).await {
                                    failures.push(format!("{} asset type enrichment: {error}", corporation.name));
                                }
                                match self.hydrate_asset_roots(&esi, &mut mapped).await {
                                    Ok(unresolved) if unresolved > 0 => failures.push(format!(
                                        "{}: {unresolved} corporation asset rows still have no resolved root solar system/region; check ESI structure access and missing parent-container rows",
                                        corporation.name
                                    )),
                                    Err(error) => failures.push(format!("{} asset location enrichment: {error}", corporation.name)),
                                    _ => {}
                                }
                                preserve_asset_root_metadata(&assets, &mut mapped, corporation.corporation_id, "corporation");
                                summary.corporation_assets = mapped.len();
                                replace_owner_assets(&mut assets, corporation.corporation_id, "corporation", mapped);
                            }
                            Err(error) => failures.push(format!("{} assets: {error}", corporation.name)),
                        }
                    }
                    Err(error) => failures.push(format!("{} ESI client: {error}", corporation.name)),
                }
            }
        }

        // Persist every successful owner result even when another owner failed.
        self.storage.write("wallet_entries.json", &wallet_entries)?;
        self.storage.write("assets.json", &assets)?;
        // Keep the independent consolidated portfolio history current in the
        // background, even when the user does not open its dashboard.
        if !portfolio_ids.is_empty() {
            let prices: Vec<MarketPrice> = self.storage.read("market_prices.json")?;
            let totals = crate::calculate_portfolio_totals(&assets, &prices, &wallet_entries, &portfolio_ids, portfolio_corporation_id);
            let now = Utc::now();
            let today = now.date_naive().to_string();
            let mut snapshots: Vec<crate::DailyNetWorthSnapshot> = self.storage.read("portfolio_daily_net_worth.json")?;
            let snapshot = crate::DailyNetWorthSnapshot {
                date: today.clone(),
                total_isk: totals.grand_total_isk,
                character_assets_isk: totals.character_assets_isk,
                character_wallets_isk: totals.character_cash_isk,
                corporation_assets_isk: totals.corporation_assets_isk,
                corporation_wallets_isk: totals.corporation_cash_isk,
                recorded_at: Some(now),
            };
            if snapshots.last().is_some_and(|existing| existing.date == today) {
                *snapshots.last_mut().expect("last snapshot exists") = snapshot;
            } else {
                snapshots.push(snapshot);
            }
            self.storage.write("portfolio_daily_net_worth.json", &snapshots)?;
        }
        let error_text = if failures.is_empty() { None } else { Some(failures.join(" | ")) };
        record_worker_state(&self.storage, "finance_and_assets", Utc::now(), error_text)?;
        Ok(summary)
    }

    pub async fn refresh_market_prices_once(&self) -> Result<usize, SyncError> {
        let settings: AppSettings = self.storage.read("settings.json")?;
        let assets: Vec<AssetRecord> = self.storage.read("assets.json")?;
        let mut prices: Vec<MarketPrice> = self.storage.read("market_prices.json")?;
        // Jita regional market orders are public ESI endpoints; price refresh must not
        // require an SSO client ID or a connected character token.
        let esi = EsiClient::public(&settings.esi_user_agent)?;

        let mut type_ids: Vec<u32> = assets.iter().map(|asset| asset.type_id).collect();
        let pi_type_ids: Vec<u32> = self.storage.read("pi_market_type_ids.json").unwrap_or_default();
        type_ids.extend(pi_type_ids);
        type_ids.push(settings.telemetry_type_id);
        type_ids.sort_unstable();
        type_ids.dedup();

        let mut refreshed = 0;
        for type_id in type_ids {
            let quote = esi.jita_market_quote(type_id).await?;
            let type_name = assets
                .iter()
                .find(|asset| asset.type_id == type_id)
                .map(|asset| asset.type_name.clone())
                .unwrap_or_else(|| format!("Type {type_id}"));
            let price = MarketPrice {
                type_id,
                type_name,
                buy_price_isk: quote.best_buy_isk,
                sell_price_isk: quote.best_sell_isk,
                region_id: Some(quote.region_id),
                updated_at: Some(quote.fetched_at),
            };
            if let Some(existing) = prices.iter_mut().find(|existing| existing.type_id == type_id) {
                *existing = price;
            } else {
                prices.push(price);
            }
            refreshed += 1;
        }
        self.storage.write("market_prices.json", &prices)?;
        record_worker_state(&self.storage, "market_prices", Utc::now(), None)?;
        Ok(refreshed)
    }



    async fn hydrate_asset_type_names(
        &self,
        esi: &EsiClient,
        assets: &mut [AssetRecord],
    ) -> Result<(), SyncError> {
        let mut metadata: Vec<TypeMetadata> = self.storage.read("type_names.json")?;
        let known: std::collections::HashSet<u32> =
            metadata.iter().map(|item| item.type_id).collect();
        let missing: std::collections::BTreeSet<u32> = assets
            .iter()
            .map(|asset| asset.type_id)
            .filter(|type_id| !known.contains(type_id))
            .collect();

        for type_id in missing {
            if let Ok(info) = esi.universe_type_info(type_id).await {
                metadata.push(TypeMetadata {
                    type_id,
                    name: info.name,
                    volume_m3: info.volume,
                    updated_at: Some(Utc::now()),
                });
            }
        }

        let by_id: HashMap<u32, &TypeMetadata> =
            metadata.iter().map(|item| (item.type_id, item)).collect();
        for asset in assets {
            if let Some(info) = by_id.get(&asset.type_id) {
                asset.type_name = info.name.clone();
                asset.volume_m3 = info.volume_m3.unwrap_or_default();
            }
        }

        self.storage.write("type_names.json", &metadata)?;
        Ok(())
    }

    async fn hydrate_asset_roots(
        &self,
        esi: &EsiClient,
        assets: &mut [AssetRecord],
    ) -> Result<usize, SyncError> {
        let mut root_locations = std::collections::BTreeSet::new();
        for index in 0..assets.len() {
            if let Some(root) = resolve_root_location(index, assets) {
                root_locations.insert(root);
            }
        }

        let mut resolved: HashMap<(i64, String), (String, u64)> = HashMap::new();
        for (root_id, root_kind) in root_locations {
            let location = match root_kind.as_str() {
                "station" => match esi.universe_station_info(root_id as u64).await {
                    Ok(station) => Some((station.name, station.system_id)),
                    Err(_) => None,
                },
                "solar_system" => match esi.universe_system_info(root_id as u64).await {
                    Ok(system) => {
                        resolved.insert((root_id, root_kind.clone()), (system.name, system.region_id));
                        None
                    }
                    Err(_) => None,
                },
                _ => match esi.universe_structure_info(root_id as u64).await {
                    Ok(structure) => Some((structure.name, structure.solar_system_id)),
                    Err(_) => None,
                },
            };

            if let Some((name, system_id)) = location {
                if let Ok(system) = esi.universe_system_info(system_id).await {
                    resolved.insert((root_id, root_kind), (name, system.region_id));
                }
            }
        }

        for index in 0..assets.len() {
            if let Some((root_id, root_kind)) = resolve_root_location(index, assets) {
                if let Some((name, region_id)) = resolved.get(&(root_id, root_kind)) {
                    assets[index].root_location_id = Some(root_id);
                    assets[index].root_location_name = name.clone();
                    assets[index].root_region_id = Some(*region_id);
                }
            }
        }
        Ok(assets.iter().filter(|asset| asset.root_region_id.is_none()).count())
    }

    async fn refresh_owner_client(
        &self,
        owner_kind: &str,
        owner_id: u64,
        client_id: &str,
        user_agent: &str,
    ) -> Result<EsiClient, SyncError> {
        let token = EsiTokenVault::load(owner_kind, owner_id)?;
        let refreshed = self.oauth.refresh(client_id, &token.refresh_token).await?;
        self.oauth.verify_access_token(&refreshed.access_token, client_id).await?;
        EsiTokenVault::store(owner_kind, owner_id, &refreshed)?;
        Ok(EsiClient::new(&refreshed.access_token, user_agent)?)
    }

    async fn usable_token(
        &self,
        owner_kind: &str,
        owner_id: u64,
        client_id: &str,
    ) -> Result<EsiTokenSet, SyncError> {
        let token = EsiTokenVault::load(owner_kind, owner_id)?;
        if token.is_expired_or_near_expiry() {
            let refreshed = self.oauth.refresh(client_id, &token.refresh_token).await?;
            self.oauth
                .verify_access_token(&refreshed.access_token, client_id)
                .await?;
            EsiTokenVault::store(owner_kind, owner_id, &refreshed)?;
            Ok(refreshed)
        } else {
            Ok(token)
        }
    }


    fn credentials_ready(&self) -> bool {
        let Ok(settings) = self.storage.read::<AppSettings>("settings.json") else {
            return false;
        };
        if settings.esi_client_id.as_deref().is_none_or(str::is_empty) {
            return false;
        }
        let Ok(characters) = self.storage.read::<Vec<crate::CharacterRecord>>("characters.json") else {
            return false;
        };
        let any_character_connected = characters.iter()
            .filter(|character| character.enabled)
            .any(|character| EsiTokenVault::load("character", character.character_id).is_ok());
        let any_corporation_connected = self.storage
            .read::<Option<CorporationRecord>>("corporation.json")
            .ok()
            .flatten()
            .is_some_and(|corporation| {
                EsiTokenVault::load("corporation", corporation.corporation_id).is_ok()
            });
        // Let each owner sync independently; one missing token must not block
        // the other connected characters or corporation from background sync.
        any_character_connected || any_corporation_connected
    }

    pub async fn run_background_workers(self: Arc<Self>) {
        let finance_worker = {
            let service = Arc::clone(&self);
            tokio::spawn(async move {
                let mut timer = interval(Duration::from_secs(15 * 60));
                timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
                loop {
                    timer.tick().await;
                    if service.credentials_ready() {
                        if let Err(error) = service.sync_finance_and_assets_once().await {
                            let _ = record_worker_state(
                                &service.storage,
                                "finance_and_assets",
                                Utc::now(),
                                Some(error.to_string()),
                            );
                        }
                    }
                }
            })
        };

        let market_worker = {
            let service = Arc::clone(&self);
            tokio::spawn(async move {
                let mut timer = interval(Duration::from_secs(5 * 60));
                timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
                loop {
                    timer.tick().await;
                    if service.credentials_ready() {
                        if let Err(error) = service.refresh_market_prices_once().await {
                            let _ = record_worker_state(
                                &service.storage,
                                "market_prices",
                                Utc::now(),
                                Some(error.to_string()),
                            );
                        }
                    }
                }
            })
        };

        let _ = tokio::join!(finance_worker, market_worker);
    }
}


fn is_unauthorized(error: &EsiError) -> bool {
    matches!(error, EsiError::Http(request) if request.status().is_some_and(|status| status.as_u16() == 401))
}

fn resolve_root_location(index: usize, assets: &[AssetRecord]) -> Option<(i64, String)> {
    let asset = assets.get(index)?;
    let owner_id = asset.owner_id;
    let owner_kind = asset.owner_kind.as_str();
    let mut current = asset;
    let mut visited = std::collections::HashSet::new();

    for _ in 0..100 {
        if !visited.insert(current.item_id) {
            return None;
        }
        if current.location_type.eq_ignore_ascii_case("station") {
            return Some((current.location_id, "station".to_string()));
        }
        if current.location_type.eq_ignore_ascii_case("solar_system") {
            return Some((current.location_id, "solar_system".to_string()));
        }
        if current.location_type.eq_ignore_ascii_case("other")
            || current.location_type.eq_ignore_ascii_case("structure")
        {
            return Some((current.location_id, "structure".to_string()));
        }
        if !current.location_type.eq_ignore_ascii_case("item") {
            return None;
        }
        let parent_id = current.parent_item_id?;
        current = assets.iter().find(|candidate| {
            candidate.owner_id == owner_id
                && candidate.owner_kind == owner_kind
                && candidate.item_id == parent_id
        })?;
    }
    None
}

fn newest_source_id(
    entries: &[WalletEntry],
    owner_id: u64,
    owner_kind: &str,
    source_type: &str,
) -> Option<u64> {
    entries
        .iter()
        .filter(|entry| {
            entry.owner_id == owner_id
                && entry.owner_kind == owner_kind
                && entry.source_type == source_type
        })
        .filter_map(|entry| entry.source_id.as_deref()?.parse::<u64>().ok())
        .max()
}

fn merge_wallet_entries(existing: &mut Vec<WalletEntry>, incoming: Vec<WalletEntry>) {
    let mut by_id: HashMap<String, usize> = existing
        .iter()
        .enumerate()
        .map(|(index, entry)| (entry.id.clone(), index))
        .collect();

    for entry in incoming {
        if let Some(index) = by_id.get(&entry.id).copied() {
            existing[index] = entry;
        } else {
            let index = existing.len();
            by_id.insert(entry.id.clone(), index);
            existing.push(entry);
        }
    }

    existing.sort_by_key(|entry| entry.date);
}

fn preserve_asset_root_metadata(
    existing: &[AssetRecord],
    incoming: &mut [AssetRecord],
    owner_id: u64,
    owner_kind: &str,
) {
    let previous: HashMap<i64, &AssetRecord> = existing.iter()
        .filter(|asset| asset.owner_id == owner_id && asset.owner_kind == owner_kind)
        .map(|asset| (asset.item_id, asset))
        .collect();

    for asset in incoming {
        if asset.root_region_id.is_some() {
            continue;
        }
        if let Some(old) = previous.get(&asset.item_id) {
            if old.root_region_id.is_some() {
                asset.root_location_id = old.root_location_id;
                asset.root_location_name = old.root_location_name.clone();
                asset.root_region_id = old.root_region_id;
            }
        }
    }
}

fn replace_owner_assets(
    existing: &mut Vec<AssetRecord>,
    owner_id: u64,
    owner_kind: &str,
    incoming: Vec<AssetRecord>,
) {
    existing.retain(|asset| asset.owner_id != owner_id || asset.owner_kind != owner_kind);
    existing.extend(incoming);
}

fn record_worker_state(
    storage: &AppStorage,
    worker_name: &str,
    at: DateTime<Utc>,
    error: Option<String>,
) -> Result<(), crate::StorageError> {
    storage.update(
        "worker_state.json",
        Vec::<WorkerState>::new(),
        |states| {
            if let Some(state) = states.iter_mut().find(|state| state.worker_name == worker_name) {
                if error.is_none() {
                    state.last_success_at = Some(at);
                }
                state.last_error = error;
            } else {
                states.push(WorkerState {
                    worker_name: worker_name.to_string(),
                    last_success_at: if error.is_none() { Some(at) } else { None },
                    last_cursor: None,
                    last_error: error,
                });
            }
        },
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wallet_merge_is_idempotent() {
        let mut current = vec![WalletEntry {
            id: "c:1:j:10".into(),
            source_id: Some("10".into()),
            ..WalletEntry::default()
        }];
        let incoming = vec![
            WalletEntry {
                id: "c:1:j:10".into(),
                amount_isk: 100,
                ..WalletEntry::default()
            },
            WalletEntry {
                id: "c:1:j:11".into(),
                amount_isk: 200,
                ..WalletEntry::default()
            },
        ];

        merge_wallet_entries(&mut current, incoming);
        assert_eq!(current.len(), 2);
        assert_eq!(current[0].amount_isk, 100);
    }
}

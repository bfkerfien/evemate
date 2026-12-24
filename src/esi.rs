use chrono::{DateTime, Utc};
use reqwest::{header, Client, Response, StatusCode};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::time::Duration;
use thiserror::Error;
use tokio::time::sleep;

use crate::models::{AssetRecord, WalletEntry};

const ESI_BASE_URL: &str = "https://esi.evetech.net/latest";
const SDE_BASE_URL: &str = "https://sde.evetech.net/tranquility/latest";
const JITA_REGION_ID: u64 = 10_000_002;
const JITA_STATION_ID: u64 = 60_003_760;
const MAX_PAGES: u32 = 1_000;

#[derive(Debug, Error)]
pub enum EsiError {
    #[error("ESI HTTP request failed: {0}")]
    Http(#[from] reqwest::Error),
    #[error("ESI returned an invalid response: {0}")]
    InvalidResponse(String),
    #[error("ESI throttled the request too many times")]
    RateLimited,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct EsiWalletJournalEntry {
    pub id: u64,
    pub date: DateTime<Utc>,
    #[serde(rename = "ref_type")]
    pub reference_type: String,
    pub amount: Option<f64>,
    pub balance: Option<f64>,
    pub first_party_id: Option<u64>,
    pub second_party_id: Option<u64>,
    pub reason: Option<String>,
    pub description: Option<String>,
    pub context_id: Option<u64>,
    pub context_id_type: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct EsiAsset {
    pub item_id: u64,
    pub type_id: u32,
    pub quantity: i64,
    pub location_id: u64,
    pub location_type: Option<String>,
    pub location_flag: Option<String>,
    pub is_singleton: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct EsiTypeInfo {
    pub name: String,
    pub volume: Option<f64>,
    pub group_id: Option<u64>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct EsiCharacterInfo {
    pub name: String,
    pub corporation_id: u64,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct EsiStationInfo {
    pub name: String,
    pub system_id: u64,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct EsiStructureInfo {
    pub name: String,
    pub solar_system_id: u64,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct EsiSystemInfo {
    pub name: String,
    pub region_id: u64,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct EsiMarketOrder {
    pub order_id: u64,
    pub type_id: u32,
    pub location_id: u64,
    pub system_id: u64,
    pub price: f64,
    pub volume_remain: u64,
    pub is_buy_order: bool,
}

#[derive(Debug, Clone, Default)]
pub struct MarketQuote {
    pub type_id: u32,
    pub best_buy_isk: Option<f64>,
    pub best_sell_isk: Option<f64>,
    pub observed_orders: usize,
    pub region_id: u64,
    pub fetched_at: DateTime<Utc>,
}

#[derive(Clone)]
pub struct EsiClient {
    http: Client,
    base_url: String,
}

impl EsiClient {
    pub fn new(access_token: &str, user_agent: &str) -> Result<Self, EsiError> {
        Self::with_base_url(access_token, user_agent, ESI_BASE_URL)
    }

    /// Creates an unauthenticated ESI client for public endpoints such as regional market orders.
    pub fn public(user_agent: &str) -> Result<Self, EsiError> {
        if user_agent.trim().is_empty() {
            return Err(EsiError::InvalidResponse("a descriptive ESI User-Agent is required".into()));
        }
        let mut headers = header::HeaderMap::new();
        let agent = header::HeaderValue::from_str(user_agent)
            .map_err(|e| EsiError::InvalidResponse(e.to_string()))?;
        headers.insert(header::USER_AGENT, agent);
        headers.insert(header::ACCEPT, header::HeaderValue::from_static("application/json"));
        let http = Client::builder()
            .default_headers(headers)
            .timeout(Duration::from_secs(45))
            .build()?;
        Ok(Self { http, base_url: ESI_BASE_URL.trim_end_matches('/').to_string() })
    }

    pub fn with_base_url(
        access_token: &str,
        user_agent: &str,
        base_url: &str,
    ) -> Result<Self, EsiError> {
        if access_token.trim().is_empty() {
            return Err(EsiError::InvalidResponse("missing ESI access token".into()));
        }
        if user_agent.trim().is_empty() {
            return Err(EsiError::InvalidResponse("a descriptive ESI User-Agent is required".into()));
        }

        let mut headers = header::HeaderMap::new();
        let auth = header::HeaderValue::from_str(&format!("Bearer {access_token}"))
            .map_err(|e| EsiError::InvalidResponse(e.to_string()))?;
        let agent = header::HeaderValue::from_str(user_agent)
            .map_err(|e| EsiError::InvalidResponse(e.to_string()))?;
        headers.insert(header::AUTHORIZATION, auth);
        headers.insert(header::USER_AGENT, agent);
        headers.insert(header::ACCEPT, header::HeaderValue::from_static("application/json"));

        let http = Client::builder()
            .default_headers(headers)
            .timeout(Duration::from_secs(45))
            .build()?;

        Ok(Self {
            http,
            base_url: base_url.trim_end_matches('/').to_string(),
        })
    }

    pub async fn character_wallet_journal(
        &self,
        character_id: u64,
    ) -> Result<Vec<EsiWalletJournalEntry>, EsiError> {
        self.character_wallet_journal_since(character_id, None).await
    }

    pub async fn character_wallet_journal_since(
        &self,
        character_id: u64,
        last_known_id: Option<u64>,
    ) -> Result<Vec<EsiWalletJournalEntry>, EsiError> {
        self.get_journal_since(
            &format!("/characters/{character_id}/wallet/journal/"),
            last_known_id,
        )
        .await
    }

    pub async fn corporation_wallet_journal(
        &self,
        corporation_id: u64,
        division: u8,
    ) -> Result<Vec<EsiWalletJournalEntry>, EsiError> {
        if !(1..=7).contains(&division) {
            return Err(EsiError::InvalidResponse("corporation wallet division must be 1 through 7".into()));
        }
        self.corporation_wallet_journal_since(corporation_id, division, None).await
    }

    pub async fn corporation_wallet_journal_since(
        &self,
        corporation_id: u64,
        division: u8,
        last_known_id: Option<u64>,
    ) -> Result<Vec<EsiWalletJournalEntry>, EsiError> {
        if !(1..=7).contains(&division) {
            return Err(EsiError::InvalidResponse("corporation wallet division must be 1 through 7".into()));
        }
        self.get_journal_since(
            &format!("/corporations/{corporation_id}/wallets/{division}/journal/"),
            last_known_id,
        )
        .await
    }

    pub async fn character_assets(&self, character_id: u64) -> Result<Vec<EsiAsset>, EsiError> {
        self.get_pages(&format!("/characters/{character_id}/assets/"), &[])
            .await
    }

    pub async fn corporation_assets(
        &self,
        corporation_id: u64,
    ) -> Result<Vec<EsiAsset>, EsiError> {
        self.get_pages(&format!("/corporations/{corporation_id}/assets/"), &[])
            .await
    }

    /// Static universe data moved out of ESI; resolve item metadata through CCP SDE.
    pub async fn universe_type_info(&self, type_id: u32) -> Result<EsiTypeInfo, EsiError> {
        let record = self.get_sde_record("types", u64::from(type_id)).await?;
        let name = sde_localized_string(record.get("name")).unwrap_or_else(|| format!("Type {type_id}"));
        let volume = record.get("volume").and_then(serde_json::Value::as_f64);
        let group_id = record.get("groupID").or_else(|| record.get("group_id")).and_then(serde_json::Value::as_u64);
        Ok(EsiTypeInfo { name, volume, group_id })
    }

    pub async fn character_info(&self, character_id: u64) -> Result<EsiCharacterInfo, EsiError> {
        self.get_one(&format!("/characters/{character_id}/")).await
    }

    pub async fn universe_station_info(&self, station_id: u64) -> Result<EsiStationInfo, EsiError> {
        let record = self.get_sde_record("npcStations", station_id).await?;
        let system_id = record.get("solarSystemID").and_then(serde_json::Value::as_u64)
            .ok_or_else(|| EsiError::InvalidResponse(format!("SDE station {station_id} has no solarSystemID")))?;
        let name = self.universe_name(station_id).await.ok().flatten()
            .or_else(|| sde_localized_string(record.get("name")))
            .unwrap_or_else(|| format!("Station {station_id}"));
        Ok(EsiStationInfo { name, system_id })
    }

    /// The dynamic /universe/names endpoint remains available for resolving in-game labels.
    pub async fn universe_name(&self, item_id: u64) -> Result<Option<String>, EsiError> {
        let url = format!("{}/universe/names/", self.base_url);
        let response = self.http.post(url).json(&[item_id]).send().await?.error_for_status()?;
        let rows: Vec<serde_json::Value> = response.json().await?;
        Ok(rows.iter()
            .find(|row| row.get("id").and_then(serde_json::Value::as_u64) == Some(item_id))
            .and_then(|row| row.get("name").and_then(serde_json::Value::as_str))
            .map(str::to_string))
    }

    pub async fn universe_structure_info(&self, structure_id: u64) -> Result<EsiStructureInfo, EsiError> {
        self.get_one(&format!("/universe/structures/{structure_id}/")).await
    }

    pub async fn universe_system_info(&self, system_id: u64) -> Result<EsiSystemInfo, EsiError> {
        let record = self.get_sde_record("mapSolarSystems", system_id).await?;
        let name = sde_localized_string(record.get("name")).unwrap_or_else(|| format!("System {system_id}"));
        let region_id = record.get("regionID").and_then(serde_json::Value::as_u64)
            .ok_or_else(|| EsiError::InvalidResponse(format!("SDE system {system_id} has no regionID")))?;
        Ok(EsiSystemInfo { name, region_id })
    }

    /// Lists a character's PI colonies. Requires esi-planets.manage_planets.v1.
    pub async fn character_planets(&self, character_id: u64) -> Result<Vec<serde_json::Value>, EsiError> {
        self.get_pages(&format!("/characters/{character_id}/planets/"), &[]).await
    }

    /// Reads one colony's current ESI snapshot.
    pub async fn planet_detail(&self, character_id: u64, planet_id: u64) -> Result<serde_json::Value, EsiError> {
        self.get_one(&format!("/characters/{character_id}/planets/{planet_id}/")).await
    }

    pub async fn jita_market_quote(&self, type_id: u32) -> Result<MarketQuote, EsiError> {
        let orders: Vec<EsiMarketOrder> = self
            .get_pages(
                &format!("/markets/{JITA_REGION_ID}/orders/"),
                &[("order_type", "all".to_string()), ("type_id", type_id.to_string())],
            )
            .await?;

        let mut quote = MarketQuote {
            type_id,
            region_id: JITA_REGION_ID,
            fetched_at: Utc::now(),
            ..MarketQuote::default()
        };
        for order in &orders {
            if order.location_id != JITA_STATION_ID || order.volume_remain == 0 {
                continue;
            }
            quote.observed_orders += 1;
            if order.is_buy_order {
                quote.best_buy_isk = Some(
                    quote.best_buy_isk.map_or(order.price, |current| current.max(order.price)),
                );
            } else {
                quote.best_sell_isk = Some(
                    quote.best_sell_isk.map_or(order.price, |current| current.min(order.price)),
                );
            }
        }
        Ok(quote)
    }

    pub fn map_wallet_journal(
        entries: &[EsiWalletJournalEntry],
        owner_id: u64,
        owner_kind: &str,
        source_type: &str,
        wallet_division: Option<u8>,
    ) -> Vec<WalletEntry> {
        entries
            .iter()
            .map(|entry| WalletEntry {
                id: format!("{owner_kind}:{owner_id}:{source_type}:{}", entry.id),
                owner_id,
                owner_kind: owner_kind.to_string(),
                source_type: source_type.to_string(),
                wallet_division,
                date: Some(entry.date),
                amount_isk: entry.amount.unwrap_or_default().round() as i64,
                balance_isk: entry.balance.unwrap_or_default().round() as i64,
                reference_type: entry.reference_type.clone(),
                first_party_id: entry.first_party_id,
                second_party_id: entry.second_party_id,
                context_id: entry.context_id,
                context_id_type: entry.context_id_type.clone(),
                description: entry
                    .description
                    .clone()
                    .or_else(|| entry.reason.clone())
                    .unwrap_or_default(),
                is_operational_expense: owner_kind == "character"
                    && entry.amount.unwrap_or_default() < 0.0
                    && !entry.reference_type.eq_ignore_ascii_case("corporation_tax"),
                source_id: Some(entry.id.to_string()),
            })
            .collect()
    }

    pub fn map_assets(
        entries: &[EsiAsset],
        owner_id: u64,
        owner_kind: &str,
        updated_at: DateTime<Utc>,
    ) -> Vec<AssetRecord> {
        entries
            .iter()
            .map(|asset| AssetRecord {
                item_id: asset.item_id as i64,
                owner_id,
                owner_kind: owner_kind.to_string(),
                owner_name: String::new(),
                type_id: asset.type_id,
                type_name: format!("Type {}", asset.type_id),
                quantity: asset.quantity,
                location_id: asset.location_id as i64,
                parent_item_id: if asset.location_type.as_deref() == Some("item") {
                    Some(asset.location_id as i64)
                } else {
                    None
                },
                location_type: asset.location_type.clone().unwrap_or_default(),
                location_flag: asset.location_flag.clone().unwrap_or_default(),
                updated_at: Some(updated_at),
                ..AssetRecord::default()
            })
            .collect()
    }


    async fn get_journal_since(
        &self,
        path: &str,
        last_known_id: Option<u64>,
    ) -> Result<Vec<EsiWalletJournalEntry>, EsiError> {
        let url = format!("{}{}", self.base_url, path);
        let mut all = Vec::new();
        let mut expected_pages = None;

        for page in 1..=MAX_PAGES {
            let response = self.send_page(&url, &[], page).await?;
            let page_count = response
                .headers()
                .get("X-Pages")
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.parse::<u32>().ok())
                .unwrap_or(1);

            if page_count == 0 || page_count > MAX_PAGES {
                return Err(EsiError::InvalidResponse(format!("invalid X-Pages header: {page_count}")));
            }
            if expected_pages.is_some_and(|expected| expected != page_count) {
                return Err(EsiError::InvalidResponse("ESI journal pagination changed during sync".into()));
            }
            expected_pages = Some(page_count);

            let rows: Vec<EsiWalletJournalEntry> = response.json().await?;
            let overlap = rows.iter().any(|row| last_known_id.is_some_and(|known| row.id <= known));
            all.extend(rows.into_iter().filter(|row| last_known_id.is_none_or(|known| row.id > known)));

            if overlap || page >= page_count {
                return Ok(all);
            }
        }

        Err(EsiError::InvalidResponse("ESI journal pagination exceeded the safety limit".into()))
    }

    pub async fn sde_table_jsonl(&self, table: &str) -> Result<Vec<serde_json::Value>, EsiError> {
        if table != "planetSchematics" {
            return Err(EsiError::InvalidResponse("unsupported SDE table requested".into()));
        }
        let url = format!("{SDE_BASE_URL}/{table}.jsonl");
        let response = self.http.get(url).send().await?.error_for_status()?;
        let body = response.text().await?;
        body.lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| serde_json::from_str(line).map_err(|error| EsiError::InvalidResponse(error.to_string())))
            .collect()
    }

    async fn get_sde_record(&self, table: &str, id: u64) -> Result<serde_json::Value, EsiError> {
        let url = format!("{SDE_BASE_URL}/{table}/{id}.json");
        let response = self.http.get(url).send().await?.error_for_status()?;
        Ok(response.json().await?)
    }

    async fn get_one<T: DeserializeOwned>(&self, path: &str) -> Result<T, EsiError> {
        let url = format!("{}{}", self.base_url, path);
        Ok(self.http.get(url).send().await?.error_for_status()?.json().await?)
    }

    async fn get_pages<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<Vec<T>, EsiError> {
        let url = format!("{}{}", self.base_url, path);
        let mut all = Vec::new();
        let mut expected_pages = None;

        for page in 1..=MAX_PAGES {
            let response = self.send_page(&url, query, page).await?;
            let page_count = response
                .headers()
                .get("X-Pages")
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.parse::<u32>().ok())
                .unwrap_or(1);

            if page_count == 0 || page_count > MAX_PAGES {
                return Err(EsiError::InvalidResponse(format!(
                    "invalid X-Pages header: {page_count}"
                )));
            }
            if expected_pages.is_some_and(|expected| expected != page_count) {
                return Err(EsiError::InvalidResponse(
                    "ESI pagination changed while fetching a dataset".into(),
                ));
            }
            expected_pages = Some(page_count);

            let mut rows: Vec<T> = response.json().await?;
            all.append(&mut rows);
            if page >= page_count {
                return Ok(all);
            }
        }

        Err(EsiError::InvalidResponse("ESI pagination exceeded the safety limit".into()))
    }

    async fn send_page(
        &self,
        url: &str,
        query: &[(&str, String)],
        page: u32,
    ) -> Result<Response, EsiError> {
        for attempt in 0..4 {
            let response = self
                .http
                .get(url)
                .query(query)
                .query(&[("page", page)])
                .send()
                .await?;

            let status = response.status();
            if status == StatusCode::TOO_MANY_REQUESTS
                || status.as_u16() == 420
                || status.is_server_error()
            {
                if attempt == 3 {
                    return Err(EsiError::Http(response.error_for_status().unwrap_err()));
                }
                let wait_seconds = response
                    .headers()
                    .get("Retry-After")
                    .and_then(|value| value.to_str().ok())
                    .and_then(|value| value.parse::<u64>().ok())
                    .unwrap_or(1_u64 << attempt)
                    .min(30);
                sleep(Duration::from_secs(wait_seconds)).await;
                continue;
            }

            return Ok(response.error_for_status()?);
        }

        Err(EsiError::RateLimited)
    }
}

fn sde_localized_string(value: Option<&serde_json::Value>) -> Option<String> {
    let value = value?;
    value.as_str().map(str::to_string).or_else(|| {
        ["en", "en-us", "en-US"].iter()
            .find_map(|locale| value.get(*locale).and_then(serde_json::Value::as_str))
            .map(str::to_string)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn journal_mapping_marks_only_character_outflows_as_operational_expenses() {
        let entry = EsiWalletJournalEntry {
            id: 987,
            date: "2026-12-18T12:00:00Z".parse().unwrap(),
            reference_type: "market_transaction".into(),
            amount: Some(-1_250_000.0),
            balance: Some(10_000_000.0),
            first_party_id: None,
            second_party_id: None,
            reason: None,
            description: Some("Ship fitting".into()),
            context_id: None,
            context_id_type: None,
        };

        let mapped = EsiClient::map_wallet_journal(
            &[entry],
            123,
            "character",
            "journal",
            None,
        );
        assert_eq!(mapped[0].amount_isk, -1_250_000);
        assert!(mapped[0].is_operational_expense);
        assert_eq!(mapped[0].source_id.as_deref(), Some("987"));
    }
}

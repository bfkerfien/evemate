use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::HashMap, sync::Arc, time::Duration};
use thiserror::Error;

use crate::{AppSettings, AppStorage, EsiAuthError, EsiClient, EsiError, EsiOAuthClient, EsiTokenVault};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct PiInventoryItem {
    pub type_id: u32,
    pub type_name: String,
    pub quantity: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct PiPlanetSnapshot {
    pub character_id: u64,
    pub character_name: String,
    pub planet_id: u64,
    pub planet_name: String,
    pub solar_system_id: u64,
    pub solar_system_name: String,
    pub planet_type: String,
    pub upgrade_level: u8,
    pub num_pins: u32,
    pub synced_at: DateTime<Utc>,
    pub detail: Value,
    pub launchpad_inventory: Vec<PiInventoryItem>,
    pub esi_inventory: Vec<PiInventoryItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct PiSyncState {
    pub last_sync_at: Option<DateTime<Utc>>,
    pub last_error: Option<String>,
    pub character_errors: Vec<String>,
    pub planets_synced: usize,
}

#[derive(Debug, Error)]
pub enum PiError {
    #[error("storage error: {0}")]
    Storage(#[from] crate::StorageError),
    #[error("ESI error: {0}")]
    Esi(#[from] EsiError),
    #[error("SSO error: {0}")]
    Auth(#[from] EsiAuthError),
    #[error("EVE SSO Client ID is not configured")]
    MissingClientId,
}

pub struct PiService {
    storage: Arc<AppStorage>,
    oauth: EsiOAuthClient,
    sync_lock: tokio::sync::Mutex<()>,
}

impl PiService {
    pub fn new(storage: Arc<AppStorage>) -> Result<Self, EsiAuthError> {
        Ok(Self { storage, oauth: EsiOAuthClient::new()?, sync_lock: tokio::sync::Mutex::new(()) })
    }

    pub fn planets(&self) -> Result<Vec<PiPlanetSnapshot>, PiError> {
        Ok(self.storage.read("pi_planets.json").unwrap_or_default())
    }

    pub fn state(&self) -> Result<PiSyncState, PiError> {
        Ok(self.storage.read("pi_sync_state.json").unwrap_or_default())
    }

    pub async fn sync_once(&self) -> Result<usize, PiError> {
        // The background worker and manual Sync button share one token vault.
        // Serialize syncs so they cannot race refresh-token rotation or overwrite snapshots.
        let _sync_guard = self.sync_lock.lock().await;
        let settings: AppSettings = self.storage.read("settings.json")?;
        let client_id = settings.esi_client_id.as_deref().ok_or(PiError::MissingClientId)?;
        let mut characters: Vec<crate::CharacterRecord> = self.storage.read("pi_characters.json")?;
        // Existing installations start with their current finance characters in PI.
        // Thereafter PI's own list is independent and can grow to 15 without changing Potchven.
        if characters.is_empty() {
            characters = self.storage.read("characters.json")?;
        }
        let mut snapshots: Vec<PiPlanetSnapshot> = self.storage.read("pi_planets.json").unwrap_or_default();
        let configured_ids: std::collections::HashSet<u64> = characters.iter().map(|character| character.character_id).collect();
        snapshots.retain(|snapshot| configured_ids.contains(&snapshot.character_id));
        let mut errors = Vec::new();
        let mut system_names: HashMap<u64, String> = HashMap::new();
        let mut pin_groups: HashMap<u32, Option<u64>> = HashMap::new();
        let mut item_names: HashMap<u32, String> = HashMap::new();
        let tracked_characters: Vec<&crate::CharacterRecord> = characters.iter()
            .filter(|character| character.enabled && character.character_id > 0)
            .collect();

        for character in tracked_characters.iter().copied() {
            let result: Result<Vec<PiPlanetSnapshot>, PiError> = async {
                let mut tokens = EsiTokenVault::load("character", character.character_id)?;
                if tokens.is_expired_or_near_expiry() {
                    tokens = self.oauth.refresh(client_id, &tokens.refresh_token).await?;
                    let identity = self.oauth.verify_access_token(&tokens.access_token, client_id).await?;
                    if !identity.scopes.iter().any(|scope| scope == "esi-planets.manage_planets.v1") {
                        return Err(PiError::Auth(EsiAuthError::InvalidResponse(
                            format!("refreshed EVE SSO token is missing required PI scope esi-planets.manage_planets.v1; reconnect {} in Settings", character.name)
                        )));
                    }
                    EsiTokenVault::store("character", character.character_id, &tokens)?;
                }
                let identity = self.oauth.verify_access_token(&tokens.access_token, client_id).await?;
                if identity.character_id != character.character_id {
                    return Err(PiError::Auth(EsiAuthError::InvalidResponse(format!(
                        "stored EVE SSO token belongs to character {}, not {}; reconnect this character in Settings",
                        identity.character_id, character.character_id
                    ))));
                }
                if !identity.scopes.iter().any(|scope| scope == "esi-planets.manage_planets.v1") {
                    return Err(PiError::Auth(EsiAuthError::InvalidResponse(format!(
                        "{} is missing esi-planets.manage_planets.v1; reconnect this character in Settings and wait for EVE Mate's in-app connection confirmation",
                        character.name
                    ))));
                }
                let mut esi = EsiClient::new(&tokens.access_token, &settings.esi_user_agent)?;
                let colonies = match esi.character_planets(character.character_id).await {
                    Ok(colonies) => colonies,
                    Err(EsiError::Http(error)) if error.status().map(|status| status.as_u16()) == Some(401) => {
                        // ESI may reject a token before its locally recorded expiry. Refresh once,
                        // validate the PI permission, persist the rotated refresh token, and retry.
                        esi = self.refresh_pi_client(
                            client_id, character, &mut tokens, &settings.esi_user_agent
                        ).await?;
                        esi.character_planets(character.character_id).await?
                    }
                    Err(error) => return Err(PiError::Esi(error)),
                };
                let mut character_snapshots = Vec::new();
                for colony in colonies {
                    let Some(planet_id) = colony.get("planet_id").and_then(Value::as_u64) else { continue };
                    let detail = match esi.planet_detail(character.character_id, planet_id).await {
                        Ok(detail) => detail,
                        Err(EsiError::Http(error)) if error.status().map(|status| status.as_u16()) == Some(401) => {
                            // The colony-list endpoint and detail endpoint can reject tokens independently.
                            // Refresh the token and rebuild the client before retrying the detail request.
                            esi = self.refresh_pi_client(
                                client_id, character, &mut tokens, &settings.esi_user_agent
                            ).await?;
                            esi.planet_detail(character.character_id, planet_id).await?
                        }
                        Err(error) => return Err(PiError::Esi(error)),
                    };
                    let mut launchpad_inventory: HashMap<u32, u64> = HashMap::new();
                    let mut esi_inventory: HashMap<u32, u64> = HashMap::new();
                    if let Some(pins) = detail.get("pins").and_then(Value::as_array) {
                        for pin in pins {
                            let Some(pin_type_id) = pin.get("type_id").and_then(Value::as_u64).and_then(|id| u32::try_from(id).ok()) else { continue };
                            let contents = pin.get("contents").and_then(Value::as_array);
                            if let Some(contents) = contents {
                                for content in contents {
                                    let Some(type_id) = content.get("type_id").and_then(Value::as_u64).and_then(|id| u32::try_from(id).ok()) else { continue };
                                    let quantity = content.get("amount").and_then(Value::as_u64).unwrap_or_default();
                                    if quantity == 0 { continue; }
                                    *esi_inventory.entry(type_id).or_insert(0) += quantity;
                                    if let std::collections::hash_map::Entry::Vacant(entry) = item_names.entry(type_id) {
                                        if let Some(name) = esi.universe_type_info(type_id).await.ok().map(|info| info.name) { entry.insert(name); }
                                    }
                                }
                            }
                            let group_id = if let Some(group) = pin_groups.get(&pin_type_id) {
                                *group
                            } else {
                                let group = esi.universe_type_info(pin_type_id).await.ok().and_then(|info| info.group_id);
                                pin_groups.insert(pin_type_id, group);
                                group
                            };
                            // EVE's Spaceports group (1030) contains planetary launchpads.
                            if group_id != Some(1030) { continue; }
                            let Some(contents) = contents else { continue };
                            for content in contents {
                                let Some(type_id) = content.get("type_id").and_then(Value::as_u64).and_then(|id| u32::try_from(id).ok()) else { continue };
                                let quantity = content.get("amount").and_then(Value::as_u64).unwrap_or_default();
                                if quantity == 0 { continue; }
                                let stored = launchpad_inventory.entry(type_id).or_insert(0);
                                *stored = stored.saturating_add(quantity);
                                if let std::collections::hash_map::Entry::Vacant(entry) = item_names.entry(type_id) {
                                    let name = esi.universe_type_info(type_id).await.ok().map(|info| info.name);
                                    if let Some(name) = name {
                                        entry.insert(name);
                                    }
                                }
                            }
                        }
                    }
                    let launchpad_inventory = launchpad_inventory.into_iter().map(|(type_id, quantity)| {
                        PiInventoryItem { type_id, type_name: item_names.get(&type_id).cloned().unwrap_or_else(|| format!("Type {type_id}")), quantity }
                    }).collect();
                    let esi_inventory = esi_inventory.into_iter().map(|(type_id, quantity)| {
                        PiInventoryItem { type_id, type_name: item_names.get(&type_id).cloned().unwrap_or_else(|| format!("Type {type_id}")), quantity }
                    }).collect();
                    let solar_system_id = colony.get("solar_system_id").and_then(Value::as_u64).unwrap_or_default();
                    let solar_system_name = if let Some(name) = system_names.get(&solar_system_id) {
                        name.clone()
                    } else {
                        let name = esi.universe_name(solar_system_id).await.ok().flatten()
                            .unwrap_or_else(|| format!("System {solar_system_id}"));
                        system_names.insert(solar_system_id, name.clone());
                        name
                    };
                    let planet_name = esi.universe_name(planet_id).await.ok().flatten()
                        .unwrap_or_else(|| format!("{} Planet", colony.get("planet_type").and_then(Value::as_str).unwrap_or("Unknown")));
                    character_snapshots.push(PiPlanetSnapshot {
                        character_id: character.character_id,
                        character_name: character.name.clone(),
                        planet_id,
                        planet_name,
                        solar_system_id,
                        solar_system_name,
                        planet_type: colony.get("planet_type").and_then(Value::as_str).unwrap_or("Unknown").to_string(),
                        upgrade_level: colony.get("upgrade_level").and_then(Value::as_u64).unwrap_or_default() as u8,
                        num_pins: colony.get("num_pins").and_then(Value::as_u64).unwrap_or_default() as u32,
                        synced_at: Utc::now(),
                        detail,
                        launchpad_inventory,
                        esi_inventory,
                    });
                    tokio::time::sleep(Duration::from_millis(150)).await;
                }
                Ok(character_snapshots)
            }.await;

            match result {
                Ok(character_snapshots) => {
                    snapshots.retain(|snapshot| snapshot.character_id != character.character_id);
                    snapshots.extend(character_snapshots);
                }
                Err(error) => errors.push(format!("{} ({}): {}", character.name, character.character_id, error)),
            }
        }

        if tracked_characters.is_empty() {
            errors.push("No enabled PI characters are connected. Add and connect up to 15 characters in Settings.".into());
        }

        let count = snapshots.len();
        self.storage.write("pi_planets.json", &snapshots)?;
        self.storage.write("pi_sync_state.json", &PiSyncState {
            last_sync_at: Some(Utc::now()),
            last_error: if errors.is_empty() { None } else { Some(errors.join(" | ")) },
            character_errors: errors,
            planets_synced: count,
        })?;
        Ok(count)
    }

    async fn refresh_pi_client(
        &self,
        client_id: &str,
        character: &crate::CharacterRecord,
        tokens: &mut crate::EsiTokenSet,
        user_agent: &str,
    ) -> Result<EsiClient, PiError> {
        let refreshed = self.oauth.refresh(client_id, &tokens.refresh_token).await?;
        let identity = self.oauth.verify_access_token(&refreshed.access_token, client_id).await?;
        if identity.character_id != character.character_id {
            return Err(PiError::Auth(EsiAuthError::InvalidResponse(format!(
                "refreshed EVE SSO token belongs to character {}, not {}; reconnect this character in Settings",
                identity.character_id, character.character_id
            ))));
        }
        if !identity.scopes.iter().any(|scope| scope == "esi-planets.manage_planets.v1") {
            return Err(PiError::Auth(EsiAuthError::InvalidResponse(
                format!(
                    "EVE SSO token for {} does not contain esi-planets.manage_planets.v1; reconnect this character in Settings and wait for the in-app connection confirmation",
                    character.name
                )
            )));
        }
        EsiTokenVault::store("character", character.character_id, &refreshed)?;
        *tokens = refreshed;
        Ok(EsiClient::new(&tokens.access_token, user_agent)?)
    }

    pub async fn run_worker(self: Arc<Self>) {
        let mut timer = tokio::time::interval(Duration::from_secs(15 * 60));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            timer.tick().await;
            if let Err(error) = self.sync_once().await {
                let previous = self.state().unwrap_or_default();
                let _ = self.storage.write("pi_sync_state.json", &PiSyncState {
                    last_sync_at: previous.last_sync_at,
                    last_error: Some(error.to_string()),
                    character_errors: previous.character_errors,
                    planets_synced: previous.planets_synced,
                });
            }
        }
    }
}

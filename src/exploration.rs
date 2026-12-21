use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ExplorationSystem {
    pub system_id: u32,
    pub system_name: String,
    pub region: String,
    pub explored: bool,
    pub permanently_excluded: bool,
    pub last_scanned_at: Option<DateTime<Utc>>,
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ExplorationSignature {
    pub id: String,
    pub system_id: u32,
    pub signature_id: String,
    pub group_name: String,
    pub signature_type: String,
    pub name: String,
    pub strength: Option<f64>,
    pub wormhole_type: String,
    pub connection_system: String,
    pub notes: String,
    pub first_recorded_at: Option<DateTime<Utc>>,
    pub last_scanned_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CynoInfrastructure {
    pub system_id: u32,
    pub system_name: String,
    pub infrastructure_type: String,
    pub source: String,
}

pub const EXPLORATION_REGIONS: [&str; 4] = ["Branch", "Tenal", "Venal", "Geminate"];

pub fn toggle_explored(systems: &mut [ExplorationSystem], system_id: u32) -> bool {
    if let Some(system) = systems.iter_mut().find(|row| row.system_id == system_id) {
        system.explored = !system.explored;
        system.last_scanned_at = Some(Utc::now());
        true
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn toggles_explored_and_updates_scan_time() {
        let mut systems = vec![ExplorationSystem { system_id: 30000142, system_name: "Jita".into(), region: "The Forge".into(), ..Default::default() }];
        assert!(toggle_explored(&mut systems, 30000142));
        assert!(systems[0].explored);
        assert!(systems[0].last_scanned_at.is_some());
        assert!(!toggle_explored(&mut systems, 999));
    }
}

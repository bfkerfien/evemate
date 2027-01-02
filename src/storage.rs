use fs2::FileExt;
use serde::{de::DeserializeOwned, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};

// Windows file-lock operations can fail with ERROR_ACCESS_DENIED when several
// threads open and lock the same lock file concurrently. Serialize operations
// in-process; the per-file fs2 lock still protects against other processes.
static STORAGE_MUTEX: Mutex<()> = Mutex::new(());
use thiserror::Error;
use uuid::Uuid;

use crate::models::{
    AppSettings, AssetRecord, CharacterRecord, CorporationRecord, IskHourSession, MarketPrice, PiManualStock, PortfolioCharacterRecord,
    SiteEvent, TypeMetadata, WalletEntry, WorkerState,
};

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("application data directory could not be resolved")]
    DataDirectoryUnavailable,
    #[error("invalid data filename")]
    InvalidFileName,
}

pub struct AppStorage {
    root: PathBuf,
}

impl AppStorage {
    pub fn open_default() -> Result<Self, StorageError> {
        let dirs = directories::ProjectDirs::from("com", "EveMate", "EVE Mate")
            .ok_or(StorageError::DataDirectoryUnavailable)?;
        Self::open(dirs.data_local_dir())
    }

    pub fn open(root: impl AsRef<Path>) -> Result<Self, StorageError> {
        let root = root.as_ref().to_path_buf();
        fs::create_dir_all(root.join("data"))?;
        fs::create_dir_all(root.join("backups"))?;
        let store = Self { root };

        store.initialize_file("settings.json", &AppSettings::default())?;
        store.initialize_file("characters.json", &Vec::<CharacterRecord>::new())?;
        store.initialize_file("pi_characters.json", &Vec::<CharacterRecord>::new())?;
        store.initialize_file("portfolio_characters.json", &Vec::<PortfolioCharacterRecord>::new())?;
        store.initialize_file("portfolio_daily_net_worth.json", &Vec::<crate::DailyNetWorthSnapshot>::new())?;
        store.initialize_file("corporation.json", &Option::<CorporationRecord>::None)?;
        store.initialize_file("wallet_entries.json", &Vec::<WalletEntry>::new())?;
        store.initialize_file("site_events.json", &Vec::<SiteEvent>::new())?;
        store.initialize_file("assets.json", &Vec::<AssetRecord>::new())?;
        store.initialize_file("market_prices.json", &Vec::<MarketPrice>::new())?;
        store.initialize_file("type_names.json", &Vec::<TypeMetadata>::new())?;
        store.initialize_file("pi_selected_options.json", &Vec::<String>::new())?;
        store.initialize_file("pi_market_type_ids.json", &Vec::<u32>::new())?;
        store.initialize_file("pi_manual_stock.json", &Vec::<PiManualStock>::new())?;
        store.initialize_file("pi_sde_schematics.json", &Vec::<serde_json::Value>::new())?;
        store.initialize_file("pi_sde_cache_updated.json", &Option::<chrono::DateTime<chrono::Utc>>::None)?;
        store.initialize_file("isk_hour_sessions.json", &Vec::<IskHourSession>::new())?;
        store.initialize_file("worker_state.json", &Vec::<WorkerState>::new())?;
        store.initialize_file("exploration_systems.json", &Vec::<crate::exploration::ExplorationSystem>::new())?;
        store.initialize_file("exploration_signatures.json", &Vec::<crate::exploration::ExplorationSignature>::new())?;
        store.initialize_file("exploration_cyno.json", &Vec::<crate::exploration::CynoInfrastructure>::new())?;
        // Finance dashboard records a daily net-worth snapshot on first load.
        // Initialize the flatfile here so existing installs do not fail with NotFound.
        store.initialize_file("daily_net_worth.json", &Vec::<crate::DailyNetWorthSnapshot>::new())?;

        Ok(store)
    }

    pub fn data_dir(&self) -> PathBuf {
        self.root.join("data")
    }

    pub fn backups_dir(&self) -> PathBuf {
        self.root.join("backups")
    }

    pub fn read<T: DeserializeOwned>(&self, file_name: &str) -> Result<T, StorageError> {
        let _guard = STORAGE_MUTEX.lock().map_err(|_| std::io::Error::other("storage mutex poisoned"))?;
        let path = self.safe_data_path(file_name)?;
        let lock = self.lock_file(file_name)?;
        lock.lock_shared()?;

        let mut file = File::open(path)?;
        let mut contents = String::new();
        file.read_to_string(&mut contents)?;
        let value = serde_json::from_str(&contents)?;

        FileExt::unlock(&lock)?;
        Ok(value)
    }

    pub fn write<T: Serialize>(&self, file_name: &str, value: &T) -> Result<(), StorageError> {
        let _guard = STORAGE_MUTEX.lock().map_err(|_| std::io::Error::other("storage mutex poisoned"))?;
        let path = self.safe_data_path(file_name)?;
        let lock = self.lock_file(file_name)?;
        lock.lock_exclusive()?;
        self.write_locked(file_name, &path, value)?;
        FileExt::unlock(&lock)?;
        Ok(())
    }

    /// Atomically read-modify-write one JSON document under a single exclusive lock.
    /// This prevents two local workers from overwriting each other's updates.
    pub fn update<T, R, F>(
        &self,
        file_name: &str,
        default_value: T,
        operation: F,
    ) -> Result<R, StorageError>
    where
        T: DeserializeOwned + Serialize,
        F: FnOnce(&mut T) -> R,
    {
        let _guard = STORAGE_MUTEX.lock().map_err(|_| std::io::Error::other("storage mutex poisoned"))?;
        let path = self.safe_data_path(file_name)?;
        let lock = self.lock_file(file_name)?;
        lock.lock_exclusive()?;

        let mut value = if path.exists() {
            let mut file = File::open(&path)?;
            let mut contents = String::new();
            file.read_to_string(&mut contents)?;
            let value = serde_json::from_str(&contents)?;
            // Windows cannot replace a destination while this read handle is still open.
            drop(file);
            value
        } else {
            default_value
        };

        let result = operation(&mut value);
        self.write_locked(file_name, &path, &value)?;
        FileExt::unlock(&lock)?;
        Ok(result)
    }

    fn write_locked<T: Serialize>(
        &self,
        file_name: &str,
        path: &Path,
        value: &T,
    ) -> Result<(), StorageError> {
        if path.exists() {
            let backup_name = format!(
                "{}.{}.{}.bak",
                file_name,
                chrono::Utc::now().format("%Y%m%dT%H%M%S%.fZ"),
                Uuid::new_v4()
            );
            fs::copy(path, self.backups_dir().join(backup_name))?;
            self.prune_backups(file_name)?;
        }

        let bytes = serde_json::to_vec_pretty(value)?;
        let temp_path = self
            .data_dir()
            .join(format!(".{}.{}.tmp", file_name, Uuid::new_v4()));
        let mut temp_file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)?;
        temp_file.write_all(&bytes)?;
        temp_file.sync_all()?;
        drop(temp_file);

        replace_file(&temp_path, path)?;
        Ok(())
    }


    fn prune_backups(&self, file_name: &str) -> Result<(), StorageError> {
        let prefix = format!("{file_name}.");
        let mut backups: Vec<PathBuf> = fs::read_dir(self.backups_dir())?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with(&prefix) && name.ends_with(".bak"))
            })
            .collect();
        backups.sort();
        let excess = backups.len().saturating_sub(20);
        for old_backup in backups.into_iter().take(excess) {
            fs::remove_file(old_backup)?;
        }
        Ok(())
    }

    fn initialize_file<T: Serialize>(&self, file_name: &str, default_value: &T) -> Result<(), StorageError> {
        let path = self.safe_data_path(file_name)?;
        if !path.exists() {
            self.write(file_name, default_value)?;
        }
        Ok(())
    }

    fn safe_data_path(&self, file_name: &str) -> Result<PathBuf, StorageError> {
        let path = Path::new(file_name);
        if path.components().count() != 1 || path.file_name().and_then(|s| s.to_str()) != Some(file_name) {
            return Err(StorageError::InvalidFileName);
        }
        Ok(self.data_dir().join(path))
    }

    fn lock_file(&self, file_name: &str) -> Result<File, StorageError> {
        let lock_path = self.data_dir().join(format!("{}.lock", file_name));
        Ok(OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path)?)
    }
}

#[cfg(not(windows))]
fn replace_file(source: &Path, destination: &Path) -> Result<(), StorageError> {
    fs::rename(source, destination)?;
    Ok(())
}

#[cfg(windows)]
fn replace_file(source: &Path, destination: &Path) -> Result<(), StorageError> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };

    let source_w: Vec<u16> = source.as_os_str().encode_wide().chain(Some(0)).collect();
    let destination_w: Vec<u16> = destination.as_os_str().encode_wide().chain(Some(0)).collect();
    let ok = unsafe {
        MoveFileExW(
            source_w.as_ptr(),
            destination_w.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn initializes_json_store_and_round_trips_settings() {
        let dir = tempdir().unwrap();
        let store = AppStorage::open(dir.path()).unwrap();

        let mut settings: AppSettings = store.read("settings.json").unwrap();
        assert_eq!(settings.telemetry_type_id, 89_219);
        assert_eq!(settings.telemetry_units_per_site, 60);
        settings.market_refresh_seconds = 300;
        store.write("settings.json", &settings).unwrap();

        let reloaded: AppSettings = store.read("settings.json").unwrap();
        assert_eq!(reloaded.market_refresh_seconds, 300);
        assert!(store.data_dir().join("wallet_entries.json").exists());
        assert!(store.data_dir().join("daily_net_worth.json").exists());
    }


    #[test]
    fn concurrent_updates_do_not_lose_json_writes() {
        let dir = tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let mut threads = Vec::new();

        for _ in 0..6 {
            let root = root.clone();
            threads.push(std::thread::spawn(move || {
                let store = AppStorage::open(root).unwrap();
                for _ in 0..25 {
                    store.update("counter.json", 0_u64, |counter| {
                        *counter += 1;
                    }).unwrap();
                }
            }));
        }

        for thread in threads {
            thread.join().unwrap();
        }
        let store = AppStorage::open(dir.path()).unwrap();
        let count: u64 = store.read("counter.json").unwrap();
        assert_eq!(count, 150);
    }

    #[test]
    fn rejects_path_traversal() {
        let dir = tempdir().unwrap();
        let store = AppStorage::open(dir.path()).unwrap();
        assert!(matches!(store.read::<AppSettings>("../settings.json"), Err(StorageError::InvalidFileName)));
    }
}

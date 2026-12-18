use evemate::AppStorage;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let storage = AppStorage::open_default()?;
    println!("EVE Mate local data initialized.");
    println!("Data directory: {}", storage.data_dir().display());
    Ok(())
}

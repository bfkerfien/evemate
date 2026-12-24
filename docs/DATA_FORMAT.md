# Local JSON data format

EVE Mate stores its application data as separate JSON documents in the user's local application-data directory.

| File | Purpose |
| --- | --- |
| settings.json | Tracked EVE character/corporation IDs and finance configuration |
| characters.json | Tracked character metadata |
| corporation.json | Tracked corporation metadata |
| wallet_entries.json | Deduplicated character and corporation wallet journal entries |
| site_events.json | Site and telemetry accounting events |
| assets.json | Last synchronized asset snapshot |
| market_prices.json | Cached market prices |
| isk_hour_sessions.json | Ratting session records and reconciliation state |
| worker_state.json | ESI worker cursors, timestamps, and last error |

All files are UTF-8 JSON. The storage layer serializes writes under an OS file lock, writes to a temporary file in the same data directory, flushes it, and replaces the destination. Before replacing an existing file it copies the previous version to the backups directory.

ESI OAuth tokens must not be written into these JSON files. When OAuth is implemented, token secrets must be stored in the Windows Credential Manager (or the platform credential vault), with only non-secret identifiers in settings.

The initial schema is versioned with settings.schema_version. Future schema changes must include explicit migrations and must preserve a restorable backup before migration.

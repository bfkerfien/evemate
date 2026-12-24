# EVE Mate

EVE Mate is a standalone Windows desktop application for Potchven finance tracking. It is being built with Rust and Tauri, with local JSON flat-file storage.

It runs entirely as a local Windows application with JSON storage. ESI is accessed directly over HTTPS.

## Implemented foundation

- Tauri desktop shell and initial Overview, Finances, Pochven Assets, ISK per Hour, and Settings pages.
- EVE SSO Authorization Code + PKCE flow for tracked characters and the corporation.
- OAuth access and refresh tokens stored in the operating system credential vault (Windows Credential Manager on Windows), never in JSON files.
- ESI client for character/corporation wallet journals, assets, Jita market orders, character identity, station/system data, and EVE type metadata.
- Local sync workers: finance journals and assets every 15 minutes; Jita market prices every 5 minutes.
- Potchven finance calculations, session lifecycle, and a 15-minute reconciliation schedule through 90 minutes after a session stops.
- JSON storage with atomic replacement, file locks, backups, and locked read-modify-write updates.

This is an active development build. The desktop workflow, ESI scopes, Windows build, and finance results must pass CI and live ESI testing before the application is considered production-ready.

## Finance rules

- Track three finance characters and one corporation.
- CorpSAG3 telemetry item type: 89219.
- 60 telemetry units represent one site.
- Telemetry is valued at 300,000 ISK per unit (18,000,000 ISK per 60).
- One successful site is 27,000,000 ISK revenue.
- ISK/hour counts 9,000,000 ISK per matching Division 1 corporate reward payout.
- Character operational outflows are deducted; corporation tax is excluded.
- Pochven asset valuation includes the three tracked characters and corporation inventory in region 10000070, excludes corporation CorpSAG3 contents, uses Jita IV-4 station (region 10000002) buy orders, and values telemetry at 300,000 ISK per unit.

## Local data

JSON documents are stored in the user's operating-system application-data directory, separate from the executable and installation directory:

- `settings.json`
- `characters.json`
- `corporation.json`
- `wallet_entries.json`
- `site_events.json`
- `assets.json`
- `market_prices.json`
- `type_names.json`
- `isk_hour_sessions.json`
- `worker_state.json`

The storage layer writes a temporary file, flushes it, then atomically replaces the destination. Existing versions are backed up before replacement. Per-file locks protect concurrent readers and writers.

## EVE SSO setup

1. Register an EVE SSO application.
2. Add this exact redirect URI: `http://127.0.0.1:49152/callback`.
3. Register it as a native/desktop PKCE application and add the EVE SSO client ID in EVE Mate Settings.
4. Connect each of the three finance characters with character wallet and asset scopes. Structure-read is requested for player-owned structure valuation but is optional.
5. Save the corporation ID, then connect using a director character with corporation wallet and corporation asset scopes. Structure-read remains optional.

Tokens are kept in the platform credential vault, not in the JSON data directory. JWT signatures are checked against the JWKS URL published by EVE SSO metadata; the deprecated v1 verify endpoint is not used.

## Build

Install the stable Rust toolchain and the Tauri v2 Windows prerequisites, then:

```powershell
cargo test --all-targets
.\scripts\generate-icon.ps1
cargo check --manifest-path src-tauri/Cargo.toml
```

To run or package the desktop application locally, generate the Windows icon first, install the Tauri CLI v2, then use the Tauri dev/build commands from the `src-tauri` project. To build installable MSI and NSIS packages in GitHub, open Actions and run **Build EVE Mate Windows Installer**; the installers are published as a downloadable workflow artifact. Pushing a `v*` tag also triggers the packaging workflow.

## Security

Never put EVE SSO access tokens, refresh tokens, passwords, or client secrets in JSON settings or source control. EVE Mate stores OAuth tokens using the operating system credential vault.

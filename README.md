# EVE Mate

Standalone Windows EVE companion application. Built with Rust, with local JSON flat-file storage. No SeAT, Laravel, PHP, Docker, SQLite, or server-side database dependency. ESI is accessed over HTTPS.

## Current status

This repository currently contains the initial application and storage foundation. Finance calculations, ESI synchronization workers, and the desktop UI are not yet complete.

## Local data

JSON files are stored in the operating system application-data directory, separate from the executable and installation directory. The first version creates settings, character, corporation, wallet, site event, asset, market price, ISK/hour session, and worker-state files automatically.

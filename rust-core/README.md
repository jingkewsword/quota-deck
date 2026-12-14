# Quota Deck shared Rust core

Headless library for account and workspace identity, provider credentials and
authorization, quota refresh, and compatible JSONL history. The crate does not
own a window, renderer, or packaging workflow. Enable `providers` for network
services; parsers and history contracts are available independently.

Run the headless contract tests with `cargo test --locked --features providers`.
The Windows-specific checks use isolated synthetic fixtures. Use the existing Quota Deck data directory and JSONL format. The optional
Rust client has its own credential targets under io.github.moyf.quota-deck-rust.

## Shared model boundary

A host supplies its data directory, refresh interval and current time. Use
`providers::refresh` for scoped Codex/GLM data and `ExtraService` for explicitly
authorized custom sources. Only pass data for the current account to the models.
On Windows the updated clients elect one collector per profile. Other windows follow locally and retry the lock every 30 seconds. Older versions ignore this protocol and should be closed. See [the coordination contract](../quota-app/README.md#collection-and-read-only-following).

- [quota-model](../quota-model/) normalizes observations, validates history, and computes measured usage.
- [rust-forecast](../rust-forecast/) owns all estimates, including balance, depletion, backfill and rate guidance.
- [quota-app](../quota-app/) coordinates refresh, scoped sample collection and analysis for both desktops.
- Hosts own user interaction, timers, rendering and IPC. Raw history stays in Rust. The Codex reader considers up to 56 days for weekly learning, bounded by the final 64 MiB and 80,641 scoped rows. The on-disk format and seven-day quota window limit are unchanged.

## Compatibility and failure handling

- Resolve the login directory in order from `QUOTA_DECK_HOME_DIR/.codex`, `CODEX_HOME`, then `~/.codex`. An invalid override stops the read. Do not modify login files.
- Retry transient Codex usage failures at most twice within 20 seconds. Never retry 401/403. Observe a valid Retry-After cooldown for that login. Recheck membership before appending and before displaying a response. Identical Codex observations within 30 seconds are suppressed, while changed values are kept.
- Like Electron, allow up to 20 custom sources of at most 128 KiB each. An oversized declaration or a previous preview's 21–24 source file stays untouched. Reduce it to the supported size before use. Edits take a short OS file lock, recheck the original contents, and replace the file through a unique sibling.
- GLM uses GLM_API_KEY if supplied, otherwise the Windows credential store. Custom credentials require explicit target and address confirmation. Do not import an Electron key or a project .env file. Shared observations cannot authorize a new client.

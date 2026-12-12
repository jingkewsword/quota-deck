# Quota Deck shared Rust core

Headless library for account and workspace identity, provider credentials and
authorization, quota refresh, and compatible JSONL history. The crate does not
own a window, renderer, or packaging workflow. Enable `providers` for network
services; parsers and history contracts are available independently.

Run the headless contract tests with `cargo test --locked --features providers`.
The Windows-specific checks use isolated synthetic fixtures. The data directory,
credential targets, and JSONL format remain unchanged.

## Shared model boundary

A host supplies its data directory, refresh interval and current time. Use
`providers::refresh` for scoped Codex/GLM data and `ExtraService` for explicitly
authorized custom sources. Only pass data for the current account to the models.
Use one collector per profile. Switching hosts requires exiting the previous one.

- [quota-model](../quota-model/) normalizes observations, validates history, and computes measured usage.
- [rust-forecast](../rust-forecast/) owns all estimates, including balance, depletion, backfill and rate guidance.
- [quota-app](../quota-app/) coordinates refresh, scoped sample collection and analysis for both desktops.
- Hosts own user interaction, timers, rendering and IPC. Raw history stays in Rust.

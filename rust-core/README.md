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

- [quota-model](../quota-model/) handles validated runs, daily totals, measured rates,
  previous spans, supplier samples and balance projections. Long weekly histories
  use the latest day. Earlier estimates use 12 hours of history or at least four
  hours with distributed, sufficiently observed consumption.
- [rust-forecast](../rust-forecast/) computes the gold consumption guide only.
  It does not alter measured data or balance forecasts.
- Hosts own scheduling, UI state, rendering, packaging and IPC. None of these
  libraries requires either desktop framework. Keep the three lockfiles
  independently testable. Windows credential storage is platform-specific.

# Quota Deck shared Rust core

Headless library for account and workspace identity, provider credentials and
authorization, quota refresh, and compatible JSONL history. The crate does not
own a window, renderer, or packaging workflow. Enable `providers` for network
services; parsers and history contracts are available independently.

Run the headless contract tests with `cargo test --locked --features providers`.
The Windows-specific checks use isolated synthetic fixtures. The data directory,
credential targets, and JSONL format remain unchanged.

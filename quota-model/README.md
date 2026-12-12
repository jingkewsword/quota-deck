# Quota model

Pure Rust calculations shared by desktop clients: validated history segments,
measured consumption rates, daily totals, and current or previous 168-hour spans.
Calendar boundaries use a caller-supplied local date function. The crate does
not load credentials or history files, draw the UI, or depend on a consumption forecast engine.

`balance` computes the green balance projection and display-only backfill. `supplier` holds session-only samples by supplier and revision. `rate` computes measured consumption with 30-minute half-windows and a 20-minute centered time-weighted average. A gap splits the measured runs. Never insert backfilled points into the history.

Run independently from the repository root:

```text
cargo test --manifest-path quota-model/Cargo.toml --locked
```

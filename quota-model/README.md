# Quota model

Pure Rust calculations shared by desktop clients: validated history segments,
measured consumption rates, daily totals, and current or previous 168-hour spans.
Calendar boundaries use a caller-supplied local date function. The crate does
not load credentials or history files, draw the UI, or depend on a consumption forecast engine.

`observation` supplies typed observations, live windows and capabilities to both clients. `supplier` holds session-only samples by supplier and revision. `rate` computes measured consumption with 30-minute half-windows and a 20-minute centered time-weighted average. A gap splits the measured runs. Never insert backfilled points into the history.

Run independently from the repository root:

```text
cargo test --manifest-path quota-model/Cargo.toml --locked
```

The centered smoothing pass uses two cumulative trapezoid integrals, following
[Hanekit's update](https://github.com/Moyf/quota-deck/pull/14). The default is
20 minutes. A width of zero returns raw measured rates. Balance projections
expose the actual lookback in milliseconds for hover labels. The weekly
4/12/24-hour quality gates and five-hour continuity checks remain in effect.

# Quota model

Pure Rust calculations shared by the GPUI widget: validated history segments,
measured consumption rates, daily totals, and current or previous 168-hour spans.
Calendar boundaries use a caller-supplied local date function. The crate does
not load credentials or history files, draw the UI, or run forecast engines.

Run independently from the repository root:

```text
cargo test --manifest-path quota-model/Cargo.toml --locked
```

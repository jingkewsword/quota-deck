# Quota Deck forecast

Pure Rust consumption guidance shared by host applications. The caller supplies
already account-scoped samples, the current quota windows and time. The library
returns only the gold guide; it does not read files, handle credentials, make
requests or calculate the blue/green charts. Call `calculate_in` with an explicit
timezone when reproducing results; `calculate` uses the host's local timezone.
Tauri can call the same library through its own host bridge if desired.

Migration baseline: [old GPUI JS at b570dd6](https://github.com/jingkewsword/quota-deck/tree/b570dd60dee0a86aa9a2de7c3fe9c1df820ab120/gpui-desktop/forecast)
(port of the fork's four-mode Web forecast). Differential checks used synthetic
weekly and short windows, stable or changed plans, gaps/caps, weekday/weekend,
multi-day cadence and daylight-saving transitions in UTC, Asia/Singapore and
America/New_York. Compare reconstructed rate values, not normalization factors:
the view scales the gold guide together with the unchanged actual blue series.

```sh
cargo test --locked --manifest-path rust-forecast/Cargo.toml
```

# Quota Deck forecast

Pure Rust consumption guidance shared by host applications. The caller supplies
already account-scoped samples, the current quota windows and time. The library
computes balance, depletion, backfill, recommended rates and the four-mode guide.
It never writes inferred points into observations. Call `calculate_in` with an explicit
timezone when reproducing results; `calculate` uses the host's local timezone.
All desktop hosts can call the same API without a JavaScript runtime.

Migration baseline: [old GPUI JS at b570dd6](https://github.com/jingkewsword/quota-deck/tree/b570dd60dee0a86aa9a2de7c3fe9c1df820ab120/gpui-desktop/forecast)
(port of the fork's four-mode Web forecast). Differential checks used synthetic
weekly and short windows, stable or changed plans, gaps/caps, weekday/weekend,
multi-day cadence and daylight-saving transitions in UTC, Asia/Singapore and
America/New_York. Compare reconstructed rate values, not normalization factors:
the view scales the gold guide together with the unchanged actual blue series.

```sh
cargo test --locked --manifest-path rust-forecast/Cargo.toml
```

### Optional recency weighting

Adapted from [Hanekit's proposal](https://github.com/Moyf/quota-deck/pull/14)
at `fa8a265`. Set `WeightedOptions.enabled` when calling
`calculate_with_options` in complex mode. The default remains calendar-based.
The optional model groups observed intervals into local five-minute slots,
weights use and observation time equally with a three-day half-life, and
smooths across midnight with a circular Gaussian (90 minutes). It uses up
to 14 days by default. With less than a day of history or no usable decline
it spreads the budget evenly. Both projections integrate to the remaining
balance. No synthetic backfill enters the inputs.

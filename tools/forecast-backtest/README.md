# Local Codex quota backtest

Private analysis only. This standalone crate is outside the desktop build and has publishing disabled. From the repository root, run the synthetic example first. It needs no login or profile.

```powershell
cargo test --locked --manifest-path tools/forecast-backtest/Cargo.toml
cargo run --locked --manifest-path tools/forecast-backtest/Cargo.toml -- --demo
```

For your own history, run under the Windows account that created the profile. Replace both example paths. Pass file paths only. Never paste a token or key.

```powershell
cargo run --locked --manifest-path tools/forecast-backtest/Cargo.toml -- --profile 'D:\example\Quota Deck' --auth 'D:\example\codex\auth.json'
```

The profile directory must already contain `Local State`, `history-scope.enc` and `quota-history.jsonl`. The Windows Tauri default is `%LOCALAPPDATA%\io.github.moyf.quota-deck-rust\profile`. The tool uses the selected Codex login file to resolve workspace and member via the core library. Its read-only history reader unlocks the existing scope key and selects matching Codex rows from the last 56 days (at most 80,641 records from the last 64 MiB). No automatic profile discovery, provider requests, sampling, key creation or history writes. The executable prints aggregate JSON only. Keep the report private because it still describes usage. Cargo may populate build and dependency caches.

## Reading the results

Each report covers a single window ID and period. The first eligible sample in a cycle starts the replay. Subsequent starts are at least an hour apart. Empty balances are excluded. The allocation audit includes late starts even when a future observation is unavailable. An accuracy or adherence score requires the entire horizon to fit before reset. Each forecast sees only recorded rows through that start, using the current machine's local timezone and the [shared forecast engine](../../rust-forecast/README.md) with its default options. Recent routines and weekly patterns have less evidence at early starts.

For a weekly window the adaptive guide uses the nearest eligible credit expiry known at the start. An origin without a usable expiry uses the natural reset. Later credit records cannot change an earlier budget. `guidance.adaptive.creditTargets` counts matched starts with a credit deadline. `beyondCreditTarget` counts those whose measured endpoint fell after that deadline. These endpoints are skipped for the adaptive guide only. A measurement exactly at expiry uses the full projected budget. Compare the coverage counts before comparing modes.

- `origins` counts eligible starts. `matched` counts those with a later observation at or just after one hour for a five-hour window, or six hours for a weekly window. Allow at most one starting sample interval of delay, capped at five minutes. Score at the actual elapsed time. Reject changes in plan, period, reset time beyond one second, or any intervening balance increase. The reset tolerance applies to the origin and each adjacent pair. Weekly reports also include a separate `oneHour` view using the same forecasts.
- `balance.n` counts matches where the shared engine returned a forecast, including preliminary estimates. `maePp` is mean absolute remaining-balance error in percentage points. Positive `biasPp` means predicted balances ran high. Compare with `unchangedMaePp` on exactly the same starts, assuming the balance stayed flat. The demo has three forecasts, MAE 4 and unchanged MAE 20.
- `guidance` measures how closely actual spending followed each suggested budget. The tool integrates the displayed rate curve to the matched time. Positive `meanActualMinusBudgetPp` means spending exceeded the guide on average. `meanAbsoluteGapPp` ignores direction. These gaps measure adherence, not forecast accuracy or the benefit of following advice. Each mode includes its normal fallback behavior.
- `allocation` audits the adaptive guide independently of actual spend. It splits natural reset and credit deadlines, each with a separate urgent group when the engine applies deadline pressure. Check `missing`, `invalid` (malformed curves or wrong endpoints) and `maxAllocationErrorPp` (largest absolute difference between the engine's integrated budget and remaining quota). Peak and required mean rates are descriptive maxima in percentage points per hour. A very high rate can be intentional.
- `quality` splits matched outcomes by coverage. A gap longer than 1.5 times the recorded interval takes precedence over a binding five-hour cap. Only continuous, unconstrained outcomes with both advanced and adaptive budgets enter `paired`. The top-level guidance totals retain all matched outcomes for comparison with earlier runs.
- Compare routine use under `quality.paired.reset`. Its overlapping subsets include `first48h` of a weekly cycle, `flat` and `active` outcomes, and greedy `nonOverlapping` starts. Transitions (`stillFlat`, `resumed`, `continued`, `stopped`) require a continuous preceding hour in the same cycle. A flat balance can reflect rounding. It does not prove inactivity. Credit and urgent groups never enter these routine subsets.
- Check each `n` before comparing values. Missing estimates are excluded and empty averages are null. Sparse history, irregular sampling and the limited warm-up period can reduce coverage or favor active periods.

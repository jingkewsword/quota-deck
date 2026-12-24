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

## Synthetic weekly comparison

Run `cargo run --locked -- --weekly` from this directory. It needs no files or credentials. All starts are independent, in UTC, using default options. These are stress cases for comparing revisions. They do not measure real-world accuracy.

- `balanceHoldouts` compares the public balance extrapolation with the mean rate between the first and latest observed readings of the same cycle. Only the input through the origin is visible to either estimate. The adaptive budget curve is excluded. The public interface exposes no separate raw adaptive demand estimate.
- Five generated weeks cover two steady rates, daytime use, a two-day pause and late acceleration. Start every six hours while quota remains. Observe rounded-down percentages every 15 minutes, then repeat with 12-hour sampling, daytime only, the preceding 48 hours missing, or historical resets alternating by ±3 seconds. Always retain the current reading. Score against unrounded consumption capped at 100%, with exhaustion timed to the first full reading on the 15-minute grid.
- `missing` counts unavailable rates across all origins. `missingWhenExhausted` counts the subset that went on to exhaust. A measured zero rate is a prediction. Compare errors, false positives and misses only on `paired` origins with both estimates. Next-day MAE requires 24 hours left (`fullDayPairs`). ETA MAE requires both estimates and the outcome to reach exhaustion (`etaPairs`). Empty means are null.
- `adaptiveGuidance` measures the gold line separately. Compare the projected duration and next six hours of budget around 4, 8, 12 and 24 hours of uniform spend with dense history, a gap or reset jitter. The hourly arrays show allocated percentage points starting 4, 12, 36, 60, 76 and 148 hours ahead for eight weeks of regular habits, a recent schedule change, measured rest, missing nights and one atypical Thursday. `lastTwoWeeks` truncates that last history. `urgent` gives start, midpoint and end rates in points/hour with 8, 4 and 1 hour left.
- In the profile replay, `earlyReset` and `earlyCredit` group early-ending adaptive curves separately. The full budget applies from projected exhaustion through the target. Measurements past credit expiry are still excluded.

### Compare another checkout

From this directory, set `$root` to the candidate checkout (for example, a sibling checkout of `fix/weekly-lean`). Use a temporary manifest under ignored `target/` to point the same tool source at that checkout's crates. Verify the paths printed by Cargo before comparing outputs. This requires a compatible public API and dependency graph.

```powershell
$root = (Resolve-Path ../../../weekly-lean).Path.Replace('\','/')
$dir = (New-Item -ItemType Directory -Path ("target/weekly-" + [guid]::NewGuid().ToString('N'))).FullName
$manifest = Join-Path $dir Cargo.toml
Copy-Item -LiteralPath Cargo.lock -Destination $dir
$text = (Get-Content -Raw Cargo.toml).Replace('../../', "$root/") + "`n[[bin]]`nname = 'forecast-backtest'`npath = '../../src/main.rs'`n"
[IO.File]::WriteAllText($manifest, $text, [Text.UTF8Encoding]::new($false))
cargo tree --locked --manifest-path $manifest --depth 1
cargo test --locked --manifest-path $manifest
cargo run --locked --manifest-path $manifest -- --weekly
```

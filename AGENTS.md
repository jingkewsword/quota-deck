# Quota Deck

Tauri is the released desktop client on Windows and macOS. See [the client guide](tauri-desktop/README.md) for setup and packaging. Electron is maintained separately and shares some UI sources with Tauri.

## Where to make changes

- Before changing providers, read [README.md](README.md), [data and privacy](docs/data-and-privacy.md) and the [legacy JSON examples](examples/README.md).
- Use `rust-core` for provider requests, normalization, authorization and account-scoped history. Use `quota-app` for refresh scheduling, sampling and snapshot reuse.
- Keep observed usage and cycle boundaries in `quota-model`, estimates and guidance in `rust-forecast`. Never write predictions or display backfills to history.
- Use `tauri-desktop/src/` for native windows, commands and presentation data. `tauri-desktop/prepare.mjs` adapts shared pages from `desktop/` and combines them with `tauri-desktop/web/`. Edit these sources and regenerate `tauri-desktop/dist/`. Check the adapter when changing shared markup or renderer code.
- Validate shared preferences in `desktop/preferences.cjs`. Reuse theme colors from `desktop/quota.css`. Keep Tauri-specific controls, styles and bridge code in `tauri-desktop/web/`.
- During drags, handle `pointermove`, `pointerup` and `pointercancel` on `window`. Pointer capture can fail or be lost while the button is held. Do not end a drag on `lostpointercapture` alone.

## Data and credentials

- Use synthetic fixtures for tests and demos. Normal startup connects to real providers. Never ship local configuration, auth files, tokens, API captures or logs.
- Store app-managed API keys in the OS credential store. Never return stored secrets to a webview, log them or put them in fixtures. Preserve target review before authorizing a custom provider. A connection test must not record usage.

## Verification

Choose checks for the code and behavior affected. Run each command from the directory shown.

| Change | Directory | Check |
| --- | --- | --- |
| Tauri UI, bridge or shared renderer | `tauri-desktop/` | `node --test "web/*.test.cjs"` |
| Tauri native code or command interface | `tauri-desktop/` | `node prepare.mjs` then `cargo test --locked --bin quota-deck-tauri` |
| Provider or application services | `rust-core/` or `quota-app/` | `cargo test --locked --features providers` |
| Usage or forecast calculations | `quota-model/` or `rust-forecast/` | `cargo test --locked` |

The bridge test runs `prepare.mjs` and checks the generated renderer. For changes to native window behavior, verify the affected interaction on the target OS. A startup smoke test alone cannot verify dragging, focus or layout.

## Legacy Electron

- `src/quota.cjs` handles Electron provider requests. Keep credentials in the main process and send only display data to the renderer.
- From the repository root, use `pnpm test` for the JavaScript suites in `test/`, including shared helpers. Run `pnpm test:desktop` for changes that affect Electron behavior. Tauri-only and Rust-only changes do not require Electron.
- Electron smoke scripts are embedded in template strings in `desktop/main.cjs`. Avoid nested backticks. The launcher syntax-checks scripts before startup and defaults to a 90-second smoke timeout.

# Quota Deck

- Read `README.md` and `examples/README.md` before changing provider integrations.
- Use synthetic fixtures for tests and demos. Never ship local configuration, auth files, tokens, API captures, or logs.
- Keep Electron as the default desktop release. The Windows GPUI preview builds independently. Check both implementations when changing provider semantics, account isolation or history formats. Record intentional differences in [the parity checklist](docs/quota-deck-gpui-parity.md).

## Electron

- Fetch and normalize provider data in `src/quota.cjs`. Keep credentials in the main process and send only display data to the renderer.
- Validate user preferences in `desktop/preferences.cjs`. Keep theme colors in `desktop/quota.css` so cards, controls, and tooltips stay consistent.
- Run `pnpm test` and `pnpm test:desktop` after functional changes. Windows is the primary verification target.
- Do not rely on `setPointerCapture` for drag gestures: measured in this app, capture requested on pointerdown usually never takes effect and can be lost while the button is still held. Never treat `lostpointercapture` as the end of a drag; listen for `pointermove` / `pointerup` / `pointercancel` on `window`.
- Test scripts injected into the page live inside backtick template strings in `desktop/main.cjs`; do not nest backtick template strings in them. The launcher compile-checks scripts before starting Electron, and `--smoke-test` is stopped after 90 s.

## Rust and GPUI

- Keep provider I/O, credentials, account scoping and history in `rust-core`. Keep measured usage in `quota-model` and the gold guide in `rust-forecast`. The Windows host owns display, input, preferences and balance projections.
- Run the affected crate's locked tests from the repository root with `cargo test --locked --manifest-path <crate>/Cargo.toml`. Add `--features providers` for `rust-core`. Each crate has its own lockfile. Check consumers when dependencies change.
- For UI changes, use the Windows debug build with `--fixture-test` and verify the affected interactions. CI's short `--smoke-test` checks startup. Record any outstanding manual checks. See [Windows build and test commands](gpui-desktop/README.md).

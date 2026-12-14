# Quota Deck

- Read `README.md` and `examples/README.md` before changing provider integrations.
- Fetch and normalize provider data in `src/quota.cjs`. Keep credentials in the main process and send only display data to the renderer.
- Use synthetic fixtures for tests and demos. Never ship local configuration, auth files, tokens, API captures, or logs.
- Validate user preferences in `desktop/preferences.cjs`. Keep theme colors in `desktop/quota.css` so cards, controls, and tooltips stay consistent.
- Run `pnpm test` and `pnpm test:desktop` after functional changes. Windows is the primary verification target.
- Do not rely on `setPointerCapture` for drag gestures: measured in this app, capture requested on pointerdown usually never takes effect and can be lost while the button is still held. Never treat `lostpointercapture` as the end of a drag; listen for `pointermove` / `pointerup` / `pointercancel` on `window`.
- Test scripts injected into the page live inside backtick template strings in `desktop/main.cjs`; do not nest backtick template strings in them. The launcher compile-checks scripts before starting Electron, and `--smoke-test` is stopped after 90 s.

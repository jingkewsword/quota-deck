# Quota application service

The two hosts own timers, connection policy, cancellation and window lifetime.
With the providers feature, refresh::builtin returns display data and a separate
Dataset scoped to that response. refresh::all also queries approved sources,
four at a time. A single-source refresh uses refresh::custom. Never send the
Dataset to a webview. Replace it on account changes, refresh or disconnect.

## Adding a supplier

1. For a compatible HTTPS GET response, start with the [configuration examples](../examples/README.md).
   The Rust contract is [custom_source::parse and Source::map](../rust-core/src/custom_source.rs).
   Validate a synthetic response offline. The Rust clients require target review
   and approval in ExtraService. Editing display flags cannot grant network access.
2. Pass the approved source metadata and successful result to Suppliers::record
   once per refresh. Keep one Suppliers per profile and remove revoked sources.
   Its in-memory history is scoped by source ID and configuration revision.
3. Check Source::capabilities in quota-model/src/observation.rs. Missing time
   bounds mean display only. A valid custom window supports measured charts,
   backfill and flat guidance. Codex also supports historical comparisons,
   daily totals, green projection and adaptive guidance. GLM keeps its token
   meter and detail view. A custom window named primary_window is still custom.
4. For other transports or authentication, add a reviewed adapter to rust-core.
   Do not expose arbitrary code or credentials through the JSON mapping.

## Calculation lifetime

Analyze a dataset on a worker after refresh, changes to calculation settings or
a clock tick. Each span lazily builds its measured runs and totals once. Only
the most recent smoothing setting is retained per span. Projections read the
original observations. A hover, resize or repaint needs no analysis call.
Run cargo test --locked --features providers in this directory.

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

## Collection and read-only following

On Windows the first connected host holds a handle to `quota-collector.lock` in the profile. Rust denies sharing, Electron also requires its own single-instance lock. A busy handle means follow locally. A permissions error stops queries. Followers retry every 30 seconds or on refresh. At disconnect Rust keeps the handle alive through pending requests. Process exit, including a crash, releases it. Never delete lock files or steal the role from a slow process.

Codex stays in scoped JSONL. Followers must match both user and workspace and recheck identity after the read. They do not initialize a key. For GLM and custom meters, the leader publishes a bounded display-only frame in memory. The user profile's quota-follow-v1 contains 64 random hex characters. The first half identifies a local Windows pipe and the second half is the 32-byte ASCII proof sent before receiving a single newline-terminated JSON frame. A reader acknowledges with a dot. Only trust the local user's private profile. A stale token has no authority over the lock.

Frame v1 contains v, minutes, glm and extra indexed by visible provider ID. Each extra entry carries the SHA-256 of compact recursively sorted configuration JSON and the provider sample. The receiver rebuilds labels locally. Only successful, recent readings are eligible. Do not copy free-form custom details, raw responses, credentials, endpoint URLs or account identifiers. Keep the original timestamp and interval. Repeated polls must not add samples. When changing roles clear per-session custom history. The Electron adapter is maintained separately from these crates. Old binaries do not participate.

### Taking over a scheduled refresh

Only a successful live sample advances `quota-last-poll-v1`. The optional UTF-8 JSON marker contains only `{"v":1,"at":<Unix milliseconds>,"minutes":<1..60>}`. A scheduled follower that wins the real file lock may hold it until the previous interval expires. A manual refresh bypasses the delay but never the lock. A cold start, corrupt or missing marker, future timestamp or expired interval does not delay polling. An inherited frame keeps its original timestamp and is never published as new data. The new collector uses its own credentials.

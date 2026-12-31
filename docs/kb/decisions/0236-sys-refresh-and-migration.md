# 0236 — Explicit Sys refresh, attachment and runtime migration

Supersedes [ADR 0172](0172-independent-sys-init.md) and the generated-file merge
policy. Retain its separation between installing packages and delivering startup code.

## Decision

Use `sys enable` and `sys disable` for individual settings and integrations.
`sys list` distinguishes safe installation detection, receipt intent and loader
health. Both item detail routes share the same targeted observation. Show only
attributable, safe phase changes. Treat the entire diff context as private unless
the loader or generated PATH syntax is verified. Check all managed claims together,
then defer privileged changes without removing their claims. A detached disable
only changes intent. Bootstrap gates profile work on successful items matching
the current shell. Empty refreshes skip account work only after excluding existing
ownership, orphaned entries, scripts and applicable startup content.

[ADR 0237](0237-retire-sys-managed-file.md) limits historical files to inspection,
receipt-bound removal and recovery. Only a missing file without a backup permits
receipt-only removal. Otherwise the exact managed file must be back in place.
An upgrade that preserves local edits counts each preservation separately from failures.

`sys refresh` can establish the first attachment or reattach after
[detach](0234-macos-login-profile-owner.md). Compose each nonempty phase from
current sources. Replace changed generated files directly. Preserve personal startup
bytes outside managed blocks. Do not create an empty profile.

Untargeted update and upgrade consider the profile only with matching ownership and
live attachment evidence. Revalidate that condition before applying the reviewed
upgrade. Never infer attachment from intent. Keep targeted operations local.
Use live managed planning for both checks and writes. Failed observations require
attention. Compare only isolated blocks for startup previews and suppress unsafe
content. Filter administrator changes before confirmation, including removal of
previously privileged resources and changes in privilege declarations.

Runtime schema 3 ends support for editing generated scripts. Migrate an owned
profile once during `state migrate`. Preserve divergent or unbased originals,
reuse verified copies on retry, publish at the existing path and verify delivery
before deleting baselines. Leave conflict material in place. Commit the schema
last. Missing runtime configuration with matching ownership requires migration.
Report verified backups before publishing so a later interruption cannot hide them.
The managed manifest has its own schema. Downgrade requires matching runtime,
presets, startup files and recovery evidence.

## Consequences

An interrupted delivery can require another review. Account ownership survives
until cleanup succeeds. The existing journals retain their narrower recovery
scope. Never promote a receipt, a failed observation or a diff to write approval.

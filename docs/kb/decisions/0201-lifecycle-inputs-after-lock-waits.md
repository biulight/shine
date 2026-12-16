# 0201 — Recheck lifecycle inputs after lock waits

**Status** Accepted for Shine 3.0 stage 4.1 (F11)

## Decision

A prepared runtime can regenerate the approved Plan even after an editor has changed
the source or the user has revoked trust. Extend the [configuration check](0190-user-management-and-lifecycle-inputs.md)
with an independent observation before dispatch and under the domain locks.
Compare the lifecycle preset digest, source roots and layers, [managed Git binding](0196-implicit-code-and-managed-overlay-trust.md)
and persistent grants to the inputs of the validated runtime. Never replace those inputs.
Development grants can survive edits across operations. The approval for this operation
still binds the reviewed bytes. One-time grants remain separate from the trust store.

Use one cached lifecycle digest for planning, analysis evidence, recovery plans that
bind preset content, and fresh checks. It covers effective files under
`app/<category>/`, `shell/<category>/` and `sys/<os>/`, including helpers, executable
intent and source layer. Classification follows the logical path. A category can
deliver a file named `shine.env.toml` or `app-manifest.toml`. A checkout can also
contain a project or runtime outside those trees. Binding those files as preset
code rejected project edits and invalidated later domains on Shine's own commits.
Keep the [complete snapshot digest](0176-preset-snapshot-storage.md) available separately.
The user overlay Env remains a configuration input regardless of its location.

Keep the [existing lock order](0105-app-lifecycle-and-persistent-operation-locks.md).
Before a new transaction, repeat the full check after a contended privileged lock.
Hosts without contention information assume a wait. Check private file inputs after
locking the paths, before decryption. An invalidated approval stays invalid even if
the executor collects per-file failures. Keep commit, rollback and cleanup available
for work that already started. Recovery retains its own Plan and missing-root policy.

## Cost and limits

Each full check enumerates the selected roots once, including any overlay. Native
runtime capture enters only App, Shell and Sys trees. It checks loose files at
possible category or domain paths for conflicts across layers without opening
their contents. This keeps unrelated unreadable projects out of capture. Preserve
portable separator collision checks and the full reader for validation and migration.
Upgrade compatibility checks use the lifecycle reader with the same selection,
missing-root and mirror ownership rules as before, including after a pull.
Check the source identity on both sides of the read. For a bound mirror each side
uses local Git queries for the worktree, Git directory, binding, origin and commit.
An embedded-only source needs no tree read. Uncontended file transactions reuse the
domain observation and recheck configuration files, resolved directories, pending
switches and persistent grants. No check reruns preset analysis or obtains another lock.

All preset categories remain in scope, along with the existing Plan grant list.
Receipt and host observations keep their existing selection rules. External edits
after the last observation remain possible. There is no cross-domain rollback.

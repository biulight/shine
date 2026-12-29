# 0101 — Preflight and roll back reported proxy installation failures

- **Status**: Accepted. [ADR 0211](0211-proxy-launcher-ownership.md) replaces the marker check.
  [ADR 0212](0212-proxy-mutation-and-recovery.md) extends rollback to both removal paths.
- **Date**: 2026-10-09
- **Evidence**: `cli/src/env/proxy.rs`

## Context

Proxy installation wrote launchers and rules before reading its manifest. Invalid manifest state
therefore returned failure after enabling the proxy. Windows launcher sets also need one failure
boundary across all companions and persistent inputs.

## Decision

Prepare the complete file set and capture regular-file preimages before mutation. Parse rules and
manifest from those same bytes, retaining comment-preserving rule rendering. Existing launchers
must pass the ownership marker check. Recheck each file before writing; use private atomic temporary
files and apply the intended Unix mode. On a reported write error, restore touched files in reverse
order, including a replacement that became visible before synchronization failed. Restore previous
bytes and modes or remove a newly created file only if the current state still matches this
installation's expected content/mode states. Preserve concurrent edits and report rollback failure.

In 2.x, even project installs shared the user's launcher and manifest. In 3.0
[installation](0218-proxy-publication.md) is user-only. Install and uninstall acquire
`proxy-lifecycle.lock` before the [runtime configuration lock](0223-runtime-configuration-lock.md).
Uninstall captures all launcher preimages after locking, rechecks the set
before rule changes, and verifies each preimage again before deletion. Changed/new paths are
preserved and reported. This does not promise an atomic compare-and-delete against noncooperating
writers in the final filesystem interval.

## Consequences

- Malformed or conflicting state fails before writing any installation file.
- Fault injection tests cover each launcher/rule/manifest write before and after visible replacement.
- Rollback state lives only in memory; process termination and noncooperating filesystem races are
  outside this guarantee. Empty parent directories may remain after failed installation.
- Proxy installation remains a CLI user-state operation; this adds no Preset trust or lifecycle
  approval authority and does not change uninstall semantics.

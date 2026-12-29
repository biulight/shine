# 0211 — Verify proxy launchers against the previous installation

**Status** Accepted for Shine 3.0 stage 6A.2 (F02)

## Decision

Replace the marker check in [ADR 0101](0101-proxy-install-failure-rollback.md).
Before reinstallation, ordinary removal or self removal, use the current manifest's
exact command and absolute target to reconstruct the installed launchers. The newly
selected target cannot establish ownership of existing files. Reject overlapping
Windows names, including collisions with companions of historical suffixed commands.

Resolve aliases of the selected runtime root. Its `bin` entry must be absent or a
direct directory. Reject links and Windows junctions there, even if the contents
match. Two runtimes with the same command and target can have identical legacy
launchers. Check each resolved launcher parent against this directory. If an existing
directory's spelling differs, require matching directory identities without following
links. A missing directory still requires the exact planned path. Retain the declared
paths for destination rechecks.

Historical manifests have no format field. All surviving members must match one
generation. Reconstruct the earlier templates from before `97186645` without a
runtime argument, including literal percent signs in CMD. The subsequent templates
bind the runtime and double percent signs in CMD. Verify exact bytes, single-link
regular files and Unix launcher mode `0755`. An unrecorded or changed member
blocks the whole operation for that command.

Missing launchers can be recreated or their records removed explicitly, even when
the old target is gone. Without a receipt or any launcher, ordinary uninstall can
still remove a user rule. Self removal only inventories recorded commands.
Pass-through requires the complete runtime-bound set. Include historical
receipts in listing even outside the project that installed the wrapper.
Check the same launcher set before reporting legacy pass-through or a
disabled installation. An unbound template needs explicit reinstallation
even when the user switch is off. Neither inspection nor
execution repairs an installation or grants [automatic injection](0200-automatic-injection-during-migration.md).

## Limits

[ADR 0212](0212-proxy-mutation-and-recovery.md) covers per-file rechecks and reported failures.
This decision adds no crash recovery or atomicity against external editors.

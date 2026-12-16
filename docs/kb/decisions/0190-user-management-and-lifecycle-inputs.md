# 0190 — User management and lifecycle configuration inputs

**Status** Accepted for Shine 3.0 stage 2

[ADR 0201](0201-lifecycle-inputs-after-lock-waits.md) extends the check to source and
trust observations. [ADR 0202](0202-first-action-upgrade-batch.md) defines when a batch
must recheck all reviewed domains.

## Decision

Select the runtime before project discovery for self installation and upgrade, Trust listing
and revocation, recovery and global proxy management. Preserve historical project
`self_install_dest` even when it matches a recorded copy. Keep the receipt checks in
[ADR 0165](0165-self-uninstall.md). Proxy toggles can still report project overrides
after saving without opening any Env sidecars.

Extend [snapshot-bound approval](0043-cli-enforces-snapshot-bound-lifecycle-approval.md)
to the file inputs of the actual loaded view. A digest of the active config alone misses
sidecars, inherited settings and previously absent files. An in-memory Env map cannot
detect edits during a lock wait. Verify file versions during review, before preparation
and apply, and under the domain locks before approved work. Bind a private revision to
the frontend approval so reloading cannot silently replace those inputs. Keep only paths,
presence and hashes in the lock-time check. Never print a sidecar digest.

## Consequences

Whole-file edits, including comment changes, can require review again. The check adds
no persistent state or locks. External editors can still change files after a check.
Source snapshots, trust, permissions and journal validation retain independent gates.
The user view excludes project files. [ADR 0192](0192-user-command-inputs.md) moved
domain uninstall to that view. [ADR 0193](0193-uninstall-cache-ownership.md) limits
cache removal independently of source selection. Changing a program destination never
authorizes different teardown code.

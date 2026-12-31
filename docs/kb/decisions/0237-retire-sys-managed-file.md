# 0237 — Retire Sys file delivery and preserve historical recovery

## Decision

Use App categories for static files, templates and privileged file delivery. Keep
Sys software, generated startup phases and split DNS. The built-in Sys catalog
uses no generic file driver. Remove its second delivery path in 3.0.

Report the source and IDs of removed declarations. Reject them in authoring and
exclude them from execution. Never derive a destination, new privilege or update
from them. Users adapt external presets themselves. Old receipts still own their
paths even if a new item reuses an ID. Review and remove by receipt before App
installation. Never infer permission to discard an edited file or missing backup.

Keep the historical journal decoder and both recovery directions. Support interrupted
create, backup, update, move and removal, but initiate only reviewed removal from a
legacy receipt. Recheck claims, permissions, modes, bytes and paths under lock.

Both migration modes inspect every recovery domain directly. Preserve the separation
in ADR 0226 for verified, independent runtime edits. Block unverified or inseparable
work, guide the user to the current program's recovery command and retry migration.
Neither a completed receipt nor the absence of a preset requires rollback. A missing
configuration cannot prove a runtime is new when recovery evidence exists.

## Consequences

There is no automatic App conversion or driver reactivation. Historical recovery
still needs action validation, rollback, committed cleanup and interruption tests.
Generated startup files follow ADR 0236 and remain independently rebuildable.

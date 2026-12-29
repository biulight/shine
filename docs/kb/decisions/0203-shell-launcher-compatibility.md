# 0203 — Reconstruct Shell launchers before changing delivery

**Status** Accepted for Shine 3.0 stage 4.3 (F12)

## Decision

Use one typed format for receipt reconstruction, inspection and launcher resource generation.
Keep the existing fields on the manifest and Action receipts. A root alone cannot select a
template. Preserve the exact [Live Bun](0102-single-process-live-bun-launch.md) and
[native CMD](0103-native-cmd-literal-script-path.md) bytes, including Windows companions.

| Format | Root | Use |
| --- | --- | --- |
| Absent | Absent | Historical templates |
| `native-cmd-v2` | Absent | Static native PowerShell scripts and historical transformed PowerShell launchers |
| `live-bun-v2` | Absolute | Transformed Live Bun without sourcing on Unix and historical Windows installations |
| `live-bun-v3` | Absolute | Transformed Live Bun without sourcing on Windows |
| `runtime-bound-v1` | Absolute | Other nonsourced Bun commands and transformed Native Live, including sourced scripts |
| `windows-bun-utf8-v1` | Absolute | [ADR 0231](0231-windows-shell-unicode-paths.md) takes precedence for new Windows Bun deliveries with a non-ASCII root, effective source path, category or command name |

Reject unknown or inconsistent fields before acting on a receipt. Version 0/1 receipts
cannot specify either field. Shine 2.14.2 accepts an unknown format in a version 2 manifest
on the Native Live render path and can write output. Version 3 stops it before the write.
Normalize supported manifests to version 3 in memory. [Encode](../../../core/src/runtime/shell.rs)
version 3 on disk if any entry uses `runtime-bound-v1`, `live-bun-v3` or `windows-bun-utf8-v1`.
Otherwise write version 2, including the empty file expected during self removal.
Ordinary invocation and inspection
leave receipt and launcher bytes alone. Stage 4.3 introduced reconstruction and recovery
before [stage 4.4 enabled selection](0204-shell-runtime-binding.md).

An entry root can contain a directory alias followed by `..`. Resolve that binding component
by component, preserving the original path for source, rendered file and launcher identity.
Live rendering can use an equivalent recorded installation directory after checking physical
identity. Keep normal components and directory checks below the output root. This equivalence
does not authorize removal, replacement or recovery through another spelling.

Live commands can use a separate preset root that the caller no longer selects. For a recorded
source containing parent components, derive the required `shell/<category>/<file>` suffix
from the scoped rendered path. Require the same normal suffix on the source, resolve
aliases before parents in its independent prefix, and check that the resolved source agrees
with that root plus the suffix. Continue reading through the recorded source path.

## Legacy launcher migration and repair

An ordinary installation may transition a launcher matching its previous receipt.
If a switch would replace a receiptless or changed launcher, block the plan before any
shared work. Otherwise a snapshot, render or profile can promise a receipt for a skipped
command. Keep the existing ownership check for every part of the launcher.

After [batch approval](0202-first-action-upgrade-batch.md), carry the exact previous
resources through the operation-lock wait. When preparing updates, reread the manifest
once and check the recorded receipt or its absence, resource identity and free rollback
paths. Publish the snapshot or rendered file before switching the command. Verify every
selected launcher before publishing the complete planned manifest. No new lock or
extra source-tree traversal is needed.

A category upgrade can commit a new snapshot inventory for a later command whose source
is unchanged. Before including that sibling transition, compare its complete old receipt
with the pending launcher evidence. Advance only the transferred digest after successful
commit. The next command must still check the complete expected receipt and the actual
launcher under its own lock. A failed commit advances nothing.

Use the existing update action for distinct receipts. The explicit migration action
distinguishes an absent receipt from a repair that retains the same receipt. The latter
requires a positive commit marker. A receipt matching the desired state before any
writes cannot prove that the replacement completed. Roll back to the observed resource
before commit and clean up the exact rollback copy after commit. Preserve user changes
and stop recovery on conflicts.

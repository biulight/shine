# 0179 — Share file ownership checks between App and managed Sys

Accepted on 2026-12-01.

An App preset and a managed Sys item can address the same directory entry. Identical content
can satisfy both receipt hashes, allowing either uninstall to remove a file the other still owns.
A destination can also coincide with another item's backup or rollback path during recovery.

Within one Shine configuration, each domain checks file-backed receipts and pending transactions
from the other. Resolve the parent directory and use the platform's receipt path comparison for
the final entry. Keep the existing App and Sys receipt formats as the source of ownership,
including secret-file receipts. This avoids another persisted index that could drift after a crash.

Managed Sys execution and Sys recovery take the existing App lock, then the Sys lock, before
replanning. This serializes the ownership decision with App mutations through receipt persistence
and cleanup. Opaque scripts and changes outside Shine have no declarative file claims.

# 0239 — Recover same-path App strategy changes

**Status** Accepted

An interrupted change between Copy and JSON merge can leave a complete file with an
incompatible receipt. Restoring JSON keys alone can alter the original Copy's formatting
and invalidate its whole-file hash.

Reuse managed file creation at an absent destination and [replacement](0051-transactional-app-managed-file-update.md)
at an existing one. Bind the complete previous and desired App receipts in
`RestoreAppStrategy`. The action hashes identify actual file bytes. Receipt hashes retain
their original whole-file or managed-key meaning, even when the numbers happen to match.
No file payload enters the journal. Older readers must stop on unknown rollback variants.

Require the same source, destination and administrator requirements. Preserve the backup
and personal-key checks. A matching file can require only a receipt update. Before commit,
restore an exact original or remove an unchanged creation. Later edits block rollback.
After commit, verify and clean remaining transaction material without replaying generators.
Ordinary [JSON merges](0057-key-owned-json-merge-transactions.md) retain key-level recovery.

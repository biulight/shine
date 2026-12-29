# 0228 — Keep proof of restored JSON keys until journal cleanup

[Key-only rollback](0057-key-owned-json-merge-transactions.md) can preserve unrelated
edits that change the whole-file hash. If removing the journal fails after deleting
the rollback copy, a previous receipt cannot always prove restoration. Initial merge
may have no receipt, and forced removal can start with locally edited values.

Extend the ordinary App journal's action progress for explicit recovery only.
After restoring keys in an existing object, atomically record `json-restored` with
the original managed subset hash and the preserved destination mode. This also applies
to the old side of relocation. Include the journal write in the recovery Plan.
Retain the exact rollback copy if saving progress fails.

On retry, require fresh review of the receipts, restored keys, mode and any remaining
copy. Only cleanup remains. A journal without this evidence still needs the original
whole-file match when the copy is gone. Never infer completion from absence alone.

This narrowly extends the progress states covered by [ADR 0225](0225-recovery-evidence.md).
Existing journals remain readable. The schema number, action IR, approvals and serialized
reports stay unchanged. Older readers reject the unfamiliar state. Complete recovery
with the newer program before downgrading.

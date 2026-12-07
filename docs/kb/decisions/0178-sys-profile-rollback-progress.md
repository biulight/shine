# 0178 — Record Sys profile rollback progress before cleaning backups

- **Status**: accepted
- **Date**: 2026-12-01

A profile can contain personal commands alongside the Shine loader. An interrupted shell switch
can leave the only complete startup file at the rollback path. During recovery a user can also
edit unrelated lines, so a successful restoration can have a different whole-file hash from the
original. File absence or hash equality alone cannot identify the next safe operation.

After validating the approved recovery plan and restoring the previous receipt, record
`restoring-profile` before writing profile files. Restore the full staged bytes when the original
has been moved and its replacement is missing. If the replacement contains later edits, restore
the previous owned blocks in place. Keep the exact backups throughout this pass. Record
`profile-restored` only after every restoration succeeds. Cleanup can then accept missing backups,
while checking the previous owned blocks, receipt and any remaining backup before retrying.

These markers apply only to profile rollback. Existing version 1 journals remain readable.
Older binaries reject the two new state names, so finish an interrupted recovery with a version
that understands them before downgrading. The forward commit boundary remains defined by
[ADR 0168](0168-sys-profile-unchanged-receipt-boundary.md).

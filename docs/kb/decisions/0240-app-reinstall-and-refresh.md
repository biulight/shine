# 0240 — Separate edited App content from receipt identity

**Status** Accepted

A reviewed replacement can have three different values. The old Copy receipt owns one,
the user edited the file to another, and the preset supplies the third. Keep the existing
update transaction and restore the reviewed edit on rollback. Bind the old receipt separately
with `RestoreEditedCopy` so readers that lack this proof stop on the unknown rollback kind.
JSON already separates these identities through its managed-key transaction.

When a first successful generation repeats the old managed value, no new hash distinguishes
the result. If refresh must write, save just its generation marker before repairing the file.
Recheck the entire target and leave a failed repair retryable. Keep pending changes to other
receipts in the [ordinary batch](0130-refresh-receipt-preparation-and-ssh-boundaries.md).
A matching target needs only that batch save.

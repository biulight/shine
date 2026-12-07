# 0183 — Reserve Shine control files before creation

Extends [Shell output protection](0182-shell-output-directory.md).

App and managed Sys transactions can otherwise replace their own receipts or journal.
Replacing a persistent lock also separates waiters from the locked file. Keep reserved
names in Core alongside the Shell output boundary. Compare both declared and resolved
paths, including ancestors and descendants, during planning, mutation and recovery.
Reserve individual entries so custom sibling destinations remain usable.

Existing conflicting receipts and interrupted operations block instead of authorizing
cleanup of control files. No receipt format changes or automatic migration are required.

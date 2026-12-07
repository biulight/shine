# 0180 — Preserve file identity through profile recovery

Accepted on 2026-12-01. Extends [cross-domain file ownership](0179-cross-domain-file-ownership.md)
and the [Sys profile recovery boundary](0178-sys-profile-rollback-progress.md).

A pending Sys profile action records startup and rollback paths in its action, even when the
toggled item's receipt has no file. App checks both paths until the journal is cleared. Within
App, check the physical parent of alternative receipt and destination spellings during planning,
before typed file actions, and during recovery. Keep the spelling in the receipt so existing
selection, relocation and stale-entry rules still work.

Shell recovery records which startup file it is about to restore in the existing journal.
This allows a retry to recognize the old sentinel alongside a verified backup left by failed
cleanup. Without that marker, the old sentinel alone cannot distinguish an authorized rollback
from a user edit. Older journals start without markers. Older readers reject a journal containing
the new field, so finish that recovery before downgrading.

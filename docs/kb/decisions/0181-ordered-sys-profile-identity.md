# 0181 — Bind Sys profile recovery to block order

Accepted on 2026-12-02.

Sys profile reconciliation can move the pre and post blocks without changing either body.
A hash built in fixed phase order made that transition unrepresentable. New actions mark
their ordered identity and hash complete marker-delimited blocks in file order. This excludes
personal commands between blocks and permits recovery after unrelated edits. Restoring a
partially edited file replays the previous block order from the verified backup.

The optional action field defaults to the original phase-order algorithm for existing journals.
Older readers reject the new field. Finish an outstanding recovery with the newer binary before
downgrading. The receipt boundary and rollback markers follow
[ADR 0178](0178-sys-profile-rollback-progress.md).

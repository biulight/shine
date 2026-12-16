# 0202 — Recheck the upgrade batch at the first protected action

**Status** Proposed for Shine 3.0 stage 4.2 (F11)

## Decision

Keep [typed preparation](0123-typed-upgrade-handoffs-and-launcher-tests.md) in Shell, App,
managed Sys order. Before the first domain with a create, update, remove or execute step
starts work, recheck the other two reviewed Plans in its [full input check](0201-lifecycle-inputs-after-lock-waits.md).
This includes a domain that already returned without changes. A preservation or permission-only
review can precede the first write even though it cannot use the
[convergence shortcut](0153-read-only-converged-upgrade.md).

Each observation shares the prepared preset snapshot, keeps its own request, resolved context,
analysis and operation-local trust evidence, and compares the exact permissions and fingerprint.
It has no apply method or decryption provider. Reuse the App planner with prepared evidence.
Do not acquire another lock, run analysis or execute presets during observation.
At the lifecycle locks Core checks the current domain. If the first operation then waits
for the separate privileged lock, check the current domain again alongside both peers.
Every later active domain and targeted upgrade also rechecks its own Plan on that first
operation wait. Mark the start after a successful action check. Legacy Shell link changes
and receipt-only publications can precede the first operation lock. Count actual publications
as a start too. Skipped links and unchanged receipts leave the check pending. Later actions can
observe receipts from earlier commits. They retain their configuration checks and
transaction preconditions without requiring the original whole Plan again. Completion,
rollback and recovery of an existing transaction keep their separate gates.

For Shell installs and upgrades, derive the rendered replacement's prior file identity
from the same read that binds the approved Plan. Pass the expected absence or content
hash and mode to the transaction, including later commands in the category. Compare
again after locking, before publishing any actions. Never adopt a concurrent edit as
the approved previous version.

An error identifies where execution stopped and reports changes returned by earlier
domains. A managed Sys resource execution error also identifies how many earlier
updates in that domain completed. Completed changes stay applied.

## Costs and limits

Before it starts, the first active domain makes two extra read-only plans per full
check, including during App secret preparation. A contended first operation adds one
current-domain plan. Uncontended per-file checks do not repeat these plans. No extra
preset tree capture, persistent lock or schema is needed.
The observations are sequential. They cannot exclude external edits after a read or make
the three domains one transaction.

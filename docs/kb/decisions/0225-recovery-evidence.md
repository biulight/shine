# 0225 — Inspect recovery evidence without loading configuration

The [operation state API](0079-frontend-operation-state-and-events.md) reports
one recovery Plan per domain. App recovery deliberately selects a private
transaction first. A runtime check also needs to report the ordinary journal
when both exist, including when either is damaged.

Use a file-only Core observation over the selected runtime and effective home.
Reuse each domain's validated journal and recovery planner. Return only typed
outcomes and safe reasons. A blocked Plan establishes a conflict. Unreadable
evidence leaves the check incomplete. Continue the other checks, retaining
their normal dependencies on cross-domain claims. Each observation is local
to its read and grants no authority to execute recovery.

While private recovery may be pending, decode the ordinary App journal without
assessing readiness. Require the existing [installation key](0158-managed-app-secret-files-and-file-broker.md)
for private recovery even before the first receipt. A stored receipt also
requires a key check when there is no journal. Reject inconsistent private
journals before comparing live resources. The transaction must bind one
target, retain the preimage's identity through permission changes, and
associate any applied file with its desired receipt.

If the transaction has a previous private receipt, recovery needs the
manifest itself. A committed removal leaves a valid manifest even after
removing its last entry. Ordinary App recovery checks each action against
private destinations and rollback paths before reading the action's files.
Sys checks the nested receipt versions on both sides of the transaction
and on the current record for the affected item. Duplicate records for
that item make the transition ambiguous.

Shell snapshot and cache actions require the actual source selection. Native
DNS rules require a provider query. Leave these checks incomplete and defer
full review to the domain command. Inspection preserves the existing serialized
operation reports, approvals, journal formats and lifecycle lock order.

[ADR 0228](0228-restored-json-progress.md) subsequently added `json-restored`
to ordinary App recovery. Older readers reject this progress state even though
the journal schema number is unchanged. Complete recovery with the newer program
before downgrading.

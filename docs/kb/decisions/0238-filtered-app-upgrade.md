# 0238 — Keep filtered App upgrades in one Plan

**Status** Accepted

Creating or removing the last [personal JSON exception](0177-app-json-key-ownership-choices.md)
changes the shared manifest schema. Executing separately approved categories could invalidate
the next approval during a legitimate upgrade.

Under `--skip-admin`, attribute actual administrator requirements to their categories
during the full preview. Propagate deferral across all linked `--prune-stale` transfers.
This avoids a complete manifest review per category. Bind the remaining categories to the
effective preset snapshot and platform. Review their exact set and the full manifest
together. Skipped owners still constrain destinations. Only selected
categories contribute file, secret, cache, hook and [stale removal](0061-transactional-app-upgrade-stale-prune.md)
actions. Keep the [first-write checks](0202-first-action-upgrade-batch.md) and per-resource
transactions. Any external schema change before execution still invalidates approval.
A manual generator or privileged JSON merge cannot take over a stale path. Validate
automatic output and fallback after transforms before pruning. For new Copy and
unprivileged JSON files, journal creation at an absent path even if the content came
from a generator. Only the approved evaluation supplies the desired hash. The journal
covers the file effect and never replays the generator. When a category would lose all its
old sources, publish independent additions first. Recovery handles only the
interrupted transaction without replaying hooks or undoing completed removals.

Extend [Copy updates](0051-transactional-app-managed-file-update.md) and
[JSON merges](0057-key-owned-json-merge-transactions.md) to generated upgrades in place.
Require the same path, file strategy family and privilege identity. JSON must be
unprivileged with no backup. Bind rollback state before evaluation and admit only the
reviewed file effect after evaluation. Keep generated moves on their existing path.
For missing destinations, distinguish a reviewed repair from an unowned creation.
Bind the old Copy receipt in `RemoveRecreatedIfUnchanged` and keep its persistent
backup untouched. A JSON merge records the old strategy even when the key set
is unchanged. With no old bytes to restore, roll back the new file or managed
keys only while the old receipt still matches. Older journals keep their existing
meaning. A reader that cannot interpret the new rollback kind must stop.

New administrator JSON files at free paths still use a direct write. If receipt
publication fails, identify the file for inspection and a fresh install preview.

An unsupported privileged JSON transfer blocks approval. Selection with `--skip-admin`
can still defer both owners when this is the only blocker and all permission and code
checks passed. Only a fresh Plan for the remaining categories can proceed.

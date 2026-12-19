# 0218 — Publish a joint proxy grant before replacing launchers

**Status** Accepted for Shine 3.0 stage 6D.2 (F17).

## Decision

Only user `install --with` creates a [grant](0213-proxy-grant-binding.md).
Retain the user switch and default to the existing bound policy or `inherit`.
Show the executable, mappings, policy, switch and downgrade warning before writing.
An existing rule or receipt requires terminal confirmation or an exact absolute
`--expect-target` matching PATH discovery. Preserve the dispatch name. Release both
[locks](0212-proxy-mutation-and-recovery.md) for review, reacquire in order and
recheck the proposal and executable identity. The persistent grant binds the path.
Replacing the program at that path during an ordinary software upgrade remains possible.

Write the user rule with a fresh ID first. Even the [old CLI](../operations/shine-3.0-baseline.md#阶段-6-的代理降级对照)
rejects the new rule, whereas it ignores a replacement receipt. Never publish a
new grant using a legacy launcher as its entry point.

| Operation | Remaining writes in order |
| --- | --- |
| First installation | Final receipt, then missing launchers |
| Bound rebind | Final receipt, then any missing launchers. Leave identical files alone |
| Historical launchers present | Receipt with migration evidence, launchers, final receipt |
| Explicit removal, including self removal | Remove launchers, user rule and receipt in that order |

The temporary `migration` table stores the prior target, runtime path, template
(`bound` means the historical explicit-runtime template, `legacy` predates it)
and presence flags in extensionless, CMD, PowerShell order as applicable.
During explicit repair or removal each surviving file must match the planned
[new template](0217-proxy-launch-protocol.md) or an exact old member recorded as
present. Refuse edits, links, conflicting ownership and unknown formats. Verify
the whole set before dropping the table. It contains no credential material.

## Recovery

On reported failure restore each published change in reverse, including both
images of a twice-written receipt. Preserve concurrent edits. Process termination
loses this rollback state. A new process checks the rule, receipt and complete
launcher set. A migration table, inconsistent grant or missing member blocks
even disabled pass-through. Listing and user toggles cannot repair a grant.
Recover by explicit rebind or uninstall. A new rule without a first receipt has
no launcher to claim and can be removed with ordinary proxy uninstall.

[ADR 0219](0219-bound-proxy-activation.md) enables delivery for completed
bound grants only. New rules can also prevent unrelated 2.14.2 commands from
loading the user configuration. Restore a matching backup of all components
for downgrade.

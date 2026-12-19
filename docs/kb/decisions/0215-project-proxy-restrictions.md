# 0215 — Resolve one user mapping and at most one project restriction

**Status** Accepted for Shine 3.0 stage 6C.1 (F04, F05).

## Decision

Extend [legacy project restrictions](0191-legacy-proxy-restrictions.md) to read
`[proxy].disable` in the nearest project. Only proxy operations interpret this
table. Require a list of bare command names if `disable` is present. Reject other
fields and malformed entries without displaying their contents. A project has
no mapping authority, even when the user has no matching rule.

For each command, check the user and project independently. A project entry in
both formats is ambiguous, just like two entries in either format. Fold ASCII case
on Windows. Refuse the affected command even when the user disabled it. Keep other
commands available. A single disabled entry suppresses injection without opening
Env sidecars. It cannot bypass [receipt checks](0213-proxy-grant-binding.md).

On Windows, a project-only restriction may use different case from the wrapper.
For status checks, use the spelling from the unique case-equivalent installation
record. Repeating an existing project-only disable leaves its spelling unchanged.
Actual edits, user bindings and launcher checks still require exact spelling.

Apply the same uniqueness check to the locked preimage for installation, toggles,
removal and self removal. Do not select a winner or delete all matches. Require
manual review of the conflicting scope. Reinstalling a unique disabled user rule
keeps it disabled, including when the mapping changes.

## Compatibility

The [2.14.2 baseline](../operations/shine-3.0-baseline.md) ignored the new disable
list. Keep the compatible representation for legacy rules. For a verified bound
rule, [ADR 0219](0219-bound-proxy-activation.md) permits adding or removing the
command in the new list. Neither a rebind nor an ordinary toggle converts or
clears a legacy disabled entry. An existing list is never copied into user rules.

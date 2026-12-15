# 0186 — Keep unfamiliar upgrade diagnostics with their preset

- **Status**: Accepted
- **Date**: 2026-12-14
- **Extends**: [ADR 0071](0071-compact-upgrade-plan-presentation.md)

## Decision

In ready upgrades, a change with a known preset can use the compact step line inside its
group when the diagnostic has no dedicated wording. This keeps the action, target, resource
and unexpected diagnostics visible without changing the layout of unrelated presets.
Blocked plans, unassignable targets, Shell profile integration and preservation requiring
separate guidance retain their existing review paths.

Describe a Shell command's `rendered-output` creation or update directly only when
`shell_rendered_replace_transaction` is its sole diagnostic. A global filter would also
hide the code in other operations. Detailed review, permission attribution, trust and
approval of the complete Plan remain unchanged.

# 0191 — Keep historical project restrictions separate from proxy grants

**Status** Accepted for Shine 3.0 stage 2

## Stage 2 decision

The [historical baseline](../operations/shine-3.0-baseline.md) demonstrates that project
installation could replace a shared target without changing the user's grant. Reject
`env proxy install --project` at argument parsing. Preserve each scope's raw entries.
Only a unique user rule may supply a mapping. Check duplicates per command, including
case variants on Windows, on lookup and on the locked toggle preimage.

A unique disabled project entry suppresses injection. An enabled historical project rule
blocks automatic injection, including project-only rules and aliases. A disabled user rule
cannot be re-enabled by a project. New project disables use the old disabled shape with
an empty mapping. Keep existing mappings when explicitly disabling them. Ordinary enabling
cannot remove a project restriction until explicit migration and downgrade checks exist.

## Transition

While joint authorization is unavailable, an explicit project overlay blocks an otherwise
enabled proxy even if the directory is gone, broken or the project supplies all keys.
Do not read that overlay to infer safe inheritance. [ADR 0200](0200-automatic-injection-during-migration.md)
extends this guard to all enabled mappings, including newly installed rules. Explicit
Env operations retain their own [identity checks](0199-age-identity-review.md).

## Current behavior

Only the user can [bind a wrapper](0219-bound-proxy-activation.md).
`--source project` requires the project to [supply every mapped value](0216-proxy-value-selection.md)
under that user authorization. A retired overlay prevents fallback to user values.
Projects can [disable a bound command](0215-project-proxy-restrictions.md) through
`[proxy].disable`. Enabling it there removes only that restriction. Preserve legacy
disables until [explicit conversion](0227-project-disable-migration.md) is safe for
every reader of the project.

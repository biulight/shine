# 0191 — Keep historical project restrictions separate from proxy grants

**Status** Accepted for Shine 3.0 stage 2

## Decision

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

## Consequences

While joint authorization is unavailable, an explicit project overlay blocks an otherwise
enabled proxy even if the directory is gone, broken or the project supplies all keys.
Do not read that overlay to infer safe inheritance. Before any backend call, refuse age
and hybrid proxy requests with a project identity override or relative user identity.
Explicit Env operations keep their independent policies. Compare fresh configuration inputs
after backend waits. This check does not bind a launcher or a target to a grant.

The [remaining migration work](../../shine-3.0-prd.md) includes target and launcher
ownership, joint authorization, project-only source selection, downgrade testing and the
new disable format. No new grant format or automatic conversion is introduced here.

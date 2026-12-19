# 0200 — Pause automatic injection without joint authorization

**Status** Accepted for Shine 3.0 stage 3. Extends [ADR 0191](0191-legacy-proxy-restrictions.md).

[ADR 0219](0219-bound-proxy-activation.md) ends the blanket pause for verified
bound launchers. Legacy proxies and declared Bun restrictions remain covered here.

## Decision

A project installation could replace a shared launcher and manifest while leaving the
user mapping untouched. Leaving the project hides the conflict. Comparing the target
to that manifest, or recreating the same format today, proves nothing about whether the
user authorized those credentials for that executable. Refuse all effective enabled
rules before decryption or child launch, including plaintext mappings.

For disabled or absent rules, check both scopes for conflicts. Require the unique recorded
absolute executable path and exact expected launcher files for this installation. Check
the current project and captured inputs again before pass-through. This verifies the
routing recorded by Shine, without attesting to the executable's contents. Never repair
a wrapper on invocation. Explicit one-time injection remains available.

A retired project overlay can also change a declared Shell Bun input. Check each winning
source, including the higher-priority `KEY_SECRET`, before resolving any declared values.
Only project layers suffice while the old marker remains. This covers transformed Live Bun
and ordinary launchers. A manual invocation identical to an old launcher has the same
restriction. Do not parse the retired tree or infer a grant from its absence.

## Consequences

Installed enabled wrappers stop working until disabled or removed. Report the pause
during installation and inspection. Keep [stage 6](../../shine-3.0-prd.md) responsible for
joint authorization, value selection, launcher publication and downgrade compatibility.

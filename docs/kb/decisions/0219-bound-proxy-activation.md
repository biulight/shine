# 0219 — Deliver values only through a verified bound proxy

**Status** Accepted for Shine 3.0 stage 6D.3 (F04, F10, F12, F17).
Narrows [ADR 0200](0200-automatic-injection-during-migration.md) to legacy proxies.

## Decision

Only the [bound entry](0217-proxy-launch-protocol.md) can deliver the
[authorized mappings](0213-proxy-grant-binding.md). The historical `--target`
route still refuses every effective enabled rule. Check project restrictions
without resolving Env layers, even for missing legacy targets or receipts.
Merely verifying a managed overlay can start an independently authorized
Git wrapper and decrypt its values. Neither route repairs a
partial [publication](0218-proxy-publication.md). Both require verified routing
for pass-through, which leaves the inherited process environment intact.

Use the [existing locks](0214-proxy-execution-locks.md) to capture the user
settings, receipt, launcher set and executable. Discover the project and
[prepare the entire batch](0216-proxy-value-selection.md) outside both locks.
An enabled rule cannot mix scopes, prompt for identity review, ask for a
hybrid backend or fall back after decryption fails.

Carry the active wrapper names only into Git, GPG and age subprocesses used
to prepare values. Stop when an enabled wrapper repeats, including across
tools. A recursive age version probe must not silently select GPG for hybrid
decryption. Keep PATH unchanged and allow disabled pass-through. The chain
can deny preparation only. It conveys no authorization and does not extend
into the caller's final command.

Reacquire both locks and verify all captured inputs including the nearest
project, selected Env files, overlay and identity selection. Reinspect the
target and reject a different file handle identity during an injecting call.
This permits upgrades between calls. Pass only the requested aliases to the
child command, spawn under the guards and release them before waiting.
This checks file identity, without pinning executable or identity file contents.
External writers can still race the last filesystem checks.

## Managed source

Git verifies the managed source outside the locks before and after decryption.
When a managed Env file participates, compare local evidence under the final
locks as well. Include the local configuration, HEAD and, for a symbolic HEAD,
the loose branch reference or the packed references if no loose file exists.
Strip only the record terminator. Unicode whitespace can distinguish two
valid branch names in the same checkout.
Advancing the branch can leave HEAD, local configuration and Env bytes unchanged.
Accept ordinary standalone checkouts with a detached commit or direct branch.
Reject unsupported or unreadable reference layouts. Repacking can require a retry.
These local comparisons supplement Git's source verification.

## Project switches

For a verified bound rule, write new project restrictions to `[proxy].disable`.
Project enable removes only the selected list entry. The user switch, grant
and other commands stay unchanged. Keep existing legacy restrictions in place,
including disabled entries on rebind. Only explicit migration can convert them.
Preserve [legacy edits](0215-project-proxy-restrictions.md) for unbound rules.
Shine 2.14.2 ignores the list. Keep [legacy disables](0227-project-disable-migration.md)
while a 2.x reader still uses the project. Check [complete downgrade and re-upgrade](../operations/shine-3.0-acceptance.md#成套降级与再次升级)
separately from the [historical proxy matrix](../operations/shine-3.0-baseline.md#阶段-6-的代理降级对照).

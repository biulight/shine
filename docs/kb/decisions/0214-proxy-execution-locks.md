# 0214 — Recheck proxy execution under the installation locks

**Status** Accepted for Shine 3.0 stage 6B.2 (F03).

## Decision

Reuse the [installation lock order](0212-proxy-mutation-and-recovery.md).
Take `proxy-lifecycle.lock` before [`config-write.lock`](0223-runtime-configuration-lock.md)
in the same runtime. The latter replaced the stage 6 sibling lock. Project toggles
recheck the user input as well as the project file. Track both lock identities
and the runtime directory across filesystem waits. Listing takes neither lock.

Dispatch selects the runtime without reading rules. Capture the user configuration,
receipt, complete bound launcher set and original target under both locks. Release
them for project discovery and any Env preparation. Keep all backend waits outside both locks.

Reacquire both locks in order. Compare the captured configuration bytes and file
presence, nearest project selection, receipt and launcher images. This preserves
the checked authorization and project restriction without adopting a new rule.
Recheck the [target](0210-proxy-target-discovery.md) and lock identities, spawn
under the guards and release them before waiting for the child. A normal executable
upgrade at the same verified location remains possible.

## Limits

Only cooperating operations serialize. An external editor can still race a final
filesystem check. The locks cannot establish [joint authorization](0213-proxy-grant-binding.md)
after a writer exits mid-publication. Execution never repairs that state.
Pass-through consumes no Env values. [Bound injection](0219-bound-proxy-activation.md)
includes selected value inputs and the executable identity in the final check.

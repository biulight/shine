# 0222 — Prepare migrations and external observations before configuration writes

Build one in-memory plan per `state migrate` invocation. Preview and apply
validate the same inputs, static output restrictions, conflicts and cleanup
candidates. Preview creates no locks or directories. Keep the original text
and proposed edits together so a later read cannot silently change the plan.

After validating the plan, remove the reviewed stale update cache if needed.
Publish changed project and Workspace files before the user file. Combine
user recipient changes with both schema fields in that final edit. Recheck
the selected files against the expected contents after each lock wait and
private staging. A completed edit becomes the expected input for later writes.
On interruption, reconstruct a fresh plan from disk. There is no rollback of
earlier files or additional journal. [ADR 0223](0223-runtime-configuration-lock.md)
extends the [publication guard](0221-config-publication-guards.md) across the batch.
Check [recovery dependencies](0226-migration-recovery-dependencies.md) before cleanup.

During [mirror recovery](0197-source-selection-and-interrupted-rebinds.md),
keep the App lock while verifying Git. Compare local checkout evidence before
and after verification and after taking the configuration lock. Conflicting
settings, journal, directory identities or references leave recovery pending.

Restoring the previous selection requires the original user configuration
digest. Under the App lock, take the user configuration lock to recheck the
selection, compute that digest and publish the switch record exclusively.
The blocking publisher retains both handles. Release the configuration lock
before moving checkouts and verifying Git. Saving the new link later takes
the configuration lock again.

Check for a pending switch before migration cleanup and again before
publication whenever the plan edits that file, including a schema-only edit.
Independent project or Workspace edits can proceed. Final self-removal always
checks for a switch under the locks, even if the reviewed overlay was manual.

For [self removal](0165-self-uninstall.md), prepare the user view and preset
snapshot before the final lock sequence. Recheck their files, source roots,
managed references, service registration and inventory locally. Native service
state requires an external query. After contention, release all guards and
repeat that query and acquisition once. Stop on further contention. This
does not exclude changes by an external service manager or editor.

# 0223 — Serialize configuration commits per runtime

Use one persistent OS lock at `R/config-write.lock`. A project edit can depend
on user settings, and a migration can touch several directories. Locking only
the destination leaves those dependencies unprotected. Locking every input
would require ordering a changing set of paths and writing into source trees.
Accept contention across projects sharing a runtime to avoid both problems.

This replaces the target locks in [directed writes](0109-env-baseline-and-directed-writes.md),
[mirror checks](0194-overlay-reservation-and-clone-staging.md),
[source changes](0197-source-selection-and-interrupted-rebinds.md),
[project edits](0198-project-execution-fields.md) and
[proxy execution](0214-proxy-execution-locks.md). Switch the readers that
authorize execution together with the writers. Preserve the lifecycle order
and take the configuration lock last. Final self removal needs it even when
the reviewed inventory requires no user configuration rewrite.

Preflight the lock as a runtime output and verify the runtime identity. Bind
each destination to the same [publication guard](0221-config-publication-guards.md)
without reacquiring. Create missing output parents after acquisition. A confirmed
project `init` can create the runtime directory and lock alone. Recheck project
discovery and publish exclusively. Only first user initialization may reload
a concurrent winner and continue. Ordinary edits reject stale inputs.

Keep [migration and external observation boundaries](0222-migration-and-external-observations.md).
For a nonempty migration, hold the lock continuously from the plan recheck
through cache cleanup, project and Workspace edits and the final schema write.
Preview and a no-op apply take no lock. Recovery starts from the files on disk.
Encryption, confirmation, Git and child exit waits stay outside this lock.

The switch journal reserves the exact preimage of `R/config.toml` across
unlocked Git work. Ordinary user writes check for it at publication. A
switch saving its own selection must verify the matching record and layout.
Check known blockers before link preparation, self-installation or
[phone pairing](0075-phone-identity-setup-handoff.md). Reloading settings
after pairing must preserve the original runtime and destination identity.

After 30 seconds of contention, fail and allow retry. Never unlink the lock on
timeout or exit. Keep [legacy locks reserved](0220-reserved-configuration-lock.md)
and out of exports without opening them for coordination or deleting them.
Stop old writers before switching versions. Other runtimes, Git and editors
do not participate. Keep the [Workspace seal lock](0185-env-seal-lock.md)
and file-group locks independent.

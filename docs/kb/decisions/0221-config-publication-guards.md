# 0221 — Keep configuration locks alive through publication

## Original per-target protocol

Bind each configuration target to its declared and resolved paths and the
runtime directory observed during loading or target selection. Before waiting,
check the sidecar and create any missing target parent explicitly. Recheck
the target and runtime after creation and acquisition. Project initialization
can still run without creating the runtime. On macOS and Linux a caller with
directory search permission can read known files even when it cannot list the
directory. Keep an identity handle in that case too.

Acquire domain locks first. Pass their `HeldLocks` to the target when acquiring
the persistent `.<filename>.shine.lock` in its physical parent. A caller that
already holds the configuration guard uses `save_locked`. The save checks the
runtime and destination before reusing the guard. It must never acquire the
same lock recursively.

Dropping a future can leave its blocking publication queued or running.
Give that job a clone of the guard. It keeps strong references to the native
lock handles, including the earlier domain locks, through cleanup. Check
their identities and the relevant input snapshot again after private staging.
An absent input requires create-only publication. Cancellation can still
leave a completed write on disk.

## Runtime-wide coordination

Switching individual writers early would let cooperating processes enter the
same critical section under different locks. [ADR 0223](0223-runtime-configuration-lock.md)
switched them together. The guard lifetime and target checks above still apply.
Acquire the runtime lock before creating missing destination parents. Project
initialization can now create the runtime directory and lock. External editors
and Git do not participate.

# 0197 — Choose user sources independently of cache ownership and recover interrupted switches

**Status** Accepted for Shine 3.0 stage 3.

## Decision

With [cache ownership checks](0195-preset-cache-write-ownership.md) and
[code provenance](0196-implicit-code-and-managed-overlay-trust.md) in place, retire
the temporary priority in [ADR 0192](0192-user-command-inputs.md). Within the selected
runtime use the invocation override, then the saved user source. Without either,
compare the runtime with the default home by physical location while retaining the
invocation path. The default uses Embedded. Only a custom runtime implicitly selects
its own presets directory. An explicit selection of that same path still requires it
to exist for source capture and retains explicit Git and trust semantics.

A process can die between publishing a replacement Git mirror and saving its link.
Before moving a checkout, publish a private exclusive record under the lifecycle lock.
Bind the two sibling names to one UUID and record directory identities, the previous
config digest and the requested selector digest. Keep URLs and config text out of
the record. Block source use until the record is retired.

A standalone `shine preset pull` takes the lifecycle and configuration locks, then
rechecks the loaded settings. Complete publication only for the saved selector and
verified replacement. Otherwise require the original configuration and exact directory
layout before restoring the previous selection. Preserve displaced directories.
Refuse conflicting evidence and allow a retry after inspection.

## Consequences

Recovery is local. End the command before any pulls, since a forced mirror refresh
could erase restored edits. An extra invocation requests synchronization. Keep the
initial clone's saved-link retry behavior. This protocol covers process termination
during a recorded switch. It does not infer ownership of abandoned siblings from
older versions or guarantee durability after power loss.

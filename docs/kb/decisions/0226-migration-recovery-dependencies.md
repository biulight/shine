# 0226 — Protect recovery evidence during state migration

The [configuration lock](0223-runtime-configuration-lock.md) serializes configuration
writers. It cannot stop an App, Shell or Sys operation from publishing a journal
while migration waits. Choose the lock scope from the proposed edits.

For a project or Workspace edit, stop the entire batch if any of the four journals
is present or cannot be inspected. An external path may also be a managed file or
a backup. Acquiring the shared App lifecycle lock before the configuration lock
closes the gap with cooperating lifecycle writers. Retain both through publication.

Runtime configuration and the stale update cache are reserved against new managed
writes. Keep the configuration lock alone for this case so migration can finish
while a mirror switch holds the App lock. Validate existing journals with their
domain readers and check recorded paths against the current reserved locations.
Stop on unknown formats, unreadable evidence or conflicting resources. This check
does not establish recovery readiness or require access to managed file contents.

Preview uses the same preflight. Preview and an empty apply take no locks.
Recheck journal presence and bytes after waits and during each staged publication.
Leave the [mirror switch check and schema-last ordering](0222-migration-and-external-observations.md)
in place. Only the recovery commands may resolve interrupted lifecycle operations.

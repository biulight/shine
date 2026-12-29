# 0212 — Bind proxy removal to the reviewed files and restore failed changes

**Status** Accepted for Shine 3.0 stage 6A.3 (F02)

## Decision

Use one change set per command for installation, reinstallation, ordinary removal
and the proxy portion of self removal. Validate [ownership](0211-proxy-launcher-ownership.md)
against the same manifest bytes used to render the next receipt. Track the runtime
directory and both existing locks using [ADR 0206](0206-runtime-directory-and-held-locks.md).
Always take the lifecycle lock before the configuration lock.
Self removal shares its initial directory observation across commands. A later
command cannot adopt a second runtime with identical files at the same path.

Self removal previews without creating locks. Capture the actual proposal under
both locks, release them for confirmation and reacquire them in order. Any change
to the installation, rule file, receipt or launcher set invalidates that proposal.
Preserve absence as an input. Recheck each write after staging and each deletion
before unlinking. Verify the full result before success.

Extend [ADR 0101](0101-proxy-install-failure-rollback.md) to removal. Restore
published changes in reverse order, including a publication followed by a reported
sync failure. A failed precondition cannot authorize rollback of a concurrent write.
Restore only over the expected bytes and Unix mode. Recreate deleted files exclusively.
Preserve conflicting entries, continue restoring independent files while the locks
remain valid, and report paths that could not be restored.

On macOS and Linux, publish a new proxy file with one exclusive rename
relative to the held directory. Check the staging file still has one link.
If the writer stops between linking the destination and unlinking the staging
name, both links survive and block explicit rebind and uninstall.
Fail if exclusive rename is unavailable. Never infer ownership of a second
link from its name. This applies to rollback recreation as well.

For an existing Windows file, give
[ReplaceFileW](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-replacefilew)
a unique backup name in the same directory. Error 1176 then leaves the original
in place. On 1177, verify the original at the backup path and move it back without
replacement. Recheck identity, contents, directory and locks before recovery or
backup cleanup. Preserve the backup and staging file if recovery is blocked.
If cleanup of a backup fails after publication, keep the recovery paths in the
error and include the newly published file in rollback.
Recreating a deleted launcher from bytes does not restore custom Windows ACLs
or named streams.

## Limits

Recovery is in memory for a single command. Earlier commands and other self-removal
domains are independent. Interruption can leave partial state. A noncooperating writer
can still race the last filesystem check. No new authorization, durable journal or
change to automatic injection follows from this decision.

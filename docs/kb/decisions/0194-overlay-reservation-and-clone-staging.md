# 0194 — Reserve the runtime mirror independently of source selection

**Status** Accepted for Shine 3.0 stage 3 (F06)

The [managed checkout](0010-git-managed-overlay.md) stays reserved before cloning and
after unlinking. Reserve `overlay`, the legacy `overlay.shine-clone-tmp` name and the
`.shine-overlay-clone-` staging prefix directly under the selected runtime. Apply this
rule to config creation and saves, directed Env edits, proxy toggles, manual links,
Preset templates, copies, exports, bundles, migration edits and backups, fast-forward
pull targets and the existing [Core control-file checks](0183-reserved-control-files.md).
Reading a project inside the mirror and writing a user setting outside it remain valid.

Check the selected Env parent and its persistent lock before encryption. Compare the
physical destination before and after the lock wait and again at private publication.
Keep the [target-lock protocol](0109-env-baseline-and-directed-writes.md).
Project initialization and first user configuration publication still use create-only
semantics. Early authoring commands derive the runtime path from the selected override
or the default directory without parsing any project or user settings. A broken mirror
must still allow disabling a proxy through the user configuration.

Workspace checks follow each operation's write set. A file-group seal can read a
mirror-resident plaintext input when keeping it. Requesting deletion adds that input to
the protected set. Preflight the whole selection before acquiring path locks or invoking
crypto. Apply the same reservation to lock directories, caches, temporary plaintext,
cleanup, dotenv outputs and ordinary seal replacements. Preserve preview and optional
cache failure behavior. [Ordinary seal](0185-env-seal-lock.md) still takes one lock.
Its preliminary policy read only identifies candidate writes, and the locked read
supplies the authoritative snapshot.

Check changed recipient migration destinations before removing the update cache.
Local identity generation checks the selected output before invoking keygen.
Both creation and replacement use a private staging directory. Verify its identity
before publication and cleanup, and recheck the destination before publication.
Only `--force` permits replacing an existing identity.
The [phone plugin](0075-phone-identity-setup-handoff.md) retains control of its own setup.

Task, Trust and Broker mutations check the registry and its persistent sibling lock
before acquisition and after waiting. Recheck the output at publication. Preserve
the fresh locked read and approval checks for local changes and remote enrollment.
Readers need no write authority.

Check POSIX-remote SSH session paths before setup. Create the directory exclusively
and retain its handle. On exit, remove only identified session files and the empty
original directory. For decryption check the system temporary destination against
the selected runtime before probing backends, including hybrid selection and cache
reads. Create private ciphertext exclusively and verify the binding before cleanup.

Core plans reject writes to reserved destinations for App, private files, managed
Sys and Shell. Check the reviewed write and remove set before and after waiting for
the App lifecycle lock. Review strings can only reject early. Replan under the
domain locks and check native paths again before applying, committing, rolling back
or cleaning up. Preserve the journal and remaining backup or rollback files when
a redirect blocks recovery. Restoring the directory binding allows a fresh review.

Check both entries of a move. A recursive removal or snapshot move must also
exclude trees containing a detached mirror. Follow the final component for
in-place writes and permission changes. Creating or unlinking a launcher may
still refer to a read-only source. Persistent lock handles must identify the
same single-link regular file after waiting. Native atomic publication reuses
the [output resolver](../../../core/src/persist/output.rs) and rechecks the
selected directory after staging. Profile restoration retains rollback permissions
and the existing Windows security and stream handling.

Before initializing user settings, check the self-install destination or both
the running executable and the configured upgrade copy. A reserved synchronization
target stops upgrade before discovery. Normal copy failures after publication
retain the existing warning. Exclusively create staged programs, recheck their
identity after probing and use no-clobber moves for upgrade backup, publication
and rollback. Preserve competing files and an unverified backup.

[Self uninstall](0165-self-uninstall.md) checks existing recorded programs before
domain cleanup and rechecks final outputs under the domain locks. A file that
is already absent needs no removal authority. Its stale receipt can be retired.
Keep the separate ownership checks for startup files, proxy launchers, legacy
service registrations and CLI-generated program copies. Keep previews read-only.

First clone exclusively creates a fresh sibling directory. Check its identity after Git
returns and before publishing the verified standalone checkout. Never replace a competing
checkout. On clone failure only remove the original empty staging directory. Leave
unrecognized or nonempty remnants for inspection. No older staging name proves ownership.

The [write boundary](../../shine-3.0-prd.md#托管镜像) follows the selected runtime
into administrator staging and SSH file transfers. Protect both Git metadata
directories for fast-forward pulls. Keep script and result files exclusively
owned during elevation. Reject shared inodes for in-place mutation. Asset publication
can replace an entry without modifying its other names.

Check the transfer destination on the receiving host before dispatch. The
[transport](0011-ssh-local-transfer-rsync-scp.md) still owns recursive traversal and partial
results once started. This decision adds no execution authority, Git source
rebinding or development trust.

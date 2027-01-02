# Lessons Learned

## 2027-01-02 — Preserve the group when reopening a restricted App replacement

On macOS a caller could read a root-owned `0640` file through `staff`. After the file moved
to its rollback path, `sudo install -m 0640` created a sibling owned by `root:wheel`.
The caller could no longer open it for sync and exclusive publication. Recovery restored
the original but left the unreadable sibling behind.

The [Unix publisher](../../core/src/runtime/host.rs) must use the reviewed file's group
when group read access is required. A same-user stand-in for sudo can otherwise mask this
failure. The [CLI regression](../../tests/cli_dispatch/privileged_copy.rs) models loss of
read access and checks refusal before moving the original and recovery after a staging error.

## 2027-01-02 — Include saved detail in split-DNS display tests

An enabled split-DNS entry stores the domain and servers in `detail` as well
as in its typed receipt. A fixture without that field missed the raw values
printed below the field-only diff, even when live observation failed.
The [item info regression](../../tests/list_views.rs) supplies both fields,
checks both command routes and verifies that inspection preserves the receipt.

## 2027-01-02 — Keep the Windows NRPT result file open across the action

Windows PowerShell 5.1 `Set-Content` fails with a sharing violation while
[`AdminTemp`](../../core/src/runtime/host.rs) holds its read handle. Even a
successful NRPT change could therefore exit with an error and leave a
`prepared` journal without a receipt. Closing the handle hides the failure
and loses the file identity check.

Open the existing result for writing with read sharing before changing NRPT.
Keep the writer through success or error reporting. The Windows regression
`nrpt_script_reports_through_held_admin_result_without_elevation` runs the
generated script with ordinary file operations and checks that a missing
result prevents the action.

## Keep review notices separate from the actions they describe

The [bootstrap preview](../../cli/src/sys/render.rs) labelled an installer as a startup
file because both shared the same filesystem purpose. Check the operation too.
The [dispatch regression](../../tests/cli_dispatch.rs) checks script execution permissions
and startup writes before and after authorization. It also covers a retained login integration.

Revoking Live development trust hid environment mapping changes from targeted updates.
The [CLI](../../cli/src/info/mod.rs) filtered by an English label while upgrade hints
treated every pending row as actionable. Use the [typed status](../../cli/src/status/shell.rs)
to retain changes and check the requested deployment mode before suggesting an upgrade.
The [process tests](../../tests/list_views.rs) cover trust alone, changed mappings,
installed siblings and a return to Snapshot.

## Confirm administrator lock contention before editing an upgrade target

The [two-file upgrade](../../tests/cli_dispatch/cross_project_upgrade.rs) can hold
the App lifecycle lock while still preparing file actions. On Windows, editing the
second file then releasing the administrator lock before the first attempt reproduced
a successful first update with the edit preserved. A fixed delay cannot establish
the [first-action wait](decisions/0202-first-action-upgrade-batch.md).

Use the [dispatch probe](../../tests/cli_dispatch.rs) with a cached version and
only the administrator lock blocked. Let its paused clock observe repeated retries
before probing the lifecycle lock. Start each wait with a fresh signal. Check that
uncontended dispatch emits none and that refusal identifies the reviewed domain.

The probe polls dispatch on a libtest worker. The default stack overflowed on
Windows MSVC during install and on macOS during upgrade. Match the
[8 MiB CLI stack](../../cli/build.rs) with `RUST_MIN_STACK` on the probe child
alone. Run `stage41_admin_wait` and `stage42` with the runner's default stack.

## Isolate Windows test tools before replacing the user profile

An inherited mise shim could select itself after a fixture replaced `LOCALAPPDATA`. Select
the native Bun in the final working directory before invoking tests. Keep mise shims out
of isolated child paths. Verify cleanup with one finite child and inspect Job limits directly.
Never reproduce a runaway process tree to test the guard.

## Verify App recovery across different file operations

An earlier JSON write lost its receipt when the next Copy failed. Pruning the last receipt
also removed a category from retry selection. [Exercise both failures](../../core/src/runtime/planner/tests/app_recovery.rs)
and check the files and receipts after recovery and retry. A successful retry alone can mean
that no category remained installed. Check the last receipt on disk even if journal
cleanup failed before the in-memory change list advanced. A Secret removal can also
commit before ordinary generator assessment fails. Test receipt failure and cleanup
failure separately. After a successful handoff, [change the generated output again](../../core/src/runtime/planner/tests/app_transactions.rs)
and verify that recovery restores the prior receipt and owned content without rerunning code.
Repeat with only the old receipt present. For a missing file there are no old bytes to
move back. Check that losing the receipt blocks rollback and that recovery preserves
new personal keys before a fresh upgrade. Interrupt both reinstall and upgrade during
a same-hash write and after a changed-hash repair when the next file fails. A partial
write or an outdated first receipt can make a retry report an apparent user edit.
Exercise first generation through refresh, reinstall and upgrade. Include matching bytes,
an absent file, a JSON object containing only personal settings and an approved replacement
of edited keys. Fail receipt and file writes separately, then retry with the original input.
Static fallback must neither invent generation history nor erase it during same-value repair.
Combine the repair and a new personal exception in one operation, then compare with doing
them separately. In a mixed refresh, fail the final save and check each durable marker.
Remove the trigger and introduce an occupied JSON key. Check that the next upgrade preserves
the generated value. Exercise
both a manual and an automatic generator when retiring keys. Delete the target before
retiring the last managed JSON key as well as after it. An empty key set cannot prove that
recovery removed a newly created empty object.

## Interrupt strategy changes after file publication

A complete Copy can be unreadable under the old JSON receipt after a failed manifest save.
Interrupt both directions after writing the target and again during recovery cleanup. Verify
the old Copy byte for byte, including whitespace. A JSON subset hash alone cannot prove this
restoration. Check the first visible mode of the replacement as well. A later chmod can
leave the file outside the recovery contract after interruption.
See [ADR 0239](decisions/0239-app-strategy-recovery.md).

## Keep upgrade observations consistent and diagnostics private

Exercise exact proxy streams with both schema 2 and 3. A migration reminder can
corrupt the target's stderr even when status and stdout are correct.

Resolving an App target against a later capture let an earlier Plan report no change.
Use one snapshot per preflight and count manifest reads as well as Git calls. Check
[source identity changes during capture](../../cli/src/core_runtime.rs) even when file bytes match.

An empty resource in `app/demo/` made a privileged batch disappear from the inventory.
Reject incomplete selection even with valid siblings. A valid receipt whose Preset has
disappeared or has no applicable files still needs stale review. Test both orders of
[a schema-changing upgrade and an ordinary update](../../tests/cli_dispatch.rs).
Pair a real update with an unchanged administrator-owned JSON file and a manual generator.
Neither should request administrator access during an ordinary upgrade. For a destination
transfer, check both receipts after deferral and after the eventual handoff. Inject
failure at the new owner's receipt write as well as the old owner's removal. Recovery
must undo only the unfinished operation.
An automatic generator can succeed with unusable JSON. Test both invalid output and a
fallback missing a managed key. A valid output still needs a journal for its own receipt
write. Check that recovery keeps any personal key added before rollback and that a fresh
Plan refuses to take over the remaining file.
Check the saved receipt after `Preserve` too. The ordinary JSON remover treats a missing
managed key as absent even when the destination still exists.

Keep raw parse errors at the [reader boundary](decisions/0145-domain-owned-manifest-schema-normalization.md).
Adding context alone leaves TOML source lines in the error chain. Check inventory, direct
inspection, targeted plans and receipt commits as well as aggregate upgrades and recovery.

## 2026-12-31 — Distinguish denied privileges, skipped work and convergence

A missing `app/sudo-test` triggered an administrator retry hint because its name appeared
in an error. Use the authorization result and keep the original command's scope. When
`--skip-admin` excluded the only update, ordinary upgrade still created locks and
`--review-keys` reported nothing to upgrade. A terminal also started the advisory worker.
[Check the skip count and runtime tree](../../tests/cli_dispatch.rs) in both modes and include
a mixed upgrade that must still apply the unprivileged changes.

## Check the current driver's destination after a refused upgrade

When the [managed upgrade test](../../core/src/runtime/planner/tests/sys.rs) switched to
Ubuntu split DNS, checking the old `disabled.txt` path could miss a write to the resolver.
Check the actual destination for absence, compare the manifest bytes and inspect the host
operations since the approval became stale. This also catches writes followed by rollback.

## 2026-12-31 — Test preview flags against conflicting arguments

Clap can waive an argument requirement when another flag conflicts with the required
argument. Reject file-group-only options directly in ordinary run and seal modes.
[Exercise both orders](../../tests/workspace_secret_files.rs) and check child and backend
calls, file contents, permissions and locks. Arguments after `--` belong to the child.

## 2026-12-30 — Check cross-item destinations before filtering

Two enabled settings can move to one new destination. Planning each separately let
one move before the other failed. Exercise the same conflict with and without
`--skip-admin` and verify both originals survive. Include targeted info, upgrade and reapplication.
Removing the old record must still use its recorded destination ([ADR 0236](decisions/0236-sys-refresh-and-migration.md)).

## 2026-12-30 — Test both sides of login activation

After a successful disable, bootstrap could reattach the loader while a failed
manifest save left the previous disabled receipt intact. Checking the writer
alone missed this case. [Inject failures](../../core/src/runtime/planner/tests/sys.rs)
at both the manifest and startup writes. A failed save must leave the loader
detached. A later delivery failure must allow refresh to apply the saved intent
without another installer run ([ADR 0235](decisions/0235-login-bootstrap-receipt-order.md)).

## 2026-12-30 — Disabled receipts cannot prove a loader is gone

A failed login write followed by a linked startup file can leave an older script
active. Check the [single owner](decisions/0234-macos-login-profile-owner.md) and
every applicable loader. Never release ownership while cleanup is uncertain.

## 2026-12-30 — A cleared Sys journal can leave stale shell integrations

After a failed Homebrew toggle, recovery restored the receipt and login loader while
the interactive script still reflected the attempted change. A retry can finish with
zero new rollbacks. Use the [executor's](../../core/src/runtime/sys_action_executor.rs)
profile action and commit boundary to recommend reviewing Sys refresh. Counting
restored files misses retries and can misidentify unrelated managed operations.

## 2026-12-30 — Check the previous login owner and the approved startup paths

An incoming configuration with no enabled items could claim a shared profile while the
previous owner's linked login loader still ran. Consult the owner recorded beside the
script and require detach before switching. Separately, restoring a loader during bootstrap caused
recomposition to remove it outside the reviewed write set. A fresh file snapshot guards
against later edits only. Check the actual destinations against the original approval
before publication. The [regressions](../../core/src/runtime/planner/tests/sys.rs) share
a home across configurations and restore a login loader during installer execution.

## 2026-12-30 — Verify login detachment and exact recovery bytes

Moving a loaded `.zprofile` into a dotfiles directory and linking it back let a disable
record success while the old script still ran. Check enabled receipts against saved
login sections before skipping a non-regular startup path. A dormant script alone is
insufficient. The [login regressions](../../core/src/runtime/planner/tests/sys.rs) also
compare the full personal file after interrupted enable and disable. Interactive loader
spacing previously consumed or added a blank line when recovery preserved later edits.

## Keep the analyzer identity in sync with the parser

A dependency update can leave the previous parser version in the analysis report
and the Plan binding. Check the reported identity against all four exact pins in
the [Core manifest](../../core/Cargo.toml). The [regression](../../core/src/analysis/tests.rs)
also runs from the packaged crate, where Cargo writes dependencies as tables.

## Count protected App changes after review

An administrator flag on a static Copy file survives even when installation
has converged or an upgrade preserves a user edit. Exclude those files from
authorization and keep their destinations out of the write path. Stop on
denied authorization before dispatching any file. An inactive generator may
install its fallback directly and save the receipt only at the end of the loop.
The [App regressions](../../core/src/runtime/planner/tests/app_transactions.rs)
reject unexpected prompts and check that denial leaves no new receipt or journal.

## Verify launchd removal before deleting the registration

On macOS, `launchctl unload -w` can report a failure on stderr and exit zero
while the user-domain job remains loaded. After `unload` or `remove`, check the
exact label again before deleting the plist or clearing maintenance reminders.
If verification fails, preserve the registration for retry. The
[CLI regression](../../tests/runtime_boundaries.rs) models the loaded job
independently of the file so deleting the plist cannot hide the failure.

## Drain a local approval without blocking OpenSSH on Linux and macOS

A stopped process polling a PTY can still see readable input after another reader
consumes the line. A blocking read then waits for the next keystroke while the
SSH channel has a reply to deliver. Reopen the same terminal for the
[Broker's SSH child](../../cli/src/ssh/broker/interaction.rs) with independent
nonblocking input. A duplicated descriptor would share flags with the caller.
On Linux, OpenSSH can block on a copy of stdin. Match the terminal identity
when diagnosing a stalled read. Test immediate approval without further input,
then check that the next interactive command still works.

## Keep the remote SSH cleanup shell alive

A successful `exec` replaces the shell that installed the exit trap. Run it in a
foreground subshell and keep the trap in the parent. Check the socket entry again
after the command ends. A stopped listener can still leave a filesystem entry.
The [wrapper regression](../../cli/src/ssh/mod.rs) checks login, nonzero exit,
replacement and late creation.

## Match SSH connection lifetime to the session directory

The default Unix master can serve transfers while the foreground SSH process runs.
With `ControlPersist=60`, `ctl.sock` outlived Shine's directory cleanup and left an
empty directory after the minute elapsed. Use [session-scoped reuse](decisions/0011-ssh-local-transfer-rsync-scp.md)
and preserve any unexpected entry, even one named `ctl.sock`.

Windows OpenSSH can fail reverse socket forwarding with `Bad file descriptor`
when given a private master. Compare the same forward with and without the master
using system SSH. Setting only `ControlPersist=no` still selects the master if
`ControlMaster=auto` and a control path are supplied. Check the
[rsync overwrite guard](../../cli/src/ssh/agent/transfer/tests.rs) on reconnect.

## Separate Windows rsync path parsing from SSH reconnection

On Windows, Shine [anchors relative operands](../../cli/src/ssh/agent/transfer.rs)
to the local session directory. MSYS2 rsync 3.5.2-2 treats the colon in either
`C:\dir\file` or `C:/dir/file` as a host separator. A local copy test can then
launch SSH. Use a deliberately unavailable `--rsh` for that check.

Windows can collapse `..` before following a junction. A component-by-component
check can then resolve a different parent, especially for a new file. [Check both
spellings](../../cli/src/ssh/agent/transfer.rs) before probing and again before
writing. Refuse different targets even when both would be writable.

[Render the local drive](../../cli/src/ssh/agent/transfer/argv.rs)
under `/proc/cygdrive` only for rsync, keeping the trailing slash. Prevent MSYS2
from translating remote operands when it spawns native SSH. In
[D1](operations/shine-3.0-acceptance.md#外部集成交叉复验), system SSH still produced
code 12 after the path fix. Check the same file with matching MSYS2 SSH before
attributing a failure to authentication. Keep [SCP overwrite behavior](decisions/0011-ssh-local-transfer-rsync-scp.md) separate.

## Check Windows SSH exit status at the client

A remote process can return 37 while the SSH client reports 1 through PowerShell or 0 with
a PTY. Compare the same child command with and without a terminal. Count an output marker
unique to the remote child. A local prompt or a successful wrapper launch does not prove
the command ran. See [ADR 0232](decisions/0232-windows-ssh-command-status.md).

## Check the Windows path passed to GnuPG

GnuPG 2.5.18 on Windows reported a missing file for a verbatim path that Rust
could open. With the same ciphertext and keyring, the ordinary drive path worked.
Keep the resolved path for [staging and cleanup](../../cli/src/secret/exec.rs).
Before passing a different spelling to [GPG](../../cli/src/secret/gpg.rs), recheck
the output location and match the file to the held handle. Reject a replacement.

The [Workspace probe](../../tests/workspace_secret_files.rs) rejects verbatim
GPG inputs on Windows. Exercise both a cache hit and a binary file group so that
the string and byte decryption paths both run.

## Check Bash completion in a fresh shell

On macOS Bash 3.2, `source <(COMPLETE=bash shine)` can succeed without registering
completion. The generator may report a broken pipe. Load only the complete output
of a successful generator. Keep the exact previous profile recognizable for inline
migration and self-uninstall.

For an existing Bash installation, run `shine completions install` after updating
Shine. In a new Bash session check `complete -p shine` and request a candidate for
`shine compl`. The [CLI regression](../../tests/cli_dispatch.rs) also checks that a
failed generator cannot apply partial output.

## Windows Shell paths need a full startup test

Run the [installed launchers](../../tests/live_bun_launch.rs) under CMD 936 and 65001,
both directly and through a batch caller. Check the child's arguments, streams and
status. Check input and output code pages separately in a private console, including
initially different pages. The environment proxy uses a different protocol.
In both PowerShell generations load the user's startup file before resolving the command.
Windows PowerShell 5.1 can run the command directly even when it misreads the path
to the managed profile. Include personal lines before and after the loader and test
both a leading BOM and its absence.

## 2026-12-23 — Verify the Windows junction before testing a runtime switch

CMD can parse the slash in a joined path such as `home/.shine` as a switch to
`mklink`. Rebuild both [junction operands](../../tests/support/directory_link.rs)
from native path components and compare the resolved directories. When an open
descendant prevents a rename, switch the junction while the caller is waiting.
Recreate it against the original directory as the positive control, then verify
that a different directory prevents launch.

## 2026-12-22 — Confirm that Windows proxy tests reach the intended checkpoint

Windows refused a directory rename before the [identity check](../../cli/src/env/proxy.rs)
could run. Move the open files aside, replace the empty directory, then put the
same files back. Require the directory-change diagnostic. For a
[waiting child](../../tests/env_configuration.rs) using a renamed copy of CMD,
put redirection in a batch file. Check the ready signal and both locks while
stdin is still open. A setup failure proves neither refusal nor lock release.

## 2026-12-22 — Exercise the generated Fish function

A Fish-compatible script passed when loaded directly, but its generated function
sourced a Bash launcher and failed at `_shine_code=$?`. Run the
[profile regression](../../tests/live_bun_launch.rs) with Fish on PATH. Check
arguments, session state and status after changing a user value, then remove the
source and verify that the last successful output does not run.

## 2026-12-22 — Isolate release checks before timing CLI operations

A [trust grant](../../tests/preset_overlay.rs) can check for releases even when
its Git source is local. An [installation](../../tests/cli_dispatch.rs) can do
the same before reaching the lifecycle lock that a test is waiting for.
Seed a fresh `update-check.json` with a known older stable version in the selected
test runtime when release policy is unrelated to the assertion. Keep the original
lock deadline. Leave missing-state and version-gate tests in control of their own cache.

## 2026-12-22 — Check CMD status both directly and through CALL

The bound proxy returned 37 to a batch driver using `call`, but direct
`cmd /C` reported success for the same failing child. A trailing bare
`exit /b` lost the process status. Leave the application last and check
the exit code from outside CMD as well as inside the calling batch file.
Check a rejected launch too. A diagnostic on stderr alone cannot signal
failure to a caller that branches on the exit code.

## 2026-12-20 — Separate resolver files from active DNS and check profile bytes

Fail the Ubuntu resolver restart after the file write. A retry can find the correct
file and clear the journal without knowing whether the service loaded it. Check the
manual verification hint and the absence of another privileged operation.

For profile rollback, distinguish a missing startup file from a file containing
one newline. Model Windows file observations without a Unix mode and use an
original PowerShell profile without a final newline. On Unix, tighten only the
mode and check both the original bytes and the tighter mode. Check an edited sibling too.

## 2026-12-20 — Verify the result before discarding recovery evidence

A successful write to one resource does not prove the others are unchanged.
During a resolver move, save the new rule while the old one is being restored.
For a two-shell profile, save the first file while the second is written and
again while recording completion. Keep both backups if an owned block changed.
A personal line outside the blocks must not prevent completion.

Exercise cleanup retries with the backup already absent. A committed Shell
launcher still needs its exact replacement. Include a duplicate affected
receipt behind a matching first entry and a separate unrelated duplicate.

## 2026-12-20 — Bound both migration discovery walks in tests

Selecting a temporary runtime still let migration rewrite a parent project or Workspace.
Each discovery walk needs its own local file or explicit selection. Put legacy files in a
synthetic parent and check their original bytes after migration and lock-wait tests.
Include child processes that retry migration after an overlay switch. A malformed parent
project can also hide the Workspace diagnostic a negative test should exercise.
Only cases that actually run outside a project require a project-free ancestor chain.
For in-project migration tests, verify the local project file before launching the CLI.

## 2026-12-20 — Distinguish absent recovery evidence from failed reads

A dangling journal link produced the same read error as a missing journal.
Check the directory entry first. For private App files, interrupt the first
installation before its receipt is saved, then move the key aside. Check with
and without a cached key and with both resource paths absent. Fingerprinting
the current file alone cannot detect key loss in all three cases.

Interrupt private removal on each side of the receipt write. Moving the
manifest aside must preserve the only rollback copy in both cases. Also
redirect an ordinary App destination's parent to a private file with the
same content after approval. Recheck ownership before using the hash.
For Sys, change just the nested receipt version while keeping a valid
journal and matching resource. Container validation alone missed it.

## 2026-12-20 — Check cleanup and approval at recovery boundaries

An App JSON merge with a durable receipt skipped its approved cleanup and
left the rollback file behind. Interrupt after saving the receipt, change an
unrelated JSON key and check both the destination and the rollback path.
Only committed file creation can skip the resource handler entirely.

After a key-only rollback, unrelated edits prevent a whole-file match. Fail removal of
the journal *after* successful backup cleanup. Fresh review must recognize the restored
subset while preserving later edits to unrelated keys.

Sys recovery accepted changed evidence after waiting for the privileged
lock because the receipt and resource still allowed rollback. Edit only a
comment in the journal or manifest during the wait. The original approval
must fail, and fresh review must still permit recovery.

App, Shell and Sys could use a different journal or manifest after final review.
Even with an unchanged journal, rereading receipts could turn a decision to
keep an installed file into a removal. Change a comment in either file
during locked review and verify that both survive until fresh approval.
For managed JSON, an autosave after locked review could turn backup cleanup into a
destination rewrite. Two later reads could agree with each other while differing from
the approved observation. Exercise edits both after locked review and after execution
assessment. For private files, also check changes to the target or rollback copy after
assessment. Verify that recovery preserves the edit and the journal.

A sync tool can repopulate a missing Copy destination between review and cleanup.
Exercise this with and without a backup. For a two-file profile, interrupt rollback
after restoring the first file. On retry, distinguish cleanup of its backup from rollback
of the second file. Saving an older editor buffer must invalidate that cleanup approval
even when a different file in the same action still needs a write.

A receipt repair is another interruption point. Simulate a user saving the destination
or backup during the manifest write. The repaired receipt may remain, but recovery must
stop before moving files and keep both the new data and rollback evidence. Compare
recovery permissions with the actual moves and removals. Forward installation and
uninstall permissions can describe the opposite direction.

Also save a file in the gap between two moves, and restore an already cleaned
profile backup while its sibling is being removed. Approval must cover each
individual change. A second, fallible existence probe after checking a staged
snapshot once allowed cleanup to skip the stage and still discard the journal.
Use the verified tree inventory to decide whether to remove it. Interrupt the
next rename to verify that the retry drops only the stage removal permission.

For Shell category removal, combine a rendered command and a plain one.
Restoring the first receipt before checking the shared snapshot made an empty
manifest look partially restored. A genuinely partial manifest must still block.

## 2026-12-20 — Check the path the transfer tool receives

A literal upload destination containing brackets passed both path checks, then
the remote shell expanded it to the held lock. Test the shell boundary with
local rsync peers. Also merge a directory containing nested locks and an ordinary
`bun.lock`. Check both transferred bytes and contention on the original lock path.
Test the lock directory as a receiving root too, since child filters never see it.
For SCP uploads, a wildcard matching just one file still leaves the receiver
unable to check the child for links. Assert that the copy tool never starts.
The POSIX receiver cannot assume a backslash separates Windows path components.
Suggest forward slashes for Windows sources and keep the same basename check on both sides.

## 2026-12-20 — Recheck both the selected copy and the startup edits

An unchanged program and lock can outlive the setting that selected a second
copy. Let uninstall clear that setting while upgrade waits, then check that
upgrade stops before release discovery. For startup cleanup, queue publication
behind a busy worker. Change the account lock and the original file separately.
Cancelling the waiter must leave the locks with the worker until it finishes.

## 2026-12-20 — Isolate directory replacement from lock replacement

After Git reset or binary copy, a final configuration check can report failure
after the wrong mirror was cleaned or another installation received a receipt.
Check the intermediate artifacts too. To exercise the directory check alone,
put identical settings at the old path and move the original locked file there.
On Windows, redirect a junction instead of renaming a parent with open
descendants. Check that the alias reached the replacement and that the
operation rejected the intended identity. In a separate case, replace only
the lock. Queue the receipt behind a busy worker to exercise its own
publication check.

For self-upgrade, replace the lock during the staged version probe. The
original program must keep its identity and receipt. Repeat after moving it
to the backup path. Rollback and cleanup also need the installation lock,
so preserve the backup for inspection when that lock has changed.

## 2026-12-20 — Exercise both sides of a mirror switch

A blocked configuration lock can stop a rebind before the clone. This does
not exercise rollback. Introduce the failure after publication, then check
the original checkout, local edits and journal retirement. Losing the App
lock at the same point must leave the journal and both checkouts for a new
owner. Check the same condition after the link has been saved. Separately stop
the writer there and try proxy edits and self-installation before offline
recovery. Even a legitimate change to an unrelated user field invalidates
the switch's original digest.

## 2026-12-20 — Recheck a source before saving its link

An unchanged user file can hide replacement of a manual directory or a changed
mirror switch record. Checking the record only at retirement reports a conflict
after the new selection is already on disk. Check source evidence inside the
guarded save, then assert both the diagnostic and the original user bytes.

## 2026-12-20 — Preflight the lock as an output

An external project can pass destination checks while a dangling `R/overlay`
link points to the missing `R/config-write.lock`. A regular-file check alone
accepts that missing path. Apply the runtime output policy to the
[lock](decisions/0223-runtime-configuration-lock.md) itself before creating it.

## 2026-12-20 — Interrupt migration at each publication

An unchanged schema does not tell which project or Workspace edits reached
disk. Stop a child process after cache removal and after each file publication.
Edit a completed file, then retry from a fresh process. Verify that the edit
survives and the user schema advances only with the final user write.
For external observations, probe the configuration lock from the service
fixture and invalidate a Git reference between verification and recovery.
The [recovery checks](decisions/0222-migration-and-external-observations.md)
must detect a changed checkout even when its directory identity is unchanged.

Even adding a missing cleanup version can invalidate the configuration digest
needed to restore a checkout. Run a competing migration after digest capture
but before journal publication. A journal existence check alone misses this
interval. Also introduce a switch journal while self-removal waits on the
final locks. The original selection may still point at a manual overlay.

An external Workspace edit could finish while an App operation held its lock.
Introduce a recovery journal during each lock wait. The entire batch must stop
before stale cache removal. With the same runtime and no external edits, check
that an unrelated journal permits schema migration and one naming the cache
preserves it.

Validate existing lock files before earlier cleanup actions. On Windows the
directory entry exposes reparse attributes, but checking the number of hard
links requires a file handle. Keep the identity check after acquisition too.

## 2026-12-20 — Test lock lifetime with a queued publisher

Cancelling an async save can drop its guard while the blocking writer still
owns a pending replacement. Occupy the only blocking worker, poll the save
through submission, then drop the future and its caller's guards. Probe both
the domain and configuration locks with independent handles before releasing
the worker. Verify that both become available after the job finishes.
Also replace the runtime directory under its original name with identical
configuration bytes. A content comparison alone misses that change.
See [configuration publication guards](decisions/0221-config-publication-guards.md).

For the same replacement test, load from a search-only directory as a
non-root user, then restore permissions before swapping directories. This
catches both an unnecessary directory read requirement and a fallback that
silently skips identity checks.

On Windows, test the original file's link count before self-uninstall starts
removing state. The shared replacement code checks it again during backup
recovery. A test of the replacement alone misses a late failure after cleanup.

## 2026-12-19 — Probe the lock after a rejected replacement

A forced export could replace a locked file while the original handle still held
its OS lock. Open the destination again and verify that a second acquisition
fails until the first handle releases it. Also test an absent
[reserved lock](decisions/0220-reserved-configuration-lock.md) deep in an export
inventory and verify that no earlier file or directory appeared. Exercise directory
aliases in both directions. A maintenance writer can reach a lock through a link
while the competing writer names the physical path directly.
Also target the directory link itself. Replacing the account's `profile` link
can hide intact Sys owner records. Resolve the parent and preserve the final
entry when checking a file replacement.
Check the same destination through App and managed Sys plans. Their file claims
matched exact names, so protecting a Sys owner file still allowed a preset to
occupy its missing parent. Keep a normal Sys initialization as a positive control.

An older Shine version can leave a persistent configuration lock beside a manual
Overlay Env file. Exporting it as an asset made the destination guard reject an otherwise
valid export. Test the edit and export together and retain ordinary assets
such as `bun.lock`.

## 2026-12-19 — Preserve both sides of a renamed TOML field

When [rebinding](decisions/0218-proxy-publication.md) a legacy proxy, moving
the value from `with` to `mappings` retained its trailing comment but lost
standalone comments on the key. Carry the key's formatting too. Inside an
array, `toml_edit` stores a note after a comma on the next value or the array
ending. Keep the note with its original [source and destination](decisions/0213-proxy-grant-binding.md)
when the spelling or order changes. Test appending after a commented final
item with and without a trailing comma.

## 2026-12-19 — Check access as the user running the proxy

An owner can read but cannot execute their own `0645` file even though
other users have execute permission. Put it before an executable of the
same name on PATH and check [discovery](decisions/0210-proxy-target-discovery.md)
as a non-root user. Also remove execute access after installation and check
that the backend stays idle.

## 2026-12-19 — Interrupt the first visible proxy write

A restart after a complete write misses the gap between creating a hard
link and removing the staging name. Both names then survive, blocking
rebind and uninstall. Stop the writer immediately after the first directory
change that publishes the file. Check [single-link ownership](decisions/0212-proxy-mutation-and-recovery.md)
before any cleanup can run.

## 2026-12-19 — Put wrappers first when testing proxy dependencies

An inspected target can be safe while Git verification or decryption calls
the same wrapper again through PATH. Exercise [preparation](decisions/0219-bound-proxy-activation.md)
with a depth limit and a deadline. Include an age version probe in a cycle
and check that breaking the cycle restores nested target calls.
Also put an enabled Git wrapper on PATH for a rejected legacy invocation.
Checking the overlay just to improve an error once triggered that wrapper's
own decryption without any recursive dependency.

## 2026-12-19 — Advance a managed branch while the proxy waits to launch

An empty commit moves a branch without changing the symbolic HEAD file,
local configuration or Env bytes. Hold the configuration lock after discovery,
wait for the launcher to reacquire the lifecycle lock and advance the branch.
The old configuration-only comparison let prepared values reach the spawn callback.
Check the [local reference evidence](decisions/0219-bound-proxy-activation.md)
without starting Git under either lock. Keep an unchanged control and a second
branch that differs only by a trailing non-breaking or ideographic space.

## 2026-12-19 — Distinguish literal escapes in a proxy authorization

Escaping controls alone displayed a newline and a literal `\n` identically in
the [rebind prompt](decisions/0218-proxy-publication.md). Quote the native path
and escape backslashes there. Compare both names in the same terminal fixture
and check the recorded paths after confirmation and unchanged files after cancellation.

## 2026-12-19 — Stop the writer between proxy publications

An error return exercises rollback. Killing a writer leaves the last published
images and releases its locks. Use a fresh reader after each [publication](decisions/0218-proxy-publication.md)
and include a rebind with unchanged mappings. Check the mixed Windows group
after each replacement and after the last replacement before the receipt commits.
A missing old companion cannot authorize claiming a newly appeared historical file.

## 2026-12-19 — Vary the caller of a Windows proxy

For [bound launchers](decisions/0217-proxy-launch-protocol.md), put a different
`shine.exe` in the project and keep the intended program on PATH. Check a
Unicode runtime under code pages 437, 936 and 65001, including the caller's
code page after return. In PowerShell pass a trailing backslash, a trailing
LF and a backslash immediately before LF as separate arguments.

## 2026-12-19 — Test the old launcher with only the manifest replaced

2.14.2 still used the target embedded in the old launcher and decrypted
the old user mapping. Check both orders of a partial publication with a
fresh process. Include a literal `--target` in the caller's arguments and
count both tool calls and target starts. See the [launcher decision](decisions/0217-proxy-launch-protocol.md).

## 2026-12-18 — Check mixed proxy batches in decryption order

An installed age executable can still be too old. Put GPG first and an age
value or age-selected hybrid value last. With a valid identity and an old
age version, expect only the version probe. With an unresolved identity,
expect an empty tool log. Reverse the order and remove execute permission
from the only GPG file on PATH. Checking file existence alone let age
decrypt before the GPG failure. Repeat with a hybrid value and no preference.
Counting the same file as a candidate hid the sole usable age backend.
For ambiguous hybrid choices, provide a working
interactive chooser as a control so test-runner pipes cannot hide a prompt.

## 2026-12-18 — Select the proxy scope before preferring ciphertext

The merged Env can choose a user's encrypted token over the project's plaintext
token while taking the project's URL. Exercise [proxy selection](decisions/0216-proxy-value-selection.md)
with a matching grant so the legacy pause cannot mask the result. Keep the
same inputs as a control for explicit `--with`, which still prefers ciphertext
across layers.

## 2026-12-18 — Check project-only proxy names on Windows

With no user rule, listing took the spelling from the project restriction.
A single `DEMO` disable then appeared to collide with the installed `demo` launcher,
even though the wrapper could pass through. Test both project formats against the
unique receipt spelling, plus real case duplicates and companion collisions.
Keep the exact command spelling when repairing a 2.14.2 project disable.

## 2026-12-18 — Observe both proxy locks at the point of use

Loading rules in dispatch could reject a temporary file state before the installer
released its locks. Hold the configuration lock, wait for an independently observed
lifecycle lock and finish publishing the fixture before releasing the writer.
For toggles, change the user rule during the same wait and require a retry.
Probe both locks during preparation, at spawn and while the child waits on stdin.
The child can signal before the parent returns from spawn. Retry lock acquisition
with a deadline and confirm the proxy is still running before closing stdin.

Replacing the target with a FIFO during preparation exposed a blocking path open
in the final identity comparison. Both locks were already held. Compare the
handles used to inspect the target and launchers. Run the FIFO test in a separate
process so the timeout still works if the synchronous open stalls the executor.

## 2026-12-18 — Reject hybrid proxy rules before legacy pass-through

A reader requiring only `with` could ignore a second set of mappings and its grant ID.
The disabled legacy path then launched the target. Test a single mixed rule separately
from two valid commands using different formats. Keep a project disable in the
mismatch tests so a restriction cannot stand in for the user grant.
Pair an enabled legacy rule with a bound receipt and a broken Env sidecar.
Checking only the rule format let the sidecar error hide the recovery advice.
For receipts without a rule, validate the command before listing it. Escaping
control characters alone still prints arbitrary text from an invalid key.
Use the Windows launcher check here too. A trailing dot passes the bare name
check but makes the launcher name ambiguous on Windows.

## 2026-12-18 — Check the state left by a failed proxy write

An error from Windows replacement can leave the original at a different path.
Exercise both partial failure and a new owner at the destination before recovery.
After successful publication, a changed backup must survive and the published file
must still enter rollback. If removing a verified staging file fails, report its
escaped path alongside the original error so the user can protect the remaining data.
For directory sync failures, inject the error before recording the member as
published. A fault after bookkeeping cannot exercise the published-error branch.
Also switch directories between two self-removal commands. A per-command directory
capture alone can accept the replacement runtime.

## 2026-12-18 — Test proxy approval waits and errors after publication

Holding the proxy locks through confirmation blocked other commands. Releasing them
requires rechecking the rule and receipt as well as the launchers. Try taking both
locks during confirmation and changing one input at a time. Fail each removal step
before and after it becomes visible. A restored launcher must never replace a file
that appeared after deletion. A concurrent mode change alone also blocks restoration.

## 2026-12-18 — Check the directory that owns a proxy launcher

Two old installations for the same target produced identical launchers. Redirecting
one runtime's `bin` to the other before review passed both byte checks and subsequent
path rechecks. Test redirection both before planning and after capture of the paths.
Keep a positive control where only the selected runtime root is an alias.

Resolving a launcher can restore the spelling `Bin` while resolving its parent as
an output leaves the final component `bin` unchanged. Test on the volume's own
case rules. When both names exist separately, preserve the unrelated directory.

## 2026-12-18 — Preserve proxy edits even when the marker survives

Appending a local setting kept the marker intact, so ordinary uninstall could delete
a file that self removal preserved. Exercise the same edited member through reinstall,
both removal paths and preview. Include an exact copy without a receipt and a Windows
set whose members match different template generations.

## 2026-12-18 — Test proxy discovery and pass-through separately

A second installation could record the first installation's wrapper as its target.
Even a disabled rule then forwarded into the other runtime. Put a real generated wrapper
before the executable on PATH, then separately redirect an already installed target to
that wrapper. Check the recorded path and child output. An executable link to a normal
dispatcher must still receive the original command name.

On Windows, populate both `probe` and `probe.exe` in one PATH directory. A successful
check of the former can still launch the latter. Add the sibling during the configuration
reload as well as before the invocation so both target checks are exercised.

## 2026-12-18 — Check environment sources before selecting a file backend

A valid hybrid file in `env run` triggered `age --version` before a truncated environment
envelope failed. With both tools available, backend selection also masked an unsealed
declaration or a missing set of environment files. Check the same captured sources
used for compilation. A nonempty list needs at least one present layer, which may
contain only plaintext. File-only Workspaces can omit the list. Count the candidate
probe separately from the version checks for individual encrypt and decrypt operations.

## 2026-12-18 — Keep unknown backend values out of diagnostics

Trimming and lowercasing a backend name preserved embedded control bytes from both
CLI and TOML inputs. Report the fixed choices. For an exact stderr comparison,
clear inherited `FORCE_COLOR` and `CLICOLOR_FORCE` as well as setting `NO_COLOR`
so the CLI's own styling cannot mask the source of an escape sequence.

## 2026-12-18 — Isolate inherited test probe controls

An isolated Shine home still let the Bun probe overwrite a parent's marker and the age
probe reject a valid fixture identity. Clear optional controls on the fixture command
before each test supplies its own. Inject sentinel paths through a child test process
to avoid changing parallel tests. Use a directory for the ready marker so a leaked
rename fails before the probe enters its wait loop.

## 2026-12-18 — Keep caller identity history separate from Workspace defaults

Running from a nested project without `--with` skipped confirmation when that project
had cleared the identity list. Check the caller's historical selection even when the
parent Workspace supplies all values. The [terminal regression](../../tests/cli_dispatch.rs)
also changes the nearest project while the prompt is open.

## 2026-12-18 — Check the original temp path before file-group locking

Canonicalizing `R/overlay/../temp` first allowed locking and ciphertext replacement.
Readback then rejected the original path. Apply the same mirror check before locking
and keep the [directory binding](../../cli/src/env/workspace/file_groups/filesystem.rs)
through publication so a redirected alias also stops the write.

## 2026-12-18 — Change inherited recipients without touching sources

An ordinary cache hit survived a change of project recipients because its key covered
only Workspace and source inputs. A failed hit could also unlock the sources again.
The [cache regressions](../../tests/workspace_secret_files.rs) hold those inputs fixed,
inspect backend calls and relabel an old ciphertext under a new outer context. Also
pause both source decryption and cache encryption to check the old destination survives
a stale update. Successful child output alone cannot establish which cache was used.
On a failed hit, a directory link can point elsewhere by the time the backend returns.
Keep the resolved lookup path for the recovery message.

## 2026-12-18 — Recheck seal inputs after the last external command

A recipient change during encryption left both the Workspace and source bytes intact.
Even after private staging, Git inspection could delay publication past a Workspace edit.
The [seal regressions](../../tests/workspace_secret_files.rs) pause both the crypto tool
and the final Git inspection. A same-length edit of the private stage preserved its file
identity and overwrote valid ciphertext. A later substitution could even decrypt to
the same plaintext. Compare the generated bytes at both boundaries. Keep cancellation
points between publications so an interrupt during one Git check can stop the next file.

## 2026-12-18 — Keep explicit identity review interruptible

Moving the synchronous `--with` prompt into file-group preparation blocked the cancellation
branch of the same Tokio select. On a Unix PTY the command still held path locks after
SIGINT. Review the explicit selection before installing the preparation handlers and reuse
the reviewed configuration. The [PTY regression](../../tests/cli_dispatch.rs) interrupts at
the prompt, checks that no crypto backend ran and retries the same file group.

## 2026-12-18 — Check the recipient on a Workspace cache miss

Selecting a different Workspace changed the source files and personal preference but
left the caller project's defaults in place. A successful child process hid the wrong
cache recipient. The [cross-project tests](../../tests/workspace_secret_files.rs)
check the actual recipient arguments for ordinary seal, file groups and a fresh cache,
and the child value for an explicit caller mapping. A directory alias or `..` in the
definition path can also send a lexical ancestor search back into the caller project.

## 2026-12-18 — Preflight the last old payload before sealing the first source

With the system temp directory inside the mirror, ordinary seal could rewrite a plain
source and probe recipients before a later decrypt failed. A malformed hybrid envelope
in the last source caused the same partial write. Validate the stored tag and structure
independently of the selected output backend. Missing recipients could also trigger an
unnecessary decrypt. The [seal regressions](../../tests/env_configuration.rs) distinguish
empty output from a successful hybrid probe and from an actual key wrap. A wrapper length
check at final encoding alone cannot protect the earlier probe.

## 2026-12-18 — Check age output before adding the tag

A synthetic age process consumed stdin and exited successfully without writing ciphertext.
Adding the tag turned an empty result into a nonempty `age:` string that replaced an existing
secret. Reject empty bytes in the adapter. Exercise both saving and printing in the
[CLI regressions](../../tests/env_configuration.rs), and search both output streams for
plaintext markers as raw bytes. Debug formatting can render non-UTF-8 output as numbers.

## 2026-12-17 — A merged Env value can reach project recipients

A project write selected the correct output but read a user-only key from the merged map.
The [directed encryption regressions](../../tests/env_configuration.rs) check the bytes and
recipients together. Include an implicit project target and an equal-value project override.
Check for zero version probes on rejection, since a failed tool invocation can mask a bad lookup.

## 2026-12-17 — Recheck a Broker batch after release approval

The implicit default identity can appear or disappear during an SSH session.
Per-item checks caught the change only after an earlier GPG item had already
run. Exercise both direct and Workspace requests with GPG first, and verify
zero backend calls on a changed selection. Keep a GPG-only request as a control.

## 2026-12-17 — Check the temporary path before automatic hybrid selection

The Workspace cache and file Broker can choose a backend before decrypting a
single item. Checking the path only when staging the wrapped key let the age
version probe run with a temporary directory inside a managed mirror. Plan the
temporary destination before the batch probe and check it again for each actual
decrypt. A regression needs a usable identity and an age probe that records
version checks as well as decryptions.

## 2026-12-17 — Recover a paired phone without replacing concurrent identity edits

An invalid edit can block reload after pairing. Even a valid reload can go stale
while Shine waits for the save lock. The snapshot check protects the file, but
copying a suggested replacement array could still discard another writer's identity.
Offer only the validated stub path as a TOML string to append if missing. Suppress
the generic retry advice because pairing already succeeded.

## 2026-12-17 — Preserve the default identity when pairing a phone

Blank entries in either user identity setting still allow the default file during
decryption. Checking the raw list length before appending a phone stub dropped that
file from the next selection. Use the same explicit path resolution for both operations.
Check the saved list with blank entries and with a missing explicit path, which must
never enable the default.

## 2026-12-17 — Swap the runtime while a second lock is held

Keep the preset source outside two identical runtime directories. Hold the second
directory's lock and the admin lock, then probe the first directory's lifecycle lock.
Redirect an alias, exchange directories at the same path, or replace one lock entry.
Check both installations, the destination and the launch probe. A stale operation
could write the second manifest even after a file failed. Also swap directories
while a synthetic decryptor waits. Exercise ordinary Bun separately from transformed
Live Bun. Snapshot templates still use the ordinary path, and a script in a replacement
directory could receive the first installation's values. Test both `current/..`
and `clean/../current`. Redirecting only `current` can leave the resolved
`--config-dir` unchanged while the script moves to another installation. Recreating
the equivalent alias and atomically refreshing the script in place must still work.
See [ADR 0206](decisions/0206-runtime-directory-and-held-locks.md).

## 2026-12-17 — Check both sides of Live publication

Holding the admin lock and observing the Shell lock proves that user inputs were
loaded. Change a missing sidecar there and check that the invocation stops. A plain
lock acquisition alone does not recheck the configuration. After publication, block a
synthetic decryptor and let a second project finish. Fail the first invocation and
check the second output and timestamp. Include equal bytes with changed permissions
([ADR 0205](decisions/0205-shared-live-rendering.md)).

A Snapshot launcher kept its original receipt while a new Live command replaced the
shared script it actually executed. Check consumer compatibility before deployment,
including before the first write after a lock wait. A raw command with the same
`rendered_path` does not consume that file. Test actual launch output for both commands.
Remove the old command from the incoming catalog as well as the receipt file when
testing a legacy launcher. It can still point at the rendered file.

A replacement list omits consumers whose rendered bytes are current. Compare all
selected transform lists during planning, even when no write is planned. Otherwise
two aliases can disagree at launch or take turns replacing the same output on upgrade.

Windows in-memory launcher probes reported a Unix mode absent from both real files
and reconstructed resources. Compare platform-relevant evidence so a matching
PowerShell and CMD pair can reach the approved update and recovery checks.

## 2026-12-17 — Vary the PowerShell location and script encoding

Starting PowerShell inside the test project masks a missing child working directory.
Start in another directory, use `Set-Location`, and check the child's cwd and nested
project selection. Exercise accented and Chinese installation paths. Check the script
bytes as well as the command output. Windows PowerShell 5.1 can interpret BOM-less
UTF-8 as ANSI. Preserve earlier launcher hashes during a format change
([ADR 0204](decisions/0204-shell-runtime-binding.md)).

## 2026-12-16 — Run launchers with another installation selected

A project override can hide selection of the wrong user store. Run the same Bun launcher
from a project and a directory with no project value. For empty declarations, have the
child call `shine env get` and count launches separately. Use a custom directory named
`.shine` for Native Live and source it under both Bash and Zsh with unset-variable checks
enabled. A shell-specific variable can be absent in the other shell. See
[ADR 0204](decisions/0204-shell-runtime-binding.md).

## 2026-12-16 — Check the old command during a blocked upgrade

A receiptless link switched before the snapshot lock wait. Editing user Env during the
wait correctly stopped the upgrade but left the command dangling. Check the link while
blocked, after rejection and after recovery. Mix a receiptless link with a new command
in an ordinary category install. Publishing only the new receipt can strand the snapshot
and profile between two recoverable states. Repeat with a Live command gaining a transform
and a Snapshot link redirected after installation. A repair can have the same receipt
on both sides, so interrupt both marker publication and rollback cleanup.

Change only the second command’s metadata in a shared category. A first command may
advance its sibling’s inventory digest without changing the sibling source. Check the
exact committed transition before accepting the new digest.

Also exercise final self removal when changing the manifest schema. Hashing an empty in-memory manifest disagreed with the compatible
version written by the transaction. See [ADR 0203](decisions/0203-shell-launcher-compatibility.md).

## 2026-12-16 — Vary which upgrade domain writes first

Changing the App destination while Shell waited for its lock let Shell publish before
App rejected the batch. When only Sys needed work, changing the already checked App
receipt during the Sys lock wait had the same effect. Exercise both orders and a late
Sys failure after Shell and App actually changed. Compare outputs and receipts separately
from the exit status. Also change a second resource of the active domain during
the privileged lock wait. Checking only other domains let App and Sys commit their first
file and Shell overwrite an edited output. Then stall a third operation after two commits
to catch false rejections of the operation's own writes. See [ADR 0202](decisions/0202-first-action-upgrade-batch.md).

## 2026-12-16 — Exercise both lock waits with prepared inputs

Holding the Shell lock exposed a stale helper in the immutable runtime snapshot.
Holding the privileged lock while App already held its lifecycle lock allowed an
install after a user Env file appeared. Test these waits separately. Check the
destination and journal as well as the return value. A refresh can report a failed
file and continue with the next one.

Also nest the runtime and a project in the external checkout. Hashing every
checkout file rejected the first lock creation and the App receipt saved by an
earlier upgrade domain. Test the exit status even if the desired file was written.
Keep same-named files inside categories in the digest. Deny read access to
an unrelated project file too. Filtering after opening it still blocks installation.
See [ADR 0201](decisions/0201-lifecycle-inputs-after-lock-waits.md).

## 2026-12-16 — Resolve both sides of a Shell snapshot dependency

With `SHINE_CONFIG_DIR=../../state`, collapsing parent components in only the
launcher target hid an installed sibling during code review and cleanup. A lexical
collapse on both sides can still misidentify an external script when a directory
alias precedes `..`. Test both directions on a real filesystem. While waiting for
the lock, retarget an alias without editing the launcher, including a switch
between scripts in the same snapshot.

## 2026-12-16 — Test the selected command when only a helper changes

A test that pre-grants the selected command can miss a gap in shared code review.
Start with only old grants, then grant only the unselected sibling. Check the code
boundaries and try automatic confirmation before testing the positive path.

Keep a valid inventory receipt for A and drop only B's receipt. Leave B's launcher
in place. Verify B still requires authorization, then remove A and check both the
tree and the reported effects. On Windows test a lone CMD shim as well as a mixed
pair. A conflict prevents ownership without ruling out a dependency.

A category can finish publishing its tree before the last command saves its receipt.
Fail that later write, retry through the CLI and check the resulting receipts and
summary before removing the first command.

## 2026-12-16 — Test the first visible mode

A post-publication chmod left a rendered file readable under umask 022 and outside
the recovery journal's expected mode. Inspect the stage and interrupt immediately
after publication. Verify recovery for both a new file and a replacement.

## 2026-12-16 — Identity selection can fail before a prompt

Windows cache fallback relied on a stored prompt result, which did not exist for
an invalid drive-relative path. Classify the error itself and check the backend
and child logs with a matching age cache and a valid GPG source.

## 2026-12-16 — Remove the writer before testing the other consumer

A reviewed helper update for Shell command A left B with only the previous inventory
digest. Removing A removed the sole current proof of ownership. Test upgrading B after
removing A, including rollback of the first update. Keep the inventory transition
separate from any change to B's own command source or trust.

## 2026-12-16 — Review the whole selection before the first backend call

A GPG file in a file group was decrypted before the command encountered a Workspace
source requiring age identity review. Checking only the individual decrypt call was too
late. Capture and inspect selections across groups before decryption. Test with different
backends and assert an empty tool log on refusal, including version probes.

## 2026-12-16 — Retiring a source can also remove a restriction

An old project catalog can mark a key sensitive even when its name and user metadata
look harmless. Dropping the catalog and displaying the user values can reveal that key.
Test a custom key with conflicting catalogs and with a missing old directory. Keep
redaction independent of the old directory's availability. Creating a new project must
also avoid writing a historical source selector that triggers this protection.

## 2026-12-16 — Recheck sources at the next destructive boundary

A pull that waited behind another lifecycle operation could still clean a deselected
mirror. Verify the saved input after waiting, staging and fetching. A detached mirror
reused as an external directory can also carry development trust across repositories.
Resolve parent aliases and keep reserved paths out of local development enrollment.
Test recovery after selecting a previous cache or installed tree as an external source.
The journal can describe the expected bytes without authorizing that new use.

## 2026-12-16 — Kill the switching process between publications

An error-return test runs rollback code that a killed process never reaches. After
publishing a new mirror with the old link still saved, an offline pull could leave
the new checkout visible and the previous one stranded. Kill a child at each
rename and config boundary, take the old remote offline and check local edits
after restart. A competing directory must survive a failed recovery unchanged.

## 2026-12-16 — A managed checkout keeps its path across source changes

A development grant scoped to the overlay directory could follow a replacement
repository. Compare the configured selector, Git origin and synchronized commit
before deriving trust. Test branch changes with byte-identical repositories,
failed relinks and ordinary edits separately. On Windows, release staging handles
before directory moves and compare file identities again after publication.

## 2026-12-16 — Check the next operation before adopting an existing script

An ordinary install could turn a byte-identical file from an old checkout into a
receipted Shell script that uninstall would then delete. Test install through
uninstall, including equal bytes, partial category removal and an added sibling.
A helper created by a previous install needs its own proof for upgrade. An equal
file found on disk must never acquire that proof merely by being present.

## 2026-12-16 — Check where a delegated operation writes

An up-to-date local clone still wrote `FETCH_HEAD` inside the mirror through
`--separate-git-dir`. Check worktree and shared Git metadata before status and
pull. Test SSH transfers on the receiving side in both directions, including an
omitted destination. Confirm that a rejected download never reaches the copy tool.

Switching the mirror link while reading an asset let export replace the old file.
Recheck after staging, and distinguish a safe entry replacement from an in-place
write through a hard link. An owned App destination shared with a mirror file
changed both names on forced overwrite.

## 2026-12-16 — Check program ownership and mirror location independently

A self-installed program kept the same receipt, file identity and digest when an
inactive mirror became a link to its directory. Uninstall still removed the program.
Test both directions of redirection and check the config, receipt and domain locks
after refusal. Move the program out manually and verify that a retry can retire the
stale receipt without writing to the mirror. Change a directory link from a staged
version probe to exercise the final upgrade check.

## 2026-12-16 — Inspect transient files before their owners exit

A clean directory after exit can hide writes. Redirect `R/run` or the system temp
directory into the mirror and assert that the SSH or decryption stub never starts.
Check the reverse direction too. Pointing `R/overlay` to the parent of `R` once let
`task save` create both its lock and registry. Check for locks even on a no-op Trust
revocation or a missing Broker policy. Keep list operations available.

On Linux, unlinking a staged file and immediately recreating it under the same name
reused the inode and cleanup removed the replacement. Keep a file handle open through
the identity check. A rename-only test misses this case because the old inode stays live.

## 2026-12-16 — Change the directory binding while keeping recovery bytes intact

A Shell launcher could pass review through a redirected bin directory, and App
recovery could take a lock before rejecting a redirected backup parent. Test the
redirect before execution and during a lock wait. Also point the mirror at the
existing private file directory so all fingerprints still match. Verify that
refusal preserves the journal and rollback, then restore the binding and recover.
For in-place writes test a final symlink separately from a parent alias.

## 2026-12-15 — Test the last write destination before any earlier side effect

A workspace with a writable first source and a mirror-resident second source exposed
partial sealing. Check the complete selection before creating a lock. For file groups,
point the process temp directory at the mirror as a separate case. For state migration,
seed an old update cache and a valid global edit alongside the blocked workspace.
Verify that all three survive and that dry-run remains available.

## 2026-12-15 — Check each output component and keep recovery writes available

Windows path normalization can erase `file/..` before the resolver notices the file.
Anchor first, then inspect components in order. Test both force modes and report formats.
On Unix a dangling mirror link must reserve its missing destination while still allowing
a user to disable a proxy. Test a backup alias independently of the migration source.

## 2026-12-15 — Test writes inside an inactive mirror and preserve pre-existing clone paths

With no Git setting, a project under `R/overlay/sub` accepted an Env edit and gained a lock.
Check the destination for every scope before starting a backend. Keep a global edit from the
same cwd as a positive control. A failed first clone also deleted a user's file under the old
fixed staging name. Seed that directory before testing both successful and failed clones.

## 2026-12-15 — Check mixed completion candidates with a broken source

Receipt-only update completion survived an invalid mirror while uninstall returned early.
Exercise both top-level and domain uninstall with the same broken source. Keep private App
receipt permission checks and verify that install offers no fallback source candidates.

## 2026-12-15 — Test directory access and receipt type during completion

An overlay passed metadata checks but denied enumeration, exposing shadowed base commands.
Test the root and individual subdirectories with a different command in each layer.
Opening an ordinary installation manifest backed by a FIFO also stalled Tab. Exercise each
domain without a writer and verify that other readable receipts still contribute candidates.

## 2026-12-15 — Recheck what a command can release or remove after a view change

A project marker alone changed catalog redaction. Test a sensitive key in the user base,
not only a manual overlay. A Broker session without mappings can still serve file and
Workspace requests. Check identity overrides before opening it. Test whole-domain uninstall
in a former external preset directory without receipts. For export, change a destination
alias while the initializer waits, including when no competing config was published.

## 2026-12-15 — Test optional inputs at the command boundary

A schema warning reopened user settings after registry-only dispatch. An unconditional
project read stopped disabled proxy passthrough, and Workspace previews read Env files
they never used. Test each operation with unrelated inputs broken and a positive control
that still needs those inputs. For discovery, place a valid parent above a directory or
dangling link at the nearest marker. An `is_file` filter silently selected the parent.

## 2026-12-15 — Check mirror presence and export destinations independently

A dangling checkout link passed an existence check as missing, exposing lower Env values.
Inspect the entry itself and test checkout creation between load, preflight and commit.
A separate export test must target the mirror's parent with an `overlay/` file in the source.
Checking just the destination root missed that write, even though direct writes were blocked.

## 2026-12-15 — Verify source selection independently of cwd

An empty project marker used to select Embedded in tests with explicit state. That
fixture hid a different catalog outside the project. Use a temporary implicit home
for Embedded, explicit state for an empty external tree, and exercise both with a
broken marker. Check `SHINE_PRESETS` across task cwd changes as a separate case.

## 2026-12-15 — Keep duplicate proxy rules visible until authorization

Project merging retained the last mapping while a toggle edited the first. A successful
disable could therefore leave injection enabled. Check both orders and repeated equal
entries before merging. During backend waits, a project can introduce a new disable even
if no project input existed at review. Rediscover the project before launching the child.
Installation and removal could still replace or delete every match. Test the locked
editor with a complete launcher set, both TOML representations and Windows case variants.
After manual repair, replace the mapping and verify the disabled switch survives.

## 2026-12-15 — Recheck configuration after acquiring the domain lock

A new Env file could appear while Shell waited for its lock after CLI prevalidation.
Hold the Shell or Sys lock and observe the App lock before changing the input. Check
the failure before any receipt write. For self uninstall, apply the expected proxy
rule removals to the original snapshot before comparing it with the next review.
Otherwise legitimate proxy removal can interrupt the remaining Shell cleanup.

## 2026-12-15 — Test encryption inputs separately from the output path

A global destination still let the cwd project select both the plaintext and recipients.
Use distinct same-name inputs and have a fake backend check stdin and recipients. Also
assert zero backend calls for a key defined only in the other scope.

## 2026-12-15 — Keep a broken project boundary in place

With a directory named `shine.config.toml` below a valid project, `env get` returned the
parent's value. `Path::is_file` also hides failed metadata lookups. Continue walking only
on confirmed absence. Test with a distinct parent value and completion candidate, and
check that failed writes and migration leave the tree intact.

## 2026-12-15 — Bind overrides before changing cwd and limit implicit Git discovery

Exercise relative overrides with same-name alternatives after a task changes cwd. Trimming
an absolute path derived from `.` can select a sibling when the cwd ends in whitespace.
Lossy home expansion and error-tolerant completion parsing can also select other registries.
Test real completions with native operands and seed the release cache for task save/info.

A clean parent checkout can be fast-forwarded even when it ignores the whole runtime.
A borrowed gitfile can make Git report the expected root while sharing the parent's index.
Check the metadata binding and retain a real linked worktree as a positive control.

## 2026-12-14 — Test upgrade grouping with transformed Shell commands

Changing a template input produced a separate `shell_rendered_replace_transaction` step.
One unrecognized diagnostic made the entire batch lose its preset groups. Exercise a real
template update and mix unknown diagnostics with ordinary changes in another preset.
Check both the group headings and the diagnostic text to catch silent omissions.

## 2026-12-13 — Keep Ubuntu eza key conversion retryable

Writing directly to the APT keyring left an empty file after a failed download. On retry,
GPG prompted before overwriting it, which failed without a terminal. Run GPG in batch mode
with output redirected to a temporary file. Publish the key with mode `0644` only after both
download and conversion succeed, and clean up the temporary file on exit.

## 2026-12-13 — Preserve Sys fragment text inside command guards

Indenting every line under `when_command` moved shell here-document and PowerShell here-string
terminators and changed multiline values. Indent only generated integrations. Keep fragment
text intact, separate the closing guard with a newline, and supply a no-op for empty or
comment-only Bash and Zsh bodies. Exercise the composed text in a shell to catch parse errors.

## 2026-12-13 — Distinguish missing Broker sources from unreadable ones

`Path::is_file()` silently skipped a directory or failed metadata lookup, allowing a policy
to omit a configured layer. Share `capture_sources` with local execution and check the opened
handle. Include a valid source in rejection tests so the empty-workspace error cannot mask a skip.

## 2026-12-13 — Recognize structured Preset inputs in both TOML forms

`preset validate` accepted `[[files.env]]` but migration rejected it, blocking global upgrades
even for an uninstalled category. In `toml_edit`, an array of tables cannot contain legacy
strings. Leave it intact and convert only string arrays. Test both forms alongside legacy
entries so unrelated mappings and comments survive migration.

## 2026-12-13 — Include the SSH target in file policy enrollment and review

Two deployments with identical file descriptors shared an automatic policy name. Enrollment
replaced the first host's policy, and a descriptor-only review hid host changes. Test identical
deployments on two hosts, legacy names and explicit updates separately. The name identifies a
record; only an explicit update on its original host can replace it.

## 2026-12-13 — Preserve JSON numbers before comparing managed keys

Rounding a whole JSON object through floating point changed unrelated settings and made
adjacent large integers share a receipt hash. Keep number tokens through JSONC conversion,
merge and recovery. Check output text in regressions because parsing both sides through
the same lossy reader can hide the bug. A legacy rounded hash cannot prove ownership of
a different exact value.

## 2026-12-13 — Check dotenv import targets against one another

On a case-insensitive directory, two mode spellings could read one source and pass both
absent-target checks. The second write then failed after earlier files were published.
Use the existing source directory entries to distinguish aliases from independent names
before preview or publication. Forced replacement cannot resolve a collision within the batch.

## 2026-12-13 — Check the closing dotenv delimiter

Bun could consume subsequent variables when an odd run of trailing backslashes escaped a
closing single quote or backtick. Node read the same file correctly. Reject odd runs during
rendering and round-trip even runs through both readers without changing the value.

## 2026-12-13 — Validate the Sys profile target after item selection

On macOS, bootstrap could render `starship init bash` into a profile loaded by `.zshrc`.
An item's shell list only determines automatic selection. Check the platform, OS and shell
before planning any profile rebuild, including batches with no item-specific integration.
Exercise explicit IDs and filtered selections separately from the empty and unrecorded cases.

## 2026-12-13 — Resolve Homebrew again when starting a package install

Bootstrap could detect `/opt/homebrew/bin/brew` and then fail to start `brew install` with
a restricted PATH. An earlier item can install Homebrew without changing the parent process's
PATH. Resolve both formula and cask invocations through the detection lookup at execution time.
Test a newly present executable and a competing PATH entry in the same runtime.

## 2026-12-13 — Quote arguments that start with an equals sign

Zsh expanded `=git` in a copied task preview to the Git executable path and rejected unknown
names before launching the task. Check the prefix in the Unix argument encoder so ordinary
`KEY=value` arguments stay readable. Compare the copied command's argv and exit status with
direct execution in a clean Zsh session.

## 2026-12-13 — Self-uninstall must review scripts from previous shells

A Zsh completion install left `shell/profile.sh` behind when self-uninstall ran from Fish.
Account startup discovery already considered every Shell type, but the Shell removal plan selected
only the current script path. Derive distinct managed paths from all supported Shell types and
check each file against the renderers for its own path. Keep the existing shared-installation
protection and bind the approved removals to the Shell transaction.

A copy that appeared on PATH while uninstall waited for the Shell lock previously caused a
late failure after script deletion. Compare the approved program inventory again before the
first Shell effect, after lock waits. A new receipt can also change the approved set even if
every discovered copy now qualifies for removal. Preserve scripts with multiple hard links.
Recheck rollback destinations after inventory verification and before moving each script,
since a rename can replace a file that arrived during review.

## 2026-12-13 — Validate existing GPG recipient lists during migration

`state migrate` could advance the runtime schema and clear the update cache while a project
or default workspace still contained an unreadable `gpg_recipients` value. Check the final
string array after legacy key conversion in the shared preflight. Default workspaces may be
partial, so full workspace parsing cannot provide this check for every target.

## 2026-12-12 — Keep targeted Sys upgrades within the bulk selection

Matching an explicit ID against the catalog alone let `upgrade sys/<ITEM> --yes` install a
new resource. Pass the operation into the shared selector and check current OS managed records
again after approval. Exercise completion with a same-named App category, since its short
aliases can otherwise reintroduce invalid `sys/` candidates.

## 2026-12-12 — Account for private resources in App update checks

Enabling automatic decryption alone can add a pending step while both auxiliary files remain
current. Include secret assessments in lifecycle outcomes even without an ordinary file receipt.
Keep conditional adoption distinct from creation and report manual export without suggesting
reinstallation. Check the same category with an independent pending update as well.

## 2026-12-12 — Check manual refresh eligibility separately from file differences

An evaluated manual generator could suggest refresh for a new file or a changed destination.
Without a trigger it compared the static placeholder with the installed snapshot. Share the
refresh receipt check, retain destination changes for inspection and report missing trigger
names without values. Keep upgrade and refresh hints for eligible siblings in the same category.
Check the whole category before advising installation of a new file. Even a single-file query
can otherwise recommend an install that overwrites another generated file with static fallback.
Check JSON refresh against saved exceptions before applying proposed ownership changes.

## 2026-12-12 — Select installed App categories before assessing content

An unused template could fail global update. A destination conflict could also admit an
uninstalled category to alias resolution and generator evaluation. Select categories from both
receipt stores before assessment. Keep new files in selected categories and short-circuit an
empty selection because Core treats an empty category list as the whole catalog.

## 2026-12-12 — Check the whole encoding pipeline before sending OSC 52

`copyfile` sent an empty clipboard update after a failed input redirect because `tr` succeeded.
Capture the payload in a separate assignment with `pipefail` inside the command substitution.
Use the pipeline status to distinguish valid empty files from failed or partial encodings.

## 2026-12-12 — Serialize first-run configuration creation

Concurrent `shell list` processes treated another process's first save as a stale edit.
After observing a missing global config, recheck under the runtime configuration lock. Prepare runtime
directories before publishing defaults so a blocked directory leaves no new config.
If another writer wins, reload its settings and resolve project overrides, preset paths and
environment layers again. Ordinary edits still require the original snapshot.

## 2026-12-12 — Preserve unchanged TOML arrays of tables

`preset unlink` rewrote unrelated `[[env_proxy]]` rules as an inline array and lost their
comments. `toml_edit` represents an array of tables as a separate item, so checking only
`Item::as_value()` missed it. Compare tables by key and array elements in order before
replacing a node during a whole-config save. Skip unchanged tables before pruning empty
ones so an explicit empty `[env]` section keeps its comments.

## 2026-12-12 — Reserve final Surge subscription node names

A generated `HK (2)` can collide with a provider's literal `HK (2)` in either input order.
Allocate names after connection-signature deduplication and check each candidate against
all names already emitted. Skipped connections consume neither names nor suffix numbers.

## 2026-12-12 — Propagate Sys manifest errors during whole-preset trust review

Ignoring a Sys manifest parse failure let `trust inspect preset` report an incomplete inventory
and `trust grant preset --yes` authorize the Shell requirements collected before the error.
Use the optional Sys loader so only a missing current-platform manifest skips Sys enumeration.

## 2026-12-12 — Preserve the original text of Surge include directives

Splitting on every comma changed quoted subscription URLs. Appending at the end of a line
placed local references inside trailing comments. Scan operand boundaries once per directive
and use the original text for all references and delimiters that the artifact keeps.

## 2026-12-12 — Derive the native recipients shown by identity list

One identity file can contain several native keys or omit public comments entirely. An old
comment can also name a different valid recipient. Use `age-keygen -y` on the native lines.
Phone and Secure Enclave stubs carry public metadata that can be listed offline.

## 2026-12-12 — Isolate output-path errors during batch image planning

Adding `.compressed` to a valid input name can exceed the filesystem's component limit.
Record the output lookup failure against that input so other images can finish. Keep every
input in the source protection set, including images whose own output lookup failed.
Even a valid final name can be too long to serve as the prefix for a temporary name.
Use a short, independently named temporary file in the destination directory.

## 2026-12-12 — Let age try the configured identities

A commented Secure Enclave key or an unused SE identity alongside a matching native key
blocked decryption when the plugin was absent. Reference age could decrypt the same input.
Keep capability checks in hybrid candidate selection. After selection, pass every configured
identity to age and preserve its outcome.

## 2026-12-10 — Restore the terminal before replaying SIGINT during OSC queries

The default SIGINT disposition can terminate a query while echo and canonical mode are off.
Arm the interrupt notification before changing termios, wait for it alongside the terminal,
and restore the complete saved settings before redelivering the signal. For SSH, query before
allocating session resources. A PTY regression synchronizes on the actual OSC query bytes.

## 2026-12-10 — Keep upload glob anchors literal

An upload from `project[1]` matched files in its sibling `project1` because glob expansion
interpreted the session directory as part of the pattern. The same happened with a bracketed
home in `~/` uploads. Escape the inserted directories before joining the caller's glob suffix.

## 2026-12-09 — Complete uninstall targets after source removal

An installed category disappeared from uninstall completion when its source was removed,
even though its receipt still supported uninstall. Combine source and receipt identities
before rendering candidates. Each uninstall entry point accepts its own category and
command forms, while update also accepts individual App files.

## 2026-12-09 — Unlink only settings owned by the active config

With `SHINE_CONFIG_DIR` set, the effective preset directory can be present even when the
project has no link. Saving after that check replaced the project file and changed its Unix
permissions. Remove `presets_dir` and `external_shell_mode` from the active layer and write
only when at least one key existed.

## 2026-12-09 — Select preset sources before Git discovery

With built-in presets, the state directory can sit inside a project checkout. Running Git
discovery from its preset cache once fast-forwarded that project. Use the resolved base
source kind to select pull targets. An external source can legitimately be a repository
subdirectory, so keep ancestor discovery for selected sources.

## 2026-12-09 — Resolve clone destinations in Git's working directory

With a relative state directory, passing the entire staging path to Git created a second
state directory inside the first and the final rename failed. Clone from the staging parent
using the directory name. Shine validates, cleans and publishes the full staging path.

## 2026-12-07 — Permission ownership in batch upgrades

An unchanged App template can contribute environment permissions while another App is upgraded.
Use the request scope or recorded permission owner to group effects. Counting visible changes
can place another preset's permission under the one being updated.

## 2026-12-06 — Git source paths and repository discovery

Clone runs in the state directory and fetch in the mirror. A relative Git source passed to
both can silently select two different repositories. Anchor it when accepting the link.

Preset pull reads Git's absence diagnostic to skip plain source directories. Pin `LC_ALL=C`
on its repository-root probe and match the full diagnostic, since other errors can contain
the same words in a path. Keep the caller's locale for synchronization.

## 2026-12-06 — Recover an overlay with an invalid environment file

Parsing the current overlay's `shine.env.toml` before a pull or unlink blocked both ways to
recover a clean mirror after its upstream committed malformed TOML. Resolve source selection
first and validate environment values when the next operation consumes them.

## 2026-12-06 — Seal each physical source once

Deduplicating only the locks left two paths to the same source in the write list.
The first write changed the file, so the second failed its snapshot check.
Deduplicate the sources before locking, capturing and writing them.

## 2026-12-06 — Runtime migration targets and TOML edits

An unchanged project once blocked global migration when its write lock was unavailable.
Validate every selected target before cleanup, then schedule only changed recipient or workspace
files. Carry the selected workspace into remediation hints and trim legacy age recipients for
recognition and decoding, as encryption does. Preserve value decoration when replacing TOML
version numbers so inline comments survive.

## 2026-12-06 — Legacy service checks and cleanup scope

A failed service-manager query retains the last successful finding for automatic reminders.
Build the explicit check summary from the current probe results so a cached finding cannot
turn a failed query into a cleanup instruction. Scope the cache to the paths the platform
actually probes, and use the same account-scope check when previewing and applying service removal.
Comparing path spellings alone blocked cleanup from a relative path or symlink to the default
directory. Accept the exact default path even when absent. For any other spelling, require
both directories to resolve successfully to the same path.

## 2026-12-06 — Self-installation and release validation

Unix file modes include the file type. Pass only the source access bits to privileged
`install -m`. A successful copy of a `0700` or `0550` program can replace a working binary
with a root-owned file the caller cannot read to [record its receipt](../../cli/src/self_install/receipt.rs).
Reject unsuitable modes before elevation and recheck before copying. Test with an existing
destination and compare its contents, ownership, receipt and configuration even on failure.

Probe the staged release before moving the running binary. Falling back to
the release tag could report success for an unlaunchable program and copy it to the configured destination.
Keep environment sidecar parsing out of both binary commands so a malformed project or
global sidecar cannot block program maintenance.

## 2026-12-06 — Windows NRPT queries and namespace changes

A failed PowerShell query once let uninstall discard the receipt for a live rule. Treat cmdlet
errors as terminating and check process success before interpreting empty results. Querying
by item marker returns the same rule for its old and proposed namespaces. Comparing those
namespaces as file paths blocked migration, and removing the old resource by marker would
also remove the updated rule. Update the identified rule in place. Check the rule ID and
receipt across a second apply, and retain both on an uninstall query failure.

## 2026-12-04 — Match Shell queries to their evidence

A catalog entry may need template inputs that are absent until installation. Probe the receipt
and launcher before comparing deployed content. For available Shell shorthand, a missing App
category is a normal lookup miss; malformed metadata in a matching category is still an error.
Completion reads the selected configuration root and the effective category manifest, even
when an overlay inherits the script itself. Installed update targets come from receipts, which
can outlive their preset sources.

## 2026-12-04 — Keep preset authoring checks aligned with their inputs

Shell source existence depends on the captured category tree. Check explicit references even
when platform selection skips them, and use the runtime's relative path rules when matching
executable bundle entries such as `./tools/report.sh`. A validation error can contain a TOML
source line inside its message even after its path is removed. Build plan diagnostics from
stable codes and numeric locations. In a fixture, attach invalid host observations to the
named case so independent results survive.

## 2026-12-04 — Preserve the declaring layer when resolving preset sources

A project preset link stores its source and Shell mode together. In a project file, omitting
`snapshot` can re-enable an inherited `live`; unlink removes both keys to resume inheritance.
For manual overlays, compare against the active file's own selection before skipping a save.
An inherited directory still needs a project key when the user explicitly links it.
Pull selects the effective overlay even before its first clone. Mirror ownership checks still
need the configured global mirror path when a manual overlay takes precedence.
A literal directory such as `~shared` stays relative after tilde expansion and resolves from the
configuration file, including when Shine runs in a subdirectory.

## 2026-12-03 — Preserve App file identity in update output

Global update must show occupied destinations for installed Apps even when there are no
pending writes. A blocked category also rules out an aggregate upgrade hint. Match detailed
file rows by category and relative source because display names can repeat. For upgrade
totals, distinguish cache and hook work by its effects. An ordinary source can be named `purge`.

## 2026-12-03 — Match self-uninstall candidates in their original context

Bash and Zsh generate different completion code at the same managed profile path. Compare
the complete file against the renderers for that filename using the installed command set.
Resolve the user `self_install_dest` relative to its configuration file. Leave legacy project settings intact.
Compare directory entries so a separate symlink to the installed executable keeps its setting.

## 2026-12-02 — Select the snapshot write path before checking for changes

Excluding only changed, journaled categories from direct materialization lets a second read
turn a current snapshot into an unjournaled replacement. Select direct materialization by
the commands' rendering requirements. An untransformed selection either skips the tree or
journals its replacement.

## 2026-12-02 — Resolve only claims that can overlap

Resolving every App parent before comparing names lets an unrelated symlink loop block Shell
uninstall. Filter single-file candidates by platform-normalized name, then resolve their parents.
A recursive purge still needs every candidate. A Shell output belongs to the reserved directory
under [ADR 0182](decisions/0182-shell-output-directory.md).

## 2026-12-02 — Match file claims and identities to the operation

Two identical paths can still conflict when one is an installation target and the other is a
rollback sibling. Check declared paths, receipts and pending transactions before preparing
writes. For Shell loaders, use the same standalone marker-pair validation for installation and
removal. For Sys loaders, reversing two unchanged phases changes startup behavior and must
change the owned-block identity.

## 2026-12-01 — Check profile boundaries before preparing changes

An unmatched Sys opening marker makes every following line look owned to a line-based remover.
Check the legacy, pre and post pairs together before editing. On a shell switch, compare the
original and expected text before converting an empty result into a file removal. An existing
empty startup file and an absent file are different states.

## 2026-12-01 — Preserve the complete profile across the first rename

A missing startup file can mean its original is staged and the edited replacement has yet to be published. Merging only the original Shine blocks into an empty string loses personal commands. Restore the staged bytes in this case and retain the backup until all file restorations are durable. Exercise both a failed replacement write and a failed removal during recovery cleanup. For Shell sentinel recovery, distinguish a staged rename from a user deletion after the action was applied. For Sys profile rollback, retain tighter permissions on an edited replacement, including when recovery resumes after restoring the bytes.

## 2026-12-01 — Match resource work to the installed ownership

A missing personal-only App target was recreated as an empty object on relocation. Preview could
also fail on an unused template variable. Check which keys each side owns before rendering content,
staging rollback bytes, or creating a destination. For file-backed DNS, include the resolver file
in Sys ownership checks and recognize the exact two-file intermediate state during migration.

## 2026-12-01 — Check the transition before releasing an App receipt

Check both paths of a recorded Copy backup during uninstall and stale pruning. A missing destination
can still own a backup. In a fallback restore, replace the managed file with the backup so a failed
move leaves the managed bytes available for retry. Static moves need an applicable relocation action
covering the old path. For JSON merge, compare old and new key sets and check new claims before writing.
Matching bytes can require a first receipt even when the generator uses its static fallback.

## 2026-12-01 — Keep App ownership and lifecycle decisions consistent across commands

An alternate spelling of a claimed destination can address the same file on macOS and Windows.
Check the ownership key before choosing a backup or a fallback write. Legacy uninstall selects
the latest receipt per logical source even when its metadata is gone. Read only the selected
categories for teardown. Use the recorded install strategy to distinguish local edits from changes
introduced by the next preset. Include stale removal when deciding which post-upgrade hooks need
review, then dispatch reviewed hooks only after their category actually changed.

Compare an installed hash only under the strategy that produced it. Compare desired ownership
separately so matching bytes can still change what uninstall removes. Check private and ordinary
journals through the same planner gate for generator refresh and artifact operations.

## 2026-12-01 — Derive App upgrade decisions from the receipts that authorize them

A category remains installed while either its ordinary or private secret receipt survives. Capture
that scope before applying secret changes. Inspection and upgrade must agree on newly added files.
Use the latest receipt per logical source to plan and execute stale removals, then retire its older
receipts without touching their historical destinations. Only an unchanged copy without a backup
frees its destination on removal. Restoring a backup or removing managed JSON keys leaves a file.

Filter files by approved steps before resolving destinations, rendering templates or assessing
generators. Unused legacy path annotations and template variables cannot block a global upgrade.
Explicit generator refresh must select the latest source receipt before checking its destination.

A persistent backup belongs to its receipt even when its bytes are missing. Check backup claims
when admitting a destination or rollback path, including backups planned for the same installation.
Resolve qualified inspection targets against installed candidates before interpreting a display alias.

## 2026-12-01 — Preserve App ownership when a destination changes

Install must detect a receipt at the old destination before replacing it by source. Only upgrade
can relocate that file and restore its backup. A targeted prune can release a destination only
within its receipt scope. Inspection must report another source’s claim before reading the file.

## 2026-12-01 — Compare App receipt paths by component

A receipt can retain redundant separators from older metadata. Compare the category and resource
path components when looking up ownership, detecting stale entries, and checking action receipts.
Bind execution to the exact resource spelling in the approved action. Two effective destinations
for one source cannot be represented by the manifest.

## 2026-11-30 — Preserve source selection during validation

A missing manual overlay can expose a base metadata edit that the user never selected. Fail
capture before planning it. Candidate validation also needs the original source layers: Shell
resolves Bun dependencies from the script's layer. Validate the proposed bytes on that snapshot.

## 2026-11-30 — Recheck the source tree at each review boundary

A successful byte comparison for every previously listed file cannot detect new overlay members.
Recapture the edited categories before migration backup and apply. Capture executable intent with
file contents so packing and materialization agree on the same input.

## 2026-11-30 — Keep sensitivity flags and captured file identities intact

An unreadable overlay catalog can hide a custom variable's sensitivity flag. Only a missing
entry permits base lookup. Filesystem snapshots also need the original native path alongside
the normalized key, since two Unix names can normalize to one entry before migration or validation.

## 2026-11-30 — Bind create-only writes and overlay reads to their original selection

Project initialization can race another creator after ancestor discovery. Hold the runtime configuration lock and
publish a complete private project file with create-only semantics. Ordinary configuration saves
use atomic replacement, including the first global save on filesystems without hard links.
During export, keep the selected overlay directory open through enumeration and reads. An
enumeration error must stop export before destination creation, since a missing name in an incomplete
inventory could make a forced export overwrite a user's file with embedded bytes.
Different logical names can also refer to one output entry. Resolve their source precedence
on the destination filesystem before publishing either file.
Track Git mirror ownership independently of the active manual overlay.

## 2026-11-25 — Keep one update source and refresh execution trust

A separate compatibility capture could report migration requirements for a different revision
than the installed-status query. Sharing the whole runtime across static inspection and explicit
generator evaluation also retained revoked grants. Capture the effective source once for the
update and reload persistent trust when entering the evaluation phase.

## 2026-11-25 — Unix login names can disagree with process privileges

A missing or stale `USER` could send installers and privileged file writes down the wrong
path. Both authorization and execution use the effective UID. The runtime assembly regression
exercises a missing login name and one that contradicts the process identity.

## 2026-11-22 — ccenv must clear inherited Fable aliases

- **Symptom**: a provider overlay that omitted `ANTHROPIC_DEFAULT_FABLE_MODEL` could inherit the
  parent shell's Fable mapping and select a model from a different provider.
- **Rule**: keep Claude Code's managed model aliases in the fixed cleanup list. Test with an
  overlay that omits the alias everywhere, since built-in provider keys can mask missing cleanup.

## 2026-11-22 — Check Unix program removal before self-uninstall cleanup

Installing into a protected directory can succeed through elevation. The uninstalling account
needs write and search permission on the parent to unlink the executable. Check access during
preview and before cleanup, while the user still has the receipt, configuration and program.
A symlinked startup file is a separate case. Report it for manual inspection and leave its
target alone while collecting independently owned state.

## 2026-11-22 — App destination matching must compile on Rust 1.90

- **Symptom**: an `if let` match guard in App destination resolution compiled on the pinned
  development toolchain and failed the Rust 1.90 MSRV check with `E0658`.
- **Fix**: match the resolved category root and legacy annotation as a tuple. Keep the category
  root ahead of the annotation and preserve the default destination fallback.
- **Verification**: use `cargo +1.90.0 check --locked --workspace` for syntax compatibility and
  run the existing App destination regressions for behavior.

## 2026-11-17 — Surge module inventory can include a detail line

- **Symptom**: Surge Mac 6.11.0 listed modules successfully, but both artifact operations rejected
  the inventory before attempting a native state change.
- **Cause**: the CLI added a more deeply indented type and metadata line after each module state
  row. Shine expected a state on every nonempty line.
- **Rule**: query `surge-cli --raw module list` for discovery and verification. Read the exact
  name from the JSON summary, cross-check detailed records when supplied, and reject duplicate
  target identities or inconsistent state.

## 2026-11-17 — App install must plan the generator fallback when its gate is absent

- **Symptom**: Surge install with only the primary subscription configured was blocked by
  `secret_input_identity_unavailable` for the optional WGet Cloud subscription.
- **Cause**: the installer checked `when_env` before executing a generator, but the Plan
  requested its secret identity and script permissions even when execution would use the fallback.
- **Rule**: bind the missing gate to the install Plan, assess the static fallback, and require
  opaque secret identities for enabled generators. Revalidate before writing so enabling a
  generator after review invalidates the old approval.

## 2026-11-16 — Empty reviewed bootstrap IDs cannot mean implicit selection

- **Symptom**: Core accepted an empty bootstrap Plan, then executed default-profile items because
  the batch selector interpreted empty `requested` IDs as an implicit selection. CLI's empty
  early return hid the issue, but other approved-API callers could reach it.
- **Fix**: after approval revalidation, return an empty report for empty exact IDs. Regression
  tests cover defaults present/absent, changed IDs/shell approval rejection, and no business effects.
- **Related display boundary**: filtered-empty CLI results must escape profile names like normal
  headers; process tests cover control characters in named and default profiles, preview and execute.

## 2026-11-16 — Preserve bootstrap selection origin in CLI display

- **Symptom**: approved profile/interactive runs displayed `explicit items`, while dry-run kept
  the original source.
- **Cause**: approved execution correctly passes exact reviewed IDs back through selection, which
  resolves them as `Items`; the CLI displayed this execution source without its original context.
- **Rule**: retain the original source in the CLI observer. Never re-expand a profile after approval
  or add display-only metadata to Plan identity. Process regressions compare preview and approved
  execution for named/default profiles and both explicit-item spellings (ADR 0173).

## 2026-11-16 — Bind unselected PATH integrations to Sys approval

- **Symptom**: toggling an unselected PATH-only item's `profile_enabled` after review left
  profile enable/disable and bootstrap approvals valid while changing generated profile content.
- **Cause**: selected receipts were captured, but preserved integrations were only indirectly
  represented by permissions and code boundaries; pure PATH items can change neither.
- **Fix**: explicitly capture enabled composition inputs while retaining selected receipt binding.
  Init continues to capture the complete manifest. The regression exercises both toggle directions,
  successful fresh approvals and rejection before business writes through each approved entry.

## 2026-11-16 — Bootstrap Update does not mean software upgrade

- **Symptom**: already-installed items displayed `(update)` and entered the summary of code executing
  during bootstrap, although execution detected their presence and skipped the installers.
- **Cause**: display translated the generic action directly and grouped conservative code boundaries
  without checking the bootstrap step's action. The earlier layout fixture covered missing software.
- **Fix**: show installation `skip/run`, retain detection commands and profile changes, and describe
  skipped installation boundaries as retained trust requirements. Do not remove those boundaries:
  external script preflight still checks trust before execution's presence check.
- **Regression**: real embedded all-detected/mixed plans, missing external trust, operation-only
  consent, unchanged Plan/approval and invalidation after detection changes; color/TTY output covers
  both installation states without allowing real installation.

## 2026-11-16 — Inline permission lists must distinguish separators from path data

- **Symptom**: compact bootstrap review rendered one path containing `, ` identically to two
  separate filesystem permissions. Control-character escaping alone did not disambiguate the list.
- **Fix**: quote inline permission values containing commas, quotes, surrounding whitespace or
  the empty-cell marker. Keep ordinary paths concise and leave raw Plan identities unchanged.
- **Regression**: compare one comma-bearing destination with two destinations; cover script table
  cells, quote escaping, and unchanged approval data. This is display quoting, not shell quoting.

## 2026-11-13 — Installer PATH hints must cover login Bash

- **Symptom**: after following the installer hint on a fresh Linux system, SSH login still
  reported `shine: command not found`, although the binary worked by absolute path.
- **Cause**: the hint only wrote `.bashrc`; login Bash does not automatically read that file.
  Tests explicitly sourced the file and missed actual startup behavior.
- **Fix**: select the first existing login profile in Bash's precedence order. If it contains
  a common `.bashrc` source line (dot/source with HOME or tilde, optionally guarded by a file
  check), append a plain PATH export only to `.bashrc`; the login profile needs no
  write permission. Otherwise append to both entries, creating `.bash_profile` only if all login
  profiles are absent. Inspect only the selected login file, not lower-priority ones.
  A trailing comment must follow whitespace or a semicolon: `. "$HOME/.bashrc"#login`
  loads a different file and must retain the two-entry fallback.
  This heuristic targets ordinary interactive login/non-login terminals, not arbitrary shell
  control flow or PATH availability in non-interactive jobs. Do not execute user configuration
  during detection. Select and preflight the needed destinations without writing configuration.
  Inspect existing content there too, recognizing the plain export and both legacy guarded forms;
  print only the missing appends, with shared symlink/hard-link targets deduplicated. Use one
  `printf` redirected to a single target or piped to `tee -a` for identical additions to two files.
  New login files additionally receive an interactive-only `.bashrc` source statement.
  Reject LF/CR in HOME or the installation path before downloading or writing so generated
  statements and copyable commands stay on one line.
  Reject unusable files instead of shadowing them, preserve existing content,
  and provide a separate current-terminal command. Selection reflects the installation-time
  configuration; rerun the installer after configuration changes or a partial append failure.
  Repeated installation checks again; repeated pasting of an old hint is not deduplicated.
  Preflight is not a transaction: later write failures can leave an earlier append in place.
  Do not add a `.bashrc` source command to existing login files. Arbitrary early returns or
  later PATH overrides in user configuration still require manual adjustment.
- **Coverage**: start interactive login and non-login Bash with temporary HOME directories;
  verify profile precedence, existing source chains, repeated installation/loading, literal paths and
  unusable destinations. Feed pasted hints through interactive Bash stdin with history expansion
  enabled: `bash -c` misses `!` expansion in double-quoted paths. Single-quote special paths
  separately from PATH expansion. Both stored configuration and current-terminal hints use a
  plain `export`: repeated sourcing or nested shells may repeat a directory in PATH. File-level
  deduplication happens during installation, not on each shell startup. Fixtures never download releases.

## 2026-11-07 — Top-level errors need stderr-aware emphasis

- **Symptom**: upgrade failures used the same visual weight as ordinary progress output.
- **Cause**: the binary printed anyhow diagnostics directly, bypassing CLI color helpers.
- **Fix**: style the first summary line bold red and the cause heading bold using stderr support;
  retain the diagnostic text, error chain, backtrace, failure exit and already-reported marker.
- **Coverage**: process tests compare complete diagnostics with stderr attached to a terminal,
  redirected while stdout is a terminal, and with `NO_COLOR` set.

## 2026-11-07 — Verify Windows startup file security through the whole lifecycle

Replacing a PowerShell profile can retain its bytes and still change its owner or inherit broader
access rules. Shell moves the original into rollback before writing the reviewed result, so
preserving security only on in-place edits misses this path. Compare owner, group, DACL and named
streams across both paths and check that the rollback still contains its originals ([ADR 0165](decisions/0165-self-uninstall.md)).

When ACL tests launch `powershell.exe` from a PowerShell 7 CI session, clear `PSModulePath` on
that child process. Otherwise Windows PowerShell can find an incompatible security module and
fail at `Get-Acl` before the test exercises the file operation.

## 2026-11-07 — App manifest cleanup depends on both receipt stores

Coupling empty-manifest deletion to whole embedded-cache purge left empty schema 2 records after
external and targeted removal. Testing only ordinary entries also removed the old-client guard
while modified secret files still had receipts. Plan cleanup from both stores, then verify the
result under the App lock. Use the installed strategy for both Plan assessment and removal. After the last receipt commits,
a category retry must still review the empty guard even if it has no files left to select.
A v2.7.2 reinstall needs compatible sources and no newer App guard.

## 2026-11-06 — Check emitted bindings and capture order

Compare TypeScript shadowing cases against the pinned Bun transpiler. A type-only namespace can
vanish entirely, while a class name parsed as a type identifier still binds a runtime value.
Check direct calls on both sides of a replacement and verify the helper captured by a later
alias before recording its writes. Charge execution-scope lookup to the command budget and
reuse sibling results, including when testing whether a call can mutate a builtin.

Read a method after evaluating its receiver. Resolve ordinary writes and assign helpers against
the same capture evidence, including writes in closures. Rebuilding every alias for each unrelated
member write exhausted the node budget on a flat preset. Batch the writes and recheck only their
receiver and callee dependencies before the final effect comparison.

Exercise both skipped and evaluated arguments when checking optional calls. In a destructuring
fixture, place the loader call before and after the target that replaces it, and in the input
itself. These positions observe different values even when the call appears earlier in the file.
For ambient named exports, check the local declaration as well as the export spelling.
Pair a dependency in an `if` condition with the same dependency in its conditional body. For
receiver writes, contrast an unused function that could replace the receiver with a preceding
unconditional replacement. Check whether the assigned value is distinct and whether another
write could restore the original before the next use. Test restoration on both sides of that use.
Compare equivalent array and object patterns, and exercise a dependency from both a try body and
its finalizer. A local function declaration needs the same replacement check as an inline function,
including a control where the declared name has been reassigned.
For destructuring, pair numeric keys that collide with ones that do not. A rest target receives a
fresh value, and a definitely defined literal input skips its default. Check both cases against a
write that actually restores the original global object.

## 2026-11-05 — Budget binding lookup, not only the syntax walk

Deep blocks with many `var` declarations repeatedly searched the same ancestors. Namespace-aware
binding collection added a second parent walk, worsening the existing cost and delaying cancellation.
Resolve the nearest function/namespace binding boundary in one budgeted, cancellable walk and cache
ancestor results within that tree. Keep namespace binding scope separate from function capture
scope. Regression coverage checks terminal budget exhaustion and bounded sibling lookup while
retaining namespace shadowing; see [resource limits](architecture/code-analysis.md#resource-limits).

## 2026-11-05 — Audit semantic roles across syntax families

Per-example fixes left independent checks disagreeing about the same program: type operands
entered effect collection, unknown TypeScript declarations lost their local scope, and destructuring
write targets became environment reads. Compare equivalent spellings and negative controls across
the shared boundaries. Separate syntax validation, value bindings and runtime effects; use the same
pattern traversal for mutation and read/write roles. Keep unsupported value evaluation explicit
instead of growing a partial interpreter. The maintained matrix and limits live in
[code analysis](architecture/code-analysis.md#shared-semantic-boundaries).

## 2026-11-05 — Quoted export names need value decoding

`import { "get" as request } from 'node:https'` was treated as an unknown function because its
canonical name included quote characters. Decode string export names before resolving builtin
members. Reuse exact member-name checks so a literal `promises.readFile` export cannot become
the nested `fs.promises.readFile` API. Local aliases still use ordinary lexical binding rules.

## 2026-11-05 — An unresolved module still declares local bindings

An early return for escaped import paths discarded their local names. This misclassified an
imported `fetch` as a global call, and an imported `Object.assign` as a builtin mutation that hid
later real effects. Keep dependency resolution separate from runtime binding collection: retain
unknown local values and the dependency gap, without decoding unsupported module spellings.

## 2026-11-05 — Type queries do not execute their operands

TypeScript `typeof` queries were traversed as runtime environment accesses and import calls,
creating false permission differences or coverage gaps. Exclude their subtrees from behavior
collection while retaining syntax validation and node-budget accounting. Runtime `typeof`
expressions, default values and initializers beside annotations must still contribute effects.

## 2026-11-05 — Transparent wrappers must preserve both reads and writes

`(fetch)(url)` and `(Bun.file('in')).text()` lost definite effects, while a write through
`(fs).readFileSync` left later calls falsely classified as builtin reads. Resolve parentheses and
erased TypeScript assertions through their runtime operand, sharing that selection with mutation
tracking. Preserve the enclosing reference when deciding whether an environment access is a read
or an assignment/delete; otherwise resolving its receiver introduces false read requirements.
Apply the same unwrapping before classifying literal arguments, callbacks and `Object.assign`
sources. Treating `({other: replacement})` as an opaque source erased evidence from untouched
builtin members; `fetch(('https://example.org'))` also lost its definite host.

## 2026-11-05 — Escape decoding must preserve lexical identity

A parameter spelled `f\u0065tch` did not shadow a bare `fetch` call, while an escaped global
call went unrecognized. Decode names at every binding, lookup and write site, including
destructuring and import aliases. Decode URL contents without rewriting source bytes so reported
locations still identify the original call.

## 2026-11-05 — HTTPS request options can override a literal URL

Check the literal host in Node `https.get(url)` and `https.get(url, inlineCallback)`. A second
argument with unknown identity may be options, and an explicit options object can change the
hostname or select a socket. Keep the target unknown in those cases.

## 2026-11-05 — Qualified fetch reads and writes share a global property

`globalThis.fetch(url)` was reported as an unknown call, while overwriting `fetch` through
a `const` alias of the global object left bare calls classified as network requests. Resolve
the receiver lexically and use the same mutation identity for both spellings. A local parameter
named `fetch` shadows only the bare name.

## 2026-11-05 — BunFile access occurs at the method call

Matching only the direct `Bun.file('in').text()` chain missed the same read through a saved
`const` handle. Track the constructor site through immutable aliases and check the receiver's
method before comparing permissions. Two handles for the same path can have different methods.

## 2026-11-05 — Literal keys must stay distinct from nested filesystem methods

`fs['promises.rename']` addresses one property. Flattening it to `fs.promises.rename` can
invent a file operation on a call or hide the real operation after a write. Keep literal keys
containing the index separator or wildcard out of builtin member matching and mutation tracking.

## 2026-11-05 — Builtin methods can be replaced through an object alias

`Object.assign(alias, {readFileSync: replacement})` caused a false filesystem declaration
difference when called through the original object. Record these writes against the same member
identity as direct assignments. Check the location of both the replaced call and a call through
a previously captured function so removing one false blocker cannot hide the other real read.

## 2026-10-31 — Secret creation needs durable identity and usable parent directories

- **Failure**: after creation but before the applied journal write, recovery accepted equal-content
  replacements because a missing identity counted as a match. Separately, root-created `0700`
  parents made a service-owned secret inaccessible to that service account.
- **Rule**: never infer a created file's identity from its content. Preserve evidence when the
  applied identity was not persisted. For another non-root owner, require pre-created parents with
  applicable Unix search permission before decryption; leave shared directory permissions alone.
- **Coverage**: `missing_applied_identity_blocks_creation_and_update_recovery`,
  `service_owner_missing_parents_fail_before_decryption_or_writes`, and
  `service_owner_requires_traversable_existing_parents` cover the journal failure window, early
  rejection and parent traversal in `cli/src/apps/secret_files/tests.rs`.

## 2026-10-31 — Broker request paths belong to the peer's platform

- **Symptom**: Windows CI rejected POSIX file-release workspaces as non-absolute paths, breaking
  local authorization of Linux requests before policy matching.
- **Rule**: recognize slash-rooted POSIX paths even on Windows. File releases reject traversal.
  Environment bindings compare exact strings. Rejecting a previously valid native binding
  containing `..` on reload would block the whole policy file, including unrelated entries.
- **Coverage**: check file release and environment policy creation and reload on Windows.
  Change only the remote path and require refusal, then restore it and verify delivery.
  See [file requests](../../core/src/runtime/secret_files.rs) and
  [environment policies](../../cli/src/env/broker/tests.rs).

## 2026-10-30 — Secret recovery and ownership must retain filesystem identity

- **Risk**: first-create recovery has no rollback file, but must still check the observed applied
  identity before deleting a failed write. Equal bytes and permissions do not authorize removing a
  replacement. Ordinary and secret ownership also need the same conservative case/Unicode path key.
- **Rule**: check applied identity in both first-create and update recovery; compare ownership paths
  using the workspace alias policy before either resource can adopt a target.
- **Coverage**: `initial_secret_receipt_failure_recovers_only_the_created_file` and
  `secret_and_ordinary_ownership_reject_case_alias_takeover` in `cli/src/apps/secret_files/tests.rs`.

## 2026-10-28 — Git absence diagnostics differ at filesystem boundaries

- **Symptom**: Ubuntu CI failed file-group seal/run/export and rollback tests with
  `cannot inspect Git repository` in temporary directories outside a repository.
- **Cause**: discovery accepted only Git's ordinary non-repository message. Git stops at mount
  boundaries by default and emits a distinct two-line absence diagnostic on separate filesystems.
- **Fix / rule**: recognize both complete diagnostics, still requiring exit 128, empty stdout and
  no `.git` marker in any ancestor. Keep discovery scope unchanged and reject ambiguous failures.
- **Coverage**: a controlled Git probe exercises mount-boundary absence through run/export,
  including CRLF output, and rejects repository markers, unexpected status/stdout, incomplete or
  extra diagnostics, configuration errors and unsafe-ownership errors before backend execution.
- **Evidence**: [Ubuntu CI failure](https://github.com/biulight/shine/actions/runs/40670230278/job/122754825653).

## 2026-10-26 — Windows NRPT ownership probes need expected receipt content

- **Symptom**: `update` showed only Shell updates, but aggregate `upgrade` also reported
  `preserve sys/split-dns [sys_resource_user_modified]` and administrator permissions for an
  unchanged Windows DNS rule.
- **Cause**: the receipt ownership probe passed empty expected content. Windows observation returns
  that content when exactly one marked NRPT rule matches the namespace and ordered servers;
  the subsequent marker check therefore mistook a current rule for foreign content.
- **Fix**: supply the receipt-derived content during ownership observation, as during desired-state
  observation. Keep receipt-only `update` inspection separate from live upgrade planning.
- **Coverage**: planner regressions reuse production NRPT JSON decoding for current targeted and
  aggregate Plans, uninstall ownership, desired/live server changes, duplicate and missing rules;
  retain foreign-file preservation and observation-only checks.
- **Native validation**: Windows reproduced the installed binary's false preservation. With the
  same live NRPT rule and isolated state, the fixed binary's targeted and aggregate upgrades both
  returned `Nothing to upgrade.`; state bytes/timestamps, real config/manifest and NRPT rules stayed
  unchanged.

## 2026-10-25 — Cache hashes must encode boundaries, and unwrap limits must own stderr

- **Symptom**: two valid TOML source layouts produced identical concatenated hash input; a cached
  run still released a secret whose declaration had become a comment, while a fresh run rejected
  the payload/key mismatch. The outer encrypted cache context could not repair that ambiguity.
- **Fix**: length-prefix snapshot fields, include source count and explicit presence tags, preserve
  native path bytes, and invalidate both ordinary and hybrid-local v1 caches.
- **Second boundary**: age key unwrap inherited stderr outside quiet phone mode, bypassing the
  bounded reader. Pipe every key unwrap's stderr; discard by default and forward only interactive
  phone messages incrementally under the same 64 KiB cap. Overflow kills and reaps the child.
- **Regression**: CLI tests exercise both caches, removed declarations, legacy version rejection,
  native/SE/phone diagnostics, exact limits, terminal failure and QR output before input/exit.
  Config fixtures cover both absent and existing `[env]`; textual replacement alone is insufficient.
- **Evidence**: [audit and fix validation](operations/hybrid-security-audit-2026-10-25.md).

## 2026-10-24 — Windows launcher roots must match their marker spelling

- **Symptom**: the converged-upgrade CLI regression passed on macOS/Linux but failed on Windows
  after canonicalizing its isolated root. The unchanged Shell Plan reported an ownership conflict.
- **Cause**: Windows shim generation strips the `\\?\` prefix; ownership compared that marker
  with a verbatim managed root using native `Path::starts_with`, so the same root failed to match.
- **Fix**: strip only that prefix on Windows before component-wise containment, reject lossy path
  conversion, and retain the original markers, source/receipt/trust identities and approval gates.
- **Regression**: keep the real canonical-root CLI test. Windows-only observation tests cover drive
  and UNC roots, sibling-prefix rejection, both foreign shim-pair positions and non-Unicode refusal.

## 2026-10-24 — Converged upgrade must stop before execution authority

- **Symptom**: a ready no-op Plan skipped the prompt but still created approval, prepared execution
  and acquired lifecycle locks. Config initialization and advisory/cache work ran even earlier.
- **Fix**: ordinary upgrade first reads config and canonical requests without initialization. Core
  recognizes complete convergence before CLI approval; only this positive result exits early.
- **Boundary**: compare all steps, permissions and code requirements, not changed command bytes or
  filtered output. Preserve snapshot/cache work, user preservation, blockers, unknown diagnostics,
  compatibility checks and the original fresh approval/lock-time checks. `--pull` stays explicit.
- **Scope correction**: bulk Sys planning must select recorded managed items independently of
  `profile_enabled`, matching execution. Otherwise a preserved or outdated managed file can disappear
  from the preflight and falsely appear converged. Available-only items remain excluded.
- **Regression**: empty-state and installed App/Shell/Sys/global process tests compare the complete
  fixture tree, bytes and timestamps across output modes/`--yes`; snapshot-only work still prompts,
  approved work applies and changed external code still fails without matching trust.
- **Second review**: keep profile-only repair and stale-receipt pruning covered at the CLI boundary,
  with refusal before writes, approved application, category isolation and read-only convergence
  afterward. Current Shell delivery also remains read-only after removing its trust grant; allowed
  analysis evidence alone cannot qualify an otherwise effect-free Plan as converged.

## 2026-10-24 — Explain category snapshot updates beyond command content

- **Symptom**: `update test --diff` reported `snapshot: installed layout -> active preset layout`
  with `content: unchanged` after only `shine.toml` changed, without showing the metadata diff.
- **Cause**: snapshot convergence compares every category file and Unix executable intent, while
  detailed update rendering only diffed the command's content.
- **Rule**: retain the Shell inspection runtime's effective source capture for local category-file
  diffs, display shared changes once, and preserve targeted checks' default detail behavior.
  Keep normal status reads, raw comparisons, trust, receipts, approval and execution unchanged.
- **Coverage**: isolated targeted/global/verbose diffs cover overlay metadata, helpers, additions,
  removals, empty/binary/large files and escaped paths/content with unchanged installed state.
  Observation-only Host tests cover executable intent, invalid categories, links and read failures.
- **Second review**: command-source edits duplicated their hunks in both command and category output;
  shared scripts multiplied them again. Deduplicate by path and complete byte pairs, preserving raw
  template versus rendered-output evidence and env-only changes. Empty-file existence changes need
  their added/removed row without a contradictory `No content differences` note. Additional tests
  cover aliases, transforms, missing roots, category isolation, mode gates and failed directory reads.
- **Output order**: printing the shared category diff at its first command split the remaining
  command rows in targeted, global and verbose updates. Keep the first-command observation/cache,
  then print the snapshot after all selected rows/details in that category, before the next one.
  Group receipt-only status siblings too. Process regressions pin category/command ordering,
  single-command scope, unchanged categories and independent raw/rendered diffs.

## 2026-10-24 — Share LF-only diff construction without sharing business comparisons

- **Symptom**: App/Shell Info and update previews still replaced every line across CRLF/LF inputs.
  A standalone CR split `similar::TextDiff::from_lines` tokens but did not supply a rendered LF,
  joining deletion/addition rows and suppressing the missing-final-LF marker at bare-CR EOF.
- **Fix**: all CLI text diffs share LF-only tokenization and complete hunk construction in
  `output::unified_text_diff`. Info/update normalize uniform CRLF only on display copies, identify
  both styles and report EOL-only changes explicitly; mixed LF/CRLF retains per-line evidence.
- **Boundary**: keep raw status/hash/write semantics, migration candidate preservation, canonical
  broker TOML and separate stdout/SSH-TTY encoding. Sys three-way merge remains independent.
- **Coverage**: exact hunk/EOF/header/multiple-hunk/long-line cases, isolated App/Shell Info and
  update paths with unchanged files/receipts/trust, canonical policy CR data, and existing rejection,
  replay, contention, stale-preview and complete long-policy approval tests.

## 2026-10-24 — Metadata migration preserves checkout line endings before review

- **Symptom**: Windows migration previews replaced every metadata line and displayed `\r` on
  removed lines. Managed-overlay diffs appeared beneath `0 automatic changes` without explaining
  their scope, and the next-step hint omitted pushing upstream commits before consumer pulls.
- **Cause**: Git checked out CRLF, `toml_edit` serialized LF, and exact line comparison correctly
  detected the byte changes. Safe terminal escaping made the CR visible rather than causing it.
- **Rule**: restore uniform LF/CRLF and final-newline presence on candidate bytes before validation
  and hashing. Block mixed LF/CRLF rewrites until the author chooses a style. Normalize paired
  CRLF only on display copies with a notice; split on LF so standalone CR remains escaped data,
  including at EOF. Retain raw source/hash/backup checks and missing-newline markers.
- **Coverage**: App/Shell conversion, semantic env mappings, multiline values, source hashes,
  backup/apply/idempotence, mixed-input refusal, safe colored/plain previews, and managed-overlay
  refusal remain independent. Overlay previews explicitly require upstream commit/push before pull.
- **Native evidence**: the migration fix was checked on Windows and Linux. A Windows managed-overlay
  dry-run retained its blocker without whole-file CRLF churn; metadata, config and state entries
  stayed unchanged. These targeted checks do not establish full platform or external-system coverage.

## 2026-10-23 — Reduce diagnostic repetition without reducing evidence

- **Evidence**: built-in lint produced 768 warnings across 18 categories; ordinary text repeated
  explanations and locations for each entry comparison, obscuring distinct diagnostic kinds.
- **Rule**: aggregate only advisory analysis rows in CLI text, retaining counts and an example
  location. Keep errors individual, detailed reports complete, and grouping scoped by entry or
  category and diagnostic meaning. Never deduplicate Core evidence to shorten terminal output.
- **Boundaries**: JSON, readiness, trust, approval, incomplete reports and `--deny-warnings`
  continue using the unchanged report. Lint's all-entry scope is not the runtime triggered scope.
- **Verification**: [P2 presentation evidence](architecture/code-analysis.md#diagnostic-presentation)
  records byte-identical JSON, shorter built-in output and consumer-boundary regressions.
- **Follow-up review**: wired existing inspection detail modes through to the analysis renderer. An
  all-entry lint report cannot substitute for full locations in a runtime-selected scope.

## 2026-10-23 — Operand trivia and binding identity affect admission

- **Evidence**: comments before literal targets changed declaration errors into gaps in seven
  real-source control pairs. Unrelated same-name parameters suppressed outer builtin calls;
  body-local declarations hid calls in default initializers. Reassigned `require` still produced
  definite Node file findings for a local return object.
- **Cause**: comments are named syntax nodes; name-wide mutation invalidation and spelling-only
  loader/global checks bypassed lexical resolution. Function binding ranges included parameters.
- **Fix**: skip operand trivia without skipping holes/spreads; share bounded lexical lookup for
  reads and writes, keep body bindings out of parameter initializers, and check loader identity
  and mutation at the capture position. Analysis rule version 5 invalidates earlier evidence.
- **Coverage**: parser positive/negative pairs and Core approval checks; author readiness across
  three simulated platforms with and without trust. Gaps remain advisory and never grant trust.
- **Follow-up review (rule 6)**: include namespace-import comments, wrapped TypeScript write targets,
  non-declaring loop writes, computed method keys and class static blocks in the same identity
  rules. A loader captured before replacement must still contribute its dependency effects;
  immutable loader aliases must retain their return identity. New regressions also exercise
  no-Plan Frontend evaluation, rejecting differences before invocation writes or process starts.
- **Coverage scope**: see the [admission regression boundaries](architecture/code-analysis.md#admission-regression-boundaries)
  and [historical platform evidence](architecture/code-analysis.md#platform-evidence-and-limits).

## 2026-10-23 — Binding patterns are not arbitrary identifier subtrees

- **Evidence**: default parameters, destructuring defaults and `typeof fetch` annotations made
  real global `fetch` calls appear locally shadowed; destructuring assignment to `fetch` left the
  replaced global classified as a network API.
- **Cause**: declaration collection walked all descendant identifiers, while mutation collection
  treated a whole destructuring target as a single variable name.
- **Fix**: share a pattern traversal that follows binding/write positions and preserves member
  targets, skipping property keys, default expressions and type annotations. Rule version 4 keeps
  runtime analysis of default expressions separate from declaration and mutation collection.
- **Coverage**: JS/TS parser and Core Plan regressions cover defaults, type queries, nested/rest
  patterns, identifier/member reassignment, real local shadowing and preserved builtin calls.

## 2026-10-23 — Builtin analysis must account for generator scopes and object aliases

- **Evidence**: isolated `preset lint` rejected a local `function* fetch` as a network call and
  treated `fs.readFileSync` as a file read after replacement through `const alias = fs`.
- **Cause**: generator declarations were absent from binding/function-scope recognition; mutation
  invalidated only the written spelling, leaving aliases of the same object classified as builtins.
- **Fix**: recognize generator scopes and collect canonical member mutations before invalidating
  bindings. Whole-object invalidation hid unrelated methods and previously copied functions;
  one source-order pass missed forward closure references. Use bounded alias resolution and
  member-level invalidation with initializer capture positions under analysis rule version 3.
- **Coverage**: parser regressions cover generator/local-var scopes, chained and forward aliases,
  cycles/budgets, CommonJS, Bun, deletion, capture before/after replacement and unaffected calls;
  Core Plan regressions verify both approval acceptance and rejection.

## 2026-10-23 — Metadata grammar changes include shipped authoring examples

- **Evidence**: push CI for `27feeeca` rejected the Shell example's legacy string `env` during
  `Verify Preset authoring example`; lifecycle tests and local pre-commit checks had passed.
- **Fix**: use the structured input declaration in `examples/presets/shell/demo/shine.toml` and
  remove its redundant environment permission statement.
- **Coverage**: run the CI example validation, lint, fixture-test and pack commands when changing
  metadata grammar. Example fixtures exercise the shipped source files without executing presets.

## 2026-10-21 — Fixture observations must share the planner's native root

- **Evidence**: Windows seeded `/shine-author/home` while planning read `C:\shine-author\home`.
  A declared existing App file lost its backup permission in the report; empty-state tests passed.
- **Fix**: share the synthetic root between authoring, fixture seeding and lint. Expand Windows
  receipt placeholders with forward slashes so both TOML string styles remain valid.
- **Coverage**: all three simulated platforms check existing-file backup requirements and matching
  receipts with literal/basic strings, retaining report redaction and observation-only source reads.

## 2026-10-21 — Failure diagnostics need their own display boundary

- **Evidence**: actual env reads, task cwd failures and missing Broker policy queries split stderr
  on supplied control characters. Local Broker describe split a source row while still returning 0.
  Captured SSH cleanup and malformed-frame tests independently split nonfatal warning lines.
- **Fix**: reuse the CLI control encoder at these display/error-context boundaries. Retain raw
  key/path/selector lookup, command construction, snapshot hashes, wire parsing and task draining.
  Do not encode successful env reads, decrypted values or relayed subprocess output.
- **Coverage**: regressions retain exit 1 and unchanged config/registry/policy state on failure;
  describe retains exact source/workspace hashes without decryption or command execution. SSH
  diagnostics remain nonfatal and replacement session files survive cleanup failure. Task
  startup races and non-directory cwd paths retain their original failure policy.

## 2026-10-21 — Lifecycle reviews and results need encoding after identity decisions

- **Evidence**: a real App install/upgrade/uninstall with a control-bearing destination split
  Security Plan permissions, backup summaries and outcome rows; restart hints split rows too.
  Sys previews exposed raw profile/proxy/path controls, and verbose Git notices exposed checkout
  path controls. Refresh warning and summary regressions failed independently. A rejected upgrade
  target also exposed raw controls through the shared target-resolution error, after its title
  had already been encoded. Encode only the diagnostic operands, keeping parsing and lookup raw.
- **Fix**: encode fields at the existing CLI renderer boundaries; preserve Plan grouping and
  fingerprints, Core requests, native paths, copied-command argument identity and process output.
  Do not encode an already styled transform label or broaden an uninstall error to a full chain.
- **Coverage**: every review layout retains serialized Plan/fingerprint identity and blockers;
  ready permission summaries retain backup associations/counts. Actual App preview/install/upgrade/
  protected uninstall/forced restore preserve contents, backups, receipts and exits. Sys previews
  retain config/metadata and create no receipt; Git tests retain dirty refusal, fast-forward,
  deduplication and neighbor isolation. Observer tests distinguish notices from child output.

## 2026-10-21 — Registry, migration and task displays retain their own compatibility boundaries

- **Evidence**: malformed task and proxy documents exposed supplied markers through parser errors;
  task reads/writes and proxy install/uninstall still correctly failed before mutation. The task
  persistence helper also carries I/O failures, so replacing every error would lose compatibility.
- **Fix**: translate only task TOML errors at its CLI owner and reuse the static config mapper for
  proxy captured rules, typed rule conversion and both manifest readers. Retain the shared reader,
  missing-file default, locks, exact snapshots, preflight, rollback and write order.
- **Display evidence**: runtime migration actions/current-schema notices and release-cache warnings
  split rows on control-bearing paths. Existing task names split labels and misaligned Unicode
  columns. Encode these fields at display without feeding the encoding back into identities.
- **Windows boundary**: POSIX single-quote escaping produced three PowerShell parse errors for a
  saved task. Reuse native command program/argument encoders; test the displayed command through
  real PowerShell against direct execution, including literal syntax and child exit 17. The test's
  outer `powershell -Command` must explicitly forward `$LASTEXITCODE`: its default maps a native
  nonzero status to 1, unlike the task runner's direct child-status propagation.
- **Coverage**: syntax/type failures preserve all inputs, task reads/mutations/run aliases retain
  exit 1, migration preview/apply cover old/current schema and every input file, cached warnings
  remain nonfatal, and task lookup/deletion retain original stored names.

## 2026-10-21 — Document readers need the same diagnostic boundary as configuration readers

- **Evidence**: typed and syntax errors in workspace, personal preference, compiled cache, Broker
  and trust documents retained supplied markers in full error chains. Caller-owned path context
  did not remove the underlying parser content.
- **Fix**: reuse the existing static config parser-error mapper before adding file context. Preserve
  validation, read order, cache fallback and future-version refusal; never repair malformed stores.
- **Coverage**: reader Display/Debug tests and real run/export tests retain paths and exit behavior
  without exposing document contents or modifying inputs. Embedded catalog queries still bypass
  invalid trust storage, while runtime-backed queries and installation still reject it.
- **Presentation**: exercise cache warnings with control-bearing paths, exact binary child output
  and exit 23. Structured Shell conflicts encode every data row; categories containing controls
  request their original argument instead of generating an escaped copy command.
- **Native test boundary**: a PowerShell function consumes the `--` separator that a native CLI
  receives. Capture hint arguments with a native probe, including a leading-hyphen selector;
  hexadecimal output avoids adding console encoding behavior to the argument assertion.

## 2026-10-21 — Configuration type errors can quote supplied values without source snippets

- **Symptom**: ordinary `env get` failed with exit 1 but printed a plaintext test marker from
  malformed global/project config or env files. An invalid typed field also appeared in the
  parser's own message, so merely suppressing its source excerpt would still expose it.
- **Fix**: map TOML and comment-preserving document parse failures to one static CLI config error,
  then retain caller-owned file/field context. Keep the original parser, precedence, snapshots,
  locks and persistence. Discovery probes that previously ignored errors still ignore them.
- **Coverage**: real CLI reads/writes fail safely for syntax and type errors in all five file
  layers without changing any input; writer/validator entry points check complete Display/Debug
  error chains. Theme's quiet startup path still reports failure without leaking values.

## 2026-10-21 — Invalid migration inputs must fail without source excerpts or panics

- **Symptom**: `state migrate` and its dry run returned 1 for a malformed project/workspace file
  but echoed a plaintext test value in the parser's source excerpt on stderr.
- **Cause**: adding a file context to a TOML parser error retained the original source-bearing
  chain; hiding only the outer error would still leak through CLI or Debug formatting.
- **Related failure**: scalar or array `env`/`env.encryption` values reached nested TOML indexing
  and panicked with exit 101 instead of returning an ordinary invalid-configuration error.
  Missing optional tables or recipient keys could also panic during inspection.
- **Fix**: use one migration-local document parser with a file-only error in all inspection,
  rewrite and final schema-patch readers. Keep the existing read, lock, validation and write order.
  Validate table shapes and use optional lookups, without adding encryption tables or expanding
  inline-table conversion rules.
- **Coverage**: real CLI cases cover project/workspace files, old/current global schemas and
  preview/apply, asserting exit 1 and unchanged config/cache bytes. Owner-level cases cover every
  document reader with invalid strings and duplicate keys, checking Display and Debug chains.
  Workspace reader tests cover invalid shapes and preserve valid missing, standard and inline tables.

## 2026-10-21 — PowerShell exports must cross the native pipeline intact

- **Symptoms**: the shipped PowerShell export helper rejected multiline values as `System.Object[]`
  instead of code strings; a Unicode value returned success but changed under a legacy console
  code page. Directly evaluating an already captured Rust string did not cover either failure.
- **Fix**: render CR/LF or non-ASCII values as one ASCII UTF-8 Base64 decoding expression, using
  the existing encoder crate and literal quoting. Ordinary ASCII output, helper code, selection,
  decryption, NUL rejection, configuration and exit policies stay unchanged.
- **Coverage**: source the actual PowerShell preset under UTF-8 and code page 936, asserting exact
  empty/quoted/Unicode/CR/LF/CRLF values, inert code-like text, unchanged parent encoding and config.

## 2026-10-21 — Shell export must reject NUL before reporting success

- **Symptom**: exporting `prefix\0suffix` returned 0 and printed a NUL in shell code; the documented
  POSIX command-substitution/eval consumer silently produced `prefixsuffix` and also returned 0.
- **Related failure**: the Unix source helper also returned 0 for missing-key/failed exports because
  eval of an empty substitution succeeds. Capture code separately inside the subshell and emit only
  a numeric return for failure; keep temporary variables out of the caller's export scope.
- **Fix**: reject NUL after stored-value selection/decryption and before shell rendering, without
  including the value in the diagnostic. Reuse existing lookup, decryption and shell quoting.
- **Coverage**: CLI tests cover leading/middle/trailing NUL for every configured shell and aliases,
  unchanged config/raw reads, redacted diagnostics, native POSIX/PowerShell literal round trips,
  and a controlled GPG winner over NUL-containing plaintext. Direct decrypt remains byte-exact.
  Actual Bash/Zsh source-helper regressions retain success, failure codes 1/2/7, unchanged caller
  values, failure-output rejection and aliases matching the capture variable.

## 2026-10-21 — Identity generation must pass native output paths to keygen

- **Symptom**: non-UTF-8 `--output` failed after keygen wrote a replacement-character sibling;
  configuration hints could then describe that different UTF-8 identity instead of the real path.
- **Cause/fix**: keygen argument vectors converted paths through `to_string_lossy`. Retain OS
  strings in both ordinary and Touch ID keygen, including forced staging paths. Preserve the
  pre-generation absolute hint snapshot, but omit its copyable TOML assignment if not UTF-8.
- **Coverage**: Linux CLI substitutes cover raw filenames/parents, absent/existing lossy aliases,
  ordinary/forced generation, conflicts, backend and recipient-validation failures, 0600 output,
  unchanged aliases/config and staging cleanup. Unix argument/failure checks include macOS Touch
  ID; argument tests also retain unpaired Windows UTF-16. UTF-8 hint and removed-cwd tests remain.

## 2026-10-21 — Transparent proxies must retain signal-derived failure status

- **Symptom**: the same child printed identical stdout/stderr but returned 143/137 through `env run`
  and 1 through a transparent proxy after SIGTERM/SIGKILL. Ordinary `exit 7` already returned 7.
- **Fix**: replace the proxy's independent success/code/fallback branch with the existing environment
  completion helper. Keep injection selection, argv, inherited streams, spawn errors and launcher
  installation unchanged; add no signal relay or process-group behavior.
- **Coverage**: real installed Unix shims cover enabled, disabled and project-only-unmatched rules,
  two terminating signals, ordinary exits, binary streams, literal argv and unchanged configuration,
  receipts and launchers. Direct CLI regressions cover normal exits, bypassed missing values and
  spawn errors on all platforms, including Windows `STATUS_CONTROL_C_EXIT` preservation.

## 2026-10-21 — Preset registration must reject unrepresentable source identities

- **Symptom**: an absent non-UTF-8 operand beside a replacement-character directory made both local
  link commands exit 0 and persist that sibling as the source. `~/source` did the same with a
  non-UTF-8 home and an existing replacement-character sibling.
- **Fix**: reject unrepresentable operands before creation and resolved paths before saving. Reuse
  full expansion with the captured config home; reject an unrepresentable home only if expansion
  requests it. Keep valid expansion, source modes, no-op detection, configuration locks and saves.
- **Coverage**: native invalid-byte/UTF-16 operands with and without existing aliases and `--create`;
  unchanged config/source bytes; Unix home aliases; Linux existing non-UTF-8 directories and UTF-8
  symlinks to them; valid UTF-8 expansion, snapshot/live modes and no-op saves on all platforms.

## 2026-10-21 — Selector whitespace belongs to category identity

- **Symptom**: with both `demo` and `demo ` installed, `upgrade 'app/demo ' --yes` exited 0 but
  updated `demo`; uninstall preview and available inspection likewise selected the trimmed sibling.
- **Fix**: remove operand trimming from the shared dispatch, upgrade, installed/available info and
  Core Shell lifecycle parsers. Retain blank-input rejection, canonical suffix normalization,
  ambiguity checks, authoring command-name validation, trust, approval, execution and exit policy.
- **Coverage**: parser regressions cover leading/trailing ASCII and Unicode whitespace. Real App
  and Shell CLI fixtures use distinct adjacent categories, including Windows-valid trailing NBSP;
  check available/installed inspection, scoped mutation, refusal without approval, read-only previews,
  and unchanged sibling content/receipts. Fixture scripts are installed but never executed.

## 2026-10-21 — Trust review text must encode source-controlled fields before styling

- **Symptom**: ESC/newlines in a valid category target or source label reached trust inspection,
  enrollment review and list rows unchanged with `NO_COLOR=1`, allowing misleading terminal rows.
- **Fix**: use the shared control encoder on displayed fields and measure escaped list targets.
  Omit copyable review/grant commands for control-bearing targets; retain normal shell quoting,
  original target/source identities, trust matching, confirmation, locks and private persistence.
- **Coverage**: rendering tests retain exact grant serialization while covering target, source and
  statement fields. Real CLI tests cover list widths, stale hints, exact-target/no-op revocation and
  untouched sibling grants on all platforms; Unix enrollment checks refusal without `--yes`, both
  grant modes, matching inspection, unchanged Preset bytes and absent installed content.

## 2026-10-21 — Authoring reports need text encoding at each untrusted field

- **Symptom**: valid category names containing ESC and newlines passed static validation and reached
  validation, lint and hypothetical Plan text unchanged, even with `NO_COLOR=1`. Diagnostic paths
  and permission labels had the same presentation boundary.
- **Fix**: reuse `escape_controls` before text wrapping or field rendering. Keep internally styled
  wrapping, original Core reports, JSON fields, validity/readiness and warning exit policy intact.
  Control-bearing lint operands get an original-argument notice, never a copyable escaped alias.
- **Coverage**: shared diagnostic rendering and real CLI regressions cover missing paths on all
  platforms, Unix control-bearing categories/resources/destinations, exact JSON identities, warning
  refusal, unchanged source bytes and absent state initialization. Existing non-UTF-8 collision and
  shell-round-trip tests retain independent coverage.

## 2026-10-21 — Path notices must preserve operation and observation boundaries

- **Symptoms**: env path headings/receipts, repeated-link notices, managed overlay fields and
  retained paths, self-install receipts/PATH examples, migration backup paths and seal results
  emitted terminal controls. Overlay info called any existing managed directory `Cloned`.
- **Fix**: reuse the shared display encoder; keep resolution, saved sources, source synchronization,
  backup contents, raw values, seal publication, authorization and exits unchanged. Directory
  presence is described as presence. Control-bearing PATH/key hints request the original operand.
- **Coverage**: isolated CLI regressions preserve env redaction, reveal-without-decrypt, directed
  writes/inheritance, proxy scope, link no-op bytes, source saving before missing-Git failure,
  retained checkout content, native install/PATH identity, text/JSON backup bytes and tool-free
  secretless sealing. Fixtures attach preserved comments to retained configuration entries.

## 2026-10-21 — Encode result rows without rewriting usable data

- **Symptoms**: identity paths/recipient comments, stored proxy fields, recorded Sys details and
  project/template/copy/export paths could forge terminal rows with LF/CR/TAB/ESC.
- **Fix**: reuse `escape_controls` at the owning display sites. Keep recipient parsing, proxy
  install validation, query exits, initialization consent, template force policy and asset extraction
  unchanged. A copyable identity assignment is TOML: it may deliberately span lines and must not
  receive the display encoder, which would name a different file.
- **Coverage**: real isolated CLI tests preserve identity/config/receipt bytes, public-only keygen
  argv and multiline-hint round trips, proxy enabled states, recorded failures, init denial/yes,
  three template create/refuse/force paths, copied user files and export source selection.

## 2026-10-21 — Local status frames are structured observations, not terminal rows

- **Symptom**: successful status fields, an unavailable socket's path and a rejected status message
  printed LF/CR/TAB/ESC raw, allowing one field to look like extra status rows.
- **Fix**: reuse the display encoder at status output/error sites, retaining raw session/token/socket
  values and both phase deadlines. Connection failures stay stdout/success; later failures stay
  stderr/exit 1. Keep startup initialization, transfer logs and broker waits unchanged.
- **Coverage**: real Unix-socket CLI peers cover connected/rejected control-bearing fields, Unicode
  and literal backslashes; unavailable paths retain two rows. Existing timeout/auth tests remain,
  and preseeded configuration bytes stay unchanged. This is not live remote SSH validation.

## 2026-10-21 — Task cwd hints are display text, not child output

- **Symptom**: save/info and the stderr run announcement printed LF/CR/TAB/ESC from a valid saved
  working directory unchanged, allowing the announcement to look like extra terminal rows.
- **Fix**: encode only home-formatted cwd hints with the existing display helper. Keep the saved
  cwd, direct argv, locks, streams and numeric/signal exit policy unchanged.
- **Coverage**: cross-platform info of a stored cwd; Unix real save and exit-7 execution from the
  control-bearing directory, retaining raw `pwd` stdout and exact task registry bytes on reads.

## 2026-10-21 — Sys catalog descriptions share the label display boundary

- **Symptom**: `sys list` encoded item labels but printed declared manifest/item description
  LF/CR/TAB/ESC raw, even with `NO_COLOR`. Item info used the same raw description.
- **Fix**: encode descriptions through the existing display helper before styling; leave stored
  declarations, current-OS selection, command hints, status inspection and execution unchanged.
- **Coverage**: real CLI list/current/all and init/managed info queries retain Unicode/backslashes,
  exact metadata/config/cache bytes and absent trust/installation receipts without running items.

## 2026-10-21 — Wire transfer hints must not expand home into a lossy sibling

- **Symptom**: a non-UTF-8 HOME made `~/private.txt` resolve to an existing replacement-character
  sibling on macOS and Linux; argv construction also accepted lossy native local operands.
- **Fix**: use checked tilde-only expansion with the existing effective-home resolver and reject
  unsupported local text operands before globbing, preview or tool selection. Preserve literal
  environment references, normal argv, tool fallback, overwrite policy and child exit handling.
- **Coverage**: real alias sentinel, literal variables/other-user tilde and unused malformed home;
  upload/download error messages with all force/dry-run/tool choices; malformed Unix/Windows argv
  and default/relative/glob local paths. Existing native tool and child-lifecycle tests remain.

## 2026-10-21 — Per-project caches must hash native path identity

- **Symptom**: two distinct Linux project directories, one with a non-UTF-8 name and one with its
  replacement-character spelling, selected the same compiled environment cache directory.
- **Fix**: give the existing SHA-256 helper the canonical native path encoding instead of lossy
  display bytes. Preserve UTF-8 keys, canonicalization fallback, payload formats and encryption.
- **Coverage**: malformed Unix/Windows path keys remain distinct; ordinary UTF-8 keys and canonical
  aliases remain compatible. Linux additionally exercises both existing native directories.

## 2026-10-21 — Proxy launchers must preserve the configured runtime identity

- **Symptom**: Linux proxy installation under a non-UTF-8 runtime root succeeded, but its launcher
  pinned `--config-dir` to a different replacement-character path.
- **Fix**: validate runtime/target UTF-8 paths in the existing launcher preflight, before rendering.
  Preserve platform quoting, lifecycle/config locks, rollback and child execution/exit policy.
- **Coverage**: malformed Unix bytes and Windows UTF-16 are rejected by the renderer; a native Linux
  installation regression preserves configuration, absent launcher/receipt and the alias sentinel.
  Existing installed-launcher tests retain status, signal, binary streams and runtime-state coverage.

## 2026-10-21 — Git clone argv must not target a lossy staging-path alias

- **Symptom**: on Linux, a non-UTF-8 managed root caused a first clone to create
  `overlay.shine-clone-tmp` inside a different replacement-character directory, then fail the rename.
- **Cause**: native temp-path construction was followed by `to_string_lossy` for Git argv. Cleanup
  still used the original native path, leaving the unintended clone behind.
- **Fix**: reuse the existing UTF-8 Git boundary before clone/stale cleanup. Keep native temp-name
  construction, valid-path argv/order, clone cleanup, force-mirroring and existing checkout checks.
- **Coverage**: a real local Git clone regression fails before repair by observing the extra alias
  child; afterward it retains the sentinel and an empty native parent. Native Linux proves this
  case; filesystems unable to create non-UTF-8 names cannot establish that runtime boundary.

## 2026-10-21 — Shell catalog encoding must preserve parsed description paragraphs

- **Symptom**: Shell catalog list/info and the available-target info fallback printed declared
  LF/ESC descriptions and comment-line ESC/TAB bytes as terminal controls. Control-bearing targets
  also entered install hints and lookup-error choices unchanged.
- **Fix**: reuse the display encoder per name/path/description line, before styling and width
  measurement. Preserve parsed blank lines in detail views, exact lookup/status identity, normal
  quoting, repair options and failure exits. Control-bearing hints request the original operand.
- **Coverage**: real CLI category/command/canonical queries cover paragraph layout, missing and
  ambiguous targets, ordinary installed repair hints, preserved receipts/metadata and Unix names.

## 2026-10-21 — Shared Preset note values need encoding after source selection

- **Symptom**: a valid external/overlay physical root containing LF/ESC forged rows in the public
  source prefix even after individual query fields encoded their metadata.
- **Fix**: encode only the shared note value through `escape_controls`; retain styled labels,
  padding, source composition, saved path identities and stdout timing.
- **Coverage**: pure note tests preserve explicit ANSI label styles and literal backslashes. Real
  Unix catalog queries use isolated `SHINE_CONFIG_DIR/presets`, validate base/overlay selection,
  exact config/resource bytes, exit 0 and absent installation state.

## 2026-10-21 — Installed info has a separate metadata rendering boundary

- **Symptom**: after installation, `info` bypassed the available-catalog renderer and printed raw
  App display names, file/category descriptions and Shell descriptions as terminal rows/controls.
- **Fix**: reuse `escape_controls` for installed metadata fields and path headings. Keep inspection,
  status, manifest data, diff rendering, generator policy and explicit verbose file content unchanged.
- **Coverage**: real CLI App file/category-description fallback and Shell cases cover ordinary,
  diff and verbose modes, exact original content and unchanged receipts/source bytes. Unix fixtures
  include control-bearing physical roots without changing logical installation identities.

## 2026-10-21 — App catalog queries must encode metadata before column layout

- **Symptom**: valid metadata descriptions injected LF/ESC rows into `app list`, `app info` and
  available-target `info`; source paths and file descriptions also exposed LF/CR/TAB controls.
- **Fix**: use the shared display encoder before styling and width measurement. Keep exact category
  filtering, observation order, deferred-generator behavior and post-render failure policy. Install
  hints for control-bearing names request the original target instead of an escaped alias.
- **Coverage**: real CLI queries cover metadata on all platforms plus Unix category/source/destination
  controls, wide-character padding, normal install hints and unchanged source/config/install state.

## 2026-10-21 — Pack target text needs its own terminal boundary

- **Symptom**: a successful `preset pack` printed category LF/CR/TAB/ESC bytes as terminal controls,
  despite validation/lint/Plan text already encoding their own fields.
- **Fix**: reuse `escape_controls` only for the pack text target. Keep Core/JSON identities,
  deterministic archives, no-clobber/force publication and exit rules unchanged.
- **Coverage**: real Unix CLI text/JSON create, existing-output refusal and force replacement retain
  identical bundle bytes, exact JSON target, original sources and no initialized state.

## 2026-10-21 — Pack output normalization must retain directory traversal failures

- **Symptom**: `file/../bundle.tar.gz` was normalized through an existing regular file, so packing
  reported success and created or force-replaced a sibling bundle although the requested path
  could not be traversed by the filesystem.
- **Fix**: require each existing canonical output ancestor to be a directory before processing the
  next component. Keep virtual missing directories, symlink-directory resolution, pack policy,
  atomic publication and existing diagnostic codes.
- **Coverage**: unit tests cover regular-file and symlink-to-file ancestors; real text/JSON CLI
  regressions check exit 1, `output_write_failed`, preserved source/blocker/bundle bytes and no state
  initialization with and without force. Existing scope and no-clobber tests remain independent.

## 2026-10-21 — Task cwd resolution must not select a lossy path alias

- **Symptom**: a missing non-UTF-8 `task save --cwd` operand was accepted when a different directory
  with replacement characters existed. The task was persisted and later executed in that directory.
- **Cause**: both cwd and the home used for tilde expansion were converted with `to_string_lossy`
  before filesystem resolution.
- **Fix**: retain native path identity through expansion/canonicalization and reject canonical paths
  that the UTF-8 TOML registry cannot represent before mutation. Keep argv, locks and child exits.
- **Coverage**: real CLI saves, including `--force`, preserve existing task/config bytes on rejection;
  unit tests cover operand/home collisions and unaffected absolute paths. Linux additionally checks
  existing non-UTF-8 directories and UTF-8 symlinks resolving to them before lock/manifest creation.

## 2026-10-21 — Git path records must preserve directory identity

- **Symptom**: pulling a source whose directory ended in whitespace could update a different sibling
  repository and report success. Its actual worktree changes were not checked, and managed overlays
  with such paths were rejected on subsequent synchronization.
- **Cause**: trimming `rev-parse` path output removed characters belonging to the directory name.
- **Fix**: share a path-output decoder that removes only Git's record terminator. Keep UTF-8 error
  boundaries, clean/tracking preflight, fast-forward pulls and managed checkout guards unchanged.
- **Coverage**: real local repositories cover trailing space, tab, LF, CR and Unicode whitespace;
  selected-versus-sibling pulls in both verbosity modes; dirty selected worktrees; and managed mirror
  cleanup confined to the selected checkout. Decoder tests retain invalid UTF-8 rejection.

## 2026-10-21 — Full-external completion must retain active overlay candidates

- **Symptom**: `shell list` showed overlay-only commands while completion with the same external
  source omitted them. Category, Shell command, App capability and Sys callbacks returned before
  their overlay union in full-external mode.
- **Fix**: collect the selected base first, then reuse the existing overlay collectors and sorted
  candidate union. Keep discovery, best-effort parsing, embedded fallback rules, trust, approval
  and execution unchanged; completion does not construct a runtime.
- **Coverage**: all four collectors retain base plus overlay candidates without embedded additions.
  A real completion-protocol request matches the Shell catalog, tolerates malformed trust state,
  and preserves config/trust bytes without receipts, installed files or an update cache.

## 2026-10-20 — Diff text and release success messages describe presentation only

- **Symptoms**: inline diffs emitted source-controlled terminal escapes and carriage returns even
  with `NO_COLOR`; explicit stable-channel reinstalls and downgrades were described as upgrades.
- **Fix**: reuse `escape_controls` on each rendered diff line before coloring, preserving line
  separators and the original comparison inputs. Use neutral stable installation wording without
  version inference. Channel selection, force-install behavior, approval, execution and exits stay
  unchanged.
- **Coverage**: renderer regressions cover headers, added/removed/context lines, Unicode and CR;
  an isolated CLI App info check verifies escaped output, successful exit, unchanged source/destination
  bytes and absent trust/installation records. Message tests cover increasing, equal, decreasing
  and preview-to-stable versions while retaining both preview message cases.

## 2026-10-20 — Preset source messages must follow effective scope

- **Symptoms**: overlay info preferred inherited Git settings over an active project directory;
  project link warned that `SHINE_CONFIG_DIR` blocked an already effective setting; base-source
  unlink promised embedded presets despite environment overrides or global inheritance.
- **Fix**: reuse effective overlay selection and project-scope detection only in presentation.
  Keep unlink wording scoped to the saved setting without reloading config or predicting a source.
  Source resolution, saves, approval, execution and exits remain unchanged.
- **Coverage**: real CLI tests compare notices with subsequent catalogs and environment reads,
  covering project/manual versus inherited Git overlays, true and false environment warnings,
  blank overrides, unlink to environment/global/embedded sources, and retained configuration,
  source files and absent installation/trust state.

## 2026-10-20 — Preserve note streams and distinguish selection from review

- **Symptoms**: App install/upgrade/refresh redirected generator stderr notes to stdout; Shell
  install preview described link candidates as definite changes despite not assessing conflicts;
  lint/test summaries used plural nouns for one category, warning or case.
- **Fix**: share the CLI note renderer over existing presentation events and stream-aware colors,
  describe the unchanged Shell preview boundary, and reuse Preset `count_phrase`. Keep requests,
  trust, approval, execution, JSON reports and exits unchanged.
- **Coverage**: real CLI regressions check generator stderr versus hook stdout across all three
  App consumers and a no-op refresh, selection-only previews with a conflicting launcher and
  unchanged blocked installation, plus lint warning/error counts, JSON and warning exit policy.
  Existing fixture-name regressions retain case identity, pass/fail and single-case summaries.

## 2026-10-20 — Catalogs and targeted notices retain their query scope

- **Symptoms**: Shell catalog listing bypassed overlays in built-in mode; targeted Shell/static
  App queries printed unrelated deferred-generator guidance; failed targeted evaluation still
  concluded that no update was available.
- **Fix**: reuse active metadata capture and resolved target references for deferred notices.
  Preserve the embedded-only metadata path when there is no external source or active overlay;
  constructing a full runtime would make pure built-in listing fail on unrelated trust state.
  Reuse the notice's incomplete/failure facts for the footer. Explicit generator evaluation stays
  category-scoped, including visible fatal sibling failures; approval, execution and exits remain.
- **Coverage**: real CLI tests cover both base sources with/without overlays, additions and
  overridden descriptions, category/file aliases, default deferral, trust rejection, explicit
  failure, mixed pending changes and successful no-op evaluation, retaining receipts and content.
  Malformed/future-schema trust files and a trust-path directory retain identical embedded catalog
  output and exit 0; runtime-backed catalogs and installation retain their existing rejection.

## 2026-10-20 — Sys output must retain operand, argument and row boundaries

- **Symptoms**: valid leading-hyphen item IDs became options in suggested commands; detection
  arguments were joined without quoting; label newlines and ESC bytes split or controlled rows.
- **Fix**: reuse positional encoders, share Task's program-position quoting rule, and move the
  existing broker control-character escape rule to CLI output helpers. Measure escaped labels;
  retain raw metadata/receipts and all approval, execution and exit behavior.
- **Coverage**: isolated CLI tests pass hints through the native shell and Clap, preserve literal
  detection argv, and check catalog/info/preview/recorded rows, aligned columns, approval denial,
  approved managed-file writes and unchanged raw receipts during later inspection/previews.

## 2026-10-20 — Test final summaries, suggested arguments and output failures

- **Symptoms**: whole-config upgrade omitted kept Sys files and failed upgrades ended with `Done`;
  Shell info hints split names containing spaces; schema output panicked on a closed pipe.
- **Fix**: retain Sys lifecycle preservation totals and authoritative fatal report counts in CLI
  summaries, reuse command argument encoders, and propagate schema writer errors normally.
  Preserve approvals, execution, normal exits and non-fatal hook warnings.
- **Coverage**: production CLI regressions cover unchanged, targeted, aggregate, verbose and mixed
  App/Sys outcomes with retained bytes/receipts, App generator versus hook failures, shell-and-Clap
  parsing of install/repair hints, and closed output pipes for both schema formats without state init.

## 2026-10-20 — Native-shell hint tests need stable cwd paths and launcher counts

- **Symptom**: Windows hint regressions failed on a missing-path report and Shell uninstall preview.
- **Cause/fix**: PowerShell expanded an 8.3 cwd alias while the direct process retained it. Canonicalize
  the existing fixture cwd before both launches, retaining exact report comparison even for absent
  operands. A Windows command owns both `.ps1` and `.cmd` launchers; derive preview counts from the
  same platform-specific launcher list whose bytes and links the test verifies remain unchanged.
- **Rule**: native-shell command regressions must account for cwd alias expansion and physical
  launcher pairs without weakening argument, exit-status or non-mutation assertions.

## 2026-10-20 — Suggested commands and result rows retain consumer boundaries

- **Symptoms**: Plan/error hints split quoted targets; leading-hyphen categories passed shell
  parsing but failed Clap parsing. Live Shell blockers suggested snapshot grants, forced dotenv
  imports called replacements creations, and fixture names could forge extra text result rows.
- **Fix**: quote at command owners, group final positional operands behind `--` when needed,
  and put options first. Retain the live trust diagnostic when grouping targets and explain
  development authorization versus snapshot delivery. Use neutral forced-write wording without
  adding filesystem observations; escape fixture names only in text rendering.
- **Coverage**: CLI regressions parse hints through shell and Clap, preview leading-hyphen removals,
  preserve blocked trust/config/receipts, and compare import preview/conflict/write bytes. Fixture
  tests retain raw JSON names, pass/fail and exits while keeping control-containing names on one row.
- **Rule**: shell quoting does not protect option parsing. Display changes must not alter argv,
  approval/trust policy, atomic publication, report schemas or persisted names.

## 2026-10-19 — Command displays need position and path boundaries

- **Symptoms**: stale trust-list hints split targets containing spaces; executable names such as
  `if` or `MODE=test` ran through direct argv but failed when their displayed POSIX command was
  copied; dotenv export paths containing controls split preview and result lines.
- **Fix**: reuse suggested-command argument encoding for trust-list review hints, distinguish
  program position from argument position in Task displays, and quote/escape dotenv destination
  messages. Preserve argv, child streams/exit status, raw paths and exported bytes.
- **Maintenance**: remove migration rendering for the retired `manual_permission_review_required`
  diagnostic and its exclusive Sys-code detector, retaining actual external-code trust advisories
  and managed-overlay remediation. Author capability tables remain optional (ADR 0091).
- **Coverage**: CLI tests parse stale/missing-source trust hints without running them, compare saved
  Task displays with native POSIX execution, and exercise dotenv preview/create/force/conflict
  messages with unchanged output bytes. Migration tests retain external/embedded trust distinctions,
  active-source timing and existing read-only overlay/backup boundaries.

## 2026-10-19 — Missing App metadata does not erase installed-resource visibility

- **Symptom**: `update --verbose` claimed nothing was installed after an App category disappeared,
  while its destination files and receipts remained; ordinary `list/update` still showed them.
- **Cause/fix**: detailed status considered only active App rows. Include the existing read-only
  missing-source query in status inputs and reuse retained-content/uninstall-preview notices.
  Keep these resources out of current/update summary counts and preserve the true empty state,
  exit status, generator opt-in and raw receipt/destination bytes.
- **Coverage**: real CLI tests cover a removed file entry alongside active entries, an entirely
  removed category, verbose/diff/evaluation modes, quoted category arguments and byte preservation.

## 2026-10-19 — Distinguish nextest capture-pipe races from product process leaks

- **Symptom**: old nextest marks unrelated macOS tests `LEAK`, even pure parsing/string tests;
  isolated reruns pass. This reports unclosed captured output handles, not a heap-leak measurement.
- **Cause to check**: concurrent spawns can inherit sibling capture pipes on Apple platforms;
  [nextest 0.9.145 fixes the runner race](https://github.com/nextest-rs/nextest/pull/3553).
- **Verification**: preserve test names with `--status-level leak`, inspect subprocess ownership,
  and compare the same binaries with a fixed runner at the same timeout. Do not weaken leak
  detection or change production code solely to suppress this symptom.
- **Prevention (2026-10-22)**: `.config/nextest.toml` requires 0.9.145 or newer and fails real leaked
  output handles at the default 100 ms timeout. This also applies to CI and pre-commit runs.
- **Historical evidence**: [native CI at `4ece7d6b`](https://github.com/biulight/shine/actions/runs/39722135944)
  reported no LEAK results with the fixed runner and unchanged strict timeout. This distinguishes
  runner acceptance from the diagnostic method above.

## 2026-10-19 — Command hints and summaries retain argument and outcome boundaries

- **Symptoms**: App/trust/artifact hints split category names containing spaces; refresh counted
  preserved user modifications as execution failures; `sys list --all` suggested current-OS
  operations for foreign-OS items; file-group path newlines split metadata previews.
- **Fix**: encode suggested-command arguments for POSIX/PowerShell without changing execution
  argv, count preserved refresh files separately while retaining nonzero incomplete exits, and
  keep current-OS command guidance in the catalog owner. Quote/escape file-group preview paths
  only; keep actual paths, output streams, crypto, ownership and cleanup unchanged.
- **Coverage**: CLI hints are parsed without executing them; literal categories retain install,
  repair, artifact, missing-source and protected-uninstall guidance. Refresh tests cover approval
  denial, preserved-only and mixed success/failure, receipt preservation and explicit force. Sys
  catalogs cover current/foreign OSs with shared and unique IDs through info and apply dry-runs.
  File-group tests cover unusual paths, metadata-only previews, binary output, child exit propagation,
  cleanup and persistent export.

## 2026-10-19 — Status summaries must retain observation states

- **Symptoms**: deferred generators appeared as `user-modified` in summaries; verbose status said
  nothing was installed when only current managed Sys records existed. App Unicode rows and
  managed Sys labels also used inconsistent column widths; Shell recovery still described every
  action as launcher creation.
- **Fix**: retain generator summary states and the existing Sys inspection's installed rows;
  label receipt-based current/missing state explicitly. Measure display columns, size managed
  result rows together after visibility filtering, and describe recovery resource actions.
  Name generator counter units explicitly: categories by default, files with `--diff`. Recovery's
  legacy action counter includes committed rollback-material cleanup, so describe recovery rather
  than claiming every counted action reversed installed content.
- **Coverage**: CLI regressions cover generator deferral/trust/failure, Sys current/pending/missing
  sources with unchanged receipts/destinations, and App Unicode catalog/info/update rows. Reporter
  coverage checks mixed Sys label widths and hidden unchanged rows. Execution and approval are unchanged.
  Mixed Sys states retain each record once; multi-generator categories retain category/file units
  and actual user modifications. Real CLI recovery covers rollback, committed cleanup, journal-only
  completion and denied consent while preserving committed content and receipts.

## 2026-10-18 — Preset hints must describe source composition and inheritance

- **Symptoms**: project overlay unlink promised no overlay despite global inheritance; export
  called an embedded-plus-overlay result built-in only; activation hints split paths with spaces.
- **Fix**: describe unlink's selected scope without changing inheritance, identify overlay-aware
  export, and show command templates with separate display-escaped paths rather than shell code.
- **Coverage**: CLI tests check inherited overlay after unlink, preserved source files and global
  config, export source labels and bytes, and copy/export hints for paths with shell metacharacters.

## 2026-10-18 — Env display and proxy writes need distinct presentation contracts

- **Symptoms**: proxy toggles reported a global change as if it were effective in an overriding
  project; wide/multiline env values broke list rows; self-upgrade flattened nested errors.
- **Fix**: report saved scope separately from best-effort effective state, escape display cells
  after redaction and size them by terminal columns, and retain upgrade error context chains.
- **Coverage**: CLI tests preserve both proxy write targets and raw env values, check redaction,
  wide/combining/multiline cells, and verify upgrade error causes without exposing test credentials.
  A failed post-save proxy inspection still succeeds and leaves the saved rule intact.

## 2026-10-18 — Status deadlines and preview path boundaries

- **Symptoms**: `local status` could wait forever for a silent peer; SCP previews joined paths
  with spaces, obscuring operand boundaries and allowing filenames to split output lines.
- **Fix**: bound status connection and response phases independently while preserving their
  existing exit policies; quote and escape preview operands without changing transfer inputs.
- **Coverage**: real CLI silent-peer, connected and rejected-token fixtures check output streams
  and exit codes; preview tests cover multiple paths, spaces, quotes, newline escaping and no spawn.
- **Rule**: diagnostic commands need bounded waits; display strings must never become execution
  inputs. Theme `--quiet` suppresses non-essential diagnostics, not configuration errors.

## 2026-10-18 — Presentation must retain incomplete observations and profile attention

- **Symptoms**: `update` printed `Nothing to update` after a failed release check; explicit Sys
  profile commands displayed a success state even when Core returned `NeedsAction`.
- **Fix**: retain release-check completion for the no-update footer and project typed profile
  outcomes into the final line. Keep release-check failures and profile attention non-fatal;
  rendering does not alter approval, merge execution, receipts or recovery.
- **Coverage**: command regressions exercise unreadable version cache with/without pending App
  updates and profile merge conflicts. Preset wrapping uses terminal display width, preserves
  long tokens and keeps JSON untouched; Task info labels share the longest label's width.

## 2026-10-18 — Install summaries must not discard file failures

- **Symptom**: App install rendered per-file errors but ended with `Done · nothing changed` and
  returned success; dry-run writes were counted as skipped.
- **Cause**: the CLI counted only installed/skipped files and discarded the resulting lifecycle
  value. A blanket lifecycle-failure check would also change non-fatal hook behavior.
- **Fix**: count typed file failures and previews in the production renderer, finish reporting,
  then return `ReportedCommandFailure` for file failures. Process regressions use real generated
  JSON merge failures, partial success, and normal trust/approval; hook warnings stay non-fatal.
- **Rule**: summaries and exit status must reflect the same domain outcomes. Choose color support
  for the actual destination stream, and measure terminal columns with display width rather than
  bytes or Unicode scalar counts.

## 2026-10-18 — Cargo include basenames can admit dependency-tree files

- **Symptom**: `cargo package --list` included nested README/LICENSE files from local
  `website/node_modules`, despite an apparently narrow source-package allow-list.
- **Cause**: unanchored basename patterns match at any depth; broad source-tree patterns can also
  include a nested `node_modules` directory. `include` is authoritative over ignored local files.
- **Fix / rule**: root-anchor intended package paths and explicitly negate `**/node_modules/**`.
  The `source_package` integration test feeds the real include policy to Cargo with synthetic
  required files and forbidden dependency trees. Verify both package membership and packaged tests;
  a clean checkout without installed dependencies is insufficient regression evidence.

## 2026-10-18 — Simulated runtime fixtures must select their Shell explicitly

- **Symptom**: Windows CI returned no Shell inspection rows for the Core-only Linux harness.
- **Cause**: `RuntimeContext::isolated` defaults to the host's Shell; PowerShell filtered out the
  harness's declared `.sh` source even though its captured platform was Linux.
- **Fix**: explicitly select Bash alongside the simulated Linux platform, retaining the production
  inspection entry, all report assertions and the observation-only Host check (ADR 0138).
- **Rule**: captured platform and Shell are independent inputs. Set both when a fixture models a
  specific runtime; do not weaken production source filtering to accommodate host defaults.
- **Evidence**: native Windows reproduced the zero-row failure; selecting Bash restored the
  inspection row while retaining the production filter and observation-only assertions.

## 2026-10-18 — Production-entry fixtures must not pre-satisfy mutation assertions

- **Symptom**: the migrated legacy Shell sentinel test installed source commands through the real
  handler, which also created the managed profile. Later wrapper assertions could pass even if the
  completion entry did not write the profile.
- **Fix**: retain the real receipt and launchers, remove the fixture's managed profile, then require
  completion to report a profile update and recreate both source wrappers without changing receipts.
- **Rule**: check the precondition immediately before the operation under test; production setup
  must not silently perform the mutation the regression is meant to verify (ADR 0139).

## 2026-10-17 — Asset-removal tests must preserve production purge semantics

- **Symptom**: migrating an asset-reader deletion test to approved uninstall initially asserted
  that extra cache-tree files survived whole-shell `--purge`. The real approved purge includes them.
- **Rule**: test ordinary removal and explicit purge separately. Preserve current selection,
  approval and receipt semantics instead of importing a retired helper's deletion policy.
- **Evidence**: production-handler regressions cover ordinary user-file retention, whole-tree
  purge, configuration retention, dry-run byte preservation, repeated removal and absent-runtime
  preview. App fixtures still prove installed-source selection with distinct disk bytes (ADR 0136).

## 2026-10-17 — Test fixtures must not reimplement discovery or report aggregation

- **Symptom**: Shell description/scanner tests called retired CLI algorithms, while validation
  golden tests used a byte-for-byte copy of Core's report aggregation.
- **Rule**: seed sources and query production metadata/validation before deleting old copies.
  Preserve current parsing and platform rules; an old `.sh` scanner is not the compatibility owner.
- **Evidence**: migrated tests cover real external snapshot capture, nested sources, declared Bun
  and native platform alternatives, plus production error/warning counts. Normalize temporary
  golden paths only after checking their canonical values (ADR 0135).

## 2026-10-17 — Historical presentation tests can encode obsolete behavior

- **Symptom**: Shell simple-list and upgrade-summary tests passed against private copies while
  production used inventory availability/installation and a different summary branch.
- **Rule**: establish replacement assertions against the current production consumer before
  deleting the copies. Preserve current behavior rather than reviving obsolete status-string
  filtering or verbose `up to date` output. Keep installation and upgrade summaries distinct.
- **Evidence**: inventory tests seed real receipts/launchers; upgrade tests capture the approved
  handler's reporter. Sys installed-only filtering now tests the frontend's OS/managed selection
  rather than a standalone runtime query (ADR 0134).
- **Review check**: use distinct cross-OS targets so inventory deduplication cannot hide a missing
  OS filter. Assert receipt-only inventory flags before projection; an empty simple list alone
  cannot prove the underlying receipt remains visible.

## 2026-10-17 — Test-only destination checks can hide production gaps

- **Symptom**: legacy App parent-path rejection passed in a CLI-only resolver but failed after moving
  the test to Core. The production annotation branch returned before shared destination validation.
- **Fix**: resolve legacy full paths through the common check and test both metadata resolution and
  install planning. Supply an explicit captured data directory in embedded destination tests.
- **Rule**: migrate behavioral assertions before deleting copies; a passing independent algorithm
  says nothing about production validation or captured-context semantics.
- **Migration check**: preserve installed versus active snapshot selection. Vim/Ghostty destination
  tests must use `from_installed_presets`; distinct disk fixture bytes catch an accidental embedded
  fallback even when destination assertions still pass.

## 2026-10-17 — Optional root matching must not terminate fallback lookup

- **Symptom**: Shell conflict guidance lost the category for rendered template sources.
- **Cause**: `?` returned from the whole function when the presets prefix did not match.
- **Fix**: chain each root match independently and test the rendered-source conflict message, explicit
  hint precedence and unknown-source fallback.

## 2026-10-17 — Compilation does not prove retired adapters were removed

- **Symptom**: a detached Shell template file still received edits, and migrated App status tests
  left an unused helper chain and CLI-only JSON/Bun policy copies behind.
- **Cause**: files outside the module tree are not compiled; public helpers and self-contained
  test implementations can survive without a production caller.
- **Rule**: trace module membership and callers after migration, move behavioral assertions to
  the production owner, then delete the retired chain. Retain platform-gated code, receipt-format
  reconstruction and recovery consumers; a missing local-platform depfile alone is not proof.

## 2026-10-17 — Desired launcher delivery must have one definition

- **Cause**: Shell inspection and receipts understood native-cmd-v2, but planning's independent
  current-state comparison accepted only live-bun-v2 or an absent format.
- **Fix**: share captured-input layout, LinkSpec and receipt comparison through desired delivery;
  keep each caller's original observation and Bun-policy assessment order.
- **Rule**: share desired-state definitions, not pre-approval observations. Cover install → inspect
  → repeated upgrade convergence, including native Windows launcher migration (ADR 0116).

## 2026-10-16 — Zeroizing a buffer does not redact parser errors

- **Symptom**: malformed decrypted ordinary env-cache TOML appeared verbatim in the unreadable-cache
  warning, including the value on the failing line.
- **Cause**: `read_valid_cache` propagated the TOML error, which retains a source snippet, after
  wrapping the input in `Zeroizing`. Source payload and hybrid-cache parsing already redacted it.
- **Fix**: return a generic cache-payload diagnostic without attaching the parser error. Regression
  tests exercise both syntax and value-type failures through a controlled decryption backend.
- **Rule**: audit diagnostics alongside plaintext owners; error objects can retain their own copies.

## 2026-10-16 — Mise selection must survive nested Bun package scripts

- **Symptom**: `mise exec -- bun run check:ts` selected Bun 1.3.14 at entry, but nested scripts
  ran a different Bun from PATH. A source-filter regression alone still passed.
- **Fix**: use `bun run --bun check:ts` in the local hook and CI. Check `Bun.version` against
  `mise.toml` in the ordinary tooling suite; the old invocation fails this regression when a
  different ambient Bun is present.
- **Rule**: verify the consumer process's runtime, not only the outer launcher or command text.

## 2026-10-16 — Test guards must retain ownership and restore original process state

- **Symptoms**: the admin test directory lock reclaimed a possibly live owner after 60 seconds
  and ignored other acquisition errors. Manual HOME cleanup removed pre-existing values;
  panic skipped cleanup entirely.
- **Fix**: reuse the persistent lifecycle OS file lock, fail loudly on acquisition errors, and
  restore captured env/cwd before releasing the shared test mutex. Child-process regressions
  cover contention, owner exit, invalid lock paths, normal return and panic restoration.
- **Rule**: timeout is not abandonment evidence. Restore the original process state, including
  variable absence, rather than assuming the caller started without test-controlled values.

## 2026-10-16 — Process failure classification must survive wording and context changes

- **Cause**: Sys bootstrap classified timeouts by searching English error text, despite the
  process host preserving `std::io::ErrorKind::TimedOut`.
- **Fix**: inspect the typed error through its anyhow context chain. Derive the displayed duration
  from the configured bootstrap timeout; retain ordinary installer failures and Windows hints.
- **Coverage**: deadline errors with unrelated wording and outer context, non-timeout errors
  containing `timed out`, and nonzero process output with administrator guidance.

## 2026-10-15 — Consumed temporary credentials are already cleaned

- **Symptom**: a child consumed and deleted its mapped credential, exited zero, and left no file,
  but `env run --file-group` returned one because cleanup treated `NotFound` as a failure.
- **Fix**: check root/ancestor/link boundaries first, then accept an absent target as cleaned.
  Retain identity checks for existing entries and report all non-absence errors; a dangling
  replacement link remains a conflict. Continue other mappings and empty-directory cleanup.
- **Coverage**: real CLI children remove only a file or its parent and exit zero/nonzero;
  directory and dangling-link replacements remain protected, alongside existing replacement
  file and unreadable-plaintext regressions.

## 2026-10-15 — Quote PATH patterns once and keep Windows proxy filenames executable

- **Symptoms**: repeated Sys profile loading duplicated literal PATH entries; proxy installation
  accepted `gh.exe` and published a POSIX script as a Windows native executable.
- **Causes**: PATH membership embedded an already-quoted expression inside double quotes; proxy
  installation reused generic command-name validation without reserving executable suffixes.
- **Fixes**: use the quoted expression directly in the case pattern. Windows install rejects
  `.exe`/`.com`/`.bat`/`.cmd`/`.ps1` names before discovery or writes, while legacy uninstall stays
  available. Ordinary dotted names and Unix executable filenames retain their existing behavior.
- **Coverage**: execute repeated PATH integrations in Bash/Zsh with literal special characters,
  test Windows rejection without state writes, and exercise the real CLI on Windows.

## 2026-10-15 — Windows CLI fixtures need complete profile directories

- **Symptom**: process-level App tests failed before planning with
  `resolving platform runtime directories` on Windows.
- **Cause**: the fixture redirected `USERPROFILE` to an isolated home without its AppData
  directories, so Windows known-folder discovery could not construct `BaseDirs`.
- **Fix**: create isolated Roaming/Local directories and set both `APPDATA` and `LOCALAPPDATA`
  alongside `HOME` and `USERPROFILE`; exercise the unchanged real CLI on all platforms.
  Shell ambiguity fixtures must also use the current platform's script extension (`.ps1` on
  Windows, `.sh` on Unix), or the platform filter removes the intended competing target.

## 2026-10-15 — CI subprocesses need concrete runtime paths

- **Symptom**: Linux dotenv conformance failed with `No version is set for shim: bun` after
  entering a temporary fixture directory; the uninstall regression itself passed.
- **Cause**: the Rust matrix installed only Rust, and inherited a Bun mise shim that could
  resolve a version in the repository but not in the fixture.
- **Fix**: install pinned Rust and Bun in every matrix job and run nextest through `mise exec`
  so its child processes inherit concrete tool paths across working-directory changes.
- **Windows**: a directory change can put the mise shim back ahead of Bun. Check
  `(Get-Command bun.exe).Source` in the final working directory before running tests.
  With an isolated home the shim can invoke itself recursively. Use the pinned Bun
  executable directory and exclude shims from the test process PATH in that case.

## 2026-10-15 — Uninstall routing must retain receipt-only targets

- **Symptom**: top-level `uninstall app/<category>` rejected removed sources although
  `app uninstall <category>` could still restore backups from installation receipts.
- **Cause**: install and uninstall shared a source-only category resolver.
- **Fix**: explicit uninstall namespaces dispatch directly; bare names use Core inventory
  including receipts and retain App/Shell ambiguity checks. Ownership and approval remain
  enforced by the existing lifecycle handlers.
- **Coverage**: CLI tests remove installed App sources and verify preview, consent, modified-file
  protection, ambiguity, backup restoration, and receipt removal through both target forms.

## 2026-10-15 — Dotenv backticks must be parsed before comments

- **Symptom**: importing `TOKEN=` followed by a backtick-quoted `hello#world` succeeded but
  stored an opening backtick and `hello`, changing the value read by Bun.
- **Cause**: only single and double quotes were recognized, so backtick values entered the
  unquoted hash-comment branch, which also accepted missing closing delimiters.
- **Fix**: parse single-line backtick quotes with the shared closing/trailing-content checks
  before comment stripping; retain the dollar-syntax rejection.
- **Coverage**: real CLI imports preserve hashes, both quote types, backslashes, empty values,
  and whitespace; invalid, multiline, or interpolated values publish no files in normal/dry-run.

## 2026-10-15 — Dotenv conversion and installed paths need consumer round trips

- **Symptoms**: exported quotes/backslashes changed under Node/Bun dotenv readers; `$NAME`
  imports retained interpolation literally; relative self-install destinations moved on config reload.
- **Causes**: JSON-style escapes are not portable dotenv syntax, checking only `${` misses other
  dollar handling, and installation and config loading use different relative-path bases.
- **Fixes**: emit literal quoted dotenv values, reject dollar/CR/NUL or unavailable delimiters before
  publication, reject dollar syntax on import, and store absolute self-install destinations.
  Unquoted hashes start dotenv comments.
- **Coverage**: real CLI exports round-trip through Node and Bun; rejected imports publish no files;
  rejected exports preserve absent/existing outputs even with force. Self-install reloads from a
  different cwd and syncs a replacement into the original installation.

## 2026-10-28 — Template creation must enforce no-overwrite when opening the file

- **Symptom**: `preset new` followed a dangling `shine.toml` symlink and created its unrelated
  referent without `--force`; concurrent creators could both succeed and replace each other's bytes.
- **Cause**: the shared synchronous template writer checked `Path::exists()` before unconditional
  `std::fs::write`. The check followed links and did not reserve the destination.
- **Fix**: exclusive creation closed the concurrent overwrite race. A later write-failure regression
  showed that creating the final path directly could leave a partial template. The synchronous writer
  now stages the complete file and publishes it exclusively or atomically replaces it with `--force`.
- **Coverage**: native dangling-link preservation, concurrent single-winner/exact-byte checks, and
  all three real CLI template entry points. Existing create/refuse/force tests remain independent.

## 2026-10-15 — Git index aliases and import publication need final identity checks

- **Symptoms**: file-group release accepted a case alias of a tracked deleted path, allowing
  `git add -u` in the child to stage plaintext; dotenv import replaced dangling destinations and
  competing imports could both report success without `--force`.
- **Causes**: literal Git pathspecs compare index spelling rather than filesystem identity;
  `exists()` follows dangling links, and an early existence check cannot enforce no-overwrite
  during final atomic replacement.
- **Fixes**: compare all NUL-delimited repository index paths with shared Unicode/case keys,
  resolving the target from Git's repository prefix; inspect import directory entries and select
  private no-clobber publication unless force explicitly requests replacement.
- **Coverage**: real CLI run/dry-run/seal reject tracked file and parent case aliases plus both
  Unicode forms before crypto; import tests preserve dangling entries and absent outputs, retain
  force behavior/private modes, and require one concurrent winner without staging leftovers.

## 2026-10-15 — Configuration scope and export publication must match their final effect

- **Symptoms**: project `overlay link --git` reported success but the next invocation ignored the
  source; dotenv exports without `--force` overwrote files created during decryption, and two
  competing exports both succeeded.
- **Causes**: the handler saved keys that project loading never reads and synchronized a shared
  global mirror; export used an early `exists()` check followed by unconditional replacement.
- **Fixes**: route Git links before runtime initialization, reject project scope before saving or
  syncing, retain manual project links, and
  publish ordinary/private exports with Core no-clobber writers unless force is explicit.
  Diagnose existing entries with `symlink_metadata`, including dangling links.
- **Coverage**: real CLI project rejection leaves uninitialized global state absent and preserves
  both configs and absent/existing mirrors;
  global links survive fresh-process info/pull; delayed backend barriers expose late-created and
  concurrent destinations. Tests check exact winning bytes, private permissions and staging cleanup.
- **Rule**: writes must target a layer that reads the setting, and no-overwrite guarantees belong
  in the final atomic publication rather than the preflight check.

## 2026-10-15 — Copy targets, session failures and IPv6 need native boundary checks

- **Symptoms**: preset copy/export followed output links outside the chosen tree and truncated
  other hard-link names; failed SSH setup/spawn left context/socket files; IPv6 transfers treated
  an address suffix as a remote path.
- **Causes**: `exists()` follows links and direct writes mutate shared inodes; `?` returned before
  session cleanup; rsync/scp parse `host:path` independently of SSH's destination parser.
- **Fixes**: reject linked/special nested output entries, stage permissions/content before atomic
  replacement or no-clobber publication; own session resources before setup and clean before
  propagating status; bracket IPv6 SCP operands and select SCP for system rsync compatibility.
- **Coverage**: link/dangling-link/parent and hard-link preservation, concurrent publication,
  executable modes, Windows junction rejection, real CLI setup/spawn/nonzero-exit cleanup,
  IPv6 user/zone operands, fallback dry-run, and the native SCP parser with a local SSH substitute.
- **Rule**: validate the filesystem entry rather than its referent, acquire cleanup ownership
  before fallible setup, and test the actual downstream parser rather than argv shape alone.

## 2026-10-15 — File aliases and no-clobber publication need filesystem-aware checks

- **Symptoms**: Unicode-equivalent workspace names bypassed file-group overlap checks and could
  be deleted by `seal --remove-plaintext`; forced image conversion replaced another case-aliased
  input; concurrent non-force packs both reported success for one output.
- **Causes**: lowercasing alone did not normalize Unicode; image planning compared lexical paths
  without resolving parent aliases or file identities; pack checked existence before an atomic
  replacement that still allowed overwriting.
- **Fixes**: normalize Unicode before/after lowercasing for shared file-group overlap/lock keys;
  preflight image outputs against normalized resolved paths and input device/inode identities;
  publish non-force bundles atomically without replacement and retain `output_exists` diagnostics.
- **Coverage**: both Unicode forms and source/target workspace aliases reject before crypto or
  deletion; image tests preserve original bytes for case, Unicode, directory and hard-link aliases;
  concurrent persistence/pack tests require one winner, exact winning bytes and no staging leftovers.

## 2026-10-15 — Case aliases, delayed ownership checks, and remote-shell paths need boundary tests

- **Symptoms**: `seal --remove-plaintext` deleted a case-aliased workspace definition; proxy
  uninstall removed a replacement made while it waited for the config lock; macOS rsync split
  remote filenames containing spaces into multiple operands.
- **Causes**: workspace overlap used case-sensitive paths unlike mapping overlap; uninstall
  observed ownership before locking and deleted without rechecking; local argv boundaries do not
  survive rsync's remote-shell command construction.
- **Fixes**: compare workspace and mapping identities with the same case-folded keys; serialize
  proxy lifecycle reads/effects before target config locking and recheck each launcher before
  removal; escape rsync shell syntax while preserving globs and pin old argument mode to avoid
  double escaping in modern rsync.
- **Coverage**: case-alias sealing and dry-run reject before backend invocation/deletion; blocked
  uninstall preserves replacements and state; per-removal checks preserve changed/new files;
  project installs share lifecycle locking; real system rsync copies spaces, punctuation and
  glob selections through a local SSH substitute in both directions.

## 2026-10-15 — Disposable Git mirrors need exact repository boundaries and complete cleanup

- **Symptom**: linking a managed overlay over an ordinary directory inside another checkout reset
  the parent repository; successful pulls also left untracked `shine.env.toml` overrides active.
- **Root cause**: Git discovers ancestor repositories and honors inherited repository selectors;
  `reset --hard` restores tracked paths but does not remove untracked or ignored inputs.
- **Fix**: validate standalone non-linked worktree/metadata roots before fetch and reset, remove
  inherited repository selectors, and clean untracked/ignored files and nested repositories only
  after a successful fetch. Regressions cover parent preservation, inherited Git environment,
  linked checkout/metadata rejection, unchanged-HEAD cleanup, and failed-fetch preservation.
- **Rule**: disposal authority must bind the exact repository root before destructive Git commands;
  mirroring must reconcile every effective input, not just the tracked commit.

## 2026-10-15 — Binary secret files retain cleanup and interactive process contracts

- **Symptom**: a child `chmod 000` stranded owned plaintext; binary age decrypt discarded phone QR
  prompts; binary seal waited for a backend that closed stdin but remained alive.
- **Cause**: cleanup reopened plaintext for reading, binary decrypt always drained stderr, and
  `join!` waited for output even after an input-write error.
- **Fix**: inspect path identity without plaintext read access while checking held ownership;
  reuse phone-interaction policy; retain the encryption child through `try_join!` and kill/reap on
  I/O failure or overflow. Tests cover unreadable owned/replaced files and child status, visible/quiet
  phone prompts with binary stdout, large simultaneous pipe I/O, closed stdin and bounded output.
- **Rule**: byte-oriented crypto must preserve the interaction, ownership and subprocess cleanup
  contracts of its callers; file metadata observation is separate from content-read permission.

## 2026-10-15 — Secret file Git checks follow targets and fail closed

- **Symptom**: file-group runs released plaintext into tracked nested-repository paths or when
  Git discovery failed; mapping previews also contaminated wrapped command stdout.
- **Cause**: Git ran only from the workspace root, every exit 128 meant "no repository", and
  execution reused stdout previews.
- **Fix**: inspect from the target's closest existing parent, distinguish confirmed absence from
  failed inspection, and send execution previews to stderr while retaining dry-run stdout.
- **Rule**: safety checks follow each destination's repository; ambiguous errors block release.
  Wrappers preserve child stdout byte-for-byte. Regression tests cover nested and outer repositories,
  missing parents, tracked absent targets, malformed Git configuration, and binary stdout.

## 2026-10-13 — Windows ciphertext replacement must release the old snapshot handle

- **Symptom**: native Windows file-group tests compiled, but repeated sealing failed with access
  denied when atomically replacing existing ciphertext.
- **Cause**: the old ciphertext snapshot kept its read handle open across `MoveFileExW` replacement.
  Sharing deletion did not permit replacing that open destination.
- **Fix**: consume the old ciphertext snapshot after its final identity/content check, immediately
  before durable atomic replacement. Keep plaintext ownership handles through verification/cleanup.
- **Rule**: retain snapshot handles through validation, but release consumed destination handles
  before Windows atomic replacement; never unlink the destination to work around sharing errors.

## 2026-10-13 — Readiness files must publish complete payloads atomically

- **Symptom**: the local full suite intermittently parsed an empty PID in the live Bun foreground
  interrupt test, aborting the commit hook before the remaining tests ran.
- **Cause**: the probe created its readiness file before writing the PID; existence alone did not
  prove the payload was complete.
- **Fix**: write the PID to a sibling pending file and rename it to the readiness path.
- **Rule**: file-based readiness protocols publish complete data atomically before observers act.

## 2026-10-13 — Platform facade glob imports can collide with parent helpers

- **Symptom**: Windows CI rejected file-group command execution with ambiguous `command_status`,
  although Unix tests and an isolated Windows platform compile check passed.
- **Cause**: the facade imported the ordinary env helper through `super::*` and re-exported the
  Windows scoped helper through another glob. The isolated check omitted the parent helper.
- **Fix**: explicitly re-export the Windows platform API, including its scoped `command_status`.
- **Rule**: cross-platform compile probes must preserve caller and parent name resolution;
  checking only the platform implementation cannot establish that the application compiles.

## 2026-10-11 — Runtime path assertions must compare path components

- **Symptom**: Windows CI failed the simulated macOS legacy-service cleanup and fixed App
  environment tests, while the new env tests and Unix suites passed.
- **Cause**: expected strings joined a slash-separated suffix in one call; runtime construction
  used multiple joins, producing different Windows separator spelling for the same path.
- **Fix**: compare path arguments and environment values as `Path` values, retaining exact command
  switches, argument count and destination checks. Native Windows tests keep both cases enabled.
- **Rule**: assert path identity separately from command syntax; do not require byte-identical
  separators unless their spelling is itself part of the contract.

## 2026-10-11 — Effective env maps cannot represent persistence intent

- **Cause**: serializing effective defaults/overrides into global config obscured user intent;
  comparing effective values alone also omitted an explicit set equal to an inherited default.
- **Fix**: retain raw definitions and explicit pending edits, use one six-layer resolver, and apply
  directed single-key edits. Keep description provenance separate from value provenance.
- **Rule**: saving and taking effect are different outcomes. Capture before encryption, serialize
  final validation/replacement with every config writer, and report post-save reload failures as
  already saved. Tests cover two actual CLI processes competing from the same snapshot.

## 2026-10-11 — Superseded explicit checks must not report successful inspection

- **Symptom**: overlapping `state check` calls, or cleanup during a check, made the older call
  report zero required actions and zero incomplete checks, even after detecting a legacy service.
- **Cause**: the generation guard returned an empty successful report for both automatic and
  explicit inspection; the explicit route treated discarded results as a completed clean check.
- **Fix**: preserve supersession in the report, print a retry warning and return a nonzero exit
  without a completion summary. Real-process regressions cover both overlapping checks and
  cleanup, and verify the obsolete call cannot overwrite the newer cache.
- **Rule**: discarding obsolete observations is safe for optional reminders; explicit inspection
  must distinguish superseded work from a completed check that found nothing.

## 2026-10-10 — Shell receipt formats must agree across manifests and Action IR

- **Symptom**: Windows Shell install, upgrade and uninstall setup failed Action validation for
  cache, snapshot, rendered-file and launcher transactions.
- **Cause**: manifests accepted `native-cmd-v2`, but the Action receipt validator only accepted
  legacy and `live-bun-v2` formats, rejecting otherwise valid transaction receipt transitions.
- **Fix**: accept `native-cmd-v2` only for native `.ps1` sources without a config-dir field,
  matching manifest reconstruction. Cover round-tripping, legacy compatibility and invalid format
  combinations in portable tests; verify lifecycle behavior on native Windows.
- **Rule**: a new receipt format must update every persistence and transaction validator together;
  valid manifest decoding alone does not prove approved execution or recovery can accept it.

## 2026-10-10 — Authorization revocation and private generation need end-to-end persistence

- **Symptoms**: concurrent successful trust revocations and broker policy removals left grants
  behind; dotenv import widened 0600 plaintext to 0644; identity `--force` still failed at keygen.
- **Causes**: atomic replacements saved stale whole stores; import used the ordinary writer;
  keygen received the occupied destination despite rejecting existing outputs.
- **Fix**: serialize trust/policy writers from fresh read through save, recheck reviewed policy
  targets after confirmation, import privately, and stage forced key generation before replacement.
- **Rule**: revocation must survive unrelated writes. Protect plaintext before the first byte,
  and keep the old identity until its replacement has been generated and validated.

## 2026-10-10 — Sealing must validate file aliases and ciphertext output

- **Symptoms**: sealing a symbolic link replaced the link while its target retained plaintext;
  a GPG `output` option produced an empty sealed payload despite exit status zero.
- **Causes**: reads followed links but atomic rename replaced directory entries; backend success
  was inferred from exit status without checking stdout or controlling its destination.
- **Fix**: reject linked sources before any update and recheck at replacement; force GPG stdout
  for encryption/decryption and reject empty ciphertext before source serialization.
- **Rule**: validate the file being replaced, not only bytes read through it. A successful
  subprocess must also satisfy the caller's output contract before destructive persistence.

## 2026-10-10 — Task registry mutations need the same whole-manifest lock discipline

- **Symptoms**: 32 concurrent successful task saves retained only a few entries.
- **Cause**: atomic replacement prevented torn files but did not serialize stale manifest reads.
- **Fix**: save and delete acquire the persistent runtime-scoped OS lock before loading tasks
  and hold it through validation and persistence; add held-guard and cross-process regressions.
- **Rule**: atomic writes and serializable updates are separate requirements. Apply lifecycle
  locking to small registries as well as installation receipts.

## 2026-10-09 — Lifecycle locks must precede whole-manifest reads

- **Symptoms**: Shell uninstall dropped a concurrent category's receipt; concurrent managed Sys
  installs lost the earlier receipt despite both reporting success.
- **Cause**: the privileged transaction lock serialized effects after whole manifests were loaded.
- **Fix**: acquire domain lifecycle locks before fresh approval validation and retain them through
  receipt saves; include recovery, live rendering, bootstrap and profile writers (ADR 0106).
- **Rule**: serialize the read/validate/effect/save lifecycle. Test contention with a held guard;
  a fake host whose lock is a no-op cannot expose stale read races.

## 2026-10-09 — Reject ambiguous user-file boundaries and preserve source precedence

- **Symptoms**: an unterminated Surge legacy block discarded the remaining profile during teardown;
  a broker secret overrode a later plain value, and an unreleased later secret exposed earlier plain.
- **Causes**: block removal treated EOF as closure; broker merging separated plain and secret passes.
- **Fix**: reject unmatched/nested markers before writing; compute each key's winning source before
  secret release and remote merge, while retaining complete policy declarations.
- **Rule**: ambiguous boundaries grant no deletion authority. Value precedence applies to declarations,
  independently of whether a secret is authorized for release.

## 2026-10-09 — Preserve execution authority and serialize App receipts

- **Symptoms**: reinstall overwrote a user-modified file despite a Preserve Plan; concurrent App
  installs lost one category's receipt; a 30-second wait stole a live admin lock.
- **Causes**: files absent from the Action IR reached the fallback installer; separate operations
  loaded and saved stale whole manifests; directory-lock timeout treated age as proof of abandonment.
- **Fix**: exclude Preserve files before generator assessment; hold a configuration-scoped lock
  from fresh approval validation through lifecycle persistence; use persistent OS file locks that
  time out without unlinking and release ownership on process exit (ADR 0105).
- **Rule**: absence of execution authority is not permission for fallback effects. Serialize the
  read/validate/effect/save sequence, and never infer lock ownership from elapsed time.

## 2026-10-09 — Typed semantics must outlive names, messages and module layout

- **Symptoms**: static App names such as `generator:config` created execute-now code boundaries;
  an unrelated validation failure in a category containing `bun-lock` became a Bun policy error.
- **Causes**: resource prefixes and English error chains doubled as semantic classifiers; App
  transition policy and authority gates were duplicated, and architecture tests scanned exact
  implementation text rather than capability bounds.
- **Fix**: record actual App code triggers, attach typed metadata error origins, share relocation
  policy and authority validation, and bind typed step intent into approval. Split planning and
  recovery phases without changing receipt, snapshot or rollback checks.
- **Rule**: names and diagnostics are presentation data. Prove observation-only planning with
  generic trait bounds, compile-fail mutation examples and InMemoryHost operation assertions;
  preserve behavioral regression tests through module moves (ADR 0104).

## 2026-10-09 — Env deletion and CMD path fixes must preserve their source contracts

- **Symptoms**: deleting an inherited env value inside a project reported success without changing
  the effective value; CMD native PowerShell shims doubled apostrophes in script paths.
- **Causes**: the effective env map does not prove a local project entry exists; PowerShell
  single-quoted expression escaping does not apply to CMD's double-quoted `-File` argument.
- **Fix**: reject deletion without a project entry, preserving both files; new `native-cmd-v2`
  receipts select literal apostrophes while legacy receipts reconstruct their original bytes.
- **Rule**: check the layer being mutated; version receipt-owned template changes so update,
  uninstall and recovery retain exact ownership proofs. Windows-only execution tests complement
  portable template and receipt validation tests.

## 2026-10-09 — PowerShell 5.1 native argument binding needs actual argv tests

- **Symptom**: the Live Bun PowerShell shim lost empty args and literal `--` in real ConPTY
  execution; a smoke test passing only `hello` did not detect it.
- **Fix**: the unreleased new-format shim encodes Windows argv for `ProcessStartInfo` with shell
  execution disabled. Native regression assertions cover empty args, `--`, whitespace, quotes,
  trailing backslashes and backslashes before quotes. Legacy bytes remain available for recovery.
- **Rule**: inspect child argv, not just wrapper text. ConPTY fixtures must avoid inherited SSH
  pipe handles, restore Ctrl-C processing and check client PIDs before closing the pseudoconsole;
  closing ConPTY can itself terminate clients and hide a lifecycle failure. Record outer-shell
  Ctrl-C status separately from Unix signal mapping.

## 2026-10-09 — Validate the Windows executable stack and isolated data directories

- **Symptom**: native debug CLI startup/installation overflowed the main-thread stack even
  though unit tests passed; isolated launches also failed Windows runtime-directory discovery.
- **Fix**: reserve 8 MiB for the Windows MSVC Shine executable via its binary-specific linker
  argument, and create the fixture's HOME/APPDATA/LOCALAPPDATA directories. Native CMD and
  PowerShell launch, migration/recovery and uninstall checks then passed.
- **Rule**: test the actual executable, not only Rust test-worker futures. Stack reserve is
  virtual address space, not resident-memory measurement. Windows isolated fixtures must supply
  existing data directories; do not fall back to a developer's real profile to make tests pass.

## 2026-10-09 — Live launch consolidation needs versioned resource reconstruction

- **Symptoms**: transformed Bun launchers selected a different env store for their second Shine
  invocation, and any state directory named `.shine` lost its render binding.
- **Cause**: wrapper-local env changes cannot alter the parent, while template replacement also
  changes the exact bytes used to prove receipt-owned launcher updates and recovery.
- **Fix**: schema-2 receipts bind an explicit installation root and `live-bun-v2`; one hidden
  invocation renders under the lifecycle lock and resolves declared env from the same Config.
  Legacy byte reconstruction and strict journal receipt decoding preserve recovery boundaries.
- **Rule**: bind each wrapper invocation explicitly; migrate executable formats through receipts
  and approved resource transactions, never by editing only the current template.

## 2026-10-09 — Runtime capture and proxy installation must preflight file boundaries

- **Symptoms**: a FIFO stalled read-only listing; relative config roots broke App generators after
  changing cwd; a corrupt proxy manifest left an active launcher and rule after installation failed.
- **Fix**: RealHost rejects special filesystem entries, CLI runtime assembly resolves lexical roots
  to absolute paths, and proxy installation captures and parses all inputs before writing. Reported
  write failures restore prior bytes/modes or remove new files; concurrent edits are preserved and
  incomplete rollback is explicit. Real-generator, FIFO, malformed-state and write-fault tests cover
  these boundaries, including simulated Windows launcher pairs.
- **Rule**: metadata must distinguish regular files from devices and pipes; resolve path identity
  before changing cwd; preflight every persistent input before effects and retain rollback evidence.

## 2026-10-08 — Execution snapshots and process groups need invocation ownership

- **Symptoms**: concurrent Sys installs read another operation’s helpers; captured helpers lost
  execution bits; cancelled Core tasks left descendants writing files; interactive installers could
  not read inherited terminal input.
- **Causes**: Sys reused one category directory and copied only bytes; process-group cleanup ran
  only after an awaited error; isolated child groups never received foreground terminal ownership.
- **Fix**: private per-invocation Sys copies retain captured executable intent and have approved
  cleanup scopes. Process guards terminate groups on cancellation and temporarily hand foreground
  input to the child. Real-process and independent PTY tests cover these boundaries.
- **Rule**: directory swaps do not freeze a running process’s path namespace; kill-on-drop covers
  only the direct child. Process isolation and terminal ownership must be designed together.

## 2026-10-08 — Recovery evidence and literal paths need shared persistence contracts

- **Symptoms**: Windows runtime writes unlinked the old receipt before replacement; journal writes
  returned before syncing bytes or directory entries; Shell sentinel recovery widened private
  profiles; literal dollar signs and command substitutions in directory names were evaluated.
- **Causes**: RealHost duplicated a weaker atomic writer; profile restoration omitted mode handling;
  generated double-quoted paths escaped quotes but still allowed expansion of literal components.
- **Fix**: route RealHost through shared synced persistence with no pre-delete, preserve existing
  regular-file permissions before writing, restore current profile mode, and escape every literal
  path component while retaining the generated HOME prefix. Real-filesystem and Bash subprocess
  regressions cover replacement cleanup, private recovery, user edits, PATH and sourced commands.
- **Rule**: visible bytes are not durable commit evidence; replacement failures retain recovery
  material, and shell syntax must distinguish intended expansion from literal filesystem names.

## 2026-10-08 — Process and configuration boundaries must survive wrappers

- **Symptoms**: a disconnected SSH relay left a transfer child writing files; a macOS sudo
  invocation selected root HOME; a proxy installed with a custom config directory silently loaded
  another store on its next invocation.
- **Causes**: dropping a Tokio child does not kill it by default; `/etc/passwd` omits macOS
  Directory Services users; generated proxies omitted the installation's runtime directory.
- **Fix**: monitor control EOF, terminate/reap children with cancellation guards and Unix process
  groups; use `getpwnam_r`; pass an absolute `--config-dir` in every proxy launcher while retaining
  cwd-based project rules. Local regression tests cover silent children and descendants, real
  system-account lookup, and proxy calls with a different inherited runtime directory.
- **Rule**: bind wrapper configuration explicitly, use platform account APIs, and treat child
  lifetime as part of connection/task ownership rather than relying on handle drop.

## 2026-10-07 — Ambient paths and launcher boundaries need real-process checks

- **Symptoms**: App scripts inherited an uncaptured overlay path; macOS rsync rejected a transfer
  flag; proxying Shine recursed; uninstall removed a rule before refusing a foreign launcher.
- **Causes**: removing an env-map entry does not clear inherited process env; `--version` does not
  establish modern flag support; launchers invoke Shine through PATH; removal checked ownership
  after writing configuration and omitted Windows companion conflicts.
- **Fixes**: explicitly override absent overlay paths with an empty value, use compatible rsync
  `--progress`, reject Shine proxy names, and preflight all uninstall launchers before mutation.
- **Coverage**: subprocess-inherited and caller-injected overlay values, real macOS rsync dry-run
  and overwrite protection, case-insensitive self-proxy rejection, and conflict/link preservation
  of launchers, configuration, and receipts.

## 2026-10-07 — Review utilities need platform and transport boundary tests

- **Symptom**: lint panicked on macOS-only Surge and missed PowerShell-only warnings; SCP
  reinterpreted SSH port/user flags; proxies selected non-executable PATH files; resource URLs
  turned filename characters into queries or fragments.
- **Fix**: skip unavailable App models, select the simulated platform's shell, translate trusted
  SSH connection options for SCP, probe Unix execution bits while preserving symlink names,
  and percent-encode normalized URL path segments. Add regression cases for each boundary.
- **Rule**: validation success does not imply a resource exists on every platform. Transport
  argv and URL output need their own encoding; file existence alone is not command availability.

## 2026-10-07 — Absolute permission paths are identities, not URLs

- **Symptom**: uninstall review displayed `absolute://etc/docker/daemon.json` and asked for
  external-code consent even when no external code was listed.
- **Cause**: joining `Path::components()` added a separator after the Unix root; the encoder
  was copied in four modules and confirmation wording was unconditional.
- **Fix**: share root-aware encoding across planning and execution, format logical identities
  only at the CLI display boundary, and select consent wording from typed code boundaries.
- **Rule**: never collapse all doubled separators: Windows UNC roots need them. Keep permission
  and recovery-provenance comparisons on raw identities, with display-independent fingerprints.

## 2026-10-07 — Incomplete uninstall needs one result, not repeated errors

- **Symptom**: protected uninstall repeated preservation in review, file detail, guidance,
  summary, and the binary's generic error output.
- **Fix**: group category guidance, keep verbose/force-preview backup details, omit only known
  unchanged cache steps and empty permission sections in compact review, and use a typed
  already-reported failure marker at the CLI boundary.
- **Rule**: presentation never changes Plan identity or exit failure. Unknown diagnostics and
  ordinary errors stay visible; never suppress errors by matching their message text.

## 2026-10-07 — Protected uninstall must not look complete

- **Symptom**: App printed `Done` after preserving modified content; Shell summarized foreign
  launchers as skipped. Both CLI commands returned success despite incomplete removal.
- **Fix**: share a CLI completion/exit policy for preserved, conflicting, and failed outcomes.
  App local reports retain the receipt strategy for force-impact guidance; Shell reports exact
  retained paths and distinguishes cleared receipts from retained files.
- **Rule**: partial completion is not complete uninstall and is not rolled back by a nonzero exit.
  Successful dry-run remains zero with an explicit protection summary. Do not invent Shell force
  semantics or change Core ownership/approval contracts to improve presentation.

## 2026-10-06 — Missing App sources retain uninstall ownership

- **Symptom**: upgrade warned about an old App category absent from list after a Preset rename.
- **Cause**: list filtered receipt-owned categories by availability; targeted external uninstall
  looked up the current category and also selected receipts by destination, unlike its Plan.
- **Fix**: show missing category/file sources with receipt-based uninstall guidance; select
  uninstall receipts by their original category and assess JSON ownership from the receipt.
- **Rule**: source availability controls upgrades, not installation ownership. Preview must retain
  user modifications, and unavailable source code cannot authorize teardown.

## 2026-10-05 — Managed Sys previews looked like completed mutations

- **Symptom**: `sys uninstall split-dns --dry-run` displayed `✓ updated`, suggesting that the DNS
  configuration had already changed.
- **Cause**: the CLI rendered the shared Sys item status without the requested action or preview
  mode. Both apply and removal reported `Updated`, including previews.
- **Rule**: retain action and preview context in the CLI renderer. Mark dry-run sections explicitly,
  use prospective action labels for planned changes, and label executed removal as `removed`.
  Keep failure/no-op labels and the Core receipt/result contracts unchanged.

## 2026-10-04 — Cache convergence must not look like unrelated user updates

- **Symptom**: `update` reported only Shell utils, while upgrade review also listed proxy, Git,
  and Starship as update/create steps.
- **Cause**: status assesses installed user resources, but global upgrade also converges internal
  caches; missing cache copies and changed metadata are real maintenance effects.
- **Fix**: summarize routine App/Shell cache writes once in compact review, retaining detailed
  steps in verbose review and all permissions, code boundaries, conflicts and warnings.
- **Follow-up**: hiding cache steps alone left an App Configs heading for cache permissions and
  stale-source notices. Move a proven cache-only App scope’s permissions to maintenance and its
  preservation notices to Warnings; retain original review for ambiguous effects.
- **Rule**: classify only known routine cache writes; unknown diagnostics and preservation or
  blocking steps must remain visible. Presentation never changes the approval-bound Plan.

## 2026-10-04 — Upgrade execution reports must match review relevance

- **Symptom**: a one-category Shell update had a concise Security Plan but its verbose execution
  report listed every current App file, a current Sys item, and all installed Shell categories.
- **Cause**: execution reporters used `verbose` to include no-op rows and emitted Sys progress
  before the final outcome could be filtered.
- **Fix**: show relevant outcomes with detailed changed-resource output, suppress no-op progress
  sections, and retain all rows behind `--verbose --full-plan`.

## 2026-10-04 — Verbose upgrade review should expand relevant effects

- **Symptom**: one Shell snapshot update produced verbose review sections full of unchanged App,
  Sys, and Shell entries, obscuring the required Shell permissions.
- **Cause**: verbose upgrade review rendered every step and scope from the complete Plan.
- **Fix**: apply the compact upgrade relevance rule to verbose review, then expand exact paths,
  diagnostics, and identities only for visible effects. Keep the complete Plan approval-bound.

## 2026-10-04 — Shell profile review must follow the actual file comparison

- **Symptom**: a content-only Shell snapshot upgrade displayed `shell/profile` alongside Preset
  targets and requested `.zshrc` write/remove access although execution would leave it unchanged.
- **Cause**: the planner added every profile path whenever any Shell step changed, while execution
  already compared generated and observed profile content before preparing files.
- **Fix**: share the read-only comparison, project source-command receipts in upgrade order, grant
  only changed profile paths, and label resulting steps as internal Shell integration.
- **Rule**: derive operation permissions from observed effects in Core; presentation must not make
  internal transaction identities look like Preset categories.

## 2026-10-03 — Snapshot modes, refresh ownership, and pack aliases need boundary tests

- **Symptoms**: an external Shell install succeeded but its command failed with permission denied;
  App refresh overwrote another source's destination; packing through a directory symlink wrote
  the archive back into its source category.
- **Causes**: Shell delivery retained bytes alone, refresh matched receipts by destination alone,
  and pack compared lexical rather than resolved output directories.
- **Fix**: restore and compare captured executable flags, bind them in new recovery identities,
  require exact refresh source ownership, and resolve output parents before containment checks.
- **Rule**: test the delivered command, receipt identity, and resolved filesystem location—not
  only successful installation, matching bytes, or path spelling.

## 2026-10-02 — Filesystem review tests must cover native launcher resources

- **Symptom**: Windows CI found no installation-purpose permission for `shine:bin/demo`.
- **Cause**: the Shell review test assumed a Unix launcher name. Its Linux/Bash fixture
  selects `.sh` sources, but launcher construction still follows compile-time host rules:
  one extensionless resource on Unix, both `.ps1` and `.cmd` shims on Windows.
- **Fix**: assert the exact host-specific set of installation paths, covering both Windows
  shims while retaining the maintenance, recovery, permission-subset and read-only assertions.
- **Rule**: a simulated runtime platform does not override native launcher construction.

## 2026-10-01 — OSC deadline tests must not depend on CI scheduling

- **Symptom**: macOS CI returned only three bytes in the 50 ms fragmented-reply test
  with a 200 ms total deadline.
- **Cause**: the test used a writer thread, real sleeps, and a wall-clock deadline;
  scheduler delays could exhaust the budget even between readable bytes. Its no-reply
  fixture also closed the socket immediately, testing EOF instead of timeout.
- **Fix**: exercise the production deadline loop with a virtual clock and scheduled bytes,
  asserting the remaining total budget on every read. Keep separate real socket and PTY
  checks with generous integration budgets, and explicitly cover socket EOF.
- **Rule**: test precise timeout policy with controlled time; test OS I/O separately.
  Do not increase production timeouts to accommodate test-runner contention.

## 2026-09-30 — Derive operation permissions after no-op assessment

Bulk upgrade listed unchanged App destinations and administrator/system access for current Sys
items because capabilities were accumulated before desired-state comparison. Scope destination
permissions to actual App effects and accumulate managed Sys requirements per item, keeping
observations and author statements for no-ops. Do not hide excess permissions in CLI rendering:
changed resources, opaque execution and shared transactions still need their full requirements.
Regression coverage binds unchanged resources into approval and rejects changes after review.


## 2026-09-30 — Shell upgrade must retain receipt-owned paths after source relocation

- **Symptom**: upgrading Bun commands after changing from embedded presets to an external source
  passed Plan review but failed snapshot action validation with an empty receipt-transition set.
- **Root cause**: planning recognized the old receipt paths, while execution's preliminary launcher
  filter checked only the current source roots and excluded all three valid installed commands.
- **Fix**: include the selected command's existing receipt in the execution ownership check, retain
  strict snapshot validation, and identify empty snapshot receipt transitions explicitly. Regression
  tests cover three Bun launchers moving to external snapshot delivery and foreign launcher refusal.
- **Rule**: changing source configuration must not erase receipt ownership between planning and
  execution; neither source relocation nor display summaries authorize adopting foreign launchers.

## 2026-09-27 — Shared frontend fixtures need native absolute homes

- **Symptom**: Windows CI rejected four frontend conformance tests during App inspection or
  review because `/home/test` is not an absolute Windows path.
- **Root cause**: the shared frontend fixture used Unix-rooted context paths; the simulated Linux
  platform and `InMemoryHost` do not change native `Path` semantics.
- **Fix**: derive the fixture home from the native temporary directory, use it for seeded state
  and manifests, explicitly select Bash for the simulated Linux context, and resolve the foreign
  Shell launcher with the production naming helper.
  Redaction assertions check the unique home component so JSON-escaped Windows paths are covered.
- **Rule**: update all consumers of a shared fixture path together, including state-change tests
  and privacy assertions; select simulated shell behavior explicitly and keep runtime absolute-path
  validation intact.

## 2026-09-28 — Windows Shell cache observations ignore synthetic Unix modes

- **Symptom**: Windows frontend conformance still failed after selecting Bash because Shell cache
  receipt commit rejected files that had just been written.
- **Root cause**: Windows cache identities have no Unix mode, but `InMemoryHost` records a synthetic
  mode for every written file; the commit check treated that extra observation as a mismatch.
- **Fix**: when the expected mode is absent on Windows, compare the regular-file kind and content
  without requiring the synthetic mode to be absent. Keep exact mode comparisons when a mode is
  expected and on Unix hosts.
- **Rule**: in-memory metadata may be richer than native Windows metadata; optional Unix mode
  observations must not become a Windows receipt requirement.

## 2026-09-28 — Authoring simulations need a native absolute context root

- **Symptom**: Windows rejected valid authoring, fixture, lint, and pack reports; planner and
  Shell tests then failed to discover `.sh` commands.
- **Root cause**: hypothetical Core planning used `/shine-author/home`, and static validation
  derived a home from synthetic `/repo`; Windows treats both as rooted paths without a drive.
  Shared Linux Shell test contexts also inherited the compiling host's PowerShell default.
- **Fix**: use deterministic host-native roots for both authoring and static validation, and
  explicitly select Linux/Bash in fixtures that exercise Unix Shell sources, including external
  snapshot fixtures. Check inactive cache permissions by their canonical cache path, since a
  Windows launcher may legitimately share the `.ps1` basename. Redaction checks cover the root's
  platform-independent name.
- **Rule**: simulated target platforms do not override the compiling host's `Path` semantics.

## 2026-09-27 — Replacement and routing must preserve the effective target

- **Symptom**: Windows replacement could lose the previous file; overlay relink kept the old
  remote; project-only proxies failed outside the project and bin aliases could select the proxy itself.
- **Root cause**: pre-deleting destinations, fetching stale origin, requiring an active rule for
  every invocation, and comparing PATH directories only lexically.
- **Rule**: rename without pre-delete; fetch the configured URL/ref before switching origin;
  pass through absent rules; compare directory identities without resolving executable dispatch names.
- **Coverage**: failed replacement retains existing bytes, two-repository relink with different
  default branches and failed-fetch preservation, absent-rule execution, and bin-alias/rustup discovery.

## 2026-09-27 — Generated relocation needs explicit old-path review

- **Symptom**: changing a generated file's backup after approval did not invalidate the Plan,
  and migration restored the changed bytes without showing the old-path effects.
- **Root cause**: the opaque-generator planning branch returned before relocation state and
  permissions were collected; elevation counted only the new file and static actions.
- **Fix**: bind the canonical regular backup, enumerate old-path removal/restoration and rollback
  permissions, reject incomplete backup state, and authorize the old receipt's administrator scope.
- **Rule**: opaque output does not make known Core filesystem effects opaque or confer journal recovery.

## 2026-09-27 — EOF and multi-file ownership require complete boundary checks

- **Symptoms**: a Core child waiting for stdin EOF timed out; proxy rule edits widened `0600`
  configuration permissions; Windows proxy installation overwrote foreign `.cmd`/`.ps1` files.
- **Root causes**: Unix pipe shutdown was a no-op, a secondary config writer used ordinary atomic
  replacement, and ownership preflight covered only the extensionless launcher.
- **Fixes**: drop stdin after concurrent writing, use the private config writer for proxy edits,
  and preflight the complete platform launcher set before writing any member.
- **Rule**: verify successful EOF delivery, every writer of sensitive files, and conflicts in the
  last member of a multi-file operation, not just the first.

## 2026-09-26 — Private replacement, streaming pipes, and executable helpers need regression coverage

- **Symptoms**: editing a `0600` env override produced `0644`; real age encryption hung on a 1 MiB
  payload; a working external helper exited 126 inside an App snapshot.
- **Root causes**: replacement inherited the temporary file's default mode; stdin was filled before
  stdout was drained; snapshot materialization copied bytes without executable intent.
- **Fixes**: use private atomic config/env writes, concurrently feed and drain encryption pipes with
  failure cleanup, and capture/hash/restore executable flags for external and overlay App helpers.
- **Rule**: verify both sides of a boundary: private temp creation plus final mode, input plus output
  backpressure, and reviewed source bytes plus execution metadata. See ADR 0093.

## 2026-09-26 — Snapshot review must bind the code actually launched

- **Symptom**: an external App script edited after capture executed its new bytes under the old grant.
- **Root cause**: trust used captured bytes but process argv used the mutable physical source path.
- **Fix**: execute each App entrypoint and its helpers from an independent captured category copy;
  point source/overlay environment paths at captured bytes and declare temporary writes/removal.
- **Rule**: validating a digest is insufficient if execution reopens the original checkout. See ADR 0092.

## 2026-09-26 — Runtime ports and workspace checks must retain safety coverage

- **Symptom**: process limits were post-capture again; linked Preset roots disappeared; CI missed
  453 Core tests on the review host.
- **Root cause**: unbounded `read_to_end`, root `symlink_metadata` treated as an empty directory,
  and CLI-only workspace default members despite moving behavior into Core.
- **Fix**: bound concurrent pipe reads and terminate on errors; resolve selected root links while
  preserving ordinary source spelling; explicitly include the workspace in CI and local checks.
- **Rule**: preserve behavioral guarantees across host adapters, and enumerate tests when moving
  ownership between workspace packages. Unix `/var` versus `/private/var` must not invent relocation.

## 2026-09-17 — Fixture trust grammar must follow every code target kind

- **Symptom**: the Shell authoring example started failing with
  `shell_external_code_not_allowed` after Shell commands became derived code boundaries, while App
  and Sys fixtures could still seed exact trust.
- **Root cause**: the versioned fixture capability enum and its canonical-target validator were not
  extended with `shell-command` and `shell/<category>/<command>` when the runtime trust grammar was.
- **Fix**: expose the runtime capability in fixture schema, accept its exact target shape, seed the
  example cases with derived snapshot trust, and cover the path with a Core regression test.
- **Rule**: when adding a trust target or capability, update runtime parsing, fixture schema and
  target validation, generated schema coverage, and at least one representative authoring example.

## 2026-09-16 — Code consent must not be inferred from automatic confirmation

- **Symptom**: snapshot trust duplicated human Plan approval, while missing optional statements still
  appeared as trust blockers in CLI guidance.
- **Fix**: separate one-operation human code consent from persistent trust; remove statements from
  grant matching and keep env/admin checks in the Plan. Clear temporary review grants and replay
  only exact identities from the non-serializable approved handoff.
- **Rule**: `--yes`, AI review reports and model assertions cannot produce human code consent. Live
  sources still need explicit long-term Development trust. Tool hosts must constrain agents that
  otherwise have unrestricted shell or synthetic terminal access.

## 2026-09-16 — Author capability statements cannot classify or constrain code

- **Symptom**: missing or empty permission tables let some external Shell commands avoid trust,
  while detailed tables suggested that unlisted script behavior was prevented.
- **Root cause**: automatic operation capabilities, unverified author descriptions, and executable
  code trust were represented by one permission-resolution path.
- **Fix**: derive unisolated entry kinds in Core, retain author statements separately, preserve only
  environment and Administrator declarations as executor contracts, and bind target trust to the
  complete effective category snapshot.
- **Rule**: typed entry semantics classify code; author metadata may add review context but cannot
  turn code into data, establish a sandbox, or authorize execution.

## 2026-09-16 — Shared code replacement expands the trust review set

- **Symptom**: updating selected Shell command A could replace a category tree used by installed B
  after checking only A's grant.
- **Root cause**: the selector was treated as the affected-target set even though ADR 0064 makes the
  deployed snapshot category-scoped.
- **Fix**: derive installed dependents from the manifest, record selected and shared-affected targets
  in the Plan, and require each affected external target to match the new snapshot before mutation.
- **Rule**: authorization scope follows changed shared resources and their installed consumers, not
  only the command-line selector.


## 2026-09-16 — New trust target kinds must join lifecycle remediation

- **Symptom**: an external unrestricted Shell command blocked category upgrade with
  `shell_external_code_not_allowed`, but the final error omitted the accepted command-scoped
  `trust inspect` and `trust grant` remediation; retrying with the category target was rejected.
- **Root cause**: `583873c` added Shell trust targets and the planner diagnostic after lifecycle
  remediation had been written specifically for `app_external_code_not_allowed`.
- **Fix**: collect both App and Shell external-code diagnostics, render each Plan step's canonical
  target, and regression-test the Shell command scope.
- **Rule**: when a new target kind joins an existing security workflow, extend the terminal
  remediation and test its exact accepted target grammar together with the planner and callee.


## 2026-09-16 — Stable documentation snapshots must replace older same-major versions

- **Symptom**: the 2.2 release continued publishing 2.1 documentation after 2.0 had already
  been retired during the 2.1 cycle.
- **Root cause**: `9bc1e23` added 2.2 and moved 2.1 to a versioned route; the earlier cleanup
  in `8a730bc` had no release-runbook rule or CI guard to prevent recurrence.
- **Fix**: remove the 2.1 bilingual snapshots and metadata, record the retention policy in
  [ADR 0089](decisions/0089-documentation-version-retention.md), and run `pnpm check:versions`
  in documentation CI.
- **Rule**: publish one stable documentation version per major plus `Next`; replace same-major
  snapshots and remove their configuration, sidebars, and translation metadata together.

Dated entries mined from real bugs. Format: **symptom → root cause → fix → rule**.
Newest first. Cite the fixing commit. Add an entry whenever a bug's cause was non-obvious.

## 2026-09-13 — Full bootstrap fixtures must respect host path grammar

- **Symptom**: Windows CI failed the new Ubuntu recommended-plan rendering test from `d90fcd3`
  with `managed Sys target must be absolute or HOME-relative`.
- **Root cause**: Ubuntu's `zsh-vi-mode` detection includes an absolute `/home/linuxbrew/...` probe.
  Selecting `RuntimePlatform::Linux` and using `InMemoryHost` does not replace the Windows
  `PathBuf::is_absolute()` rules used when capturing that probe.
- **Fix**: run the full Ubuntu fixture on Unix and add equivalent Windows recommended-plan
  coverage on every host, with explicit shell, provider, privilege, and shared-write expectations.
- **Rule**: isolate filesystem I/O and choose host-compatible fixtures independently. Do not weaken
  runtime path validation or drop Windows rendering coverage to accommodate a foreign OS fixture.
- **2026-10-31 follow-up**: the Rust bootstrap matrix compared process paths as strings and failed
  on Windows when `join` produced mixed `/` and `\` separators. Compare `Path` values for native
  command identity; keep exact argv and no-reinstallation assertions. Simulated runtime platforms
  still use the test host's path grammar.

## 2026-09-13 — Empty permission sets did not imply missing declarations (superseded by ADR 0091)

- **Symptom**: an exported Sys collection could not grant profile-code trust for package-only
  `neovim` or `fzf`, leaving `sys bootstrap` blocked even though both items had schema-v1
  permission declarations.
- **Root cause**: trust derivation normalized an explicit empty declaration and an absent declaration
  to the same empty permission set, and the CLI rejected both before enrollment. Package-provider
  effects are intentionally derived from typed metadata, so an explicit declaration can validly be
  empty.
- **Fix**: retain declaration presence on the transient trust requirement and reject only a missing
  declaration; the durable grant remains bound to the exact target, capability, code digest, trust
  layer, and normalized permission set.
- **Rule**: preserve author declaration presence independently from its normalized capability set.
  Empty and absent have different fail-closed meanings.

## 2026-09-13 — Command detection must resolve executable symlinks consistently

- **Symptom**: Ubuntu `sys bootstrap` installed `bat`, created the intended
  `~/.local/bin/bat -> /usr/bin/batcat` alias, then failed because post-install detection still
  reported `bat` missing.
- **Root cause**: both security planning and execution searched the correct command directories but
  accepted only direct `File` metadata. The observation host deliberately uses `symlink_metadata`,
  so a valid executable symlink was classified as absent.
- **Fix**: share one command-candidate resolver between planning and execution, follow symlinks to a
  regular executable target, and bind the resolved target identity into the Plan state. Broken links
  and links to non-executable targets remain absent.
- **Rule**: PATH-style command detection must model platform command resolution, including valid
  symlinks, and its planner and executor must use the same target-validation semantics.

## 2026-09-11 — Plugin identity misses must not become stanza errors

- **Symptom**: hybrid age unwrap stopped at an older, revoked phone identity even though a later
  configured identity matched and worked when configured alone.
- **Root cause**: reference age invokes the identity plugin separately for each configured stub.
  The phone plugin reported a valid nonmatch as a stanza error, which is fatal to that age decrypt
  operation, instead of returning no file key so age could try the next identity.
- **Fix**: the phone plugin now returns an empty result for a valid v2 nonmatch while preserving
  state and malformed-stanza errors; Shine detects multiple phone stubs and adds upgrade and
  temporary-isolation context to hybrid unwrap failures.
- **Rule**: test plugin identities through reference age's one-identity-per-invocation behavior.
  Distinguish an ordinary identity miss from malformed input, unavailable state, and cancellation;
  never compensate by silently switching a hybrid backend.

## 2026-09-10 — Phone tagged recipients need an explicit plugin capability

- **Symptom**: phone public recipients still required a plugin on every encrypting host.
- **Root cause**: `age1phone` uses custom versioned payloads and wrapping; replacing its HRP
  like `age1se` does not produce an equivalent native recipient.
- **Fix**: Shine requests tag output explicitly and validates the public setup handoff; the
  plugin and phone app must implement native tag decryption independently.
- **Rule**: preserve old phone recipients and ciphertext. Export through the plugin after upgrade;
  never infer decryption support from a recipient prefix or silently migrate/fall back.


## 2026-09-09 — Seal lock names must preserve the complete source filename

- **Symptom**: sealing a workspace containing `env.dev` and `env.prod` reported another active
  sealer even when only one process was running.
- **Root cause**: replacing the source extension mapped both paths to `env.shine-seal.lock`;
  workspace and source filenames with matching stems could collide in the same way.
- **Original fix**: append `.shine-seal.lock` to the complete canonical path to distinguish the locks.
- **Current rule**: ordinary seal takes one lock beside the selected workspace or standalone source.
  Acquire it once for the whole batch and reject sources that alias it before any replacement.
  [ADR 0185](decisions/0185-env-seal-lock.md)

## 2026-09-09 — Public plugin recipients can still require platform-specific executables

- **Symptom**: a Windows user could decrypt through `age-plugin-phone` but could not reseal a
  workspace that also listed a macOS `age1se` recipient because `age-plugin-se` was absent.
- **Root cause**: age plugin recipients contain public material but still route file-key wrapping
  through the named plugin executable. Multi-recipient encryption therefore requires every
  recipient-side plugin, even when no private-key operation occurs.
- **Fix**: require age 1.3, generate native `age1tag` Secure Enclave recipients, provide an explicit
  `state migrate` conversion for legacy configuration, and preflight remaining known plugins before
  decrypting old payloads.
- **Rule**: cross-platform recipient policy must account for encryption-side plugin availability.
  Never skip an unavailable recipient; prefer a standard native public recipient when the identity
  plugin supports it, and disclose any target-discoverability tradeoff.

## 2026-09-06 — Shell authoring needs typed template blockers and explicit shell selection

- **Symptom**: a complete external `shell/proxy` passes validation, but authoring Plan returns only
  `authoring_plan_failed` on the current source build.
- **Root cause**: static validation does not render templates. The empty synthetic environment lacks
  proxy template inputs; Shell planning propagated the renderer's undefined-variable error instead
  of producing a blocked step. Windows previews also inherited the compiling host's default shell,
  filtering out `.ps1` commands before planning.
- **Fix**: classify missing template inputs by error type and emit `shell_template_inputs_missing`
  without raw names/values; select synthetic Zsh/PowerShell and profile paths by requested platform.
- **Rule**: valid source is not proof of readiness. Keep absent-input blockers and approval rejection;
  never fill in ambient values or implicit trust. Cross-platform synthetic tests verify selection,
  not execution on a real target OS.

## 2026-09-05 — Test hooks must not inherit the committing repository's Git environment

- **Symptom**: Git fixture tests passed directly but failed during a linked-worktree commit, and
  fixture files were staged into the outer release index.
- **Root cause**: Git exports repository-local variables to hooks; child Git commands inherit them
  even when a test changes its working directory to a temporary repository.
- **Fix / rule**: the test hook unsets the variables reported by `git rev-parse --local-env-vars`
  before starting nextest. Keep the hook enabled and let each fixture discover its own repository.

## 2026-09-05 — Isolating only the authoring dry-run misses scaffolding state

- **Symptom**: instruction audit found unisolated `preset new`/`copy` commands in a skill promising
  to leave active Shine configuration untouched.
- **Root cause**: both commands originally ran after `Config::load_or_init()`, so scaffolding could
  initialize live config before the later isolated dry-run. Both now run before config loading.
- **Fix**: use task-local temporary `SHINE_CONFIG_DIR` for scaffolding as well as runtime checks.
- **Rule**: inspect command routing for initialization effects; a command that writes only workspace
  sources in its handler is not necessarily isolated at the CLI entry point.

## 2026-09-05 — Recovery Plans must not reuse local journal resource labels

- **Symptom**: frontend conformance tests found a private destination path in a Sys recovery Plan.
- **Root cause**: the planner copied the durable ActionIR resource label, which can contain a
  physical destination, into the public Plan step.
- **Fix**: derive `managed-file`, `split-dns`, or `profile-blocks` from the action kind while
  preserving existing journal bytes and exact scoped permissions (`3d10c42`, Phase 6C).
- **Rule**: project local journal metadata explicitly; never assume ActionIR labels are safe
  frontend report fields.

## 2026-09-05 — Specialized execution must reuse its reviewed request

- **Symptom**: an `app refresh` Plan with a configured secret generator input rendered as ready and
  accepted confirmation, then failed immediately with `the Plan is blocked and cannot be approved`.
- **Root cause**: review and preparation used a request populated with opaque input versions, but
  refresh execution regenerated the Plan from the original request whose input versions were still
  empty. The secret requirement therefore became uncomputable only at Core's final approval check.
- **Fix**: extract the refresh request from `ReviewedLifecyclePlan`, matching the existing App
  artifact adapter, and exercise the full refresh suite with a secret generator input.
- **Rule**: once a frontend enriches a Plan request for review, every preparation and execution
  boundary must reuse that reviewed request rather than a pre-review clone.

## 2026-09-04 — Update guidance must preserve the operation that can apply each change

- **Symptom**: `shine update --run-generators` found changed Surge subscription output and advised
  `shine upgrade app/surge`, but upgrade correctly skipped the manual generator and reported
  `Nothing to upgrade`.
- **Root cause**: App inspection collapsed automatic and manual-generator differences into the same
  `UpdateAvail` presentation row, and update guidance treated every such row as upgradeable.
- **Fix**: retain upgrade and manual-refresh applicability on each App row, mark evaluated manual
  changes with `app_manual_refresh_required`, and render exact `shine app refresh` commands without
  discarding independent upgrade actions in the same category.
- **Rule**: update/status presentation must derive remediation from the operation that can actually
  apply a change; a generic pending status is not evidence that aggregate upgrade owns it.

## 2026-09-04 — Target shims must resolve against the effective Preset snapshot

- **Symptom**: `shine update` listed an installed overlay-only Shell category, but
  `shine upgrade <category>` and its canonical `shell/<category>` form both reported that the
  category did not exist.
- **Root cause**: update inspection used the merged built-in-plus-overlay snapshot, while the
  top-level target shim queried only embedded metadata whenever the base source was built in.
- **Fix**: resolve App and Shell shim candidates through the active snapshot while retaining the
  external-source existence guard that makes a missing candidate count as zero matches.
- **Rule**: every target resolver must use the same effective Preset namespace as the operation it
  dispatches; base-source mode must not bypass an active overlay.

## 2026-09-04 — Reports and typed transaction boundaries must describe every real failure and effect

- **Symptom**: configuration upgrade could exit successfully after ordinary App failures, generated
  first installs omitted backup mutations from review and could replace an older fixed backup,
  Split-DNS transactions paused on their own administrator lock, and an unrelated metadata string
  could make an executable payload packable.
- **Root cause**: callers inferred failure and executable provenance from selected diagnostic/string
  matches, while opaque generators and platform adapters were treated as exceptions to the typed
  Plan and transaction ownership boundaries.
- **Fix**: use the App report's authoritative failed count, include generated destinations in
  backup-aware planning and reject occupied backups at execution, make Core own the single
  privileged Split-DNS lock, and derive packable executable paths only from typed path fields.
- **Rule**: aggregate reports are the exit-status source of truth; opaque work does not exempt its
  known filesystem effects from planning; locks have one explicit owner; and security declarations
  come from typed semantic fields, never arbitrary string membership.

## 2026-09-03 — Presentation assertions must follow native path semantics

- **Symptom**: the Windows Rust test job failed after the Shell migration remediation gained a
  command-path assertion.
- **Root cause**: the test snapshot used a Unix-looking fixture root and asserted that literal
  rendered path, but `Path` and command rendering correctly follow the host's native semantics.
- **Fix**: derive the expected quoted manifest path from the snapshot and the current platform,
  then assert the complete remediation commands.
- **Rule**: cross-platform terminal-output tests must derive physical paths through the same
  platform-aware formatter used by production code; logical-path literals are not portable
  physical-path expectations.

## 2026-09-03 — Terminal presentation is not evidence of a plaintext newline

- **Symptom**: phone-backed decryption appeared noisier than Secure Enclave decryption and the next
  PowerShell prompt started on a fresh line, suggesting Shine had appended a newline.
- **Root cause**: the phone plugin sent informational standard-age `message` callbacks, and the age
  client also generated its own delayed waiting banner. Separately, the shell theme chose a fresh
  line for its next prompt even though Shine used newline-free output.
- **Fix**: keep non-QR phone interaction quiet by default, make desktop guidance explicitly opt-in,
  retain the functional QR callback, capture age progress on Shine's default non-QR phone path, and
  regression-test decrypted stdout as exact bytes with no added line ending.
- **Rule**: verify CLI output at the byte stream before attributing prompt layout to the child;
  interactive plugin callbacks must represent a required user action, not repeat another device's UI.

## 2026-09-03 — Remediation commands must respect target namespaces

- **Symptom**: a Shell permission-migration blocker instructed users to run
  `shine trust inspect/grant shell/<category>/<command>`, but trust enrollment accepts only App
  categories and Sys items.
- **Root cause**: reusable migration diagnostics embedded one generic CLI workflow for App, Shell,
  and Sys even though permission declarations and external-code trust are separate contracts with
  different target namespaces.
- **Fix**: keep Core diagnostic messages factual and render target-specific remediation in the CLI;
  Shell stops after declaration validation and planning, while executable App/Sys targets receive
  conditional trust review instructions.
- **Rule**: every suggested command must be generated from the callee's accepted target grammar;
  shared diagnostics must not invent a common namespace across distinct security mechanisms.

## 2026-09-03 — In-memory validation roots must use native absolute paths

- **Symptom**: the Windows Rust test job rejected an otherwise valid candidate Preset migration
  because the synthetic validation home expanded to a path beginning with `/`.
- **Root cause**: `validate_candidate` created its in-memory repository root with a Unix-only
  absolute path, while the shared validator correctly checks App destination expansion against the
  native Windows path model.
- **Fix**: select an absolute synthetic root using `cfg(windows)`, while retaining the Unix root on
  other platforms.
- **Rule**: test-only in-memory filesystem roots must still use the native platform's absolute-path
  syntax whenever the tested behavior expands or validates paths.

## 2026-09-02 — Lifecycle hooks cannot recursively apply App artifacts

- **Symptom**: a successful `clash-verge` App upgrade wrote its managed rule files, then its
  `post_upgrade` hook failed while recursively running `shine app artifact apply` with a blocked
  Plan.
- **Root cause**: an artifact is a separately snapshot-bound operation. Invoking it from a parent
  App lifecycle hook attempts to compose two approvals and transaction states without binding the
  artifact's own observations to the parent Plan.
- **Fix**: remove the recursive Clash Verge install/upgrade hooks and keep artifact application an
  explicit, independently reviewed command. After a category with an artifact changes managed files,
  the CLI presents that category's apply command; it does not prompt after an unchanged operation.
- **Follow-up**: an explicit artifact executor must pass the reviewed request, including opaque input
  versions, back to Core for its final approval check; recreating the request drops secret identities
  and turns an otherwise ready Plan into a blocked one.
- **Diagnostics**: classify the root `metadata_schema_version` rather than inferring legacy metadata
  from a missing `command shine` permission. A v1 overlay that contains this recursive hook gets an
  explicit `app_legacy_overlay_metadata` migration diagnostic before external-code trust is relevant.
- **Rule**: a lifecycle hook must not launch another mutation that owns its own security Plan;
  model it as one combined operation or require an explicit follow-up command.
- **Follow-up (2026-09-04)**: script-form hooks provide that combined operation. Their source,
  runtime, inputs, permissions, and embedded materialization are part of the parent lifecycle Plan;
  they do not relax the ban on invoking `shine app artifact apply` from a command hook.

## 2026-09-04 — Legacy App relocation receipts must converge before execution

- **Symptom**: upgrading a 1.8 `clash-verge` install to 2.0 blocked
  `merge.yaml` as `app_destination_occupied` or failed after approval because
  the reviewed App update Action was not consumed, although its current
  `~/.shine/clash-verge/merge.yaml` receipt and file were present.
- **Root cause**: an older manifest could retain both the pre-relocation and
  current records for one source. The planner originally selected the first
  obsolete record; after it learned to select the latest record, the executor
  still iterated both and skipped the obsolete record without consuming the
  Action approved for the current one.
- **Fix**: both planning and execution select the last receipt for a source,
  which is the latest appended legacy relocation record. A successful mutation
  rewrites it via `upsert`, drops the stale receipt, and preserves the obsolete
  destination as an unowned user file.
- **Rule**: when reading append-ordered legacy lifecycle state with duplicate
  identities, select the latest compatible receipt consistently in planning and
  execution; never reinterpret its current destination as foreign content.

## 2026-09-02 — A Windows launcher pair has two native comment syntaxes

- **Symptom**: Windows Shell update and uninstall classified a freshly installed managed launcher
  as foreign because the PowerShell shim was recognized while its paired cmd shim was not.
- **Root cause**: ownership probing accepted only the PowerShell/Unix `# shine-managed` marker even
  though generated `.cmd` launchers correctly use `REM shine-managed`; finding either unrecognized
  member makes the whole paired launcher fail closed.
- **Fix**: recognize both generated managed-marker syntaxes while retaining the existing requirement
  for a matching target beneath a Shine-managed root.
- **Rule**: paired cross-shell artifacts must be recognized using every syntax the generator emits;
  fail-closed ownership checks cannot silently omit one member's native comment format.

## 2026-09-02 — Native Shell integration fixtures must use the selected source syntax

- **Symptom**: the Windows Rust test job could not install `custom/one` in the Shell info
  snapshot-sibling regression test, even though the external category and both source files were
  present.
- **Root cause**: the fixture declared only `.sh` native commands while `Config::new_for_test`
  correctly selected PowerShell on Windows; Shell metadata therefore filtered out both commands
  before lifecycle target resolution.
- **Fix**: derive fixture source extensions from the selected Shell, explicitly select Zsh when a
  test exercises the Unix init template, and bind all-platform validation to PowerShell for Windows
  or Zsh for Unix targets instead of inheriting the build host's Shell.
- **Rule**: an integration test that exercises native Shell selection must make its fixture syntax
  match the selected Shell; filesystem presence does not override metadata activation filtering.

## 2026-09-02 — Legacy Shell activation must share one Plan and recovery model

- **Symptom**: after upgrading from 1.8, uninstalling a compatible managed Shell launcher without
  a manifest receipt rendered an empty Plan, then failed while validating profile reconciliation.
- **Root cause**: execution retained the legacy-launcher fallback, while the pure planner selected
  uninstall targets only from `shell-manifest.toml`; the fallback deletion also sat outside the
  receipt-bound launcher journal.
- **Fix**: share observation-only managed-launcher probing between planning and execution, bind
  receiptless launcher resources to a dedicated removal action and positive commit marker, and
  allow profile reconciliation to bind those exact legacy targets.
- **Rule**: compatibility activation evidence is lifecycle evidence everywhere. A planner,
  executor, journal, and recovery path must not disagree merely because an older install predates
  the current receipt schema.

## 2026-09-02 — Update hints must preserve the scope users just reviewed

- **Symptom**: `shine update` reported one App category but told the user to run the untargeted
  `shine upgrade`, whose required all-installed reconciliation then displayed unrelated no-op Shell
  steps, App Preset-cache maintenance, and preserved managed Sys state.
- **Root cause**: update inspection intentionally reports user-facing managed results, while global
  upgrade also plans internal cache convergence and every enabled lifecycle domain; the generic
  hint hid that scope expansion and the Plan renderer gave every semantic step equal visual weight.
- **Fix**: recommend the canonical targeted upgrade when exactly one update target exists, and
  group global upgrade review by lifecycle domain with no-op/cache summaries and explicit blockers.
- **Rule**: a follow-up command hint must not silently broaden a uniquely identified update; when a
  broader lifecycle operation is intentional, its presentation must distinguish mutation,
  maintenance, preservation, and blocking state.

## 2026-09-02 — Shell cache permissions follow the effective shell source set

- **Symptom**: a Bash or Zsh Shell Plan requested embedded-cache write and rollback permissions for
  PowerShell `.ps1` command sources that could not be selected in that environment.
- **Root cause**: command loading applied each file's OS platform selector but did not reject native
  source syntax for another shell, while embedded cache planning and execution independently walked
  every file in the category snapshot.
- **Fix**: derive one effective embedded-cache file set from the selected category: retain metadata
  and unbound shared resources, and exclude sources referenced only by inactive OS/shell entries.
  Native `.ps1` entries are selectable only for PowerShell; native `.sh` entries are not selectable
  for PowerShell.
- **Rule**: a security Plan must not authorize alternate-platform command sources when execution
  does not select them; Plan construction and approved cache mutation must share the same filter.

## 2026-09-02 — Shell upgrade selection precedes shared deployment planning

- **Symptom**: untargeted upgrade planned embedded cache or external snapshot writes for available
  but uninstalled Shell categories, and fully current installed commands still contributed
  launcher, source, and rendered-output write permissions.
- **Root cause**: the planner enumerated every effective category and planned shared material before
  its per-command receipt/launcher check; command permissions were accumulated globally before the
  final action was known. The executor already upgraded only receipt-owned or compatible legacy
  managed launchers but also rewrote an unchanged manifest, so review permissions and execution
  effects disagreed in both directions.
- **Fix**: filter upgrade categories and commands by the same activation evidence before shared
  planning, accumulate command permissions locally and merge them only for a non-no-op action, and
  skip manifest persistence when the projected receipt set is unchanged.
- **Rule**: command-scoped activation must select the category before category-scoped deployment is
  planned, and a `None` step must not authorize command-local mutation.

## 2026-09-02 — Available Presets are not upgrade permission targets

- **Symptom**: an untargeted App upgrade requested administrator and opaque-code capabilities from
  built-in Presets that were available in the snapshot but had never been installed; a legacy
  uninstalled Preset could also block the entire Plan for a missing permission declaration.
- **Root cause**: App convergence merged each category declaration before checking the App manifest,
  while file planning performed the installed-category check later.
- **Fix**: filter non-install App categories by manifest ownership before merging declarations,
  cache work, file permissions, or blockers.
- **Rule**: availability in the effective Preset snapshot is not lifecycle selection; collect
  permissions only after the operation has established that the target is installed or explicitly
  selected for installation.

## 2026-09-01 — File identity compares permission bits, not Unix file-type bits

- **Symptom**: normal CLI Shell installs wrote the exact new profile bytes and mode, but receipt
  commit rejected the file as non-durable; the same transaction passed on `InMemoryHost`.
- **Root cause**: `RealHost` observations carry the full Unix `st_mode` (for example `0100644`),
  while a newly desired file declares permission bits (`0644`). Exact integer equality therefore
  disagreed across host adapters even though both described the same regular-file permissions.
- **Fix**: Shell regular-file identity first requires a regular-file observation and equal content,
  then compares only the low Unix permission/special bits.
- **Rule**: when resource kind is represented separately, fingerprint mode comparison must exclude
  duplicate file-type bits and behave identically across real and in-memory hosts.

## 2026-09-01 — Transactional file removal must finish its empty-directory contract

- **Symptom**: `shell uninstall --purge` removed every managed cache file transactionally but left
  the empty category directories, regressing its documented purge result.
- **Root cause**: migration treated cache files and receipts as the complete operation while the
  legacy lifecycle also owned empty-directory cleanup.
- **Fix**: include possible empty category/root removals in Plan state and permissions, then remove
  only directory trees proven to contain no files after the journaled file transaction commits.
- **Rule**: when migrating a mutation to typed actions, inventory post-commit structural cleanup as
  well as byte writes; never restore only the main-path effect and silently drop its lifecycle tail.

## 2026-09-01 — Force does not manufacture a profile ownership transition

- **Symptom**: a forced Shell reinstall generated `ReconcileShellProfile` even when the existing
  Shine sentinel block already matched the desired block, producing an invalid Action IR and
  breaking otherwise unrelated interrupted-cache coverage.
- **Root cause**: `--force` was allowed to bypass the no-op check used to decide whether an owned
  subset actually changes. Force authorizes replacement of conflicting managed state; it is not a
  state transition by itself.
- **Fix**: always skip profile reconciliation when the exact owned sentinel is already present,
  independent of force, and keep Action validation strict about previous/desired identity changes.
- **Rule**: authorization flags may widen an eligible mutation, but must never manufacture an
  Action when the resource ownership projection is unchanged.

## 2026-09-01 — Rendered-file removal and live rendering share one mutation boundary

- **Symptom**: Shell uninstall committed command receipt removal before directly deleting the last
  rendered output, while a live launcher could atomically rewrite the same path outside the
  lifecycle lock. A crash or concurrent invocation could leave an orphan, remove an active source,
  or change rollback state during recovery.
- **Root cause**: rendered output was treated as command-local cleanup even though it has a
  file-scoped consumer receipt set and an invocation-time writer.
- **Fix**: journal `RemoveShellRenderedFile` with the exact file identity, canonical rollback,
  every previous consumer receipt, and a positive commit marker; serialize live rendering on the
  same operation lock and reject it while recovery is pending.
- **Rule**: every writer of a transactional resource must share its serialization boundary. Atomic
  replacement protects file integrity, not receipt coherence or rollback ownership.

## 2026-09-01 — Embedded cache ownership is a patch, not a whole tree

- **Symptom**: embedded Shell cache files were created or overwritten before the Shell journal, so
  a later receipt failure could leave new source bytes active after launcher recovery.
- **Root cause**: cache deployment is category-scoped but merge-like: missing files are created,
  differing files are overwritten by upgrade or `--replace-managed`, and unrelated local files remain. Neither a command
  receipt nor whole-tree snapshot replacement describes that ownership boundary.
- **Fix**: journal one category `ReplaceShellCache` action containing only actual file writes, exact
  old/new hash and mode, per-file rollback, selected receipt transitions, and a positive marker.
- **Rule**: recovery identity must match the mutation's ownership granularity; never promote a
  merge-style cache to whole-tree ownership merely to reuse a transaction primitive.

## 2026-09-01 — Rendered bytes can change without a receipt transition

- **Symptom**: transformed Shell output was rewritten before the launcher journal, so a later
  receipt failure could leave new rendered bytes active while recovery restored the previous
  command boundary.
- **Root cause**: command receipts intentionally omit environment values, but those values affect
  rendered bytes. Receipt equality therefore cannot prove that a shared rendered-file replacement
  committed.
- **Fix**: journal a file-scoped `ReplaceShellRenderedFile` with old/new hash and mode, canonical
  rollback, all consuming receipt transitions, and an independent positive commit marker.
- **Rule**: when durable output depends on intentionally unrecorded inputs, commit evidence must bind
  the output identity itself rather than infer completion from unchanged ownership metadata.

## 2026-09-01 — Shared state needs a positive commit boundary across dependent actions

- **Symptom**: an external Shell category snapshot could be replaced before the launcher journal
  existed, and a later manifest write could make a new command receipt visible even if the shared
  snapshot transaction had not committed.
- **Root cause**: the category tree is shared while receipts are command-scoped; receipt equality is
  also unchanged when only an auxiliary category file changes. Recovery that inspected launcher
  actions before reversing the snapshot receipt transition could therefore preserve a launcher that
  should be rolled back.
- **Fix**: journal a category-scoped `ReplaceShellSnapshot` with deterministic stage/rollback trees,
  all selected receipt transitions, and a positive commit marker. Recovery planning and execution
  first project uncommitted snapshot transitions back onto the manifest before assessing dependent
  launcher actions.
- **Rule**: when one transaction action changes the ownership evidence consumed by another action,
  recovery must evaluate the dependency graph at one coherent receipt boundary; action-local checks
  in journal order are insufficient.

## 2026-09-01 — JSON relocation has two independent key-ownership boundaries

- **Symptom**: App upgrade relocated a `json-merge` source through independent new-destination
  merge and old-destination uninstall calls. A crash could leave the same managed keys at both
  paths, while whole-file rollback would overwrite unrelated settings changed after interruption.
- **Root cause**: relocation was treated as path movement, but JSON ownership is a pair of declared
  key subsets whose old and new key sets may differ inside one source-receipt transition.
- **Fix**: bind both destinations, separate old/new keys and subset hashes, the previous whole-file
  rollback identity, and both receipt states in `RelocateManagedJson`; recover by removing/restoring
  only owned keys.
- **Rule**: a structured-resource relocation must model ownership independently at both endpoints.
  Whole-file rollback proof cannot be promoted to key-owned content.

## 2026-09-01 — Relocation needs one receipt transition across both paths

- **Symptom**: App upgrade wrote a new effective destination, removed or restored the old one, and
  saved the replacement receipt only afterward. A crash could leave two copies or no managed copy,
  and a successful move could retain the old backup path on the new receipt.
- **Root cause**: relocation reused independent legacy install and uninstall calls even though both
  mutations replace one source-keyed receipt and must commit together.
- **Fix**: bind both destinations, old backup/rollback, desired hash, old/new receipt fields, and
  privilege identities in one `RelocateManagedFile` journal action; clear the old backup identity
  when the new receipt commits.
- **Rule**: when one ownership receipt moves across paths, model the complete move as one action.
  Independent create/remove success is not an atomic ownership transition.

## 2026-08-31 — Upgrade-internal removals still need removal semantics

- **Symptom**: `upgrade --prune-stale` displayed a stale `Remove` step but did not bind removal,
  rollback, backup, journal, or administrator effects, then deleted the resource through the legacy
  executor before its receipt update was durable.
- **Root cause**: stale cleanup was appended after convergence planning and inherited the outer
  Upgrade operation's write-oriented assumptions instead of the inner action's removal semantics.
- **Fix**: observe stale receipt-owned paths, preserve modified state, derive exact removal Action
  permissions, and reuse the receipt-gated removal journal through manifest commit and recovery.
- **Rule**: derive observations, permissions, authorization, and commit evidence from the concrete
  action effect. An outer lifecycle name such as Upgrade does not turn an internal deletion into a
  write.

## 2026-08-31 — Receipt absence is not a removal commit record

- **Symptom**: recovery after a Shell launcher uninstall could see a missing command receipt but
  could not know whether uninstall had committed or the manifest save succeeded immediately before
  a crash.
- **Root cause**: absence represented both a desired final state and an intermediate failure window.
- **Fix**: persist a positive per-action `receipt-committed` journal marker after manifest removal;
  without it, recovery reconstructs the old receipt before restoring exact rollback resources.
- **Rule**: destructive receipt transitions need positive durable commit evidence. Never infer
  cleanup authority from absence when the same absence can occur before the transaction boundary.

## 2026-08-31 — Shell launcher Plans must enumerate platform resources

- **Symptom**: the Shell planner reviewed only the primary command path even though Windows launcher
  creation, update, and removal also mutate the sibling `.cmd` shim.
- **Root cause**: planning treated a launcher as one logical path while the launcher executor
  expanded it into platform-specific resources later.
- **Fix**: derive Plan observations and permissions from the same prepared launcher resource list
  used by execution, including rollback paths for receipt-owned updates.
- **Rule**: when one logical lifecycle resource expands into multiple platform files, planning,
  Action IR, receipt checks, mutation, and recovery must share one exact resource expansion.

## 2026-08-31 — A privileged transaction lock must outlive executor apply

- **Symptom**: a privileged App removal could release the cross-process administrator lock after
  staging filesystem changes, then save the manifest receipt and reacquire a new lock for journal
  commit. Another process could enter between those two critical sections.
- **Root cause**: the executor returned only operation metadata, so its local lock guard was dropped
  at the apply function boundary even though the transaction remained journaled and uncommitted.
- **Fix**: return a non-cloneable execution capability that owns the privileged guard, and require
  that capability when committing after the lifecycle's durable manifest save.
- **Rule**: when the caller owns part of a journaled transaction, the executor must transfer the
  lock guard as an explicit capability; reacquiring by operation ID does not preserve one critical
  section.

## 2026-08-31 — Preserved privileged files must not trigger administrator authorization

- **Symptom**: uninstalling an App with a user-modified administrator file could request elevation
  even though the reviewed outcome preserved that file and changed only no privileged path.
- **Root cause**: uninstall permission and authorization counts were derived from every selected
  `requires_admin` receipt before the planner decided whether its step was `Remove` or `Preserve`.
- **Fix**: add protected-path permissions only for an actual removal, then derive authorization
  from the approved Plan's Administrator permission and mutating file steps.
- **Rule**: privilege follows a reviewed protected mutation, not the static category of a selected
  resource. Preserve, missing-resource receipt cleanup, and receipt-only recovery must not prompt
  for administrator access.

## 2026-08-31 — Backup restoration needs permissions for both rename endpoints

- **Symptom**: an App uninstall Plan described removing the managed destination but did not include
  writing that destination from `.shine.bak` or removing the backup path, even though the legacy
  executor performed both effects.
- **Root cause**: receipt-driven uninstall permissions modeled every Copy entry as a one-path
  deletion and treated backup restoration as an implementation detail rather than a reviewed
  mutation.
- **Fix**: capture the persistent backup in the Plan state and require destination write plus backup
  removal permissions; the transactional backup-restoring action derives the same effects directly.
- **Rule**: a rename or move changes both endpoint states. Security planning must bind the source
  observation and declare source removal plus destination write, even when the user-visible outcome
  is described as “restore.”

## 2026-08-30 — Cleanup-only recovery still needs a mutating Plan step

- **Symptom**: recovering an interrupted App operation after its matching receipt was already
  durable would remove the stale journal without asking for CLI Plan confirmation.
- **Root cause**: the recovery Plan declared journal removal permission but represented only the
  managed destination as a `None` step; CLI confirmation is intentionally derived from mutating
  semantic steps rather than permissions alone.
- **Fix**: add an explicit journal Remove step to every ready recovery Plan and a Preserve step to
  blocked recovery, then expose the operation through the default-No `shine app recover` flow.
- **Rule**: infrastructure cleanup is still a user-visible mutation. Every approved cleanup must
  have a matching semantic Plan step; a permission entry by itself is not presentation or consent.

## 2026-08-30 — Generator evaluation must be explicit without inventing a preview lifecycle

- **Symptom**: making all App inspection process-free prevented developers from checking final
  transformed generator output before installation, while re-enabling implicit execution would
  restore surprising network and process effects.
- **Root cause**: generator evaluation and configuration mutation were treated as the only two
  choices even though evaluation can execute code while retaining no-write semantics.
- **Fix**: add `--run-generators` to App info and targeted/global update; ordinary inspection warns
  that dynamic output was not evaluated, while opt-in evaluation runs each selected generator once
  and keeps results in memory.
- **Rule**: code execution and state mutation are separate dimensions. An inspection flag may
  authorize explicit code execution, but it must preserve trust gates, avoid writes/hooks/artifacts,
  continue across per-file failures, and never make the default inspection path active.

## 2026-08-30 — Durable code trust must not reuse declarations or one-shot approval

- **Symptom**: global `allow_app_hooks` and `allow_sys_code` booleans trusted unrelated targets and
  future external code changes, while read-oriented App status could execute an automatic generator.
- **Root cause**: author-declared capabilities, durable user trust, and per-mutation Plan approval
  were represented by two coarse gates instead of three separate contracts.
- **Fix**: add target-local grants bound to capability, logical code digest, trust layer, and exact
  permission set; keep Plan approval one-shot; stop generator execution during inspection.
- **Rule**: a Preset declaration is an author claim, a trust grant acknowledges one exact opaque
  code identity, and a Plan approval authorizes one exact mutation. None may substitute for another.

## 2026-08-30 — Platform-only external Preset fixtures must satisfy enforced Plan declarations

- **Symptom**: Windows CI failed the Docker Desktop JSON merge roundtrip before mutation with
  `app_permission_declaration_missing`, while Linux and macOS passed.
- **Root cause**: lifecycle Plan enforcement made permission declarations mandatory for external
  Presets, but the only undeclared lifecycle fixture was compiled exclusively on Windows and was
  therefore invisible to the Linux quality job and non-Windows test suites.
- **Fix**: give the Windows external App fixture the same schema-v1 category declaration required
  of real external App Presets.
- **Rule**: when a fail-closed metadata contract becomes mandatory, migrate platform-gated external
  fixtures together with built-ins and shared fixtures; host-only tests are contract consumers too.

## 2026-08-30 — Reviewable environment permissions require executor allowlists

- **Symptom**: App artifact execution inherited the complete active `[env]` table, so a security
  Plan could not prove which environment capabilities the script would receive; reusing the whole
  category permission table also exposed generator-only values to artifacts.
- **Root cause**: the execution contract had fixed path variables but no artifact-local environment
  input list, and permission declarations were treated as a convenient source of values rather than
  as review identities.
- **Fix**: add `[artifact].env`, require each source in `[permissions].environment`, pass only those
  mappings plus fixed `SHINE_APP_*` values, and keep generators scoped to `generator.env`.
- **Rule**: a permission declaration describes capability identity; it must never implicitly grant
  or inject a value. Every executable Preset surface needs its own explicit input allowlist.

## 2026-08-30 — Planner boundary tests must distinguish assessment from approval gates

- **Symptom**: the Core boundary suite rejected `runtime/planner.rs` for mentioning mutation host
  traits even though every Plan assessment compiled and ran with an observation-only host.
- **Root cause**: the source-level test scanned the whole module, which intentionally contains both
  pure planner implementations and approved execution gates that call already-owned executors.
- **Fix**: assert the observation-only planner bounds and reject raw mutation calls, while runtime
  tests instantiate App, Shell, managed Sys, and bootstrap planners with observation-only hosts.
- **Rule**: capability-boundary tests should verify the bound and calls of the assessment seam, not
  ban a capability name from a module that also owns the post-approval gate.

- **2026-10-09 follow-up**: fixture setup is not a production planner effect, and module layout
  is not a capability proof. Replace the fixed inline-test source boundary with generic
  observation-only planner callers, a compile-fail mutation example and Host operation assertions
  so domain phases and test modules can move safely (ADR 0104).

## 2026-08-30 — Executor-side choices expanded reviewed lifecycle work

- **Symptom**: a reviewed App upgrade could still ask to remove stale files, and aggregate upgrade
  could synchronize the composed Sys profile even though neither mutation was fixed by the Plan.
- **Root cause**: lifecycle options and shared-state convergence were partly decided inside CLI
  execution adapters after planning instead of being bound to the reviewed request and steps.
- **Fix**: make `--prune-stale` the only stale-removal input, disable executor-side stale prompts,
  batch and prevalidate aggregate lifecycle Plans, and remove implicit Sys profile sync from
  untargeted upgrade.
- **Rule**: after Plan review, execution may request administrator authorization but may not add a
  target, resource, permission, or cleanup action; every such choice belongs in the reviewed Plan.

## 2026-08-29 — In-memory runtime tests still need host-native captured paths

- **Symptom**: the full Windows `shine-core` suite failed three in-memory App, Shell, and Sys
  lifecycle tests that passed on Unix hosts.
- **Root cause**: `InMemoryHost` abstracts filesystem I/O, but captured `PathBuf` values, native
  shell defaults, and Shell launcher names still follow the compiled host. The tests used
  Unix-rooted homes, inherited the Windows PowerShell default while simulating Zsh, and assumed a
  suffix-free launcher.
- **Fix**: derive isolated homes from the host-native temporary directory and resolve the expected
  launcher through the same platform helper as production code; explicitly select Zsh in the Sys
  test whose requested behavior is Zsh profile composition.
- **Rule**: in-memory host tests must use host-native absolute paths for captured runtime context
  and shared platform helpers for host-specific artifact names. Tests that simulate a target shell
  or platform must set it explicitly instead of inheriting the compiled host's default.

## 2026-08-29 — Cross-platform validation must not use host-native path parsing

- **Symptom**: Windows CI rejected every built-in App preset destination and reported a missing-file
  fixture as invalid metadata before it reached the missing reference.
- **Root cause**: static validation simulated macOS, Linux, and Windows metadata with a fixed Unix
  `/validation-home`, then used the Windows host's `Path::is_absolute()` and component parser.
  Target-platform paths were therefore interpreted using the runner's path grammar.
- **Fix**: use a native absolute synthetic home derived from the canonical preset root for runtime
  simulation, and validate declared absolute, relative, and parent-path syntax lexically across both
  separator styles.
- **Rule**: validators that evaluate multiple target platforms on one host must separate target
  path grammar from host filesystem paths; use host-native paths only for captured runtime context.

## 2026-08-29 — Platform-selected preset tests must follow the selected source

- **Symptom**: the Windows Rust test job failed while checking that Shell info rendered expected
  content from the embedded proxy preset instead of a stale extracted source.
- **Root cause**: after inspection moved to `CoreRuntime`, the test selected the native Shell preset
  at runtime but still wrote `set_proxy.sh` and asserted its Unix assignment syntax; Windows
  correctly selected `set_proxy.ps1` and rendered PowerShell syntax.
- **Fix**: discover the selected source path from runtime inspection, seed the stale file there,
  and assert the cross-platform rendered proxy value rather than one shell's assignment syntax.
- **Rule**: when production metadata selects a platform variant, tests must seed and inspect that
  selected variant and assert shared semantics unless syntax itself is the behavior under test.

## 2026-08-29 — A host boundary must remove ambient compatibility entry points

- **Symptom**: the Phase 2 migration routed normal CLI commands through `CoreRuntime`, but Sys
  preflight and preset validation could still observe the real filesystem, while public legacy
  launcher and manifest methods could mutate state without a host.
- **Root cause**: boundary tests checked that selected CLI files were deleted or mentioned Core,
  but did not reject no-host public APIs or direct `Path`/`std::fs` calls inside Core-owned flows.
- **Fix**: require hosts for validation and manifest persistence, capture cwd explicitly, move
  external/overlay discovery into shared host-backed runtime bootstrap, materialize Sys inputs only
  for authorized execution, hide test-only launcher helpers, and add behavioral boundary tests.
- **Rule**: dependency inversion does not forbid Core infrastructure from observing a real host. It
  requires shared bootstrap and resource operations to observe through explicit ports, while domain
  execution consumes captured inputs and exposes no ambient or no-host compatibility entry point.

## 2026-08-28 — Native-shell integration tests must assert native syntax

- **Symptom**: the Windows Rust test job rejected the profile written by `shell completion install`
  even though it contained the correct PowerShell completion registration.
- **Root cause**: the test let `ShellType::default()` select the native shell but always searched for
  Bash/Zsh's `COMPLETE=<shell> shine` assignment; PowerShell intentionally uses
  `$env:COMPLETE = 'powershell'`.
- **Fix**: select the expected completion marker from the native shell type before inspecting the
  installed managed profile.
- **Rule**: a test that deliberately exercises a platform-selected implementation must assert that
  implementation's syntax, not interpolate its name into one platform's syntax.

## 2026-08-27 — Generated documentation checks must ignore checkout line endings

- **Symptom**: the Windows Rust test job reported both generated preset-capability blocks as stale
  even though every row matched the runtime-derived output.
- **Root cause**: Git's Windows checkout presented the Markdown blocks with CRLF endings while the
  in-memory generator used LF, and the conformance test compared the strings byte-for-byte.
- **Fix**: normalize the checked block before comparison and preserve its existing CRLF or LF style
  when the opt-in update mode replaces it.
- **Rule**: generated documentation conformance checks must treat checkout-only line-ending changes
  as equivalent, and generators that edit a block must not introduce mixed endings into its file.

## 2026-08-27 — Serialized path assertions must compare decoded values

- **Symptom**: the Windows Rust test job failed after `shine preset link` correctly persisted an
  external preset directory in `config.toml`.
- **Root cause**: the test searched the raw TOML text for the native Windows path, but TOML string
  syntax escapes each backslash, so the serialized text intentionally differs from `Path::to_str()`.
- **Fix**: parse the saved TOML and compare the decoded `presets_dir` as a `PathBuf` against the
  canonical linked directory.
- **Rule**: cross-platform persistence tests must compare decoded semantic values; inspect raw text
  only when the serialization format itself is the behavior under test.

## 2026-08-27 — Background services must pin the resolved Shine directory

Historical context: the HTTP service was later removed by ADR 0107; the general persistence rule
below still applies to any future background process.

- **Symptom**: a service installed while using `--config-dir` or `SHINE_CONFIG_DIR` could later
  serve the default `~/.shine/http/` tree instead of the selected tree.
- **Root cause**: the service manager starts Shine outside the installing shell and does not retain
  its working directory or ad-hoc environment.
- **Fix**: every launchd, systemd, and Windows scheduled-task command records the resolved
  `shine_dir` as an explicit global `--config-dir` argument.
- **Rule**: persistent registrations must serialize all state-location inputs needed to reproduce
  the installed behavior; never rely on the installer process environment surviving a login or
  reboot.

## 2026-08-27 — Unix grouping exposed macOS-only app presets on Linux

- **Symptom**: the built-in Surge preset appeared in App listings on Linux and Windows and could
  install files beneath a meaningless Surge-style destination before its macOS-only reload hook
  failed.
- **Root cause**: runtime selection collapsed every non-Windows host into `unix`, so metadata could
  not distinguish macOS from Linux and relied on destination paths or external commands to fail.
- **Fix**: add exact `macos`, `linux`, and `windows` selectors, retain `unix` as a compatibility
  group, validate all exact OS branches, and declare Surge's destination only for macOS.
- **Rule**: encode OS availability in metadata and filter before application lifecycle effects; never use a
  platform-specific path or hook failure as the availability boundary.

## 2026-08-22 — Bootstrap sudo prompts lost their owning item

- **Symptom**: `shine sys bootstrap` could show a sudo password prompt without identifying which
  selected software caused it.
- **Root cause**: installer output was buffered until completion, including output from install
  scripts that invoke `sudo` themselves.
- **Fix**: announce each missing item from the bootstrap runner before starting its installer.
- **Rule**: a bootstrap action must identify its owning item before any authorization interaction;
  do not rely on installer output, which can be delayed by child buffering even with live forwarding.

## 2026-08-21 — External-code errors hid the active trust boundary

- **Symptom**: `shine sys bootstrap` reported external profile or legacy bootstrap code without
  explaining which external preset layers created the trust boundary, which file would execute, or
  where the global-only permission had to be configured.
- **Root cause**: the permission check correctly treated the overlay as an external trust boundary,
  but its one-line diagnostic described only the blocked item and flag.
- **Fix**: identify the executable integration kind, every active external preset layer, and the
  resolved global config path; present permission and keep-blocked remediation as separate actions,
  and state that bootstrap preflight made no system changes.
- **Rule**: permission errors must name both the blocked capability and the active trust boundary,
  then point to the configuration layer that can actually grant access. Alternative remediation
  must remove every active trust boundary, not imply that removing only one of several layers is
  sufficient.

## 2026-08-20 — Redundant detail flags should remain composable

- **Symptom**: `shine update <TARGET> --verbose` failed during argument parsing even though the
  target form was already detailed and accepting the flag would not make the request ambiguous.
- **Root cause**: the targeted update implementation intentionally bypassed the global verbose
  listing, and that internal no-op was exposed as a Clap argument conflict.
- **Fix**: accept `--verbose` with a target as a compatibility no-op while retaining the meaningful
  conflict between targeted checks and `--refresh-release`.
- **Rule**: when a shared CLI option is redundant in a more specific mode, accept it if its meaning
  is already satisfied; reserve argument conflicts for combinations with incompatible semantics.

## 2026-08-20 — Shell source presence was mistaken for command installation

- **Symptom**: `shine shell install utils/shine-env-export` was parsed as a nonexistent category,
  completed successfully with `0 linked`, and could not express the user's intent to activate only
  one independent command from `utils`.
- **Root cause**: lifecycle parsing stopped at categories, while status treated extracted source
  files and full external snapshots as installation evidence even though the manifest and launchers
  were already command-granular.
- **Fix**: accept explicit `category/command` install and uninstall targets, update manifest entries
  incrementally at that scope, treat category source material as a shared cache rather than an
  activation receipt, filter info through command installation status, and retain shared rendered
  files until the final referencing command is uninstalled.
- **Rule**: when deployment material is broader than the user-selected lifecycle unit, installed
  state must come from the unit's receipt or managed entry—not incidental source presence.

## 2026-08-20 — Structural preset updates were rendered as content replacements

- **Symptom**: renaming a live overlay root, for example `shineOverlay` to `shineOverlayTest`,
  correctly required command entries to be repointed but `shine update <TARGET>` presented the
  change as a whole-file diff. New files and destination moves had the same misleading path.
- **Root cause**: status collapsed content, manifest, path, and launcher differences into one
  `UpdateAvail` value; targeted and `--diff` output then unconditionally invoked the text renderer.
- **Fix**: retain structured update causes through status collection and render relocations and
  deployment fields directly. Generate a unified diff only for an actual content change, and omit
  inline output for binary, invalid UTF-8, NUL-containing, or over-256-KiB inputs. Keep command-entry
  absence, command-entry mismatch, and missing manifest state distinct; for a structural-only update,
  say explicitly that content is unchanged.
- **Rule**: update availability and content difference are not synonyms. Preserve the reason for a
  pending reconciliation step at the most actionable safe granularity, and never feed arbitrary
  bytes or unbounded files to a terminal diff.

## 2026-08-20 — Refreshed Clash rules left browser connections on their old route

- **Symptom**: after `shine app artifact apply clash-verge` refreshed every rule-provider, browser
  traffic did not follow the new rules until the browser was closed and reopened.
- **Root cause**: a provider refresh updates matching for new connections but does not reroute
  already-established HTTP/2, QUIC, WebSocket, or other long-lived mihomo connections.
- **Fix**: after every declared provider refresh succeeds, call the controller's
  `DELETE /connections` endpoint so applications reconnect and rematch; surface a close failure as
  an artifact failure and document the brief disruption to active proxied sessions.
- **Rule**: when a network-policy update promises immediate effect, distinguish refreshing policy
  data from rematching existing flows; explicitly drain old flows when the public controller API
  supports it, and disclose the disruption.

## 2026-08-20 — App update and upgrade exposed different reporting identities

- **Symptom**: `shine update` could list only one changed file while `shine upgrade` installed
  additional files, printed every physical destination and successful hook line, then counted files
  rather than the app category the user had selected.
- **Root cause**: status treated a file without its own manifest entry as not installed even when its
  category was installed, while upgrade intentionally adds new category files. Both commands then
  rendered the underlying file operations instead of sharing a category-level reporting identity.
- **Fix**: classify installable new files and destination moves as available updates, render default
  targets through the shared horizontal column presentation with one action hint, and reserve file
  destinations and successful hook details for `--diff` or `--verbose`. Keep failures, conflicts,
  user-modified warnings, and permission blocks visible. Exclude manual-generator destination moves
  because implicit upgrade intentionally preserves those manifest snapshots.
- **Rule**: update discovery and upgrade execution must agree on the full pending change set and use
  the same user-selected target as their default reporting and counting unit.

## 2026-08-19 — Shell upgrade counted deployment operations instead of updated targets

- **Symptom**: `shine update` listed two Shell targets with available updates, but `shine upgrade`
  printed only `Bin Links 1 updated` and finished with `1 updated`, even though both targets were
  brought current.
- **Root cause**: embedded/overlay preset extraction discarded its report, while the global footer
  summed template, snapshot, launcher, and profile operations. A raw source rewrite was therefore
  invisible, and one target could conversely be counted more than once when several deployment
  layers changed together.
- **Fix**: carry the pending target identities from the shared status model through upgrade,
  confirm which targets converged, print those target names by default, and reserve Bin Link and
  other deployment-layer counts for `--verbose`.
- **Rule**: status and mutation reports must use the same user-facing identity. Count each updated
  target once; expose the lower-level operations that implemented it only as diagnostic detail.

## 2026-08-19 — Ubuntu manual update guidance pointed to no-op bootstrap reruns

- **Symptom**: manual results from `shine sys update --verbose` told users to rerun bootstrap for
  `mise` and several other Ubuntu items, suggesting that doing so would update them.
- **Root cause**: the update checker reused a generic remediation even though each corresponding
  installer deliberately returns `already-installed` as soon as it finds an existing installation.
  The same audit found a `git pull` suggestion for Shine's AstroNvim clone even though bootstrap
  removes that clone's `.git` directory.
- **Fix**: keep the check manual because bootstrap state does not record installation provenance,
  remove remediation that cannot work, and give conditional source-specific guidance only where
  it is valid, such as `mise self-update` for standalone `mise.run` installs.
- **Rule**: validate every remediation against the implementation it invokes. Never recommend
  rerunning an idempotent installer as an upgrade path when its existing-install guard is a no-op.

## 2026-08-19 — Clash Verge provider refresh drifted from its composite source

- **Symptom**: renaming, adding, or removing a `rule-providers` entry in an overlay `merge.yaml`
  left the artifact refreshing the original three provider names, causing missed refreshes or 404s.
- **Root cause**: rendering parsed the effective composite source, but refresh used a separate
  hard-coded provider list copied from the inert example.
- **Fix**: derive refresh targets from the same parsed `rule-providers` mapping, encode each name as
  one URL path segment, and distinguish skipped refreshes from successful ones.
- **Rule**: when an artifact already owns and parses a declarative source, downstream actions must
  derive their targets from that parse rather than maintaining a parallel list.

## 2026-08-09 — Migration and authorization snapshots crossed lifecycle boundaries

- **Symptom**: a broker policy could hash one workspace revision but execute another revision's
  settings; separately, a legacy project config stayed unmigrated once the global schema was
  already current.
- **Root cause**: broker setup parsed the workspace through a second filesystem read, and state
  migration treated the global schema version as proof that every independently discovered
  project config had already been migrated.
- **Fix**: parse the captured workspace text used by the broker snapshot, and inspect the active
  project config for retired keys even when no global schema steps remain.
- **Rule**: immutable authorization snapshots must parse their captured bytes, and a global
  migration marker must not suppress migrations of project-local state discovered later.

## 2026-08-09 — SSH broker enrollment printed in raw mode and rejected pasted approval

- **Symptom**: a trusted broker enrollment candidate rendered as a diagonal staircase, duplicated
  its command/secret summary in a second confirmation block, and could display `y` while still
  returning `secret request rejected by the local user`.
- **Root cause**: candidate details were written to stderr before the broker paused OpenSSH and
  restored the pre-SSH canonical termios, so raw-mode LF did not return the cursor to column zero.
  The confirmation parser also compared the complete input line only with `y`/`yes`; a terminal
  with bracketed paste enabled wrapped a pasted answer in invisible control sequences.
- **Fix**: perform inspect display and enrollment display/confirmation only inside the guarded
  local-TTY window, render long argv/secret/source collections as vertical lists, avoid the
  duplicate generic prompt, and accept only `y`/`yes` after removing the exact bracketed-paste
  wrapper while continuing to reject every other decorated input.
- **Rule**: every local message emitted during an interactive SSH session must be written only
  after restoring local termios (or use raw-safe CRLF deliberately). Confirmation parsing must
  account for terminal protocol wrappers without broadly stripping arbitrary control sequences.

## 2026-08-07 — ccenv called a retired env decrypt command

- **Symptom**: selecting a provider with an encrypted credential always reported that decryption
  failed, without invoking the configured secret backend.
- **Root cause**: `ccenv` retained the former `shine env decrypt` command shape after secret
  operations moved under `shine env secret`, and suppressed the child command's stderr.
- **Fix**: invoke `shine env secret decrypt`, inherit stdin/stderr for that interactive child so
  GPG can obtain a card PIN/touch confirmation, and assert the complete argv in the credential test.
- **Rule**: command-wrapper tests must assert every CLI argument when invoking nested subcommands;
  otherwise a valid-looking wrapper can silently call a retired command path.

## 2026-08-04 — External shell sources exposed two incompatible apply models

- **Symptom**: editing external `cc.ts` took effect immediately, while editing an external
  template or app preset required `shine update` followed by `shine upgrade`.
- **Root cause**: external preset discovery also selected the deployment location. Raw shell
  launchers referenced the working tree, but transformed and app files used managed outputs.
- **Fix**: separate desired source from deployment. External shell commands default to managed
  snapshots; explicit live mode directly consumes raw content and lazily renders transforms.
- **Rule**: source selection must not implicitly change lifecycle semantics. Keep the default
  update/upgrade boundary uniform and make live execution an explicit, visibly reported mode.

## 2026-07-25 — Subscription values crossed the generated-config line boundary

- **Symptom**: a VMess subscription field containing CR/LF could add a second Surge configuration
  line instead of being counted as an invalid node.
- **Root cause**: quoting a value escaped quotes and backslashes but preserved control characters;
  Surge's configuration remains line-oriented even when a field is quoted.
- **Fix**: reject control characters in every emitted remote value, reject configuration
  delimiters in unquoted positional values, and keep node-name sanitization control-safe.
- **Rule**: quoting is not validation for generated line-oriented configuration. Validate every
  untrusted field before interpolation, and reject line/control characters even inside quotes.

## 2026-07-25 — Generator output limits were checked after unbounded capture

- **Symptom**: a faulty generator could make the parent buffer arbitrary stdout/stderr for the
  full timeout despite advertised 8 MiB/64 KiB limits.
- **Root cause**: `Command::output()` collected both pipes completely before their lengths were
  checked.
- **Fix**: drain stdout and stderr concurrently in bounded chunks, retain at most each configured
  limit, and terminate/reap the child immediately when either stream exceeds it.
- **Rule**: a post-capture size check is not a memory bound. Enforce subprocess output limits while
  draining both pipes concurrently so neither pipe deadlocks the child.

## 2026-07-19 — Interactive Windows SSH skipped the managed PowerShell profile

- **Symptom**: `shine ssh --remote-shell windows <host>` opened PowerShell 7, but Shine-installed
  source commands such as `setproxy` were missing.
- **Root cause**: the encoded-command wrapper launched the final interactive `pwsh.exe` child with
  `-NoProfile`. `setproxy` is intentionally a wrapper function registered by Shine's managed
  PowerShell profile rather than a standalone executable, so the command could not exist in that
  session.
- **Fix**: keep the outer selection bootstrap profile-free, but let the final interactive child
  load its normal profile; retain `-NoProfile` for explicit non-interactive remote commands.
- **Rule**: an interactive shell wrapper must preserve normal startup-file semantics unless the
  user explicitly requests isolation. Bootstrap isolation does not justify suppressing the final
  user's profile.

## 2026-07-19 — Windows split-DNS upgraded an already-current NRPT rule

- **Symptom**: `shine upgrade` always requested elevation, recreated the shine-owned Windows
  split-DNS NRPT rule, and counted it as updated even when its namespace and name servers already
  matched the active configuration.
- **Root cause**: the Windows branch of `split_dns_up_to_date` unconditionally returned false, and
  `apply_split_dns` unconditionally ran the elevated remove-and-create operation. The NRPT cmdlet
  exposes `Namespace` as an array and `NameServers` as `IPAddress` objects, not the scalar strings
  shown in its formatted table output.
- **Fix**: query `Get-DnsClientNrptRule` without elevation, project those properties into stable
  string arrays, parse only rules with shine's exact comment marker, and treat the resource as
  current only when exactly one rule has the desired namespace and ordered name-server list. Query
  or parse failures fail closed to the existing elevated repair path.
- **Rule**: convergence must validate the live managed resource before assuming a platform needs a
  write; a managed receipt alone does not prove current system state.

## 2026-07-19 — POSIX SSH wrapper failed on Windows OpenSSH remotes

- **Symptom**: `shine ssh --with-secret GH_TOKEN <windows-host>` sent `env ... sh -c` to the
  Windows remote and failed with `'env' is not recognized as an internal or external command`.
- **Root cause**: the command wrapper was selected from the local transfer architecture instead of
  the target command shell; Windows OpenSSH normally routes remote commands through `cmd.exe`.
- **Fix**: add explicit `--remote-shell windows`, which uses an UTF-16LE Base64-encoded PowerShell
  wrapper and intentionally does not create a POSIX transfer channel.
- **Rule**: remote command syntax must be chosen by the target shell. Never send a POSIX wrapper to
  Windows CMD, and never insert secret values into a cross-shell command-line syntax layer.

## 2026-07-18 — CVR Global Extend Config replaced subscription arrays and broke its own rules

- **Symptom**: `shine app reinstall clash-verge` wrote all three rule-providers but their refreshes
  returned HTTP 404. Saving Global Extend Config then failed validation because an original
  subscription rule targeted `Proxies`, which no longer existed.
- **Root cause**: CVR 2.5.1 treats global `proxies` / `proxy-groups` as whole-key replacements and
  removed global prepend/append support. The preset wrote fixed `profiles/Merge.yaml`, erasing the
  subscription groups at synthesis time; CVR also did not hot-reload that externally written file,
  so the earlier provider refresh ran against stale runtime config.
- **Fix**: split the composite source across the active subscription's bound Merge/Rules/Proxies/
  Groups files; render arrays into the editor-native `{ prepend, append, delete }` shape; never fall
  back to Global Extend Config; after a changed write, wait for profile reselection before refresh.
- **Rule**: third-party "merge" scopes are not interchangeable. Verify array semantics and reload
  behavior on the supported app version; resolve opaque per-profile filenames through the app's
  binding index, but never mutate that index or guess a global filename. Compare app-reformatted
  YAML semantically, not byte-for-byte, or every in-app save looks like a new change. Providers
  fetching an internal URL must declare `proxy: DIRECT`; otherwise a valid direct URL can fail as
  EOF when fetched through the subscription proxy. If that hostname relies on split DNS, mirror
  the suffix either in Merge's `dns.nameserver-policy` with CVR DNS Override disabled, or in
  Override's own Advanced Nameserver Policy when it remains enabled. Mihomo does not consume
  Windows NRPT, and CVR applies its generated `dns_config.yaml` after Merge, replacing the entire
  `dns` map. A Windows-side HTTP 200 does not prove mihomo resolves the same address; verify with
  the controller's `/dns/query` endpoint.

## 2026-07-18 — `sys init --proxy` had no effect on Windows (winget ignores proxy env vars)

- **Symptom**: `shine sys init --proxy` routed macOS/Ubuntu downloads through the local proxy but
  did nothing on Windows — the platform the feature was requested for — so installs still failed
  behind a firewall.
- **Root cause**: the first cut (commit `6a0ce96`) only injected the standard proxy env vars
  (`http_proxy`/`https_proxy`/`all_proxy`) into the init-script subprocess. `curl`/`apt`/`brew`/
  `rustup` honor those, but Windows `init.ps1` installs everything via **winget, which ignores
  `http_proxy`/`https_proxy` entirely** — it only accepts `winget install --proxy <uri>`, and that
  CLI option is *disabled by default* (needs a one-time admin `winget settings --enable
  ProxyCommandLineOptions`). Compounding it, `Install-WinGetPackage` never checked winget's exit
  code (a native exe's nonzero exit does not trip PowerShell's `ErrorActionPreference=Stop`), so a
  proxy-rejected install still reported `installed`.
- **Fix**: `build_proxy_env_vars` also exports `SHINE_SYS_PROXY` (the explicit URL signal), and
  `init.ps1` reads it to pass `winget install --proxy`, best-effort enabling the CLI option and
  checking `$LASTEXITCODE` to surface the admin remediation on failure.
- **Rule**: env-var proxying is not universal — verify the *actual downloader* honors it. winget
  needs `--proxy` + an admin-enabled setting, not `http_proxy`. And always check a native exe's
  exit code in PowerShell; `ErrorActionPreference=Stop` does not.

## 2026-07-19 — `winget upgrade --id` is not an update availability check

- **Symptom**: `shine sys update --proxy` installed a ZeroTier update while supposedly checking
  for updates.
- **Root cause**: the first Windows checker used `winget upgrade --id <id>` as though it were a
  scoped query. That command performs the upgrade; the proxy merely made its network access work.
- **Fix**: use the documented read-only `winget list --upgrade-available --exact --id <id>` query
  and only print `winget upgrade --exact --id <id>` for the user to run explicitly.
- **Rule**: never use a package manager's mutation verb to inspect availability, even when its
  output looks list-like. Verify the command's side effects in the upstream documentation first.

## 2026-07-17 — `app list` leaked a whole comment block as a category description

- **Symptom**: `shine app list` on a machine whose base binary predates the `clash-verge` preset
  showed the *entire* multi-paragraph `#` header of the overlay's `merge.yaml` as the category
  description (a one-line wall), while a machine whose presets include `clash-verge/shine.toml`
  showed the clean `description`.
- **Root cause**: with no `shine.toml` for the category, the legacy auto-collect path derives the
  description from each file's leading comment block via `parse_script_description`, and
  `parse_legacy_description` joined the *whole* block with spaces (no first-line truncation, no
  extension filter). A data file like `merge.yaml` uses `#` comments, so its long header was parsed
  and dumped verbatim by `apps/info.rs handle_list`.
- **Fix**: `parse_legacy_description` now returns only the first non-empty comment line (the
  summary), matching how single-line legacy presets (`git`, `starship`) already read.
- **Rule**: an auto-derived one-line description must take only the first comment line — never join
  a whole `#` block. A preset's real description belongs in `shine.toml`; the comment-header
  fallback is a last resort and must stay one line. (The cross-platform *difference* was really a
  stale binary: a machine missing the embedded `clash-verge/shine.toml` falls to this fallback.)

## 2026-07-16 — OSC 11 reply leaks in full: macOS `poll` returns `POLLNVAL` on `/dev/tty`

Follow-up to the 2026-07-14 entry. That fix (total-deadline read in `cli/src/theme/osc.rs`) cured
the *fragmented-tail* leak but left a second, distinct one that reproduces on Ghostty (macOS): the
**whole** reply leaks — `\033]11;rgb:ffff/ffff/ffff\033\\` with the leading `\033]` intact, not
just the tail. It took **two** independent fixes; the first was necessary but not sufficient, and
the second was the real blocker.

- **Symptom**: every fresh Ghostty login shell prints `^[]11;rgb:…^[\` before the first prompt;
  `shine theme sync` also reports "could not determine terminal theme". The full sequence (leading
  `\033]` present) means the read loop consumed **zero** bytes — unlike 2026-07-14, where the
  consumed head made `\033]` absent.
- **Cause 1 (necessary): canonical mode.** `EchoGuard::disable` cleared `ECHO` but not `ICANON`,
  so the tty stayed in canonical (line) mode. An OSC 11 reply has **no newline**, and the
  canonical line discipline never marks a newline-less line readable — so `select`/`poll`/`read`
  can't see it. Fixed by `EchoGuard` → `TtyQueryGuard`, which clears `ECHO | ICANON` and sets
  `VMIN=1`/`VTIME=0` (in non-canonical mode those `c_cc` slots alias `VEOF`/`VEOL`; leaving them
  inherits `VEOF`=4 as `VMIN` and stalls fragmented reads until 4 bytes accrue).
- **Cause 2 (the real blocker): macOS `poll(2)` on `/dev/tty`.** Even with `ICANON` off the leak
  persisted, because the read loop waited for readability with `poll(2)` and required
  `revents & POLLIN`. On macOS, `poll` on `/dev/tty` returns **`POLLNVAL`** (revents `= 32`,
  `POLLIN` unset) *even though the fd is readable* — a long-standing Darwin bug. So the loop broke
  on its first iteration and read nothing. Fixed by waiting with `select(2)` instead
  (`wait_readable`), which reports tty readability correctly on both macOS and Linux.
- **How it was measured** (not inferred — cf. the 2026-07-14 meta-rule): a `tty.setcbreak` probe
  against the live Ghostty tty read the full 25-byte reply in ~0.3 ms with `select`; a `poll` probe
  that *checked revents* showed `revents=POLLNVAL, POLLIN=False`. The mistake that cost a round:
  an earlier `poll` probe read the fd whenever poll returned *any* event and so "passed",
  masking the missing `POLLIN`. Always inspect `revents`, don't just test "poll returned".
- **Why the tests missed both**: the original `matrix_*` tests drove the loop over a `UnixStream` socket
  pair — no line discipline (so canonical mode never applied) and no tty (so the macOS
  `poll`/`POLLNVAL` behavior never applied). The `openpty` regression test
  (`read_loop_reads_newline_free_response_through_pty`) exercises canonical mode on a real pty, but
  even a pty **slave** does not reproduce the `/dev/tty`-specific `POLLNVAL`; that path is only
  observable against a real controlling terminal, so it stays covered by this lesson, not a test.
- **Rule**: reading a terminal-control reply needs **both** (a) non-canonical mode (`ICANON` off —
  control replies carry no newline) and (b) `select(2)`, not `poll(2)`, to wait for readability —
  macOS `poll` is unreliable on `/dev/tty`. And when probing a syscall's behavior, assert on its
  actual output flags (`revents`), never on "the call returned something".

## 2026-07-26 — Removed global state needs a fail-fast recovery tombstone

- **Risk**: silently ignoring `~/.shine/env.toml` after removing its automatic migration would
  make users believe their environment values were still active, while automatically deleting
  or rewriting it would destroy the easiest recovery path.
- **Fix**: normal config initialization now detects the removed file before saving anything and
  stops with v0.39 migration or explicit move/merge instructions. It never parses, modifies, or
  deletes the file.
- **Exception**: the read-only global loader used by dry runs and `theme sync` deliberately
  ignores the tombstone so shell startup remains non-fatal and side-effect free.
- **Rule**: when retiring user-owned state, fail before mutation and preserve the original for
  recovery; keep explicitly non-fatal/read-only startup paths outside that guard.

## 2026-07-15 — `env set`/`encrypt` silently wrote a value an override file kept shadowing

Historical policy, superseded by [ADR 0109](decisions/0109-env-baseline-and-directed-writes.md).

- **Symptom**: config writes reported success while a higher env override kept winning.
- **Original intent**: overlay priority deliberately let maintaining devices override stale local
  config. Source-directed `--force` writes attempted to make a write effective, including in a
  disposable mirror. This was a product policy, not an accidental sort bug.
- **Current boundary**: overlays are baselines. Implicit writes still reject shadowed keys; explicit
  targets can maintain them only with accurate saved/effective reporting. Env `--force` is rejected,
  managed mirrors cannot be edited, and deletion requires an actual target-local definition.

## 2026-07-14 — OSC 11 response tail leaks when the reply arrives fragmented

Supersedes the 2026-07-13 entry that blamed tty echo. That diagnosis was wrong and its fix
(`6f23c6b9`) does not work — the bug still reproduces on the latest build. The cause below is
measured, not inferred.

- **Symptom**: after `shine sys init` on Ubuntu, opening an SSH session displays a string such as
  `11;rgb:0f0f/1616/1010` at the prompt. Note the missing leading `\033]` — that omission is the
  clue, not a typo.
- **Root cause**: the managed Unix profile's OSC 11 read loop
  (`presets/sys/{ubuntu,macos}/profile.pre.sh`) gives the first byte 150 ms but drops the
  **inter-byte** timeout to 10 ms (`read_timeout="0.01"`). When the reply arrives fragmented — a
  normal outcome over SSH — the loop times out mid-response, `break`s holding only the 2 bytes it
  read (`\033]`), and restores the tty. The remaining bytes land **after** echo is back on and are
  echoed verbatim. The visible text is the response's *tail*, which is exactly why `\033]` is
  absent: the loop consumed it.
- **Why the 2026-07-13 fix failed**: `stty -echo` only covers the loop's *duration*, but the leak
  happens *after* the loop restores the tty. (Bash's `read -s` already disabled echo per-read, so
  that patch's delta was near zero to begin with.)
- **Measured** with `pty.fork()` driving the real loop against synthetic OSC replies, on **both**
  affected platforms — Ubuntu/bash 5.3.9 (the `read -n` branch) and macOS/zsh 5.9 (the `read -k`
  branch). Both reproduce identically; the only difference is the timeout return code
  (bash `142` = 128+SIGALRM, zsh `1`):

  | reply arrival | consumed | elapsed | tail leaked |
  |---|---|---|---|
  | whole packet | 25 B (full) | 1 ms | no |
  | fragmented, 50 ms gap | **2 B = `\033]`** | 10 ms | **yes** |
  | fragmented, 5 ms gap | 25 B | 6 ms | no |
  | no reply at all | 0 | 150 ms | no (silent skip — correct) |

  Only the fragmented-beyond-10 ms case is broken; the no-reply path is healthy. `read -k -t`
  (zsh) and `read -n -t` (bash) show no semantic difference here — this is the loop's timeout
  policy, not a shell quirk.
- **Fix**: landed per [`docs/terminal-theme-sync-prd.md`](../terminal-theme-sync-prd.md) §6.2 — the
  shell-only OSC read loop was replaced entirely by `shine theme sync` (`cli/src/theme/osc.rs`),
  which reads against a single total deadline via `poll(2)` with no inter-byte timeout to violate.
  `presets/sys/{ubuntu,macos}/profile.pre.sh` now only decides whether to call the binary; it
  contains no OSC/PTY/RGB parsing of its own.
- **Rule**: read terminal-control responses against a **total deadline until the terminator**,
  never with a tight inter-byte timeout — a partial read that then restores the tty converts the
  remainder into user input. Disabling echo is necessary but nowhere near sufficient. The only way
  to remove the race entirely is to not query from the remote at all (pass the value in over the
  session instead).
- **Meta-rule**: this entry was wrong for a day because the cause was *inferred from a plausible
  story* rather than measured. When a terminal/pty bug's cause is not obvious, reproduce it in a
  pty on the affected platform before writing the lesson down.

## 2026-07-13 — `shine local` now runs external tools with wire-derived argv

- **Symptom / risk**: rewriting `shine local` to spawn `rsync`/`scp` locally (ADR 0011) moved a
  process-execution boundary into the transfer agent. The two path strings in a `Transfer` frame
  (`remote_spec`, `local_spec`) come from the remote over the tunnel and are **untrusted** — the
  session token that gates them leaks via `ps eww`/`/proc/<pid>/environ` on the remote (see the
  2026-07-09 token-leak lesson), so a co-tenant on the remote can forge a `Transfer`. A naive
  implementation lets a `remote_spec` of `-oProxyCommand=evil` or an rsync `-e …`/`--rsync-path=…`
  reach an *option* position and achieve arbitrary command execution on the **local** machine.
- **Root cause**: rsync/scp interpret leading-`-` operands as options, and rsync's `-e`/`--rsh`
  (and `-o ProxyCommand`) are command-execution vectors. Any wire string that lands in an option
  slot — or is word-split by a shell — is a local RCE.
- **Fix** (`cli/src/ssh/agent/transfer/argv.rs`; originally `agent.rs`): spawn argv-only, never
  `sh -c`; emit the remote path only as the single token `<host>:<remote_spec>` after a `--` separator (a `-`-leading spec becomes an
  inert `host:-…`); anchor local operands to the session dir and `./`-prefix any dash-leading one;
  build the ssh reconnection `-e`/`-o` string **solely** from the local `SessionContext` (never the
  wire); reject control chars in `remote_spec`; expand wire paths tilde-only (not `${VAR}`); expand
  local globs with the `glob` crate, not a shell. ControlMaster reuse also avoids an *invisible*
  local password prompt (a second connection prompting on the local terminal while the user watches
  the remote one). Covered by `build_transfer_argv` injection unit tests.
- **Rule**: when an agent shells out with any wire-supplied value, keep that value out of every
  option position — argv only, `--` before operands, protocol prefixes (`host:`) that can't be read
  as flags, and connection/transport options sourced only from local, trusted state.

## 2026-07-11 — Surge's `external-resource update` never covers URL-based Modules

Historical context: ADR 0107 later removed the HTTP service. Current built-in presets install
local rule files beside the profile rather than into the old publishing directory.

- **Symptom**: after `shine upgrade` correctly rewrote the installed `custom-rules.sgmodule`
  (served via `shine serve` at `~/.shine/http/app/surge/`), Surge kept applying the old rules —
  the `post_upgrade` hook (`surge-cli external-resource update all` + `surge-cli reload`) appeared
  to run successfully but had no effect.
- **Root cause**: `surge-cli external-resource list` only enumerates rule-sets and MITM hostname
  lists (`type = ruleset`) fetched via `RULE-SET,https://...` — a Module added via URL is not
  tracked as an "external resource" at all, so `external-resource update all` is a silent no-op
  for it. `surge-cli reload` only re-parses the module content Surge already has cached from its
  last fetch; there is no `surge-cli` command that forces a URL-based Module to re-fetch on
  demand (confirmed against `surge-cli --help`).
- **Fix**: dropped the ineffective `external-resource update all` step from
  `presets/app/surge/shine.toml`'s `post_upgrade` (kept `reload`, which is still needed to apply
  other profile changes). No shine-side workaround exists to force a Module URL re-fetch; on
  macOS the practical fix is for the user to reference the module by local file path
  (e.g. `~/.shine/http/app/surge/custom-rules.sgmodule`) in Surge's own profile instead of a
  `shine serve` HTTP URL, since `reload` re-reads local files immediately with no caching layer.
- **Rule**: a post-upgrade hook exiting 0 does not mean it had any effect — verify what a
  third-party CLI's subcommand actually covers (e.g. via its own `list`/`--help` output) before
  assuming it refreshes the specific resource an app preset just changed.

## 2026-11-07 — Deleting a local Surge module does not disable its remembered state

- **Observation**: on Surge Mac 6.10, deleting an enabled local module left its effect active
  until reload; restoring the same file retained its enabled setting. Native `module disable`
  rejects a name whose file is already missing. Repeated reload did not accumulate `%APPEND%`
  values, but duplicate inputs and values already present in the base profile were not deduplicated.
- **Rule**: disable and reload while the managed module file is still installed, before Core's
  file-removal loop. A missing file can have its cached effect cleared by reload, but must be
  restored to explicitly clear remembered enable state. Keep enable/disable state owned by Surge;
  do not infer it from file presence or edit private preference files. See ADR 0166.

## 2026-07-11 — CRLF↔LF differences made `shine sys` re-install report spurious updates

- **Symptom**: tracing a user question — *install via `shine sys init`, edit config on a Windows
  host (CRLF-prone), edit the preset on macOS, re-install* — revealed that a pure line-ending
  difference is detected as a real change on the whole sys path. A CRLF copy of a loader file
  under `~/.shine/profile/` fails `active == template` (raw `&[u8]` compare in `sys/profile.rs`)
  and drops into the three-way merge, where `split_profile_lines` keeps each trailing `\r`, so
  every line "differs" → **updated / needs-action / conflict** every run. Separately the sentinel
  idempotency check in `sys/profile_blocks.rs` compares the extracted block against an LF
  `pre_block`, so a CRLF profile misses the short-circuit and gets rewritten (silently normalizing
  the user-owned file to LF).
- **Root cause**: every comparison on the sys path was byte-exact with **no** line-ending
  normalization (and `hash_content` is FNV over raw bytes), so `\r` flips every `==`. Compounding
  it, nothing pinned the embedded template's endings — a build host with `core.autocrlf=true`
  could embed CRLF, making even a clean checkout diff against an installed LF copy.
- **Fix**: (1) `.gitattributes` pins `presets/** text eol=lf` so the rust-embed'd template is
  byte-deterministic. (2) new `install_core::normalize_eol`/`eol_eq`; the sys reconciliation
  (`sys/profile.rs`) normalizes `active`/`base`/`template` at read and gates `git merge-file` off
  when any on-disk input was non-LF (falling back to the pure-Rust merge over normalized bytes);
  the sentinel idempotency check (`sys/profile_blocks.rs`) compares blocks ending-agnostically
  (trimming the trailing break, since `extract_block_with_newline` only reattaches `\n`). When only
  endings differ, both paths now report no change and leave the file's bytes untouched. The
  invariant-protected `sentinel::remove_block_*` styles were left unchanged — only the comparison
  layer normalizes.
- **Rule**: when reconciling installed files that a user (or their editor) may re-save, byte-exact
  `==`/content-hash compares silently conflate a formatting-only difference with a real edit —
  normalize line endings before comparing, and pin embedded/template endings so the baseline is
  deterministic across build and checkout environments.

## 2026-07-09 — `agent_handle.abort()` didn't actually protect in-flight `shine ssh` transfers

- **Symptom**: a follow-up review of the Ctrl-C cleanup path in `ssh/mod.rs` found that
  `agent_handle.abort()` — called right before `remove_dir_all(&session_dir)` and (for a nonzero
  `ssh` exit status) `std::process::exit(code)` — looked like it protected an in-flight `PutFile`/
  `GetFile` transfer from being cut off mid-copy. It doesn't: `agent_handle` is the `JoinHandle`
  for `LocalListener::serve`'s *accept loop* only. Each individual connection is handed off to its
  own detached `tokio::spawn` inside `spawn_connection`, whose `JoinHandle` was discarded and never
  tracked anywhere. So `abort()` only ever stopped new connections from being accepted — an
  already-running transfer kept executing as an orphaned background task with nothing in
  `handle_ssh` aware of it, and `std::process::exit(code)` (a hard process termination that skips
  Rust's normal unwind/drop machinery entirely) could cut it off before its own error-path cleanup
  (removing a partial temp file) ever ran.
- **Root cause**: "spawn a task and drop the handle" is a common, usually-harmless Tokio pattern
  for fire-and-forget work, but it silently breaks any later code that assumes it can wait for or
  cancel that work — there was no data structure connecting `handle_ssh`'s shutdown sequence to the
  connection tasks `spawn_connection` created.
- **Fix**: added `agent::ConnectionTasks` (`Arc<tokio::sync::Mutex<tokio::task::JoinSet<()>>>`),
  threaded through `LocalListener::serve` and `spawn_connection` so every connection task is
  tracked instead of detached. `handle_ssh` now calls `agent::drain_connection_tasks(&connection_tasks,
  CONNECTION_DRAIN_GRACE_PERIOD)` (a 5s bounded wait) after `ssh_run` resolves and before removing
  the session directory — since the SSH tunnel is already gone by that point, any genuinely
  in-flight transfer's next socket read/write fails almost immediately and its existing error-path
  cleanup gets to run to completion inside that grace period, rather than being abandoned.
- **Rule**: a bare `tokio::spawn(...)` with the `JoinHandle` immediately dropped is a red flag
  during review whenever the surrounding code later does anything time-sensitive (shutdown,
  cleanup, `process::exit`) — trace whether "this task is running" is ever visible to the code that
  assumes it can wait for or interrupt it.

## 2026-07-09 — `shine local` upload's `PutFile.filename` allowed a path-traversal write

- **Symptom**: a Rust code review of the SSH transfer feature found that `agent::resolve_target_path`
  (`ssh/agent.rs`) joined the wire-supplied `PutFile.filename` directly onto the resolved
  destination directory with `candidate.join(filename)` and no validation. The only gate on a
  `PutFile` request is a per-session token, but that token is exposed as plaintext in the wrapped
  remote command's argv/environ (`env SHINE_SSH_TOKEN=<token> sh -c ...` in `ssh/mod.rs`), which
  any other local user on the remote host can read via `ps eww`/`/proc/<pid>/environ`. A forged
  client that reads the token could dial the forwarded socket directly and send
  `filename: "../../.ssh/authorized_keys"`, writing outside `session_local_dir` on the machine
  running `shine ssh` — an arbitrary local file write gated only by OS file permissions.
- **Root cause**: `filename` is documented as "basename of the remote source path," and the
  honest client (`remote_client.rs`) does derive it via `Path::file_name()` — but the server side
  never re-validated that invariant on the wire. `dir_transfer.rs`'s tar-extraction path had an
  equivalent, well-tested symlink/traversal check (`symlink_target_is_safe`); the newer
  single-file `PutFile` path did not get the same treatment.
- **Fix**: added `ensure_single_path_component` in `ssh/agent.rs`, called at the top of
  `resolve_target_path`, that rejects any `filename` which isn't exactly one
  `std::path::Component::Normal` — so an absolute path, a `..` component, or an embedded
  separator is rejected with a clear error before it ever reaches `Path::join`. `dest_hint` is
  intentionally left unrestricted (it's a legitimate explicit destination the caller chose), only
  the auto-derived `filename` is constrained. Covered by unit tests in `ssh/agent.rs` and two new
  integration tests in `ssh/integration_tests.rs` that send a raw forged `PutFile` (bypassing
  `remote_client`) with a traversal/separator filename and assert it's rejected.
- **Rule**: any field in a wire protocol that's *documented* as "always a basename" or similar
  must be *enforced* as such at the point it's consumed, not just produced correctly by the one
  trusted client implementation — a session token alone is not sufficient authorization once it
  can leak through the host's own process table.

## 2026-07-07 — `shine ssh` could leak its local session directory on Ctrl-C

- **Symptom**: a PRD audit of `docs/ssh-local-transfer-prd.md` against the implementation found
  that `handle_ssh` (`ssh/mod.rs`) only ran its cleanup (`agent_handle.abort()` +
  `remove_dir_all(session_dir)`) after `cmd.status().await` on the spawned `ssh` child resolved.
  No `tokio::signal` handler existed anywhere in the crate, so a local Ctrl-C during an active
  session was delivered under SIGINT's default disposition and could terminate the `shine`
  process before that cleanup line ever ran, leaking `~/.shine/run/ssh/<session-id>` (containing
  the local transfer socket). The remote side was unaffected — its `trap ... EXIT` in the wrapped
  remote command is robust — only the local side was at risk.
- **Root cause**: nothing in the process intercepted SIGINT, so the OS's default disposition
  (immediate termination, no unwinding) applied. Cleanup code placed *after* an `.await` only runs
  if that `.await` resolves normally; it is never reached if the process is killed while still
  awaiting.
- **Fix**: raced `cmd.status()` against `tokio::signal::ctrl_c()` via `tokio::select!`. Installing
  the `ctrl_c()` listener itself overrides SIGINT's default disposition for the process, so once
  polled, a Ctrl-C resolves the listener future instead of killing the process outright; the `ssh`
  child (same foreground process group) receives SIGINT independently and exits on its own, and
  the parent awaits that exit before falling through to the existing cleanup. Verified against a
  stub `ssh` child (no real remote host available in this sandbox): sending `SIGINT` to the whole
  process group (`kill -INT -$pgid`, mirroring what a terminal does on real Ctrl-C) left the
  session directory removed and the process log clean, versus leaking it before the fix.
- **Rule**: any cleanup that must run "no matter how this async command exits" needs an explicit
  signal listener raced against the awaited operation — placing cleanup code after a bare
  `.await` only covers the success path, not process-level interrupts.

## 2026-07-07 — Windows CI failed on a module that "obviously" only runs on the remote host

- **Symptom**: the `build-preview-assets` Windows job failed with
  `error[E0432]: unresolved import tokio::net::UnixStream` in `ssh/remote_client.rs`, even though
  the preceding commit had already added `#[cfg(unix)]`/`#[cfg(windows)]` gating for the *local*
  agent side (`ssh::bind_local_listener`, `agent::LocalListener`) and passed local verification.
- **Root cause**: `remote_client.rs` implements the *remote* side of a session (it dials the
  forwarded socket via `UnixStream`), and the remote host is always assumed Linux/macOS by design
  — so it seemed safe to leave unconditional. But the `shine` binary is one cross-compiled artifact
  that must *compile* for every target it ships on, regardless of which side of a session that
  particular binary instance will ever actually play. A Windows build still needs
  `shine local download/upload/status` to type-check even though nothing will call it as a remote
  in practice yet. This repo's sandboxed dev environment cannot run `cargo check --target
  x86_64-pc-windows-msvc` to completion at all (an unrelated transitive dependency, `aws-lc-sys` via
  `reqwest`, needs the real MSVC/Windows SDK), so this gap wasn't caught before pushing — only real
  Windows CI surfaced it.
- **Fix**: gated `mod remote_client;` itself behind `#[cfg(unix)]`, and gave
  `handle_local_download`/`handle_local_upload`/`handle_local_status` in `ssh/mod.rs` a
  `#[cfg(not(unix))]` stub returning a clear "Windows is local-side only" error, so the binary
  still compiles (and fails loudly at runtime, not compile time) on Windows.
- **Rule**: when adding platform-specific code to a binary that ships cross-platform, gate by
  *what the code assumes about the runtime host*, not by *which conceptual role the current
  feature work is scoped to* — and treat any target you cannot locally `cargo check` end-to-end
  as unverified until real CI confirms it, even after careful manual reasoning.

## 2026-07-06 — `shine upgrade` prompted for sudo even when nothing needed root

- **Symptom**: every `shine upgrade` run asked for the sudo password for the managed split-DNS
  item, even when the resolved.conf.d file already matched the desired content and the item
  reported `already installed` immediately after.
- **Root cause**: the admin-authorization gate in `run_managed_for_os` decided whether to prompt
  purely from each item's static `requires_admin` manifest flag, before the driver's `apply` ever
  checked whether a write was actually needed. The read-only "already converged" comparison
  already existed inside `apply_split_dns`/`apply_managed_file`, but only ran *after* the prompt.
- **Fix**: added `SystemDriver::is_up_to_date` (read-only, no privilege required) that reuses the
  same desired-vs-current comparison, and call it per admin-required item before `authorize_admin`
  so the prompt is skipped when every such item is already converged.
- **Rule**: a privilege-escalation prompt must be gated on "will this action actually change
  anything," not on "is this category of action normally privileged" — compute the cheap
  read-only diff first.

## 2026-07-26 — Global upgrade no-op sections must honor `--verbose`

- **Symptom**: a default `shine upgrade` printed a full `Managed System Configs` section for an
  already-current split-DNS resource, even though the only result was counted as skipped.
- **Root cause**: the global upgrade's `verbose` flag was not passed to the managed-system
  handler, whose output path printed every selected item and outcome unconditionally.
- **Fix**: hide `already installed` and ordinary `skipped` managed outcomes by default, lazily
  create the section only for a visible result, and retain the full listing under `--verbose`.
- **Rule**: optional upgrade sections must not print a header for no-op rows hidden by the
  command's verbosity policy; aggregate counters may still include those rows.
- **Follow-up (2026-08-01)**: shell and app upgrade paths still printed inventory-only section
  headers during a no-op run, and the footer collapsed unlike outcomes into an incomplete
  `skipped` count. Global upgrade now lazily prints all three subsystem sections, reserves preset
  source paths and ordinary no-op rows for `--verbose`, and limits the default footer to actionable
  outcomes. The global heading is lazy too, so a fully converged default run matches `shine update`'s
  compact empty-state style with the single line `Nothing to upgrade.`.

## 2026-07-06 — Embedded Git progress overwhelms command-level results

- **Symptom**: `shine update --pull` printed Git transfer plumbing, fetch refs, fast-forward
  details, skipped directories, and Shine's update report as one visually noisy stream.
- **Fix**: capture successful pulls and summarize commit range plus short file stats; retain raw
  progress for verbose mode and always surface captured diagnostics on failure.
- **Rule**: wrapped tools should expose task-level outcomes by default and reserve transport-level
  progress for verbose output, without hiding failure diagnostics.

## 2026-07-05 — Managed update detection should explain the pending change

- **Symptom**: split-DNS changes were detected, but update output only said `converge` and did
  not show which recorded values would change.
- **Fix**: derive structured field differences from the recorded and desired receipts and show
  them in both `shine update` and `shine sys info`.
- **Rule**: desired-state checks should return actionable differences, not only a boolean, when
  the manifest already contains enough safe metadata to explain the change.

## 2026-07-05 — Info diff and update must resolve the same effective preset

- **Symptom**: `shine update` reported an embedded shell preset update while
  `shine info proxy/setproxy --diff` said there were no content differences.
- **Root cause**: update rendered the newly embedded template, but info rendered the stale
  extracted copy under `~/.shine/presets/`; info status also omitted template comparison.
- **Fix**: resolve expected shell bytes from embedded assets unless external presets mode is
  active, and reuse update's shell rows for info status.
- **Rule**: status and diff surfaces must share effective-source selection with the operation
  that will apply the update.

## 2026-07-05 — Managed sys resources need desired-state update detection

- **Symptom**: changing split-DNS variables in an overlay `shine.env.toml` was invisible to
  `shine update`, leaving no reliable path from the configuration change to `shine upgrade`.
- **Root cause**: update listing only inspected shell and app content; sys receipts already held
  the applied domain and servers but were never compared with current desired values.
- **Fix**: compare the desired built-in resource receipt with `sys-manifest.toml`, report stale
  managed resources, and let the existing upgrade convergence replace the receipt.
- **Rule**: every manifest-tracked subsystem included in global upgrade must expose an equivalent
  read-only desired-state check to global update.

## 2026-07-05 — Template update checks only see variables used by the template

- **Symptom**: changing `PROXY_NO_PROXY` in an overlay `shine.env.toml` did not make
  `shine update` report the installed Unix `setproxy` command as stale.
- **Root cause**: the Unix proxy template declared template support but hard-coded `no_proxy`, so
  changing `PROXY_NO_PROXY` did not change the rendered output that update detection compares.
- **Fix**: render `PROXY_NO_PROXY` into the Unix proxy script and cover env-only changes in the
  shell update-status tests.
- **Rule**: every documented preset environment setting must occur in the rendered template;
  update detection is content-based and cannot observe unused variables.

## 2026-07-31 — Embedded shell sources need identity and content status

- **Symptom**: after moving `agent/ccenv` from sourced `cc.sh`/`cc.ps1` to Bun `cc.ts`, a freshly
  installed binary reported `Nothing to update` and kept running the old source wrapper.
- **Root cause**: shell status compared effective bytes only for template-rendered scripts,
  treated a missing new embedded source as generic missing state, and checked bin entries only
  for existence. In external-presets mode the new source already existed, so the stale native
  link was incorrectly considered current without validating its source or runtime.
- **Fix**: `status::shell_source_status` reports an update when an installed command's expected
  embedded source is absent and compares raw extracted bytes with rust-embed. Shell rows also use
  `bin_links`' install-equivalent current-ness check for source, runtime, and runtime env.
- **Rule**: shell status must compare expected source identity, content, and launcher runtime;
  existence of some command at the target name does not prove the current preset is installed.

## 2026-07-05 — Typed config readers must not silently discard invalid entries

- **Symptom**: `{ value, description }` entries in `shine.env.toml` appeared valid but had no
  effect, while the same shape worked in `config.toml` `[env]`.
- **Root cause**: the override reader parsed a generic TOML table and used `filter_map` to keep
  strings, silently dropping every other value instead of applying the shared env value model.
- **Fix**: parse each override entry as the same string-or-detailed env type, merge optional
  descriptions by layer, and report invalid entries with their key and file path.
- **Rule**: typed configuration readers must reject unsupported value shapes explicitly; never
  use filtering as validation when a dropped entry changes user-visible behavior.

## 2026-07-05 — Filtered overlay lookup must search the merged preset namespace

- **Symptom**: `shine upgrade` failed with `app preset category not found: JetBrains` when the
  category existed in the external presets directory but not in the configured overlay.
- **Root cause**: filtered app-category discovery treated a miss in either the base or overlay
  directory as fatal instead of checking whether the category existed in their union.
- **Fix**: defer the not-found error until base and overlay category names have been merged.
- **Rule**: filtered preset lookup must resolve against the merged namespace; a category only
  needs to exist in one source, while matching overlay paths still take precedence.

## 2026-07-04 — `requires_admin` dropped from manifest entries broke sudo uninstall

- **Symptom**: CI failure in `install_then_uninstall_roundtrip`; uninstall of
  `/etc/docker/daemon.json` went through the unprivileged path and failed.
- **Root cause**: Copy-strategy manifest entries didn't persist `requires_admin`, so
  `uninstall_app_entry` couldn't route to the admin-aware removal path.
- **Fix**: `70ee910` — persist `requires_admin` on `AppEntry`.
- **Rule**: manifest fields are load-bearing across install → uninstall; every flag that affects
  removal must survive the TOML round-trip, with a roundtrip test.

## 2026-07-04 — In-process locks don't serialize nextest tests on real system paths

- **Symptom**: intermittent races between tests touching `/etc/docker/daemon.json` once
  uninstall actually removed it via sudo.
- **Root cause**: nextest runs each test as its own OS process; the in-process `env_lock()`
  mutex can't serialize two processes on one real file.
- **Fix**: `fbd9c55` — cross-process advisory lock (`$TMPDIR/shine-admin.lock`, `create_dir` as
  mutex, stale-lock reclaim) around privileged fs mutations, plus a second lock held for the
  full body of whole-category install/uninstall tests.
- **Rule**: anything shared across test *processes* (real paths, global system state) needs a
  cross-process lock, not a `Mutex`.

## 2026-07-04 — Project config must inherit global settings

- **Symptom**: project-local configs silently lost global settings.
- **Root cause**: project config was read standalone instead of layering over the global one.
- **Fix**: `a5aed62` (inheritance) + `0936f05` (scheduled cleanup of the legacy project file);
  v0.40.0 completed that cleanup after the deprecation window.
- **Rule**: project config is an overlay over global config, not a replacement; removing legacy
  state should be scheduled/graceful, not abrupt.

## 2026-06-21 — PowerShell profile BOM must be preserved

- **Symptom**: rewriting a PowerShell profile corrupted/moved the UTF-8 BOM.
- **Fix**: `81244f8` — detect and preserve a leading BOM when editing profile files.
- **Rule**: on Windows, treat the BOM as part of the file-start invariant when splicing content.

## 2026-06-18 — Legacy Sys templates needed an embedded fallback

- **Symptom**: sys profile installation failed when the external presets dir lacked a template.
- **Fix**: `5606438` — fall back to the embedded copy.
- **Historical scope**: this fallback applied to the pre-v2 Sys template loader. Sys v2 composes
  profiles from the selected snapshot; full external sources do not inherit missing files from
  embedded presets. Only overlay mode extends embedded assets.

## 2026-06-16 — Version checks must be non-fatal and rate-limit aware

- **Symptom**: GitHub API failures/rate limits broke or spammed unrelated commands.
- **Fix**: `605fdd8` (tolerate check failures) + `f033a25` (cache rate-limit cooldown per auth
  mode alongside the 24 h version cache).
- **Rule**: background nicety features must never fail the user's primary command; cache
  negative results (cooldowns), not just positive ones.

## 2026-06-13 — zsh completions need explicit compinit handling

- **Symptom**: installed zsh completions didn't activate reliably.
- **Fix**: `fc410ab` (initialize the zsh completion system) + `f7eac5a` (harden compinit
  registration).
- **Rule**: don't assume the user's `.zshrc` runs `compinit`; shine's completion install must
  ensure registration itself, idempotently.

## 2026-06-13 — Global test state races under parallel test runs

- **Symptom**: two intermittent test failures from an `OVERLAY_DIR` race and scattered env-var
  mutexes.
- **Fix**: `3f7ac41` — unified shared `crate::test_support::env_lock()` across all modules.
- **Rule**: one shared lock for one shared resource; per-module locks over the same global
  resource are a race waiting to happen.
- SSH tests that launch `sh` or rely on `sleep` also need this guard during startup.
  A concurrent Broker test gives the process a probe-only `PATH`. A missing `sleep`
  can let the descendant write immediately and mimic a failed cancellation. Check
  normal completion with the same script and retain the parallel failure log.

## Release practice — count from the latest stable tag

Taking the first version-sorted `v*` tag can select an RC and omit changes already in it.
`git describe --tags --abbrev=0` can also select `preview`. Use the runbook's
[stable baseline](operations/release-runbook.md#select-the-stable-baseline) for the
version decision and hand-written changelog. Generated GitHub RC notes are incremental.

## 2026-09-05 — Shell ownership and missing-source inspection must agree with planning

- **Symptom**: update showed no pending change while upgrade rejected an overlay launcher as
  foreign; removing a Preset could also hide a still-installed command from inspection.
- **Root cause**: the planner had a separate marker/root check that omitted overlay and receipt
  paths, while inspection used the uninstall ownership probe. Default update filtered conflicts
  out, detailed output called them updates, and inspection enumerated only available sources.
- **Fix**: reuse the observation-only complete launcher probe, append receipt-only inspection
  records, render attention separately from applicable updates, and preserve missing-source
  commands during upgrade. Block shared snapshot replacement when a missing installed sibling
  still depends on that category. Uninstall planning discovers receipt-only external categories.
- **Rule**: source availability, installed state, and ownership are separate facts. A source
  disappearance must not hide an installation or authorize removal, and a conflict is not an
  applicable update. Internal App cache maintenance remains distinct from configuration changes.

## 2026-10-18 — Sys recorded results span operations and runs

- **Symptom**: `sys status` called mixed bootstrap/managed records the last bootstrap result, and
  Unicode labels shifted result columns.
- **Cause**: the shared manifest upserts individual items across runs; label sizing mixed byte
  lengths with character-count padding.
- **Fix**: describe per-item recorded system results and use terminal display widths in Sys result
  sizing and padding. Preserve observation, exit codes, approval and recovery behavior.
- **Regression**: exercise real CLI mixed/foreign/empty records and unchanged manifest bytes; check
  ASCII, wide and combining labels through the shared outcome renderer.

## 2026-10-19 — Self-install hints preserve literal paths and sync diagnostics

- **Symptom**: the POSIX PATH hint expanded special characters in an installed directory; separate
  copy synchronization warnings used different streams and omitted inner errors.
- **Fix**: quote the literal directory separately from PATH expansion and emit sync failures on
  stderr with their error chain, retaining the Windows elevation hint and best-effort success policy.
- **Regression**: execute the generated hint in an isolated shell; capture sync stdout/stderr and
  verify preserved files, successful copying and same-path skipping.

## 2026-10-19 — Migration artifact hints must quote category arguments

- **Symptom**: a valid category containing spaces produced an artifact follow-up command that
  failed argument parsing; quotes and dollar signs could also change shell interpretation.
- **Fix**: reuse platform-specific command argument quoting in the migration renderer only.
- **Regression**: real CLI dry-runs assert the hint and unchanged sources/state; POSIX shell or
  PowerShell parses the arguments without invoking artifact execution.

## 2026-10-19 — Dotenv export previews count non-secret bindings only

- **Symptom**: `--include-secrets --dry-run` labeled a plain-only count as including secrets.
- **Fix**: qualify the count and explicitly state that secrets are neither decrypted nor counted;
  preserve compilation, secret shadowing, exit codes and publication boundaries.
- **Regression**: real CLI previews with/without secret inclusion preserve absent/existing outputs
  and sources, exclude shadowed plain values, and never print value sentinels.

## 2026-10-19 — Duplicate broker policy guidance must match update arguments

- **Symptom**: duplicate add errors suggested a positional policy name that update does not accept.
- **Fix**: show `--name`, explain that full policy parameters and optional constraints must be
  supplied again, and point to generated help without implying approval.
- **Regression**: real CLI duplicate add retains exit 1, stderr and unchanged policy bytes; help
  exposes the named options and a changed update still cannot proceed without confirmation.

## 2026-10-19 — Identity configuration hints preserve path identity

- **Symptom**: custom identity hints embedded raw paths in TOML quotes; relative paths also
  depended on the directory used by later commands.
- **Fix**: render the generated target as an absolute TOML string in the hint only; leave keygen
  arguments, publication, config loading and device selection unchanged. Capture the hint before
  keygen, resolving its parent so a disappearing invocation directory cannot cause a late failure
  or leave a `../` hint dependent on that directory.
- **Regression**: a real CLI with an isolated placeholder keygen parses the emitted TOML, checks
  special path characters and reads the same identity from another directory without another keygen.

## 2026-10-19 — Shell uninstall guidance distinguishes inventory and purge scope

- **Symptom**: help called `shell list` installed inventory and described purge as empty-directory
  removal even though whole-shell internal purge includes extra cache-tree files.
- **Fix**: direct installed-resource inspection to `shine list`; distinguish whole-shell, targeted
  and external-source purge behavior in generated help and both manual locales.
- **Boundary**: presentation only; keep approval, removal scope, recovery and exit behavior intact.

## 2026-10-19 — Default cleanup must retain incomplete App uninstall receipts

- **Symptom**: whole-App cleanup deleted the manifest after protected removal, while the summary
  claimed receipts were retained; forced retry could no longer locate backups. Preview also printed
  completed cleanup messages.
- **Fix**: lifecycle finalization deletes only an empty remaining manifest. Preview projects receipt
  removals in memory, and CLI cleanup messages use lifecycle effects. CLI uninstall APIs expose no
  cleanup toggle; both preview and execution request the same Core cleanup policy.
- **Regression**: real CLI protected/mixed removal retains receipts and restores backups on forced
  retry; denied-administrator failure preserves receipts, rejects stale approval and succeeds after
  fresh review. Default cleanup does not bypass journal or approval boundaries.

## 2026-10-19 — Remaining Shell integration needs its own empty-manifest boundary

- **Symptom**: uninstalling the last category left the managed profile and startup sentinel, but
  subsequent full uninstall generated a profile action with no receipt boundary and failed validation.
- **Fix**: represent observed remaining integration with the reserved profile-only boundary;
  require an empty manifest in preparation, commit and recovery. Include profile-only changes in
  planning even without cache or launcher changes. Keep all file, sentinel and rollback checks.
- **Regression**: real CLI category-then-full uninstall checks preview/consent and unrelated startup
  text. Interrupted removal rejects new receipts, changed rollback content and stale approval;
  freshly reviewed recovery restores integration without overwriting unrelated edits.

## 2026-10-20 — Display fixes must preserve input and stored identities

- **Symptoms**: lint remediation validated the current directory instead of its input; local path
  display rewrote literal Unix backslashes; broker project control characters forged list rows.
- **Fix**: the CLI text adapter quotes the original lint operand while leaving Core/JSON unchanged.
  Non-UTF-8 operands omit the copyable command and require reusing the original argument; lossy
  conversion can otherwise select a distinct valid input. Do not change validation admission.
  Native path display converts separators only on Windows; logical permission strings retain their
  separate normalization. Broker list cells escape controls without altering stored policy values.
- **Regression**: execute suggested validation commands through the native shell; assert exact Unix
  identity paths and unchanged key bytes; round-trip broker info and retain policy bytes after list.
  A raw non-UTF-8 operand beside a valid replacement-character path must retain exit 1 and the
  original JSON diagnostic without suggesting the other input or initializing runtime state.

## 2026-10-21 — Safe previews do not cover completion rows or warnings

- **Symptom**: file-group previews escaped paths, but successful seal/export rows and cleanup
  warnings still split at path controls. Sync and proxy notices had the same independent gap.
- **Fix**: encode only human result fields and formatted warning chains at their existing print
  boundaries. Shell details share plain-data encoding; activation hints omit copyable commands for
  control-bearing or non-UTF-8 paths instead of turning display escapes into different operands.
- **Regression**: extend production CLI/child-process capture tests, retaining exact binary stdout,
  selected raw paths, verified plaintext removal, replacement protection and child exit 42. Keep
  warning-only save/sync success, nested error causes, ordinary quoting and profile idempotence.

## 2026-10-21 — Auxiliary review output shares the terminal boundary

- **Symptom**: migration headings/diff headers, generator failure labels, update relocation rows and
  appended trust notices still emitted raw controls after the main catalog/Plan views were fixed.
- **Fix**: encode human data at each final output boundary and reuse trust command guidance;
  keep original selectors for grouping, diff lookup, trust evaluation and mutation. Migration diffs
  preserve structural LF and display CR/TAB explicitly; they are not patch input.
- **Regression**: snapshot compatibility reports and real CLI migration, generator, update/status
  and blocked lifecycle checks retain JSON/candidate hashes, redaction, exit codes and file bytes.
  Candidate hashes bind the actual preserved LF/CRLF bytes; display copies alone normalize paired
  CRLF with a notice. Explicit artifacts retain inherited process I/O and their existing failure policy.

## 2026-10-21 — Global list output has independent labels and remediation

- **Symptom**: fixing targeted info/update did not encode global generator failures, detailed status
  labels, manual refresh commands or Sys receipt-change details. Preset-link/copy errors and Git
  preflight refusals also used different path presentation from successful notices.
- **Fix**: encode final display fields and measure escaped labels; share a local refresh-hint renderer
  across global views while preserving raw command generation, sorting and target selection. Reuse
  the existing plural-count helper for extraction receipts and encode only CLI-owned Git path fields.
- **Regression**: real CLI cases retain generator opt-in/redaction/nonzero failures, manual refresh
  selection, receipt bytes and source config; Git tests reject dirty/no-upstream/detached inputs before
  fetch and retain HEAD/payloads. Captured and inherited Git process output keeps its existing contract.

## 2026-10-21 — Failure paths need the same display boundary as success receipts

- **Symptom**: self-install, identity initialization/reads and preset export/extraction success rows
  encoded controls, but their error contexts could still split terminal lines or emit ESC.
- **Fix**: use the existing display encoder in error fields; keep native paths, original policy
  lookup, I/O causes, failure timing and administrator fallback classification intact. Never format
  identity-file contents into diagnostics or expand Shine's public phone-handoff responsibility.
- **Regression**: real CLI failures preserve existing files/config, self-copy refusal and rename-error
  staging cleanup; owner tests retain I/O error types, absent-file behavior and private-content
  non-disclosure. Link extraction tests retain dangling/parent/force rejection and untouched referents.
  Preset export still initializes empty bin/presets directories; early env failures do not.

## 2026-10-21 — Review each consumer of shared paths and backend diagnostics

- **Symptom**: phone setup receipts, age preflight errors, existing-project refusals, upgrade file
  errors and legacy-service cleanup diagnostics still emitted controls after adjacent output paths
  had been fixed. Fixing one renderer did not establish coverage of other consumers.
- **Fix**: apply the existing control encoder at the final human field; preserve copied TOML, native
  operands, typed I/O causes, backend validation, service cleanup order and upgrade rollback.
- **Regression**: an isolated fake phone plugin runs once and retains its public stub even if config
  saving fails; saved/manual TOML round-trips the original path. Age failures precede tool lookup,
  project refusal preserves ancestor config, and upgrade/cleanup failures retain retry state.

## 2026-10-21 — Redacted parser errors still need safe context fields

- **Evidence**: configuration, trust and migration readers omitted private contents but retained raw
  controls in file/key context. Directed-write refusals did the same, while a suggested delete for
  `TEAM KEY` split into two arguments and exited 2 in a real shell.
- **Fix**: encode human context fields and saved/deleted labels; keep raw operands and typed errors.
  Reuse native command argument/positional quoting, place options before a leading-hyphen key, and
  omit copyable commands for control-bearing keys. Do not validate storage keys as shell env names.
- **Coverage**: all config layers retain redaction and bytes; stale saves/commits still reject under
  their existing lock, migration refuses before cleanup, and invalid trust stores remain untouched.
  Native-shell deletion hints preserve exact special keys and leave the winning sidecar unchanged.
- **Test isolation**: embedded completion checks must not fall back to a user's real global or
  project configuration. An isolated empty project plus explicit temporary config root retains the
  embedded source mode and verifies that completion creates no runtime state.

## 2026-10-23 — Diff fallbacks and long-line reviews need complete display boundaries

- **Symptom**: missing Shell diff content exposed raw path controls; SSH enrollment silently
  truncated escaped diff lines, hiding changed source-path suffixes from approval prompts.
- **Fix**: encode missing-path notices and share character escaping between bounded SSH summaries
  and complete diff lines. Preserve structural LF, encode CR and retain the final newline.
- **Boundary**: keep request limits, local-TTY color policy, metadata trust acknowledgement, nonce
  consumption, confirmation and locked policy revalidation unchanged.
- **Regression**: snapshot/live missing-file inspection preserves files, receipts and trust;
  long-line review shows both suffixes, rejection preserves policy bytes, nonce reuse fails,
  and fresh approval stores the original unescaped source path.

## 2026-10-31 — Atuin setup prompts can hide behind bootstrap output capture

- **Symptom**: Ubuntu bootstrap appeared stuck at Atuin even though its binary was installed.
- **Cause**: the upstream setup script read `/dev/tty` for post-install setup while Shine buffered
  stdout/stderr. Inheriting stdin does not make a captured prompt visible; piping a script to `sh`
  does not disable its explicit terminal reads.
- **Fix**: pass `--non-interactive` to the built-in Atuin setup invocation. History import and account
  setup remain explicit user actions. Keep sequential execution, the 30-minute installer timeout,
  and stop-on-first-failure behavior.
- **Regression**: an isolated fake download exercises the actual preset through Bash, requiring the
  non-interactive argument and preserving download and installer failures without network access.

## 2026-10-31 — Rust presence does not establish shell PATH integration

- **Symptom**: Ubuntu bootstrap reported Rust already installed while Bash could not find `rustup`.
- **Cause**: detection also searches `~/.cargo/bin`, but the Ubuntu installer uses
  `--no-modify-path` and its item lacked a PATH integration. Detection does not modify the caller's
  environment. macOS and Windows already include Cargo in their base pre profiles.
- **Fix**: declare `$HOME/.cargo/bin` as an Ubuntu Rust pre-phase PATH integration for Bash/Zsh.
  Rerunning bootstrap for an existing Rust installation enables the integration and records it;
  the user must then start a new shell or load the environment in the current one.
- **Regression**: approved bootstrap with embedded presets and an existing Rust installation
  covers Ubuntu Bash/Zsh, macOS Zsh and Windows PowerShell profile content, preserves installation,
  and keeps reruns stable. Native Bash/Zsh checks load generated profiles twice and verify command
  discovery and a single Cargo PATH entry. Cross-platform profile inspection is not native Windows
  installer or PowerShell execution evidence.

## 2026-11-01 — Plain environment requirements should not expand an ordinary install review

- **Symptom**: `utils` used the concise install summary while `image-tools` showed the expanded
  Security Plan despite also delivering built-in commands for later execution.
- **Cause**: the summary accepted only filesystem requirements and the opaque-code marker;
  `image-tools` runtime environment mappings triggered the catch-all fallback.
- **Fix**: summarize plain environment requirements by sorted, deduplicated names. Keep secrets
  and unrelated capabilities in expanded review without changing Plan data or approval.
- **Coverage**: embedded-snapshot review and isolated install-handler output cover both categories;
  a secret requirement sharing a plain variable's name still triggers expanded review.

## 2026-10-31 — Verify the complete accepted terminal layout

- **Symptom**: removing warnings passed negative substring tests, but the default installation still
  printed the detailed plan instead of the accepted task summary.
- **Root cause**: tests checked omitted text without asserting the full output or the install handler's
  separate source banner.
- **Rule**: compare the complete approved layout, including surrounding output and confirmation;
  include color-enabled, redirected and `NO_COLOR` output so missing styles cannot pass plain-text
  assertions. Retain separate tests for exceptions and unchanged approval data.

## 2026-10-31 — Atuin post-install detection must precede shell activation

- **Symptom**: Ubuntu's Atuin installer exited successfully, but bootstrap reported the declared
  command missing and omitted Atuin from profile activation and receipts.
- **Cause**: the installer wrote `~/.atuin/bin/atuin`, outside the captured PATH and known command
  roots. Sourcing its env file in a later shell cannot update the running bootstrap process.
- **Fix**: append `~/.atuin/bin` to the shared planner/executor command roots, preserving existing
  lookup precedence and regular executable/symlink validation. Successful detection then enables
  the existing pre-phase env loader and post-phase guarded init; no success checks are bypassed.
- **Platform boundary**: built-in macOS uses Homebrew and Windows uses WinGet portable installation;
  their existing provider roots remain supported. This does not cover arbitrary custom install roots.
- **Regression**: an offline first-install fixture reproduces the original failure, then verifies
  detection, receipts, Bash/Zsh activation, repeated loading and rerun without reinstallation.
  Its unique detection alias prevents ambient Homebrew Atuin from masking the failure. Memory-host
  tests cover missing/non-executable files and newly installed Ubuntu/Homebrew/WinGet commands
  without refreshing the captured PATH.

## 2026-10-31 — Installer log limits interrupted package configuration

- **Symptom**: Ubuntu Yazi bootstrap failed with `process stdout exceeded configured limit`,
  leaving APT dependencies unpacked but unconfigured and ImageMagick requiring reinstallation.
- **Root cause**: the 64 KiB diagnostic retention budget also acted as a fatal process output
  limit, killing APT during an otherwise normal large dependency installation.
- **Fix**: Sys installers explicitly retain bounded stream tails while continuing to drain;
  truncation remains recorded in the diagnostic tail and actual exit status determines success. Detection and generator
  output keep their strict limits; timeout, cancellation and process-group cleanup remain intact.
- **Regression**: real installer scripts exceed the budget on either stream, finish a marker write,
  and preserve success/failure plus the final diagnostic; reader tests cover chunk and zero limits.
- **Rule**: distinguish a diagnostic retention budget from a protocol output limit. Do not kill
  mutating installers merely because their normal logs exceed the retained diagnostic window.

## 2026-11-01 — Release installer PATH hints target the login shell

- **Symptom**: the Unix installer printed a PATH assignment without a copyable persistence
  command, leaving users to locate and edit their shell configuration.
- **Rule**: `curl ... | sh` identifies the installer interpreter, not the user's shell. Label
  Bash/Zsh hints using `SHELL` and leave other shells to manual setup. Resolve Zsh's destination
  from exported `ZDOTDIR` at installation time, defaulting to HOME when absent or empty, and print
  the literal `.zshrc` path. Custom unexported `ZDOTDIR` requires manual configuration or exporting
  it before rerunning the installer; do not defer path selection or deduplication to pasted hints.
  Print commands without editing profiles automatically.
- **Coverage**: `python3 scripts/test-install-path-hints.py` runs the installer with a local
  archive and executes Bash/Zsh hints in temporary homes, checking literal special characters,
  preservation of existing config, repeated installation and exported/unexported `ZDOTDIR`.
  Fish must receive manual setup guidance
  without a generated command or automatic profile writes.


## 2026-11-01 — Ubuntu pnpm bootstrap cannot assume Corepack

- **Symptom**: pnpm bootstrap exited 127 on a fresh Ubuntu host at `corepack enable`.
- **Cause**: the preset required undeclared preinstalled Node/Corepack; installing another
  bootstrap item did not supply them, and recent Node distributions need not include Corepack.
- **Fix**: use the official standalone installer with explicit target PNPM_HOME and
  PNPM_NO_MODIFY_PATH=1. Shine retains shell integration ownership. Upstream versions without
  no-modify-path support fail rather than modifying startup files. Append the newer
  `~/.local/share/pnpm/bin` layout to shared command fallback roots, preserving lookup precedence.
- **Regression**: offline script fixtures retain download/installer failures and enforce the
  target home/no-shell-write options. Approved first-install fixtures verify immediate detection,
  receipts, Bash/Zsh activation and repeat runs; a successful script without a binary still fails.


## 2026-11-01 — Version probes can stop on controlling-terminal access

- **Symptom**: Sys bootstrap waited indefinitely for `yazi --version`, although the same command
  returned immediately from an interactive shell.
- **Cause**: Yazi opened `/dev/tty` and set terminal attributes even during version output. The
  bounded child had a separate background process group but retained the controlling terminal,
  allowing job control to stop it. Optional version probes had output limits but no timeout.
- **Fix**: impose a 3-second probe timeout and explicitly create a new Unix session, without a
  preceding `setpgid`. Keep group cleanup and executable-path fallback on probe failure; installers
  retain foreground terminal handoff and their existing timeout.
- **Regression**: an isolated PTY executes a probe that accesses `/dev/tty`; a stalled real process
  verifies timeout fallback. PTY tests must verify access to their own controlling terminal before
  testing isolation, because a sandbox denial can otherwise make broken isolation appear correct.

## 2026-11-01 — Installer rendering must survive terminal modes and empty fragments

- **Symptoms**: apt logs drifted diagonally; Cargo occasionally appended `Compiling` after a
  padded `Building` row. Captured child and CLI writes confirmed two independent failures.
- **Causes**: apt temporarily disables terminal output processing through inherited stdin, so LF
  alone no longer returns to column zero. Separately, a timed control-only partial fragment
  cleared the pending CR replacement flag before the next visible Cargo status arrived.
- **Fix**: explicitly use CRLF for terminal log rows (including dumb/narrow terminals), retain LF
  for redirected output, and preserve replacement across invisible partial fragments until visible
  text or line completion consumes it. Do not forward child cursor/erase commands.
- **Coverage**: replay fragmented Cargo erase/style sequences, preserve control-only EOF commits,
  and exercise completed rows on an isolated Unix PTY with output processing disabled.

## 2026-11-01 — Installer indentation is display whitespace

- **Symptom**: Starship shell setup examples displayed a literal `\t` before each command.
- **Cause**: the installer text renderer encoded horizontal tabs like other control characters.
- **Fix**: render real tabs as four spaces only in installer text. Preserve literal backslash
  sequences and keep terminal commands filtered; captured process output remains unchanged.
- **Coverage**: assert the reported Xonsh example, consecutive tabs, literal escapes, other
  controls and discarded control strings, plus fragmented tagged output with and without colors
  on interactive, append-only terminal and redirected surfaces.

## 2026-11-01 — Prefer Yazi's official Ubuntu binary repository

- **Problem**: the Ubuntu Yazi preset bootstrapped Rust and compiled both crates, although
  upstream now provides signed stable APT binaries for amd64 and arm64. A reported installation
  failure lacked retained Cargo diagnostics, so its exact cause is not established.
- **Fix**: configure the official stable source and install Yazi with the existing preview/runtime
  dependencies. Download the key fully before replacing it, install it with APT-readable mode,
  and stop on any index refresh failure. Existing detection, approval and shell integration stay
  unchanged; an existing Cargo installation is not automatically migrated or removed.
- **Coverage**: execute the embedded script with offline command fixtures for repeat runs,
  restrictive umask, download/key/source/update/install failures and temporary-key cleanup.
- **Source**: [Yazi installation](https://yazi-rs.github.io/docs/installation/#debian-and-ubuntu).

## 2026-11-14 — Bootstrap approval must observe the actual profile destinations

- **Symptom**: the Arch regression could change the other shell's startup file after review and
  still reach administrator authorization.
- **Cause**: bootstrap captured only `context.shell_config_paths`, although Bash/Zsh switching
  also removes the old loader from the other startup file. Composed profile observations used
  `<os>.pre/post.sh` instead of the actual `<os>-sys.pre/post.sh` names and omitted merge inputs.
- **Fix**: observe the same OS-specific startup-file set used by profile mutation and detach,
  plus the actual active/base/new/merge paths for both phases. Preserve existing Ubuntu loader bytes.
- **Regression**: changing either startup file or a generated profile input invalidates the
  reviewed Arch request before commands or writes; existing platform profile tests remain in place.
  A startup file without an owned loader must remain byte-identical on removal: trimming its
  whitespace creates a spurious profile action with no distinct owned-block identities.

## 2026-11-14 — Frozen-clock profile switching exposes real recovery boundaries

- **Symptom**: re-enabling an existing integration after a Bash/Zsh switch failed when receipt
  timestamps matched. Advancing the fixture clock made the original Arch test pass incorrectly.
- **Fix**: retain an exact unchanged receipt only for typed profile reconciliation and rely on the
  positive journal commit marker. Receipt/marker-write failures roll back; cleanup interruption
  after commit preserves desired blocks and tolerates already-removed rollback files (ADR 0168).
- **Regression**: frozen-clock Arch/Ubuntu execution, interruption at each boundary, preserved
  user edits and fail-closed receipt/owned-block/rollback conflicts. Plan tests separately assert
  removal of pending profile artifacts and force-only backup write permission.

## 2026-11-14 — Explain pacman prerequisites before package download failures

- **Symptom**: Arch bootstrap failed downloading an old dependency with HTTP 404 from many mirrors;
  the local sync database still referenced a version replaced in the repositories.
- **Rule**: show the existing-database/full-update prerequisite during native pacman review and
  preview, retain original error output, and describe 404 causes conditionally. Database age and
  localized error text cannot prove a safe system state or authorize repairs.
- **Boundary**: continue using fixed install-only argv, existing approval, typed timeout and
  fail-stop behavior. Do not refresh databases, upgrade the system or retry automatically.
- **Review**: scope the no-upgrade promise to native pacman when scripts can be selected alongside
  it. Add download advice only for nonzero process exit codes, not signal termination; retain the
  original failure and logs even if a 404 appeared before interruption.

## 2026-11-14 — Distinguish observed download errors from possible causes

- **Symptom**: pacman failure output already showed HTTP 404, but generic advice still said “If”;
  unrelated lock/signature failures received the same upgrade suggestion.
- **Rule**: match a complete known package-download diagnostic and exact status in stderr, then
  state the observed 404 directly. Keep causes uncertain; unknown formats retain the original
  failure. Never use a bare substring, concatenate streams or change success/approval semantics.
- **Regression**: real-shaped download errors, curl wording variants, misleading package/host
  names, other statuses, truncated output, successful fallback and Ubuntu APT isolation.
- **Review**: native colored error prefixes must remain recognizable without rewriting raw logs.
  An earlier mirror 404 followed by a signature/file-conflict transaction failure must not suggest
  system maintenance; require a subsequent retrieval-failure summary before adding download advice.

## 2026-11-14 — Installer PATH availability does not establish Bash startup integration

- **Symptom**: the printed installer hint populated `.bashrc` and `.bash_profile` with PATH
  assignments, so login Bash found Shine but never loaded bootstrap aliases from `.bashrc`.
- **Fix**: when the installer observes that a Bash login file needs creating, include an interactive-only
  `.bashrc` source statement. Preserve existing login logic; no legacy migration is needed for
  this unreleased behavior. Installation itself still only prints configuration instructions.
- **Regression**: real Bash in temporary homes verifies login aliases, non-interactive isolation,
  repeated installation and Ubuntu's existing `.profile` chain without double loading.


## 2026-11-14 — Linux release builds need an explicit glibc baseline

- **Symptom**: a successfully installed preview failed before CLI startup on Ubuntu 22.04
  (glibc 2.35), requiring GLIBC_2.38 and GLIBC_2.39.
- **Cause**: GNU release binaries linked against the moving `ubuntu-latest` userspace. Rust's
  target support does not constrain native dependency headers or the final linker's libc.
- **Rule**: build both GNU Linux targets in Ubuntu 22.04 userspace, reject newer version
  requirements (including weak references), and execute the extracted archive against that
  baseline before upload. Keep cache keys separate from the former newer-libc builds.
- **Coverage**: `scripts/test-linux-glibc.py` checks ABI admission boundaries; the shared
  packaging workflow checks real ELF requirements and runs version/help/schema probes, using
  QEMU and the matching cross sysroot for aarch64.


## 2026-11-14 — Source-only validation builds need complete version provenance

- **Symptom**: a working validation binary printed only `shine 2.10.0-preview`.
- **Cause**: the source copy omitted `.git` and provided `SHINE_GIT_SHA` without
  `SHINE_GIT_DATE`; the existing formatter omits the whole suffix when either is missing.
- **Rule**: capture SHA and commit date from the source checkout, pass both to copied-source
  builds, and check the actual executable's output against them. After amending the source
  commit, rebuild with the new SHA before delivering validation packages.
- **Coverage**: `scripts/test-release-version.py` rejects missing or incorrect provenance;
  the shared packaging workflow checks version output before uploading runnable artifacts.


## 2026-11-14 — Container checkout trust must cover later workflow steps

- **Symptom**: both Linux package jobs failed at `git rev-parse HEAD` with dubious ownership,
  before Cargo ran. Non-container macOS/Windows packages succeeded.
- **Cause**: checkout configured `safe.directory` in its temporary global config, which was
  removed after checkout. The container user differed from the mounted workspace owner.
- **Rule**: explicitly trust only the checked-out workspace in the Linux job's Git config;
  never use `safe.directory=*`. Source-only builds cannot validate this runner boundary.
- **Regression**: `scripts/test-release-version.py` simulates a different owner, executes the
  actual workflow trust command, verifies commit/date access, and keeps other repositories denied.

## 2026-11-16 — Independent Sys refresh must retain exact OS and mutation outcomes

- **Symptom**: Arch profile consent queried Ubuntu item metadata; explicit Arch base grants could
  be listed as missing on another platform. A pending journal also produced a fictitious
  `sys/profile` code target, hiding recovery guidance behind an item lookup error.
- **Rule**: use the operation's captured OS for Sys item consent and the CLI's detected OS for
  enrollment. Profile identities carry their own OS. Recovery-only blockers deliver no code.
- **Symptom**: removing only the other Linux shell's loader returned `Skipped` because the shared
  reconciler discarded the removal result. Combine both startup-file mutation results.
- **Coverage**: approved init tests cover real pending journals, Arch consent, loader-only removal,
  partial-write retries without new state, and merge/force behavior; CLI tests inspect explicit
  cross-platform profile grants. Keep native PowerShell validation separate from virtual hosts.
- **Privacy**: force-profile backups and merge artifacts must inherit the active profile's
  permissions before any copied bytes are written. Prepare a mode-preserving Unix destination before writing and use the
  existing profile-like write for Windows ACLs; an ordinary new-file atomic write uses defaults.

- **Windows publication**: the Shell recovery `write_profile_like` operation publishes a new
  destination when copying from another file. Sys `.new`/`.merge` retries require replacement;
  use an explicit replacement entry that shares ACL staging, without loosening recovery's
  create-only publication. Force reconciliation rejects non-regular paths and propagates read
  errors instead of treating them as missing, including EOL-equivalent symlinks that need no backup.

- **Native Windows finding**: ordinary atomic replacement preserved file bytes but replaced a
  protected active-profile DACL with inherited permissions. Existing active/base and startup files
  must use same-path profile-like replacement; new files still use ordinary creation. Native tests
  exercise repeated conflict artifacts, force/clean updates, ACLs, named streams and failed
  publication, while keeping the recovery interface's create-only rule independent.

## Lifecycle control files and previews

- A receipt hash can match a control file that cleanup will later remove. Reserve control
  paths before any receipt exists, including persistent locks whose identity must survive
  atomic renames. Test recovery with a matching hash from an older journal.
- A diagnostic allowlist let App previews report blocked steps as installable. Decide from
  the step action and reuse approval diagnostics for the explanation. Compare preview and
  apply on the same unchanged filesystem.
- A missing rollback path can become a directory during the same install. Compare ancestors
  and descendants before the first write, in both declaration orders.

## Channel switches across a major release

- Explicit stable selection bypasses the usual newer-version comparison. Check the stable
  version before downloading and the staged version on both channels before replacement.
  Keep a same-major reinstall as the positive control.
- A Preview built from an RC prints `X.Y.Z-rc.N.preview`. Identify the final prerelease
  component when displaying the previous channel. Require the exact expected version at
  packaging time, since the RC and Preview can share a commit and date.
- At the 3.0 RC bump, a test expecting a mandatory patch update ran the command instead.
  The stable update cache ignores prerelease versions. Seed offline fixtures with a known
  older stable version. For the patch gate, increment the patch and clear the prerelease
  suffix so the cache still triggers the gate during RC builds.

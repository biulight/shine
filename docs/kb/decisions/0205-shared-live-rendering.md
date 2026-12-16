# 0205 — Share one Live rendering boundary

**Status** Proposed for Shine 3.0 stage 4.5 (F20)

## Decision

Use the same preparation for Native, historical render-only calls and
[transformed Live Bun](0102-single-process-live-bun-launch.md). Acquire the Shell
lifecycle lock and then the existing privileged operation lock. Reject pending
[Shell recovery](0067-transactional-shell-rendered-file-removal.md) before rendering.
Recheck user configuration, including missing Env files, overlay selection and root
identities. Fail a stale invocation and let the next one start with fresh inputs.

Require a unique transformed Live command and use the current receipt under lock.
The preset root may differ from the caller's selection. Verify its recorded
`shell/<category>/<source>` tail against the bounded rendered path. Commands sharing
one output must agree on its source and transforms. Read the live source under lock.
No new approval, trust grant, project scan or second preset capture occurs there.

## Consumer checks before delivery

An untransformed command retains a potential output path but reads the source directly.
For publication, count receipts with transforms and resolve potential aliases. Preserve
the separate removal checks. An unselected consumer vetoes replacement, and a switch
to an incompatible mode, source or transform is blocked even for identical bytes.
A legacy launcher can outlive both its receipt and its catalog entry. Check the
installation's bin directory one level deep for unrecorded links and marked shims.
Cache the candidate list only within one planning or publication check. Read at
most 128 KiB per unrecorded regular file on native hosts, enough for the marker
and extended Windows path. A matching launcher can veto a conflicting write.
It does not authorize removal or overwrite.

For each desired output, compare the source and ordered transform list of every
selected consumer, including commands already current. Equal bytes alone can hide
different transformations that diverge when a user value changes.

Bind consumer receipts to the plan. Upgrade selected commands connected by a shared
rendering in one existing Shell transaction, retaining command-scoped receipt updates.
Do not add uninstalled commands to the group. Recheck the manifest and shared delivery
under the operation lock before publishing any transaction resource. Keep the final
manifest comparison and journal commit checks as well.

## Invocation-time publication

Stage the replacement with the source mode on Unix. Keep first publication exclusive.
For identical bytes, repair mode drift through guarded in-place access and otherwise
leave the file alone. Report failures even if a replacement is already visible.

Drop both locks before loading declared project values, decrypting or waiting for Bun.
A later failure cannot undo a successful publication. Another invocation can refresh
the same script before the first child opens it. The file is shared across projects
and its contents depend on user inputs. Only declared process values vary by project.

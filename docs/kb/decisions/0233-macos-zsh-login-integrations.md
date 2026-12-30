# 0233 — Optional login integrations for macOS Zsh

Amends [Sys composition](0027-sys-bootstrap-providers-and-profile-composition.md) and
[Sys initialization](0172-independent-sys-init.md).

## Decision

A Sys v2 item in `sys/macos` may declare `phase = "login"` with `shells = ["zsh"]`.
A login shell reads `~/.zprofile` even when non-interactive. Keep interactive settings in
`pre` and `post` in `~/.zshrc`. Only enabled items contribute to the login phase.
There is no login base template or new trust grant.

The macOS Homebrew installer prints setup instructions. A detected installation skips that
installer altogether. Both paths need the same initialization, so the item declares one
guarded fragment in login and pre. The pre fallback covers standalone interactive shells.
Personal login commands run first. A populated `HOMEBREW_PREFIX` takes precedence. The
fragment invokes only the two default absolute brew paths and requests Zsh output. Homebrew
can omit all output when its bin and sbin already lead PATH, so only the child receives a
system-first PATH. Keep inherited search order between the two prefixes in the base profile.

## Ownership and compatibility

Append an exact Sys login loader at the end of `~/.zprofile`. Planning binds that file and
the applicable generated files to approval. A conflicting merge cannot attach a previously
inactive script. On last disable, detach the loader and retain the inactive script and merge
base. This preserves user edits and lets [toggle recovery](0178-sys-profile-rollback-progress.md)
restore a functioning loader. Reconcile those files on reactivation. Generated files and
bootstrap/init delivery retain their existing non-transactional boundary. Final self-uninstall
includes the exact login loader in account cleanup.

A linked `~/.zprofile` cannot prove detachment. Check the recorded login sections against
the current owner's enabled receipts without reading the link target. Refuse to record
a disable or transfer ownership while an active section could still run. If the previous
owner's manifest is missing, require a regular startup file before taking over retained
login sections. A confirmed disable leaves unrelated links alone.

Recomposition after a partial bootstrap may need fewer startup files than planned. Check
the final destinations against the approved write permissions before publishing phases.
A loader that appears during installation cannot grant a new write permission.

Login insertion uses only a required line ending. Rollback after personal edits must
preserve every blank line beside the loader.

The public Rust phase enum gains `Login` and `SYS_PROFILE_PHASES` has three entries. Existing
pre/post presets retain their routing. Older binaries reject manifests using login and cannot
recognize the new marker. Finish interrupted operations with the writing version before a
downgrade. Legacy unordered journal identities still use only the original phases.

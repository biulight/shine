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
the applicable generated files to approval. [ADR 0234](0234-macos-login-profile-owner.md)
binds all three phases to the same runtime. Remove obsolete generated files after
detaching the loader and committing any toggle journal. Reject unsafe startup paths.
Keep final bootstrap destinations within the reviewed permissions even on partial success.

Login insertion uses only a required line ending. Rollback after personal edits must
preserve every blank line beside the loader.

The public Rust phase enum gains `Login` and `SYS_PROFILE_PHASES` has three entries. Existing
pre/post presets retain their routing. Older binaries reject manifests using login and cannot
recognize the new marker. Finish interrupted operations with the writing version before a
downgrade. Legacy unordered journal identities still use only the original phases.

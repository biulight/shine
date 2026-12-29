# 0188 — Bind runtime overrides before changing directories

**Status** Accepted for Shine 3.0 stage 1. Identity migration applies in stages 3 and 5.

[ADR 0197](0197-source-selection-and-interrupted-rebinds.md) updates base source precedence for 3.0.

## Decision

Resolve `--config-dir` ahead of `SHINE_CONFIG_DIR`, and resolve `SHINE_PRESETS` independently.
Anchor nonblank overrides to the invocation directory before starting Tokio or providing
dynamic completions. Export absolute paths without following symlinks or requiring existing
directories. A child can explicitly override them. Its cwd still selects its project.
Reject unrepresentable overrides, including a home used by `~`. Dynamic completion must
retain native operands through parsing so invalid paths cannot expose fallback candidates.

Keep [source precedence](0005-config-discovery-priority-chain.md) during the transition.
Exporting an implicit default as `SHINE_CONFIG_DIR` would turn an Embedded cache into an
external source. Even the same physical directory may hold both user files and released
presets. Defer source changes until stage 3 can protect ambiguous files and verify ownership.

For [Git pulls](0007-explicit-safe-git-pull.md), an implicit state-local source must itself
be a worktree root. Skip aliases of the enclosing repository and symlinked Git metadata.
A Git file can borrow a different checkout's HEAD and index while reporting the expected
root. Require a matching worktree backlink or local `core.worktree` in that case.
An explicit source or manual overlay may intentionally select a repository subtree.
The managed overlay keeps its [separate checks](0010-git-managed-overlay.md).

## Identity migration contract

Resolve user `age_identity` and `age_identities` relative to the selected runtime after
home expansion. Keep explicit CLI file operands relative to the caller. Do not probe the
caller’s directory for alternative keys.

Before first use of an unconfirmed legacy relative identity, show the resolved user paths
and require explicit confirmation before invoking any backend. Apply the same rule when
removing a project override changes the selected identities or equivalence is unknown.
An interactive confirmation covers that invocation only. Unattended use and automatic
proxies stop until the user makes the selection explicit, for example by setting absolute
user paths and removing the obsolete override. Preserve the original files during reads.

# 0010 — shine-managed Git overlay is a depth-1 force-mirror

- **Status** Accepted. [ADR 0196](0196-implicit-code-and-managed-overlay-trust.md) supersedes the relinking sequence.
- **Evidence**: `cli/src/config/mod.rs` (`presets_overlay_git`, `managed_overlay_dir`,
  `overlay_git_source`, `active_presets_overlay_dir`), `cli/src/git_pull.rs`
  (`sync_managed_overlay`), `cli/src/preset_commands.rs` (`shine preset overlay link --git`)

## Context

An overlay could already be a Git checkout, but every machine had to `git clone` it somewhere and
then `shine preset overlay link <path>` that path. For a user who maintains the overlay on one machine and
only *consumes* it elsewhere, that manual clone/link step on each device is pure friction, and a
full-history clone wastes disk on devices that never need the history. See ADR 0007 for how manual
overlay/preset checkouts are fast-forward-pulled.

## Decision

Add `presets_overlay_git` (+ optional `presets_overlay_git_branch`) to `config.toml`. When set (and
no manual `presets_overlay_dir` is configured), shine owns the checkout at `<shine_dir>/overlay`
(so it follows `SHINE_CONFIG_DIR`). `shine preset pull` clones it `--depth 1` on first use, then
**force-mirrors** it to the configured URL and branch on every subsequent run: fetch depth 1
directly from that URL (remote `HEAD` when no branch is specified), update `origin` after a successful
fetch, then `git reset --hard FETCH_HEAD` and `git clean -ffdx`. Before fetch and destructive
synchronization, require a standalone, non-linked checkout with worktree and metadata roots exactly
at the managed directory and its `.git` directory; inherited repository selectors cannot redirect
Git. Cleaning includes untracked/ignored files and nested repositories even for an unchanged HEAD.
Manual and Git links are mutually exclusive. For a changed mirror binding, follow the
[replacement protocol](0196-implicit-code-and-managed-overlay-trust.md) and
[interrupted switch recovery](0197-source-selection-and-interrupted-rebinds.md).

In 2.x, Git links required leaving the project first. In 3.0,
[source management](0198-project-execution-fields.md) edits the user's selection even
inside a project. A project can neither select a manual overlay nor redirect the mirror.

Force-mirror (not fast-forward) was chosen deliberately: the managed checkout is a read-only mirror
of an overlay maintained elsewhere, so it should always equal the remote — even when the maintainer
rebases, amends, or force-pushes — with no merge conflicts to resolve on consumer devices. This
matches the request's "只拉取最新的，无需关注 git 历史" intent.

Env precedence and mutation semantics are defined by [ADR 0109](0109-env-baseline-and-directed-writes.md):
overlay values now provide a baseline below explicit local/project configuration. Env commands
reject writes to this mirror. The force-mirror synchronization decision remains unchanged.

## Consequences

- Consumer devices need only the URL (in `config.toml` or via `overlay link --git`); no manual
  `git clone`, and `--depth 1` keeps storage minimal.
- Local edits to the managed checkout are discarded on the next pull. Users who want to *edit* the
  overlay use the manual `overlay link <path>` mode against their own working clone instead.
- A failed fetch leaves the working tree intact. A failed first clone does not publish
  a partial checkout. In 3.0, consuming managed Env or code also requires a verified
  binding. A failed switch cannot authorize the old checkout under a new selector.
- The managed overlay is excluded from the fast-forward pull path (`configured_targets`); only
  manual `presets_overlay_dir` checkouts go through `git pull --ff-only` (ADR 0007).

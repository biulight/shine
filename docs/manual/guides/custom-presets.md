---
title: Customize presets with overlays
sidebar_position: 4
---

# Customize presets with overlays

Use an **overlay** when you want to tweak a few built-in files (such as Surge or Clash rules) while
keeping the rest of the built-in presets up to date. Use an external `presets_dir` when you want to
maintain a complete preset collection of your own.

To build new App, Shell, or Sys presets from scratch, validate metadata, or package presets for
distribution, see [Author and publish presets](./author-presets.md) and the
[Preset authoring schema](../reference/preset-configuration.md).

An overlay overrides matching relative paths and inherits everything else from its base source. A
full external `presets_dir` supplies all App and Shell categories; missing files are not filled in
from built-ins.

Check `Preset Source` and `Presets Overlay` in `shine list` output to confirm which files Shine is
using. Replace example paths and `<PATH>` with your own directory; quote paths containing spaces.

If Shine warns that the default `$SHINE_CONFIG_DIR/presets/` may contain an old cache,
check the files first. Set `SHINE_PRESETS` to the source root you intend to use for both
review and installation. Grants for an explicitly selected directory do not carry over
to implicit App or Shell code, even at the same path.

## Override selected files with an overlay {#override-selected-files-with-an-overlay}

To customize a built-in category, create an overlay directory, copy the category, and link it.
For example, start with Surge:

```bash
mkdir -p ~/dotfiles/shine-overlay
cd ~/dotfiles/shine-overlay
shine preset copy app/surge
shine preset overlay link .
shine preset overlay info
```

Edit the files under `app/surge/` and delete copied files you do not customize so they continue to
come from the base source. Follow [Surge setup](../built-in-presets/surge.md) to apply the configuration.
Overlays can also add new categories.

`preset copy` accepts complete `app/<name>`, `shell/<name>`, or `sys/<name>` categories. Existing
files are overwritten only with `--force`.

When you want to stop using this overlay:

```bash
shine preset overlay unlink
```

Unlink removes the user setting and keeps the source files. The managed mirror directory
remains reserved. For development trust, keep the Git overlay linked or use a separate
checkout. Selecting a detached mirror through `SHINE_PRESETS` cannot grant development trust.

### Mirror an overlay from Git {#mirror-an-overlay-from-git}

To share a read-only overlay across devices, run these commands on each device.
They change the user configuration even when run inside a project.

```bash
shine preset overlay link --git https://example.com/team/shine-overlay.git --branch main
shine preset pull
shine preset overlay info
```

Treat the managed mirror as read-only: pulling replaces its contents, including local edits and
extra files. Edit and push changes from a separate checkout, then run `shine preset pull` on each
device. Use a manually linked overlay if you need to keep local edits. Without `--branch`, Shine
follows the remote's default branch. If Shine reports an unexpected directory at the mirror path,
move it aside before retrying.

To change repositories or branches, repeat `shine preset overlay link --git` with the new
selection. If an installed command points directly into the mirror, uninstall that command
first and reinstall it after switching. Shine keeps the previous checkout at the path it
prints. Check it for local files before deleting it.

If Shine reports an interrupted switch, run `shine preset pull` on its own in the same
configuration directory. This invocation only recovers the selection saved in your user configuration.
Check `shine preset overlay info` and the preserved copy before running the command again
to synchronize. If recovery reports a conflict, keep the mirror and its sibling directories
intact for inspection.

If Shine cannot verify the checkout, confirm the selection with `shine preset overlay info`,
then run `shine preset pull`. This also applies when Shine cannot load the mirror’s
`shine.env.toml` because the checkout is unverified. Review affected grants
with `shine trust inspect <TARGET>` before authorizing the new source.

## Export the complete preset collection {#export-the-complete-preset-collection}

To maintain a full standalone collection, link a directory and export all presets into it
(`shine preset export` writes into the linked directory when no target directory is passed):

```bash
shine preset link ~/dotfiles/shine-presets --create
shine preset export
```

Export includes built-in presets plus overrides and additions from the active overlay (files found
only in an external base directory are excluded; `preset copy` always extracts the original built-in
category). Without `--force`, existing regular files are preserved.

<details>
<summary>Export and copy safety rules (symlinks and collisions)</summary>

- Use regular files for overrides. Export skips symbolic links inside the overlay and keeps any matching built-in file.
- Both `preset copy` and `preset export` reject linked or special output files and linked subdirectories, including with `--force`. Choose an ordinary directory tree for the output.
- Choose a different export directory if any file would overwrite an overlay source or land in the reserved mirror. Even with `--force`, exporting to the mirror’s parent stops if the export includes an `overlay/` subtree.
- If two overlay filenames collide on the destination filesystem, rename one or choose a destination that distinguishes their names.

</details>

After linking an external directory, `install`, `list`, and `update` read from it. If you move
a linked source or overlay, restore it or link its new location before installing or upgrading.

You can also try a preset directory for a single command without saving it to user settings:

```bash
SHINE_PRESETS=~/dotfiles/shine-presets shine list --available
```

To stop using the external collection, run `shine preset unlink`. This removes the source setting,
not its files or installed presets. `SHINE_CONFIG_DIR` and `SHINE_PRESETS` may still select another
source; check `Preset Source` afterward.

### Choose how external shell presets are deployed {#choose-how-external-shell-presets-are-deployed}

External Shell presets use **snapshot** mode by default: installed commands keep using the
reviewed copy until you update them. After editing the source, run `shine update` to inspect changes
and `shine upgrade` to apply them.

For preset development, explicitly enable **live** mode when linking the source:

```bash
shine preset link ~/dotfiles/shine-presets --live
```

Once installed in live mode, Shell and Bun source edits take effect on the next invocation.
Changes to `target`, `runtime`, `transforms`, or `env` still require `shine upgrade`.

Live templates use user values to refresh the shared script on each invocation. For values that
vary by project, declare Bun `env` inputs and read them from the process environment. A failed
template substitution stops the command and keeps the previous script. If decryption or startup
fails after rendering, fix that error and retry. Shine keeps the refreshed script, which another
invocation may update again.

If Shine blocks a change because another command uses the same rendered script, review
the installed commands together with `shine upgrade shell/<CATEGORY>`. Retry the installation
after resolving any conflicting deployment modes or sources. Commands that render the same
source must apply the same transforms in the same order. Use separate source files if they
need different transformations.

To return to snapshot mode while keeping the same source, run
`shine preset link ~/dotfiles/shine-presets` without `--live`. After switching either way, run
`shine update shell/<CATEGORY>` and `shine upgrade shell/<CATEGORY>` for each installed category
you want to switch. Linking alone does not change already installed commands.

Live mode requires [development trust](#authorize-external-code), which also authorizes future code
changes. If you move a linked source, link the new path and run `shine update`; apply any reported
changes with `shine upgrade`.

## Pull Git-managed sources

For an external preset directory or manually linked overlay in Git, choose one pull operation:

| Operation | Command |
| --- | --- |
| Pull preset sources only | `shine preset pull` |
| Pull, then check for updates | `shine update --pull` |
| Pull, then apply configuration updates | `shine upgrade --pull` |

Git must be available in `PATH`. Commit or set aside your edits before pulling. After pulling,
`update` and `upgrade` reload user settings and the selected overlay's environment.

If Shine uses `$SHINE_CONFIG_DIR/presets/` by default, it pulls that directory only when it
can verify that the directory has its own Git worktree. Shine skips the enclosing repository
and can still update a separate overlay.
An explicitly selected preset source or manual overlay can be a repository subdirectory.
In that case the pull updates the whole repository.

Every repository processed must meet these conditions before any pull begins:

- the worktree has no tracked or untracked changes;
- `HEAD` is on a branch, not detached;
- the current branch has an upstream.

These sources use `git pull --ff-only`. Shine never stashes, rebases, resets, or resolves conflicts.
Resolve reported worktree or branch problems yourself before retrying. These restrictions do not
apply to an overlay managed with `--git`, where pulling replaces the local mirror.

## Authorize external code {#authorize-external-code}

External preset and overlay scripts run with your account's permissions without sandbox isolation.
For an interactive installation or update, review the operation plan and confirm the listed code.
This authorizes only that operation and the reviewed content, including Shell commands installed
for later use. Changes after review require a new approval. `--yes` cannot provide this consent;
automation needs a matching trust grant already in place.

For persistent authorization, inspect the target, then choose the scope you need:

| Operation | Command |
| --- | --- |
| Inspect code and required access | `shine trust inspect <TARGET>` |
| Trust the reviewed version | `shine trust grant <TARGET>` |
| Also trust future code changes | `shine trust grant <TARGET> --development` |
| List grants | `shine trust list` |
| Revoke a grant | `shine trust revoke <TARGET>` |

Targets are `app/<CATEGORY>`, `shell/<CATEGORY>/<COMMAND>`, `sys/<ITEM>`, or
`sys/profile/<os>` for shared system startup configuration (`macos`, `ubuntu`, `arch`, `windows`).
`preset` selects all executable targets in the active presets; `shine trust revoke preset` clears all stored preset grants.

Snapshot trust requires renewed review when category files, metadata, source layers, or executable
permissions change. It does not verify external dependencies, interpreters, tools, or downloads.
Development trust also accepts future code changes from the selected local source. A source move,
new target, or new capability requires another grant. For a managed Git overlay, development
trust follows updates to the selected URL and branch. Changing either requires a fresh review
for code using that overlay. Use development trust only if you accept that scope.
Shell live mode requires it. Choose snapshot mode if you want to review each update.

Explicit `info`/`update --run-generators` also requires persistent trust. For one-operation
generator approval, use interactive `shine app refresh`. If an old grant is marked as needing
review, inspect the target and grant it again.

AI-generated code needs your review too. Development trust on an AI-writable directory also
authorizes future AI edits for the covered targets.

## Write your own presets

Ready to create a new App, Shell, or Sys category, declare capabilities, or package presets for
sharing? Continue to [Author and publish presets](./author-presets.md).

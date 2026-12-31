---
title: Initialize and manage a system
sidebar_position: 1
---

# Initialize and manage a system

Use system presets to install selected development tools on macOS, Ubuntu, Arch Linux, or Windows
and enable their shell integration. Shine can also manage system settings such as private DNS separately.
Ongoing software updates remain the responsibility of the package manager or upstream tool.

## Check available software {#inspect-before-applying}

Skip Sys if you do not need system presets. Start with `shine sys list` and
`shine sys info fzf`. **Installed** is a live presence check. `Unknown` means Shine could
not verify the software. **Enabled** describes your saved integration choice or a managed
setting's receipt. For example, **Enabled** can say **Yes** while **Resource missing**
means the DNS resource is absent. The Shell summary checks shared startup
entries and generated scripts separately. `--all` adds other systems for browsing only.

Use `shine sys info fzf --diff` to check one item. For shared startup changes, use
`shine update --diff`. These checks never apply changes. Private file contents and
changes that cannot be safely displayed are summarized. If a preset is missing, restore
it to verify the saved entry.

## Choose and install tools {#select-interactively-or-apply-a-profile}

Choose one method:

| Goal | Command |
| --- | --- |
| Choose items interactively | `shine sys bootstrap` |
| Install only fzf | `shine sys bootstrap fzf` |
| Install Neovim, then fzf | `shine sys bootstrap neovim fzf` |
| Use a named selection | `shine sys bootstrap --preset <PROFILE>` |

Review the changes, permissions and recovery limits before approving. Use `--verbose` for
details. Review external scripts first because they run with your permissions without a sandbox.

Follow any installer prompts and wait for the operation to finish. Items run in order, and Shine
stops at the first failure or timeout. Each installer has a 30-minute limit. Use Shine's final
result to confirm success, rather than a success message within an installer's log.

For scripts, see [system command options](../reference/commands.md#system-presets), including
`--yes` and the authorization required for external code.

Software without shell integration leaves startup files alone. An installed or detected tool
with integration enables it automatically. If delivery fails after Shine saves your choice,
fix the reported problem and run `shine sys refresh`. You can keep the installed software.

The default selection matches the current shell. Explicit IDs and `--item` bypass that filter.
Check [installation methods](../built-in-presets/system-bootstrap.md#installation-methods)
and [post-install notes](../built-in-presets/system-bootstrap.md#post-install-notes).

## Arch Linux preparation {#arch-linux-preparation}

For the built-in Arch selection and required full system update, follow
[Arch Linux preparation](../built-in-presets/system-bootstrap.md#arch-linux-preparation).

## Manage individual tools {#manage-shell-integration-state}

`shine sys disable fzf` stops the integration and keeps fzf. Use `shine sys enable fzf`
to turn it back on. A tool without integration needs neither command.

## Manage system settings {#managed-system-items}

After [configuring private DNS](../built-in-presets/split-dns.md), run `shine sys enable split-dns`.
Run `shine sys disable split-dns` to undo the managed setting. Review the plan before authorizing changes.

### Retire a legacy Sys file {#legacy-sys-files}

Shine 3.0 removed `managed-file`. Remove old declarations from external presets or overlays.
For continued file delivery, use an [App preset](./app-presets.md). Shine leaves existing
files and records in place. Check the recorded path, backup and removal status with `shine sys info <ITEM>`.

- If the file matches the record, use `shine sys disable <ITEM>` to remove it or restore the
  original. Confirm removal of the old record before installing the App replacement.
- If the file is missing and no backup was recorded, disabling clears only the record.
  With a recorded backup, first put an exact copy of the last managed file back at its original path.
- If the file changed, a backup is unavailable or a path cannot be verified, preserve the
  file, backup and record until you can verify them.

## Refresh startup and settings {#refresh-initialization}

Run `shine sys refresh` after editing presets, overlays or user settings. This applies enabled
managed settings and can set up shell startup for the first time. You do not need to refresh
when opening a terminal or switching projects.

- `shine sys refresh --diff` previews changes without applying them. Use `--dry-run` for just the plan.
- `shine sys refresh --skip-admin` leaves changes requiring administrator privileges for a later refresh.
- `shine update --diff` checks all installed configuration, including **already connected** Sys startup.
  `shine upgrade` applies reviewed updates. Neither reconnects a detached runtime.
  Use `shine upgrade --skip-admin` to apply other updates now and defer privileged changes.

Open a new shell to load changes. On macOS, [Homebrew login integration](./upgrading.md#macos-zsh-login)
also uses `~/.zprofile`. Check `brew --prefix` in a new login shell.
Put customizations in a user overlay or outside Shine blocks. Refresh replaces generated
scripts in `~/.shine/profile/` and removes stages with no remaining commands.

## Change runtime directories

Run `shine sys detach` in the old runtime before switching `SHINE_CONFIG_DIR`. This removes
startup blocks, generated scripts and ownership. It keeps tools, enabled choices and managed
settings. In the new runtime, run `shine sys refresh` if you want startup integration.
If the old directory was deleted, check the recorded path before confirming `detach`.
Reconnect unavailable storage first. Shine cannot take over another existing runtime.

## After an interruption {#profile-recovery}

When prompted, use `shine sys recover` from the same runtime. If a startup change was rolled back,
check `shine sys refresh --dry-run`. Refresh also includes enabled managed settings.
Use `shine sys refresh --skip-admin` to defer privileged changes.

If a startup file is linked, keep its original in your dotfiles and replace the link with
a regular copy. Review the changes, retry, and check a fresh shell before syncing back.
For external code, follow [authorization instructions](./custom-presets.md#authorize-external-code).

## Use a download proxy

Add `--proxy` to use Shine's HTTP proxy settings. For example, run the following command.

```bash
shine sys bootstrap fzf --proxy
```

Set `PROXY_HOST`, `HTTP_PROXY_PORT`, and `PROXY_NO_PROXY` in your
[user environment settings](./environment.md#inspect-and-set-values). The default address is `http://127.0.0.1:6152`;
check the effective values in the plan.

On Windows, winget may first require this command in an administrator PowerShell:

```powershell
winget settings --enable ProxyCommandLineOptions
```

## Upgrade installed software {#upgrade-bootstrap-software-with-its-owner}

Use the package manager or upstream tool that installed the software, such as Homebrew, apt, pacman,
winget, mise, or rustup. Rerunning `shine sys bootstrap` skips software it detects as already
installed. Completing an incomplete package set may update its existing components; see the
[Ubuntu installation notes](../built-in-presets/system-bootstrap.md#ubuntu-installation-notes). `shine update` and `shine upgrade` manage Shine configuration,
not third-party software versions.

## Supported shells {#platform-notes}

Shell integration supports zsh on macOS, bash and zsh on Ubuntu and Arch Linux, and PowerShell on Windows.
For automatic terminal appearance settings on Ubuntu, Arch Linux, and macOS, see
[terminal theme synchronization](./terminal-theme-sync.md).

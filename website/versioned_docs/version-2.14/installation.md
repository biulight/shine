---
title: Installation and upgrades
sidebar_position: 2
---

import Tabs from '@theme/Tabs';
import TabItem from '@theme/TabItem';

# Installation and upgrades

The official scripts download Shine from GitHub Releases for macOS, Linux or Windows
on x86_64 and ARM64. Already using Shine? [Check your upgrade path](#upgrade-shine)
before replacing the program.

## macOS and Linux

Official Linux binaries support Ubuntu 22.04 and newer, with glibc 2.35 as the minimum
supported version. For systems with older glibc, build from source in a compatible environment.

```bash
curl -fsSL https://github.com/biulight/shine/releases/latest/download/install.sh | sh
```

The default destination is `~/.local/bin/shine`. If `shine --version` reports `command not found`, follow the installer’s `PATH` instructions (for example, add `export PATH="$HOME/.local/bin:$PATH"` to your shell profile) and open a new terminal.

Verify the installation:

```bash
shine --version
```

If you need a different installation directory or a specific version, use the corresponding example below.

<Tabs>
<TabItem value="directory" label="Custom directory">

```bash
curl -fsSLo install.sh https://github.com/biulight/shine/releases/latest/download/install.sh
SHINE_INSTALL_DIR="$HOME/bin" sh install.sh
```

</TabItem>
<TabItem value="version" label="Specific version">

```bash
curl -fsSLo install.sh https://github.com/biulight/shine/releases/latest/download/install.sh
SHINE_VERSION=2.14.2 sh install.sh
```

</TabItem>
</Tabs>

## Windows PowerShell

```powershell
irm https://github.com/biulight/shine/releases/latest/download/install.ps1 | iex
```

The default destination is `%LOCALAPPDATA%\Programs\shine\shine.exe`. If its directory is missing from your user `PATH`, follow the installer’s instructions to add it and open a new terminal.

Run `shine --version` to verify the installation.

If you need a different installation directory or a specific version, use the corresponding example below.

<Tabs>
<TabItem value="directory" label="Custom directory">

```powershell
Invoke-WebRequest https://github.com/biulight/shine/releases/latest/download/install.ps1 -OutFile install.ps1
$env:SHINE_INSTALL_DIR = "$env:USERPROFILE\bin"
.\install.ps1
```

</TabItem>
<TabItem value="version" label="Specific version">

```powershell
Invoke-WebRequest https://github.com/biulight/shine/releases/latest/download/install.ps1 -OutFile install.ps1
$env:SHINE_VERSION = "2.14.2"
.\install.ps1
```

</TabItem>
</Tabs>

These environment variables remain set in the current PowerShell session.

:::tip Next step
Once `shine --version` works, continue to the [Quick start](./quick-start.md) to try your first commands, or browse [Built-in presets](./built-in-presets/index.md).
:::

## Install preview

Installing preview replaces any stable release in the same directory.
Before trying a newer major version, keep your current program and privately back up
the entire runtime, project settings, workspace and environment files, startup files,
installed files and their original backups.
Preview builds may be less stable. If you previously set `SHINE_VERSION`, unset it before
running the installer (for example, `Remove-Item Env:SHINE_VERSION` in PowerShell).

macOS or Linux:

```bash
curl -fsSL https://github.com/biulight/shine/releases/download/preview/install.sh | sh
```

Windows PowerShell:

```powershell
irm https://github.com/biulight/shine/releases/download/preview/install.ps1 | iex
```

Run `shine --version` to verify the installation. To update preview or switch back to stable,
see [Upgrade Shine](#upgrade-shine).

## Install with cargo-binstall

With [cargo-binstall](https://github.com/cargo-bins/cargo-binstall) installed:

```bash
cargo binstall shine-cli
```

Make sure `$CARGO_HOME/bin` (usually `~/.cargo/bin`) is in `PATH`. Run `shine --version`
to verify the installation. Repeat `cargo binstall shine-cli` to upgrade.

## Install from source

With **Rust 1.90 or later** installed, you can install from crates.io:

```bash
cargo install shine-cli
```

To install from your local checkout, run `cargo install --path .` from the root of the Shine repository.

## Upgrade Shine

<span id="upgrade-to-shine-28" />
<span id="upgrade-to-shine-272" />
<span id="upgrade-to-shine-271" />
<span id="upgrade-to-shine-27" />
<span id="upgrade-to-shine-26" />
<span id="retire-an-older-local-http-service" />

Before upgrading, read [Upgrades and migration](./guides/upgrading.md) for actions that apply to your
current version and features. See [Release notes](https://github.com/biulight/shine/releases)
for new features and fixes.

Before switching to a newer major version, [back up your installation](#install-preview).
Switching channels changes the program. It does not restore earlier settings or installation records.

**Returning to an earlier major version?** If the newer version wrote changes or
you're unsure, pause automation and stop writers. Finish pending recovery with
the newer version. Privately save any data and edits made since the backup separately.
If you cannot finish these steps or any backup is missing, stop here.
Restore the matching program and full backup together at the original paths before
using the older version.

| Operation | Command |
| --- | --- |
| Upgrade to the latest stable release | `shine self upgrade` |
| Reinstall latest stable or switch back within the same major version | `shine self upgrade --channel stable` |
| Update to the rolling preview | `shine self upgrade --channel preview` |

## Install an additional copy of Shine

Use `shine self install --dest <PATH>` with the target executable path (for example,
`~/bin/shine`) to install another copy. If you plan to run `shine self upgrade` from this copy,
choose a directory you can write to. Add its directory to `PATH` if you want to run the copy by
name.

Self-upgrades also update this copy. If Shine reports that the copy could not be updated, see
[Troubleshooting](./troubleshooting.md#copy-update-failed).

## Uninstall Shine

Using the account and configuration you want to clean up, run `shine self uninstall --dry-run` to
review what will be removed and which copies of Shine will remain. Shine keeps your personal
configuration, tasks, external presets, encryption identities, and software installed by bootstrap.

Run `shine self uninstall` to confirm interactively, or add `--yes` to skip confirmation.
After cleanup, follow Shine’s instructions for any remaining executable or startup entries.

If the preview asks you to remove a protected or running program, or cleanup stops, see
[Troubleshoot an interrupted uninstall](./troubleshooting.md#uninstall-blocked).

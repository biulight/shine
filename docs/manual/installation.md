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

## Choose a release {#choose-release}

You are viewing the **Next (Shine 3.0)** documentation.

- **Latest stable release (currently 2.x):** run the default macOS/Linux or Windows installer below (with `SHINE_VERSION` unset), and switch the top-right version selector to match your installed release.
- **Shine 3.0 release candidate (RC.2):** use the **Specific version** tab only after [GitHub Releases](https://github.com/biulight/shine/releases) lists `v3.0.0-rc.2` and its installers. The stable updater skips release candidates, including upgrades from RC.1.
- **Rolling preview:** see [Install preview](#install-preview) (changes frequently).

Before installing RC.2, [back up your 2.x installation](./guides/upgrading.md#upgrade-to-shine-3)
if applicable. On macOS, check the [Zsh upgrade steps](./guides/upgrading.md#macos-zsh-login)
before updating external presets. After installation, open a fresh terminal and run
`shine --version`. The version must be `3.0.0-rc.2` before you migrate. If it differs,
check which executable your shell finds on `PATH`.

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
curl -fsSLo install.sh https://github.com/biulight/shine/releases/download/v3.0.0-rc.2/install.sh &&
  SHINE_VERSION=3.0.0-rc.2 sh install.sh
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
& {
    Invoke-WebRequest https://github.com/biulight/shine/releases/download/v3.0.0-rc.2/install.ps1 -OutFile install.ps1 -ErrorAction Stop
    $env:SHINE_VERSION = "3.0.0-rc.2"
    .\install.ps1
}
```

</TabItem>
</Tabs>

These environment variables remain set in the current PowerShell session.

:::tip Next step
Once `shine --version` works, continue to the [Quick start](./quick-start.md) to try your first commands, or browse [Built-in presets](./built-in-presets/index.md).
:::

## Install preview

Installing preview replaces any stable release in the same directory.
Before trying a 3.0 preview on a 2.x installation, [back up the full installation](./guides/upgrading.md#upgrade-to-shine-3)
and keep the matching 2.x program.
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

Before moving from 2.x to 3.0, including a preview, [make a full backup](./guides/upgrading.md#upgrade-to-shine-3).
Switching channels changes the program. It does not restore earlier settings or installation records.

**Returning from 3.x to 2.x?** `shine self upgrade` refuses to install an older major
version, even with an explicit channel. This applies to previews and release candidates too.
If 3.x has written changes or you're unsure,
[restore the matching 2.x installation](./guides/upgrading.md#downgrade-to-shine-2)
before running any 2.x command. Replacing only the program can re-enable credential injection.

| Operation | Command |
| --- | --- |
| Upgrade to the latest stable release | `shine self upgrade` |
| Reinstall latest stable or switch back within the same major version | `shine self upgrade --channel stable` |
| Update to the rolling preview | `shine self upgrade --channel preview` |

## Install an additional copy of Shine

Use `shine self install --dest <PATH>` with the target executable path (for example,
`~/bin/shine`) to install another copy. Without `--dest`, Unix defaults to `/usr/local/bin/shine`
(which may require `sudo`), unlike `install.sh` which defaults to `~/.local/bin/shine`. Choose a
writable directory outside the managed preset mirror, even if you have unlinked it. Add the directory
to `PATH` to run the copy by name.

Shine records the destination in the selected user's `config.toml`. Self-upgrades update that
copy from any working directory. If an older installation recorded the path only in a project's
`shine.config.toml`, run `shine self install --dest <PATH>` from another copy of Shine to
register it for future upgrades. Uninstall leaves the old project setting untouched.

If Shine reports that the copy could not be updated, see
[Troubleshooting](./troubleshooting.md#copy-update-failed).

## Uninstall Shine

Using the account and configuration you want to clean up, run `shine self uninstall --dry-run` to
review what will be removed and which copies of Shine will remain. Shine keeps your personal
configuration, tasks, external presets, encryption identities, and software installed by bootstrap.

Run `shine self uninstall` to confirm interactively, or add `--yes` to skip confirmation.
When removing the last known program, Shine also detaches this runtime's verified Sys integration.
After cleanup, follow Shine’s instructions for any remaining executable or startup entries.

If the preview asks you to remove a protected or running program, or cleanup stops, see
[Troubleshoot an interrupted uninstall](./troubleshooting.md#uninstall-blocked).

---
title: Installation and upgrades
sidebar_position: 2
---

import Tabs from '@theme/Tabs';
import TabItem from '@theme/TabItem';

# Installation and upgrades

Shine supports macOS, Linux, and Windows. The official install scripts download the binary for the
current platform from GitHub Releases.

## macOS and Linux

Official Linux binaries support Ubuntu 22.04 and newer, with glibc 2.35 as the minimum
supported version. For systems with older glibc, build from source in a compatible environment.

```bash
curl -fsSL https://github.com/biulight/shine/releases/latest/download/install.sh | sh
```

The default destination is `~/.local/bin/shine`. If its directory is missing from `PATH`, follow the installer’s instructions to add it.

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
SHINE_VERSION=2.14.0 sh install.sh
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
$env:SHINE_VERSION = "2.14.0"
.\install.ps1
```

</TabItem>
</Tabs>

These environment variables remain set in the current PowerShell session.

## Install preview

Installing preview replaces any stable release in the same directory.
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

After installation, check the version with `shine --version`.

To update preview, run `shine self upgrade --channel preview` (`shine self upgrade` checks only
the stable channel by default). To return to the latest stable release, run
`shine self upgrade --channel stable`.

## Install with cargo-binstall

With [cargo-binstall](https://github.com/cargo-bins/cargo-binstall) installed:

```bash
cargo binstall shine-cli
```

After installation, make sure `$CARGO_HOME/bin` (usually `~/.cargo/bin`) is in `PATH` and run `shine --version` to verify. To upgrade, run `cargo binstall shine-cli` again.

## Install from source

With **Rust 1.90 or later** installed, you can install from crates.io:

```bash
cargo install shine-cli
```

To install from your local checkout, run `cargo install --path .` from the root of the Shine repository.

After installing Shine, see the [Quick Start guide](./quick-start.md) if you’d like to install your first preset.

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

Choose one update command:

| Operation | Command |
| --- | --- |
| Upgrade to the latest stable release | `shine self upgrade` |
| Reinstall latest stable; also return from preview | `shine self upgrade --channel stable` |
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

Run `shine self uninstall` to confirm interactively, or use `shine self uninstall --yes` to skip
the prompt. After managed cleanup, use the Cargo command shown by Shine for a Cargo installation,
or remove the executable yourself for a manual download. If Shine lists startup entries to review,
check them in your shell profile.

If the preview asks you to remove a protected or running program, or cleanup stops, see
[Troubleshoot an interrupted uninstall](./troubleshooting.md#uninstall-blocked).

---
title: System setup selections
sidebar_position: 8
---

# System setup selections

Shine installs the development tools you select and enables their shell integrations.
For tools it detects, Shine skips installation and still enables the integrations.
Choose items or a group from the [profile contents](./index.md#system-presets) to suit your machine.

For preview, approval, and shell integration controls, see
[Initialize and manage a system](../guides/system-init.md).

## Installation methods by platform {#installation-methods}

The built-in `shine sys bootstrap` presets use the installation method specified for each item.

| Platform | Installation method and prerequisites |
| --- | --- |
| macOS | Most tools use Homebrew, including Homebrew Cask for some apps. Rust uses a separate installer. Built-in profiles list Homebrew first. When selecting an individual tool that uses Homebrew, make sure `brew` is available. |
| Windows | Software installation items use WinGet. Make sure `winget` is available before installing. |
| Ubuntu | Items use APT or a separate installer. For example, Neovim uses APT and Rust uses the rustup installer. |
| Arch Linux | The `minimal` profile uses pacman. [Complete a full system update](#arch-linux-preparation) before installing. |

On macOS, Ubuntu, or Windows, preview and install the default `recommended` profile (or pass individual item IDs):

```bash
shine sys bootstrap --preset recommended --dry-run
shine sys bootstrap --preset recommended
```

- **Ubuntu note:** `recommended` includes Docker Engine, which removes conflicting distro packages (such as `docker.io`, `podman-docker`, `containerd`, and `runc`). For servers or minimal setups without Docker, use `--preset minimal` (which still uses `sudo` for APT packages) or pass explicit item IDs.
- **Shell filtering:** Profiles and `shine sys list` filter items to match your current shell (for example, several macOS items target Zsh and Windows items target PowerShell). Run `shine sys list --all` to inspect the full catalog.

## Post-install notes & disabling items {#post-install-notes}

- **Homebrew on macOS** — To enable integration for an existing installation, run
  `shine sys bootstrap homebrew`. Open a new Zsh login shell and check `brew --prefix`.
  You can keep your existing `brew shellenv` line in `~/.zprofile`. Shine only initializes
  Homebrew when `HOMEBREW_PREFIX` is empty or unset. Standalone interactive Zsh sessions
  get the same fallback through `~/.zshrc`.
- **Atuin (macOS, Ubuntu, Windows):** open a new shell after installation and run `atuin import auto` to import existing shell history. Run `atuin register` or `atuin login` if you want cross-device history synchronization.
- **ZeroTier (macOS, Windows):** open ZeroTier after installation and join your network.
- **Undo or disable:** `shine sys uninstall` applies only to managed OS settings (such as `split-dns`), not bootstrap tools. To turn off a tool's Shine-managed shell integration, run `shine sys profile disable <item>`; remove the software itself with your OS package manager (`brew`, `apt`, `pacman`, or `winget`).

## Arch Linux preparation {#arch-linux-preparation}

Only official x86_64 Arch Linux is supported. The only preset is `minimal` (the default),
which includes Neovim, fzf, bat, eza, and zoxide.

Before installation, review Arch's update instructions and complete a full system update
(omit `sudo` as root). Once the update succeeds, preview and install:

```bash
sudo pacman -Syu

shine sys bootstrap --preset minimal --dry-run
shine sys bootstrap --preset minimal
```

Shine does not upgrade the system automatically. Arch does not support partial upgrades;
do not run `pacman -Sy` alone before installing packages.

If a download fails with HTTP 404, confirm that the system update completed successfully;
if the problem persists, check the configured mirrors. For other errors, follow pacman's output.
See [Arch system maintenance](https://wiki.archlinux.org/title/System_maintenance).

## Ubuntu installation notes {#ubuntu-installation-notes}

- **Yazi:** installs from the official stable APT repository with preview dependencies. It requires
  administrator access, but not Rust or Cargo. Existing installations are skipped without changing
  their installation method.
- **Docker Engine:** included in `recommended` and `all` on supported Ubuntu releases (`jammy`,
  `noble`, `resolute`, `stonking`) and architectures (`amd64`, `armhf`, `arm64`, `s390x`, `ppc64el`). Follows the
  [official Ubuntu APT installation](https://docs.docker.com/engine/install/ubuntu/#install-using-the-apt-repository):
  removes conflicting distribution packages, configures Docker's signed stable repository, and installs
  Engine, CLI, containerd, Buildx and Compose. Requires administrator access. Removing conflicts such as
  `docker.io`, `podman-docker`, `containerd` or `runc` can affect existing workloads and dependent packages;
  review the installation plan before continuing. Container data is not deleted.
  Installation is skipped only when all five official packages are fully installed and no conflicting
  package remains; a `dockerd` command alone is insufficient. Missing components are installed through APT, which may also update other packages in this set.
  After installation, Shine starts Docker if needed and runs `hello-world` to verify it; network access
  to Docker Hub is required. Use `sudo docker`; Shine does not add your user to the `docker` group.
  Review Docker's firewall notes before publishing container ports.
- **pnpm:** does not require Node.js, npm, or Corepack beforehand. It installs under
  `~/.local/share/pnpm`; Shine configures the command path. Open a new shell to use it.
- **Minimal server setup:** `minimal` includes only the tools in its [profile row](./index.md#system-presets), without history sync,
  a prompt, the Node.js toolchain, or Homebrew. Review the actual steps with
  `shine sys bootstrap --preset minimal --dry-run` before installing.

## Rust commands missing after an older Shine setup on Ubuntu

Upgrade Shine, run `shine sys bootstrap rust`, and open a new shell. This repairs integration without
reinstalling detected Rust. In Bash/Zsh, you can also run `. "$HOME/.cargo/env"` for the current session
if that file exists.

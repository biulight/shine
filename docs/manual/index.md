---
title: Shine
slug: /
sidebar_position: 1
description: Manage everyday script tools and application settings, with sensitive information stored encrypted and used on demand.
---

# Shine

**Shine helps you manage everyday script tools and application settings, with sensitive information stored encrypted and used on demand.**

Everyday script tools and application settings are often scattered across different locations, making them
harder to maintain over time and leaving you to set them up again on another computer. Shine helps
you manage them in one place. It can also store passwords, access keys, and other sensitive
information encrypted, then provide it on demand when a selected program runs.

[![Shine overview: choose, preview, and install everyday script tools and app settings; store sensitive information encrypted, decrypt it at runtime, and provide it to a program; reduce plaintext secrets in projects when using AI coding tools. Temporary-file cleanup is attempted after use, and programs can read secrets they receive.](/img/shine-overview-en.webp)](/img/shine-overview-en.webp)

**New to Shine?** [Install Shine](./installation.md), then try the [Quick start](./quick-start.md) or browse [Built-in presets](./built-in-presets/index.md). Upgrading an existing installation? See [Upgrades and migration](./guides/upgrading.md) (or [Upgrade from 1.x](./guides/upgrade-to-2.md)).

```bash
shine list --available                      # See what presets are ready to use
shine shell install utils                   # Preview changes and install everyday commands
shine env run --with API_KEY -- my-command  # Decrypt a secret only for one command
```

## Everyday script tools and settings

**Use existing presets without writing scripts yourself.** A **Preset** bundles tool scripts,
application settings, and installation rules so you can preview, install, update, or uninstall them
consistently across machines. Shine runs in your terminal, and applications or runtimes required by a
preset are installed separately.

- **[Shell presets](./guides/shell-presets.md):** install reusable scripts (such as image compression, proxy toggles, or clipboard utilities) as everyday terminal commands.
- **[Application presets](./guides/app-presets.md):** manage configuration for apps like Ghostty, Surge, or Clash Verge Rev. Shine backs up existing unmanaged files before replacing them, keeps locally modified files for review by default, and restores backups during uninstall when removal is safe.
- **Safe preview and recovery:** before installing, updating, or uninstalling, Shine shows the planned changes for your approval. Interrupted operations that support recovery provide step-by-step guidance.

## Use sensitive information on demand

Once encryption is configured, Shine stores passwords, API keys, and sensitive files encrypted and
decrypts them only when a chosen program runs. This avoids leaving long-lived plaintext in working
folders or across an entire terminal session.

For programs that must read a file from disk, Shine can provide
[temporary decrypted copies](./guides/secrets-and-workspaces.md#workspace-secret-files) without overwriting
existing files and attempts to remove them when the command exits. Because decrypted values are
plaintext while in use (and interrupted runs may leave temporary files behind to clean up), only
provide secrets to programs you trust.

## Use AI coding tools with fewer plaintext secrets

After you encrypt sensitive values and remove or relocate the original plaintext `.env` files, AI
tools inspecting your repository see ciphertext rather than raw secrets. Remember that `.gitignore`
does not stop AI tools from reading local files, and decryption keys need separate protection.

Shine reduces accidental exposure in project files, but it is not a sandbox: any program or AI agent
that can invoke decryption or run a command with injected secrets can read the plaintext it receives.
See [protect secrets during AI-assisted development](./guides/agent-secret-safety.md) for practical
setup steps and permission boundaries.

## Explore what you need

- **Environment variables and command wrappers:** use `shine env` to manage variables, provide values to one command, or set up a command wrapper (which applies to all subcommands of that program). See [environment variables and command wrappers](./guides/environment.md).
- **Project environments and encryption:** use `shine.workspace.toml` to define layered environments (such as development and production) and GPG/age encryption recipients. Commit config and ciphertext; keep private keys, plaintext secrets, and personal overrides out of Git. See [encrypt secrets and project workspaces](./guides/secrets-and-workspaces.md#use-layered-project-environments).
- **Sensitive file groups:** organize signing certificates or service account files by purpose with encrypted storage and temporary decrypted paths. See [temporary secret files](./guides/secrets-and-workspaces.md#workspace-secret-files).
- **Custom presets:** tweak built-in presets with overlays ([customize presets](./guides/custom-presets.md)) or package your own scripts and settings ([author and publish presets](./guides/author-presets.md)). External presets require code review and explicit authorization before running.
- **Common tasks and remote operations:** [save repeated commands](./guides/tasks-and-serve.md), or use [SSH](./guides/ssh-transfer.md) to transfer files and [broker secrets](./guides/ssh-secret-broker.md) to remote commands.
- **System setup and appearance:** [initialize selected parts of a system](./guides/system-init.md) or [synchronize terminal themes](./guides/terminal-theme-sync.md). Shine does not manage third-party tool versions.

## Next steps

- First time here? [Install Shine](./installation.md) and follow the [Quick start](./quick-start.md).
- Want ready-made tools and configs? Browse the [Built-in presets](./built-in-presets/index.md).
- Setting up encrypted project secrets? Start with [Encrypt secrets and project workspaces](./guides/secrets-and-workspaces.md).
- Need help or exact syntax? Check [Troubleshooting](./troubleshooting.md) or the [Command reference](./reference/commands.md).

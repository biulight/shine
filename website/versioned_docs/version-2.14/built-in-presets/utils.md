---
title: Shell utilities
sidebar_position: 5
---

# Shell utilities

The `utils` preset provides commands for importing Shine values, synchronizing terminal themes,
and copying file contents to the clipboard.

## Install

Inspect and install the whole category (or install a single command such as `utils/copyfile`; Shine
displays the full plan and defaults to No before writing), then open a new shell:

```bash
shine info shell/utils
shine shell install utils
```

Run the installed command names rather than executing scripts directly inside the preset directory:
commands like `shine-env-export` and `shine-theme-sync` run as shell functions so they can update
your current terminal session. To remove later, preview with `shine shell uninstall utils --dry-run`.
See [Manage shell presets](../guides/shell-presets.md) for general lifecycle options.

## Export a value {#export-a-value}

```bash
shine-env-export MY_TOKEN --as API_TOKEN
```

This loads a plaintext Shine value or decrypts `<KEY>_SECRET` into the current shell. Exported
values remain available to later commands; use [one-command injection](../guides/environment.md#provide-values-to-one-command)
when only one program needs them. See [environment secrets](../guides/environment.md#encrypt-values-with-gpg)
for encryption setup and export limits.

## Apply the terminal theme {#terminal-theme}

```bash
shine-theme-sync
```

This applies `SHINE_TERMINAL_THEME` and `BAT_THEME` to the current session without an extra `eval`.
For detection behavior, automatic profile synchronization, and SSH forwarding, see
[Synchronize the terminal theme](../guides/terminal-theme-sync.md).

## Copy a file to the clipboard {#copy-a-file-to-the-clipboard}

```bash
copyfile ./notes.txt
```

`copyfile` sends file content to your local clipboard via OSC 52 escape sequences—useful for copying
files on a remote SSH host straight to your local clipboard. It is Unix-only (macOS/Linux), and your
terminal (or multiplexer such as tmux) must allow OSC 52 clipboard writes.

---
title: Troubleshooting
sidebar_position: 7
---

# Troubleshooting

Start by running `shine --version` to record your version. Then use `shine list`,
`shine info <TARGET>`, or the relevant command's `--dry-run` option to inspect current state.

## Installation and commands

### A command is missing after installation

First check whether the preset provides a standalone command in `~/.shine/bin/` (such as `img-compress`) or a shell-integrated function loaded from your shell profile (such as `setproxy` from `shell/proxy`):

1. **Open a new terminal** (or run `source ~/.zshrc` / `source ~/.bashrc`) so updated `PATH` and profile entries take effect.
2. **Verify `PATH` and installation state:**

```bash
echo "$PATH"
shine list
shine info shell/utils
```

For standalone commands, check that the installation's `bin` directory (normally
`~/.shine/bin`) is on `PATH`. For functions such as `setproxy`, check that your shell
loaded its startup file. If commands or completion still fail after updating Shine,
[refresh the integration for your shell](./guides/shell-presets.md#refresh-shell-integration).

If a command file is still missing, review local edits before rebuilding the managed files and command entries with `shine shell install <CATEGORY> --replace-managed`.

### A copy of Shine could not be updated {#copy-update-failed}

If Shine reports that managed mirrors are read-only, check both the running program and
`self_install_dest` in your user `config.toml`. Run Shine from outside the mirror. If the
recorded destination points into it, use `shine self install --dest <PATH>` to register a
different executable path outside the mirror, then retry `shine self upgrade`.

For other errors, locate all installed copies (`which -a shine` on macOS/Linux or `where.exe shine` on Windows),
resolve the reported error, and confirm you can write to the target path. Then run
`shine self install --dest <PATH>` from the upgraded executable using the path shown in the warning.

### `shine self uninstall` cannot finish uninstalling Shine {#uninstall-blocked}

This section applies to uninstalling the **Shine program itself** (`shine self uninstall`). If uninstalling a specific App or Shell preset is blocked because a file was modified locally, see [Application configuration is reported as user-modified](#application-configuration-is-reported-as-user-modified) or run `shine <app|shell> uninstall <CATEGORY> --dry-run`.

If `shine self uninstall` needs a separate copy to finish, manually copy the executable to a temporary
location outside the managed preset mirror. Do not use `shine self install` for this copy.

- **Program inside the managed mirror.** Check the path with `shine self uninstall --dry-run`.
  If a directory link changed, restore it. If the executable itself is in the mirror, move only
  that verified copy out of the mirror before retrying.
- **Protected executable on macOS or Linux.** After saving the copy, have an administrator
  remove the listed executable.
- **Running executable on Windows.** Close all instances using the listed executable.

Run `<saved-copy> self uninstall` as the original user with the same configuration.
Delete the temporary copy only after cleanup succeeds.

If a modified file or unfinished operation blocks cleanup, follow the reported recovery steps
and retry. Completed steps stay applied. If Shine requests separate service cleanup, follow
[the HTTP service removal steps](./guides/upgrading.md#retire-an-older-local-http-service).

## Configuration and presets

### Application configuration is reported as user-modified {#application-configuration-is-reported-as-user-modified}

Shine preserves files changed after installation by default. Inspect the difference first:

```bash
shine info app/starship --diff
```

Run `shine app install starship --replace-managed` to use the preset version. During uninstall, use
`shine app uninstall starship --force` only when you explicitly want to delete those local changes;
preview the same command with `--dry-run` first.

### An interrupted operation blocks later changes

If `shine upgrade` stops, completed changes stay in place. If the plan changed while waiting
for approval or a lock, check the reported changes and run `shine upgrade` again to review
the remaining work.

If Shine reports an interrupted installation, upgrade, or removal that requires recovery,
run the matching command before retrying.

```bash
shine app recover      # For Application presets
shine shell recover    # For Shell presets
shine sys recover      # For managed settings, legacy managed-file transactions and shell integration
```

Review the recovery plan and confirm. Shine preserves any files modified since the interruption;
do not manually delete recovery records or `*.shine.bak` backup files to bypass an error.

If a tool still loads unexpectedly or goes missing after a Sys profile rollback,
[refresh the generated shell scripts](./guides/system-init.md#profile-recovery)
before reinstalling anything.

If `shine shell recover` reports an unverified cache or snapshot directory, check whether you
selected that directory as a preset source after the interruption. Preserve any local files
and restore the original source selection before retrying in the same runtime.

### External preset code is blocked as untrusted

Built-in presets work without extra trust grants, but external presets and overlays require code
review before running—especially with `--yes`, `--run-generators`, or `live` Shell mode:

```bash
shine trust inspect <TARGET>    # Review code paths and declared capabilities
shine trust grant <TARGET>      # Grant snapshot trust after review
shine trust list                # Inspect active grants
```

For `live` Shell development mode, grant development trust with `--development`. See
[External-code trust](./reference/configuration.md#external-code-trust).

### Shine is using an unexpected preset source

Preset sources and overlays come from user settings. Check the active selection from any
directory.

```bash
shine list
shine preset overlay info
```

Check `Preset Source` and `Presets Overlay` in the output and compare with the
[directory and source precedence rules](./reference/configuration.md#directory-and-source-precedence).

If two terminals show different sources, compare `SHINE_CONFIG_DIR` and `SHINE_PRESETS` in
both terminals. A project's `shine.config.toml` cannot select a different preset source.

### Installed configuration does not change after updating an environment value

`shine env set` updates the value but does not automatically rewrite installed templates. Run:

| Operation | Command |
| --- | --- |
| Inspect pending changes | `shine update --verbose` |
| Apply updates with detailed output | `shine upgrade --verbose` |

Shared templates use the user environment. Editing a project value alone leaves them unchanged.
Run `shine env explain <KEY>` outside any project to check the user value's source. Use
`shine env set <KEY> <VALUE> --global` to change the user setting.

If a private domain or `192.168.x.x` address is still intercepted by a terminal proxy, verify that
`PROXY_NO_PROXY` includes the domain or CIDR, run `shine upgrade shell/proxy`, and reopen the
terminal (Chinese walkthrough: [排查终端代理误拦截 ZeroTier 私有域名](https://blog.biulight.top/timeline/knowledge/terminal-proxy-no-proxy-zerotier)).

### Shine ignores a project file or reports an old environment file {#shine-reports-an-old-configuration-file-after-upgrading-to-040}

For project settings, use `shine.config.toml` and `shine.env.toml`. Rename `config.toml` or
`.env.toml` only if they belong to Shine.

If Shine reports `~/.shine/env.toml`, rename it to `~/.shine/shine.env.toml`. If both files
exist, merge the values into `shine.env.toml` and resolve duplicate keys before removing
`env.toml`.

### Refreshing a generated application file fails

Confirm the category is installed. Find the source filename with `shine app info <CATEGORY>`.
Prepare the runtime required by the preset. Outside any project, use `shine env explain <KEY>`
to check which user file supplies each generator input. Retry with the source filename
in place of `<SOURCE_FILE>`.

```bash
shine app refresh <CATEGORY> <SOURCE_FILE>
```

For Surge subscription errors, see [Refresh subscriptions](./built-in-presets/surge.md#refresh-subscriptions).

If the destination was modified, inspect the difference. Add `--force` only if you intend to replace
those local changes. A failed refresh preserves the last successfully generated file.

For automatic versus manual generation, see [Refresh generated configuration](./guides/app-presets.md#generated-files-and-surge-uri-subscriptions).
Check error output for secrets before including it in a bug report.

### `shine preset pull` refuses to update a source

First check the source type. An overlay created with `shine preset overlay link --git` is a
Shine-managed mirror: pulling discards local edits and extra files in that mirror. Edit its
upstream repository instead. See [Git overlays](./guides/custom-presets.md#mirror-an-overlay-from-git).

For an external source or manually linked overlay that you maintain yourself, `shine preset pull`
only fast-forwards a clean normal branch with an upstream. Enter the repository shown in the error
and inspect it:

```bash
git status
git branch --show-current
git branch -vv
git pull --ff-only
```

Commit or stash local changes and resolve branch divergence yourself, then rerun `shine preset pull`.
For these manually maintained sources, Shine does not discard changes or resolve conflicts automatically. If Git is missing, install it and
make sure `git` is in `PATH`. Non-Git preset directories are skipped normally.

## Encryption and secrets

### Decryption or sealing fails (`age` / GPG)

Check the active backend, available CLI tool, and configured local identities:

```bash
shine env secret identity list
shine env explain <KEY>
```

Common causes:

- **Missing encryption tool:** install `age` (1.3+ for tagged Touch ID / phone recipients) or `gpg` and confirm it is in `PATH`.
- **Recipient mismatch:** your local identity is not in the ciphertext's `age_recipients` or `gpg_recipients`. Ask a teammate with decryption access to add your recipient and reseal.
- **Workspace variable seems ignored in `shine env run`:** by default (`override_process_env = false`), variables already exported in your current terminal override workspace values. Unset the shell variable or set `override_process_env = true` in `shine.workspace.toml`.
- **Legacy `gpg_key_id` or `age1se...` errors:** preview and apply migration with `shine state migrate --dry-run` and `shine state migrate`.

## System initialization and tasks

### Preview system initialization effects

```bash
shine sys info <ITEM>
shine sys bootstrap --dry-run
shine sys disable <ITEM> --dry-run
```

Use `shine sys list` and `shine sys info` to check the items and prerequisites available in your
installed version. If a previous merge left conflict markers (`<<<<<<<` / `=======` / `>>>>>>>`)
in your shell profile, edit the file to resolve them before applying changes.

### A saved task behaves differently from the original command

For tasks that use pipes, redirection, variable expansion, or globs, include a shell explicitly:

```bash
shine task save kill-port -- sh -c 'lsof -ti :3000 | xargs kill'
```

Additional arguments are appended to the saved command:

```bash
shine task run my-task -- --verbose
```

## SSH and updates

### SSH file transfer is unavailable

`shine local` works only inside a remote shell opened by `shine ssh`. If
`SHINE_SSH_SESSION`, `SHINE_SSH_TOKEN`, or `SHINE_SSH_REMOTE_SOCK` is missing, exit and reconnect with
`shine ssh <HOST>`.

The remote host must also be able to run a compatible `shine local`. Check:

```bash
shine local status
which shine
shine --version
```

Preview paths and overwrite behavior before transferring:

```bash
shine local download ./remote.log ./remote.log --dry-run
shine local upload ./local.log /tmp/local.log --dry-run
```

With rsync, existing files are skipped unless you add `--force`; for an existing directory target,
`--force` means merge into the directory. SCP, including automatic fallback, may overwrite files
even without `--force`. Preview paths and back up any destination files you need before transferring.

### Check maintenance tasks and interrupted operations {#maintenance-reminders-are-missing}

`shine state check` reports maintenance tasks and interrupted operations separately.
Use `shine state migrate --dry-run` to preview migration. If it requires recovery, review
and run the indicated recovery command in the same runtime, then retry migration.

Automatic reminders may appear on a later
interactive command; redirected or automated commands skip them. If a check cannot complete,
confirm that the current user can access the service manager, then retry.

### Automatic update checks fail

When the network or GitHub API is unavailable, Shine skips the version check and continues the
original command. After connectivity returns, bypass the 24-hour cache and check again:

```bash
shine update --refresh-release
```

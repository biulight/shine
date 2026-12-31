---
title: Upgrades and migration
sidebar_position: 13
slug: /upgrading
---

# Upgrades and migration

Run `shine --version` before upgrading and read every item that applies to your starting version
and the features you use. When skipping versions, these requirements apply cumulatively;
the groups below do not require installing each intermediate release. Prepare the applicable
configuration or script changes below before [updating the program](../installation.md#upgrade-shine).

When upgrading from **1.x**, also read [Upgrade from Shine 1.x](./upgrade-to-2.md).

This page covers advance preparation and manual migration. For new features and fixes, see
[Release notes](https://github.com/biulight/shine/releases).

## macOS Zsh login integration in RC.2 {#macos-zsh-login}

**Upgrade Shine before updating external presets.** RC.1 and 2.14.2 reject a
`sys/macos` preset containing `phase = "login"`, even with `version = 2`. If you
share presets, keep the previous revision available for machines still using older
versions. Built-in presets come with the program.

If you use 2.x, complete the [in-place upgrade](#upgrade-to-shine-3) below.
From RC.1, back up your runtime, external
presets, `~/.zprofile` and `~/.zshrc` before [installing RC.2](../installation.md#choose-release).
Check `shine --version` before switching presets.

From RC.1 or a preview with runtime schema 2, run `shine state migrate` once per runtime.
The same step below covers 2.x. Shine migrates existing Sys startup entries in place,
keeps disabled integrations off, and leaves other runtimes' files alone. It reports the
backup location before replacing customized scripts. Save that path even if migration stops.
After migration, those edits are no longer active. Copy personal
changes into an overlay or outside the Shine blocks. Keep existing conflict copies for review.
Runtime schema 3 is a downgrade boundary. Restore the matching runtime, presets, original
startup files and recovery materials together. Editing the version number cannot restore them.

If Homebrew integration was enabled, open a new Zsh login shell and check `brew --prefix`,
especially if you have both Apple Silicon and Intel installations. The base profile
now preserves their inherited search order.

Before returning to RC.1 or 2.x, finish recovery with the version that wrote the
changes. Restore matching presets and startup files together. Older versions do
not recognize Shine's login entry in `~/.zprofile`. For 2.x, follow the
[full restore procedure](#downgrade-to-shine-2).

## Upgrade from 2.x to 3.0 in place {#upgrade-to-shine-3}

**Keep the existing runtime directory.** [Move it separately](#move-runtime) after the upgrade.
Stop old writers and pause automation that uses Shine wrappers. If you still need
Shine 2.14.2 with this user configuration on any machine, postpone the upgrade.
It cannot read new wrapper authorizations or newer Shell installation records.

Keep the matching 2.x program and privately back up the entire runtime, affected
project settings, environment files and workspace definitions. Include startup files,
installed files outside the runtime and their original backups. Check that you can
restore them at the original paths with the same ownership, permissions and links.
If you cannot verify the backup, stop before upgrading.

**Check old scripts before running them.** Shine 3.0 no longer accepts
`shine env proxy install --project`. Simply removing `--project` would authorize
the wrapper for the user. `--source project` only controls where values come from.
Any project that supplies the full set can qualify. Keep the script paused until
you choose how to run the command in step 5.

For a 3.0 release candidate, [install the exact version](../installation.md#choose-release)
after these checks. The stable updater skips release candidates. Confirm the version
with `shine --version` before continuing.

1. Keep the same runtime directory with Shine 3.0. If your external presets or overlays
   used `managed-file`, [review legacy files](./system-init.md#legacy-sys-files).
   Completed installations do not prevent migration.
2. Run `shine state migrate`. For a preview, add `--dry-run`. Both check interrupted
   operations. If migration stops, keep the files in place, [recover](../reference/commands.md#maintenance-reminders)
   with the current version in the same runtime and retry. Repeat migration in each affected project. Alongside
   user settings, only the nearest project and workspace are selected. For another
   workspace, pass the same `--workspace <FILE>` to both commands. Recipient changes
   leave existing ciphertext untouched. Keep the identities needed to decrypt it.
   If interrupted, completed changes remain. Preview again from the same directory
   with the same workspace selection.
   Leave old lock files in place until you have confirmed their origin and stopped old writers.
3. Check your user preset sources and scripts. Project preset paths, overlays, Shell mode
   and installation destinations are ignored. `shine preset link` and `shine preset unlink` change user
   settings. Restore a missing Live source or review uninstall using its installation record.
   A same-named replacement cannot take over an old installation.
4. Check `shine env explain KEY` and, for encrypted values, `shine env explain KEY_SECRET`.
   Supply values formerly provided by a project overlay in that project.
   Resolve relative age identity paths against the runtime directory and confirm
   the absolute paths in user settings before retiring project overrides.
5. For a one-time operation, check the sources and use
   `shine env run --no-workspace --with KEY -- /verified/path/to/tool`.
   Substitute the variable name and the real program's absolute path. An encrypted
   user value can still take precedence over project plaintext.
   For automatic injection, verify the exact executable on PATH and every mapping
   before [installing or rebinding a wrapper](./environment.md#install-a-transparent-wrapper-for-fixed-credential-variables).
   No mapping may target `SHINE_CONFIG_DIR` or `SHINE_PRESETS`, even through an alias.
   On Windows, case variants count too.

   After rebinding, run `shine env proxy list` in the original project. An enabled
   legacy rule or duplicate entries in the [project configuration](../reference/configuration.md#project-configuration)
   can still block the command even if it works outside the project.

   Rebinding preserves a disabled user rule. Ordinary migration preserves old project
   restrictions. Keep them while any machine uses 2.x with this project. Once all
   such readers have stopped, verify the binding and wrappers. If you want to convert
   project disables, repeat the preview and migration separately with
   `--convert-project-disables` on both commands.
6. Run `shine update` and review changes before upgrading installed categories.
   If a Shell launcher still points elsewhere, review an upgrade of its category.
   Reopen your shell and verify the commands, decryption and installed files you use
   before resuming automation.

## Downgrade to 2.x {#downgrade-to-shine-2}

Shine 2.14.2 ignores the new project disable list. Restoring only the program and
runtime can re-enable credential injection. Before replacing anything, locate the
matching program and [complete backup](#upgrade-to-shine-3). If either is missing,
stop and keep automation paused.

1. Pause automation and stop writers. Finish pending recovery with the newer version.
   Save any data and edits made since the backup separately and privately.
2. Restore the matching 2.x program and the entire backup to the original paths.
   Include the runtime with its launchers and installation records, the backed-up
   project settings, environment files and workspace definitions, and the startup
   files, installed files and original backups outside the runtime.
   Verify ownership, permissions and links before starting Shine.
3. In a fresh shell, verify the program and launcher paths, installed files,
   workspace settings and project disables before using credentials or resuming automation.

## Move a runtime to another directory {#move-runtime}

Changing `--config-dir` selects a different runtime. Existing launchers can still
point to the old one. Move only after the original installation works. If Sys manages startup, run `shine sys detach` in the old runtime. Once the new runtime is ready, use `shine sys refresh` to reconnect.

1. Finish recovery in the old runtime. Privately back up the entire directory, affected
   startup files, installed files and their backups. Verify that the backup preserves
   ownership and permissions. Use the relevant App, Shell, Sys or proxy uninstall command
   for installations that need rebuilding. Stop on ownership or backup conflicts.
   Avoid `shine self uninstall` because it also affects the program and shared startup files.
2. Privately transfer only reviewed user settings, Env data, tasks and identities.
   Check absolute and relative paths, task working directories, trust and Broker
   permissions. Keep the old installation records, backups, recovery journals, private App
   records and fingerprint key together. Don't copy locks, rendered caches or launchers.
3. Before reinstalling Shell commands, check each startup file. Uninstall can leave
   a block between `# >>> shine >>>` and `# <<< shine <<<` that still loads the old
   profile. Shine won't overwrite it. Remove only that block, including the markers,
   after confirming it belongs to the retired runtime and contains no personal edits.
   If you're unsure, leave it intact and stop.
4. Select the new directory explicitly. A custom runtime uses its own `presets/`
   unless you select another source. Check the source, sync managed overlays again
   and rebuild installations and wrappers after review.
5. Update PATH and open a new shell. Keep selecting the new runtime with
   `--config-dir` or `SHINE_CONFIG_DIR` when running `shine state check` and `shine update`.
   Keep the old directory until you've reviewed the results and verified installed
   files, shell commands, wrappers, tasks and decryption in the new runtime.
   On Windows, test commands from each shell you use, including a fresh PowerShell
   session that loads your startup file.

## Review external App presets when moving to 2.10 {#upgrade-to-shine-210}

If you maintain App presets with Bun scripts, use Shine 2.10 to run
`shine preset lint ./my-presets` before using them in automation. Scripts accepted by 2.9 may now
be blocked for undeclared access. For each blocking finding, correct the script or declare the
access it needs, then run lint again. See [App code checks](./author-presets.md#check-app-code-before-execution).

## From 2.7.x or earlier: SSH and downgrade planning {#upgrade-to-shine-28}

- **If you use Shine over SSH, coordinate both ends before upgrading.** Upgrade the local and remote
  installations together, then reconnect; updating only one end can interrupt existing workflows.
- **Before enabling SSH file authorization, back up your policies and review the
  [file authorization migration](./ssh-secret-broker.md#file-secret-broker).** Existing environment-variable
  policies do not authorize files. Downgrading the binary does not undo a policy migration.
- **Keep a compatible Shine version for installed Apps.** After the newer version writes App state,
  Shine 2.7.x and earlier cannot read it. Before downgrading, back up configuration and use the newer
  version to complete uninstall as described in [Upgrade and downgrade](./app-presets.md#upgrade-and-downgrade).
  Do not delete installation records to bypass the compatibility check.

## From 2.6.x or earlier: Preset environment inputs {#upgrade-to-shine-27}

When upgrading from 2.6 or earlier, review these compatibility changes before updating external
Presets or automation. Source builds now require Rust 1.90; prebuilt binaries do not require Rust.

**Convert legacy Preset environment inputs.** Shell Bun commands and App generators, hooks and
artifacts require structured `env` entries containing `source`, optional `target`, and
`sensitivity`. Legacy string arrays are rejected. Use Shine 2.7 or later to preview the conversion
before applying it; the migrator automatically backs up the metadata it changes:

| Operation | Command |
| --- | --- |
| Preview this source's migration | `shine preset migrate ./my-presets --dry-run` |
| Apply after reviewing the preview | `shine preset migrate ./my-presets` |
| Validate the migrated metadata | `shine preset validate ./my-presets` |
| Check authoring issues | `shine preset lint ./my-presets` |

The migrator needs explicit sensitivity from the old declarations; missing or conflicting
classifications require manual correction. Migrate Git-managed overlays in their upstream
checkout, then pull again. Migration backs up metadata but does not execute scripts, decrypt
values, or renew trust. Review changed external snapshots before normal install/upgrade.
See [runtime environment inputs](./author-presets.md#declare-runtime-environment-inputs).

## From 2.5.x or earlier: uninstall scripts {#upgrade-to-shine-26}

Shine 2.6 removes `--purge` from `uninstall`, `app uninstall`, and `shell uninstall`.
Remove that option from scripts; commands that still contain it fail.

## From 2.3.x or earlier: replace HTTP service dependencies {#retire-an-older-local-http-service}

Shine 2.4.0 removed the old HTTP service. If applications such as Surge or Clash Verge still
reference it, switch them to local files before upgrading. Replace `SHINE_APP_HTTP_DIR` in scripts;
application artifacts can keep persistent output in `SHINE_STATE_DIR` or `SHINE_CACHE_DIR`.

After updating references and upgrading to 2.4.0 or later, run as the user who installed the service:

```bash
shine clear serve
```

This stops the old service and removes its user service registration, even if the old
configuration can no longer be loaded. Before upgrading, the old binary's
`shine serve uninstall` can also remove the service.

Upgrading does not remove files in the old `http/` directory. Keep any files you still need and
update application references before deleting them.

## From 2.3.x or earlier: environment layering

This release changes value precedence to: built-in defaults < overlay baseline < global `[env]` <
global env file < project `[env]` < project env file. Older versions ranked overlays and env files
differently, so effective values can change after upgrading; no automatic migration preserves the
old result. See the [configuration reference](../reference/configuration.md#environment-value-precedence).

1. Before upgrading, record important projects' value sources and privately back up configuration
   you will edit. Keep secrets out of public logs.
2. Replace old env-write `--force` usage: use `--global --env-file` for the global env file,
   `--project --env-file` for project env files, and `--overlay` for a manual overlay. Edit a
   Git-managed overlay upstream or use local overrides.
3. After upgrading, run `shine env list` and `shine env explain KEY` outside projects and in each
   important project to confirm the effective sources.
4. Old explicit entries still take precedence, even when they equal a previous default. Delete an
   entry with `shine env delete` and an explicit layer only when you no longer need it, then check
   inheritance again. Editing a plaintext key does not stop the matching `KEY_SECRET` from taking
   precedence.
5. Run `shine update` to inspect installed configuration, then review and run `shine upgrade`.
   Editing environment values or upgrading the program does not update installed configuration
   automatically.

Downgrading Shine restores old precedence, but not deleted values or updated application
configuration. Restore private backups where needed, checking for later edits before replacing
files; there is no dedicated env rollback command. Older versions may write defaults again,
but this does not recover deleted custom values.

---
title: Manage application configuration
sidebar_position: 3
---

# Manage application configuration

Use App presets to install and update application configuration. The
[built-in App presets](../built-in-presets/index.md#application-presets) require you to install the
applications separately.

:::info What this changes & how to undo
- **What Shine writes:** configuration files at each application's normal path (visible via `shine app info <CATEGORY>`), plus internal preset caches under `~/.shine/presets/app/`.
- **How your existing files are protected:** unmanaged files are backed up as `*.shine.bak` before replacement, and files you edit later are preserved by default.
- **How to undo:** preview with `shine app uninstall <CATEGORY> --dry-run`, then run `shine app uninstall <CATEGORY>` to remove managed files and restore backups when safe.
:::

## Browse and preview

```bash
shine app list
shine app info starship
shine app install starship --dry-run
```

Use `shine app list` to choose a category and `shine app info <CATEGORY>` to check each file’s
status and destination. Preview the installation before writing to a system directory that needs
administrator access. `--dry-run` does not write application files.

## Install and update

```bash
shine app install starship
shine update app/starship
shine upgrade app/starship
```

`update` checks for differences; `upgrade` applies configuration updates. These commands affect only
Starship. The equivalent install form is `shine install app/starship`.

Before making changes, Shine shows a plan and asks for confirmation, defaulting to No. Review the
files, required inputs, and permissions. Automation can use `--yes` after review; it cannot bypass
permission, trust, or safety checks. Presets that run external code also need
[code authorization](#lifecycle-hooks).

Existing unmanaged configuration files are backed up as `*.shine.bak` before replacement.
[Secret files](#managed-secret-files) have stricter conflict rules and never create plaintext backups.
Reinstallation preserves your later edits, including managed JSON keys. To replace those edits with
the preset content, preview and then approve:

```bash
shine app install starship --replace-managed --dry-run
shine app install starship --replace-managed
```

A symbolic link at the destination, even a broken one, blocks any reinstall, upgrade or
`--prune-stale` operation that would write or remove the file. This includes JSON merges.
`--replace-managed` cannot override this check. Inspect the link target before deciding whether
to restore a regular file there. A parent directory can still be a symbolic link.
If the preset changed a file’s administrator requirements and either the file or all its
previously managed JSON keys are missing, restore the preset’s original permission declaration
before retrying the installation or upgrade.

If a preset changes an installed file’s destination, run `shine upgrade app/<CATEGORY>` to review
the move. Reinstalling stops at this point so the old file and its backup remain available.

To remove unchanged files no longer declared by the preset, add `--prune-stale` to the upgrade
command you review. Modified files remain preserved. If one category takes over a path from
another and either needs administrator access, `shine upgrade --prune-stale --skip-admin`
defers both categories. To review the transfer, rerun the command without `--skip-admin`.
If the replacement requires manual generation or a JSON merge with administrator access,
upgrade leaves the old file in place. Review the old category's removal separately before
installing the new category.

### Understand configuration changes {#configuration-transforms}

Some presets convert JSONC or supported JSON5 to JSON, fill `@@VAR_NAME@@` from user settings, or manage
only selected JSON keys. Updates compare the installed result with the processed configuration;
settings outside managed JSON keys are preserved.

If a preset adds a JSON key you already use, `shine upgrade app/<CATEGORY>` lets you keep
your setting (the default) or adopt the preset value. Uninstall preserves personal keys and
removes adopted keys, even if both values matched when you chose. Cancelling the upgrade
discards all choices from that review.

Shine remembers your choice. An unattended upgrade with `--yes` reports new personal settings
and keeps them. Reinstalling with `--replace-managed` also preserves personal keys.
Use `shine app info <CATEGORY>` to see ownership. If Shine reports that only personal keys
remain for a missing JSON file, run `shine upgrade app/<CATEGORY>` to update the installation
record without recreating the file. To reconsider personal keys that the preset
still declares, run an interactive upgrade, even if the category is already up to date:

```bash
shine upgrade app/<CATEGORY> --review-keys
```

### Refresh generated configuration {#generated-files-and-surge-uri-subscriptions}

Generators read inputs such as subscription URLs from user settings. Ordinary `list`, `info`, and
`update` do not run generators. `generator not evaluated` means the content has not been checked,
not that the installed file is current.

To evaluate generated content without installing it:

```bash
shine update app/surge --run-generators --diff
```

This runs both automatic and manual generators for the selected App and may access the network.
External or overlay generators need an existing [trust grant](#lifecycle-hooks). Evaluation does not
install files or run application follow-up actions. Resolve failed or incomplete checks before
relying on the result. Use `shine update --run-generators` to check all installed App categories.

To refresh installed files, choose the whole category or a source path relative to the preset category.
A failed refresh keeps the last successful result. Add `--force` only to replace local edits.

| Scope | Command |
| --- | --- |
| Entire category | `shine app refresh <CATEGORY>` |
| One file | `shine app refresh <CATEGORY> <SOURCE_FILE>` |

Before adding a new file with `shine app install <CATEGORY>`, check the inputs for **all**
generators in the category. Missing inputs can cause installation to replace a generated
file with the preset’s static copy.

Installation can run both automatic and manual generators. Routine upgrades run only
automatic generators. If the trigger is missing, an upgrade keeps the last generated file
and may use the static fallback for a new file. Restore the input and retry the upgrade
to regenerate the file. Use `refresh` to rerun a manual generator.

### Connect configuration to the application {#build-helper-resources}

If the preset asks for an additional setup step, run:

```bash
shine app artifact apply <CATEGORY>
```

This can change application settings. Follow the preset's instructions and review the plan. Some
presets reload the application after an install or upgrade. If any file in a category fails
to install or upgrade, Shine skips that category's reload. Resolve the failure and retry.
If the retry leaves all files unchanged, reload the application manually.
A failed follow-up action does not stop other categories. Use `shine upgrade --verbose` to see
successful output that the preset makes available.

To write these scripts, see [Author and publish presets](./author-presets.md#application-artifact-runtimes).

## Authorize external code {#lifecycle-hooks}

External hooks, generators, and artifact scripts run without sandbox isolation. Review the code
before approving it. Interactive confirmation can authorize the listed code for that operation
only, without saving trust. Automation and explicit `--run-generators` checks need persistent trust:

```bash
shine trust inspect app/<CATEGORY>
shine trust grant app/<CATEGORY>
```

A grant covers all listed code in the category, including helpers; category changes may require a
new review. `--development` also trusts future code changes from the displayed local source. Use it
only if you intend that wider authorization. Trust does not fix missing inputs, incompatible
metadata, or blocked [App code checks](./author-presets.md#check-app-code-before-execution).

## Uninstall and restore

```bash
shine app uninstall starship --dry-run
shine app uninstall starship
```

Uninstall preserves files modified after installation and reports a conflict. It restores the
original backup when one was created. `--force` permits deleting modified managed content; preview
that removal with `--dry-run` first. When an installation owns a backup, uninstall and
`--prune-stale` require both the installed file and its backup to be regular files. If the
installed file is missing, reinstall it from the original preset and retry. If the backup is
missing, recover the original backup at its recorded path first.

The preset directory `~/.shine/presets/app/` may contain your original sources. Installation
and upgrade can add missing cache files. They preserve existing copies even with
`--replace-managed`, which applies to installed configuration. Uninstall leaves these
copies in place. Check their contents before removing them manually. External preset sources and overlays are preserved.
`shine uninstall app/<CATEGORY>` uses the same category scope.

Application cleanup may fail while managed files are still removed. Inspect warnings and the final
result, and follow the application's removal instructions. Where a preset provides cleanup, run
`shine app artifact remove <CATEGORY>` separately if needed. Its effect depends on the preset;
check which settings it removes and which steps you must complete manually.
If apply or remove fails or is interrupted, some settings may already have changed: fix the reported
problem and repeat the command. Do not delete installation records or backups to bypass a failure.

## Resolve conflicts and interruptions

If another App operation is running, wait for it to finish. If Shine reports that files or settings
changed after review, review a new plan. If installation or upgrade stops partway through,
check which changes took effect before retrying. Recovery leaves completed changes in
place, including removal of stale files. It does not run skipped post-upgrade
actions. If the preset normally reloads your application, check whether you need to restart it.

Check that the new path is free before approving a move. For whole-file copies, local edits to
the old file block the move. For JSON merge, local edits to managed keys block the move.
Personal keys can stay in the old file when the managed settings move. For generated files,
check the old backup before approval.
A missing or changed backup may need manual repair. `shine app recover` cannot recover a
generated-file move.

If a static file changes both destination and install mode, uninstall the old installation before
installing at the new path. To switch between whole-file copy and JSON merge at the same path,
keep the original administrator requirements until the switch is complete.

To switch from JSON merge to whole-file copy, first save any settings outside Shine’s managed
keys and remove them from the destination. If you previously kept a key personal, review the
switch interactively. The plan lists the choices you will give up, even for keys you have deleted.
Approval replaces the entire file, and uninstall will delete it. For an unattended switch,
uninstall the old category first and review a fresh installation. For a switch from copy to JSON merge with an
existing installation backup, uninstall the category to restore the original file, then reinstall.

### Recover an interrupted App operation

An interrupted operation may block further changes; read-only commands remain available. Run:

```bash
shine app recover
```

Review the recovery plan and any administrator access it requests. Recovery completes or rolls back
the operation only when the affected files still match the recorded state. It preserves later
changes, including unrelated JSON settings, and stops on conflicts. If a switch between whole-file
copy and JSON merge was interrupted, even a change to a personal key can block rollback.
Back up and inspect the named files before resolving conflicts. Recovery files can contain
sensitive configuration. Do not edit or delete recovery state manually. After resolving a conflict,
run recovery again and review the new plan.

If Shine finds both private-secret and ordinary file journals, it handles secret files first. If a
missing App fingerprint key is reported, restore it from a backup of the same configuration directory.
If the ordinary journal remains, run `shine app recover` again and approve its plan separately.
Automation can use `--yes` after review (one transaction per invocation).

If an interrupted upgrade removed a category’s last installation record, `shine upgrade`
will no longer select it. After recovery, preview `shine app install <category> --dry-run`.
Check the destinations before reinstalling the category.

If an upgrade stops while adding a JSON file that requires administrator access, the file
may exist without an installation record. `shine app recover` cannot undo that write.
Back up the file and review `shine app install <category> --dry-run` before reinstalling.

### Downgrade or migrate an older preset {#upgrade-and-downgrade}

<span id="migrating-legacy-app-metadata-to-shine-2" />

If you plan to downgrade from Shine 3.0 to 2.x, follow the
[full backup and downgrade steps](./upgrading.md#downgrade-to-shine-2). If only App records need to
be removed before returning to an older Shine release (2.7.x or earlier, or after choosing personal
JSON keys), back up your files, finish any pending recovery (`shine state check` / `shine app recover`),
and uninstall those App categories with the newer binary before replacing Shine. Installing an old
binary, resealing encrypted sources, or using `--replace-managed` cannot convert records; do not
delete them or edit their version to bypass compatibility checks.

If Shine reports incompatible 1.x metadata in an external preset or overlay, preview and convert it
with `shine preset migrate --dry-run` and `shine preset migrate`; see
[migrate a 1.x source](./author-presets.md#migrate-a-1x-source).

## Manage secret files {#managed-secret-files}

App presets can install encrypted workspace files and manage the decrypted files a service needs.
Keep plaintext out of the preset repository and decryption identities on the decrypting machine.
To author a preset, follow [Declare managed secret files](./author-presets.md#app-secret-files).

With `auto_decrypt` enabled, install and upgrade decrypt required files after approval and before
changing the category's destination files; unchanged files skip decryption. Read-only commands and
diffs show status without decrypting or displaying content. In an enabled SSH broker session,
decryption and hardware authorization happen on your local computer; otherwise the installing
machine uses its configured backend. Broker failure does not fall back to another backend.
Upgrade both SSH peers before using these presets; see [SSH file authorization](./ssh-secret-broker.md#file-secret-broker).

### Prepare service access

Unix defaults are the installing user's ownership and `0600`. The installing account must be able
to create the target and set its ownership. It also needs read access to each directory where Shine
adds, renames, or removes an entry. For example, when updating an existing secret file, Shine needs
to read its immediate parent directory. Higher directories that Shine only traverses need search
(`x`) permission.

To use a different service account, set the preset's optional `unix_uid`, `unix_gid`, and
`unix_mode` (`0400` or `0600`). For a different non-root owner, pre-create all parent directories
with search (`x`) permission for that UID, selected GID, or others. Supplementary groups or ACLs
alone are insufficient. Shine does not change existing directory permissions.

On Windows, secret files are private to the current user; omit Unix fields. Review permissions
before installing.

### Handle existing files and removal

- An unmanaged target is adopted only if its content matches the decrypted file. Different content
  is a conflict even with `--replace-managed`; no plaintext `.shine.bak` is created.
  On Windows, the installing user must own the existing file. Disable permission inheritance
  and keep a single allow entry for that user before retrying.
- Later local edits are preserved unless explicitly replaced. Uninstall removes unchanged secret
  files and preserves local edits. Turning off automatic decryption pauses creation and updates but
  leaves existing files managed. Removing a declaration requires `upgrade --prune-stale` to remove
  an unchanged old target; destination moves require handling the old installation first.
- After interrupted writes, review and run `shine app recover`. Do not delete Shine's private
  secret state or keys. Recovery may require manual inspection even if file contents look unchanged.

With automatic decryption off, you can use `shine env workspace export --format files` from the
installed workspace, explicitly selecting the mode and file group. Manual export refuses existing
files, uses private default permissions, and does not make them App-managed. Set service read
permissions yourself; later automatic installation can adopt identical files.

Containers still need plaintext at runtime. Shine does not start or restart them: recreate containers
whose file mounts need to pick up replaced password files, and stop dependent services before
uninstalling required configuration.

## Choose a built-in preset {#application-specific-setup}

<span id="surge-uri-subscriptions" />
<span id="clash-verge-rev" />

Browse [built-in application presets](../built-in-presets/index.md#application-presets) for optional
configurations and their prerequisites, customization, and removal steps.

---
title: Manage application configuration
sidebar_position: 2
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

If a preset changes an installed file’s destination, run `shine upgrade app/<CATEGORY>` to review
the move. Reinstalling stops at this point so the old file and its backup remain available.

To remove unchanged files no longer declared by the preset, add `--prune-stale` to the upgrade
command you review. Modified files remain preserved.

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
Use `shine app info <CATEGORY>` to see ownership. To reconsider personal keys that the preset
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
automatic generators. Use `refresh` to rerun a manual generator.

### Connect configuration to the application {#build-helper-resources}

If the preset asks for an additional setup step, run:

```bash
shine app artifact apply <CATEGORY>
```

This can change application settings. Follow the preset's instructions and review the plan. Some
presets also reload the application automatically after installation or upgrade changes files;
unchanged categories do not trigger these actions. Check any reported failures. A failed follow-up
action does not stop installation or upgrades for other categories; use `shine upgrade --verbose`
when you need successful output that the preset makes available.

To write these scripts, see [Custom presets](./custom-presets.md#application-artifact-runtimes).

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
metadata, or blocked [App code checks](./custom-presets.md#check-app-code-before-execution).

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
changed after review, review a new plan. A failed installation can leave some files installed;
check the reported results before retrying.

Check that the new path is free before approving a move. For whole-file copies, local edits to
the old file block the move. For JSON merge, local edits to managed keys block the move.
Personal keys can stay in the old file when the managed settings move. For generated files,
check the old backup before approval.
A missing or changed backup may need manual repair. `shine app recover` cannot recover a
generated-file move.

If a static file changes both destination and install mode, uninstall the old installation before
installing at the new path.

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
changes, including unrelated JSON settings, and stops on conflicts. Back up and inspect the named
paths before resolving them. Recovery files can contain sensitive configuration; do not edit or
delete recovery state manually. After resolving a conflict, run recovery again and review the new plan.

If Shine finds both private and ordinary file journals, it handles private files first. Restore a
missing fingerprint key from a backup of the same runtime. If the ordinary journal remains, run
`shine app recover` again with the same runtime and approve its plan separately. Automation can
use `--yes` after review. It covers only one transaction per invocation.

### Use an older Shine version {#upgrade-and-downgrade}

Shine 2.8 and later save App installation records that 2.7.x and earlier cannot read. Once you
keep a JSON setting personal, use Shine 2.14 or later to manage or uninstall the App.

If you use Shine 3.0 project disables, bound proxy rules or newer Shell installation records,
follow the [instructions for restoring a matching backup](./upgrading.md#downgrade-to-shine-2).
Uninstalling Apps alone leaves those changes in place.

If only App records are incompatible:

1. Back up configuration you want to keep. Use the newer binary to resolve protected files and
   pending recovery, then preview and complete App uninstall.
2. If uninstall stops, keep using the newer binary and the same runtime. On Shine 3.0, run
   `shine state check`. If an App journal remains, run `shine app recover` and review its plan
   before approving. Check again and repeat for any remaining App journal.
3. Preview and finish any remaining uninstall work before replacing the binary. Reinstall
   using presets supported by the older version.

Installing an old binary, resealing encrypted sources, or using `--replace-managed` cannot convert
the records. Do not delete them or edit their version to bypass the check.

### Migrate an older preset {#migrating-legacy-app-metadata-to-shine-2}

If Shine reports incompatible metadata in an external preset or overlay, preview with
`shine preset migrate --dry-run`, then review and run `shine preset migrate`. Migration backs up
metadata and preserves customized configuration files. Resolve items needing manual changes before
installing; see [migrate a 1.x source](./custom-presets.md#migrate-a-1x-source).

## Manage secret files {#managed-secret-files}

App presets can install encrypted workspace files and manage the decrypted files a service needs.
Keep plaintext out of the preset repository and decryption identities on the decrypting machine.
To author a preset, follow [Declare managed secret files](./custom-presets.md#app-secret-files).

With `auto_decrypt` enabled, install and upgrade decrypt required files after approval and before
changing the category's destination files; unchanged files skip decryption. Read-only commands and
diffs show status without decrypting or displaying content. In an enabled SSH broker session,
decryption and hardware authorization happen on your local computer; otherwise the installing
machine uses its configured backend. Broker failure does not fall back to another backend.
Upgrade both SSH peers before using these presets; see [SSH file authorization](ssh-transfer.md#file-secret-broker).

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

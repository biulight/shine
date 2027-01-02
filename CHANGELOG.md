# Changelog

All notable changes to this project will be documented in this file.
See [Conventional Commits](https://www.conventionalcommits.org/) for commit guidelines.

---

## [Unreleased]

## [3.0.0-rc.2] — 2027-01-02

This prerelease builds on RC.1. If you are upgrading from 2.x, read the
[migration guide](docs/manual/guides/upgrading.md) and the RC.1 breaking changes
below before replacing Shine. The stable updater skips release candidates.

### Breaking Changes

- Sys no longer installs or updates `managed-file` items. Replace external declarations
  with App presets or remove them. Review old files with `shine sys info <ITEM>`
  and release them with `shine sys disable <ITEM>` before installing replacements.
  `shine state migrate` checks pending operations. Use the indicated recovery command
  in the same runtime if migration stops, including `shine sys recover` for old file transactions.

- Before upgrading from RC.1, back up your runtime, external presets, startup files
  and recovery materials together. RC.1 supports runtime schema 2 and cannot
  migrate a schema 3 runtime back to schema 2.
- Run `shine state migrate` once per existing runtime. Schema 3 preserves changed
  generated scripts in backups. Move personal changes into an overlay or outside
  managed startup blocks before relying on them again.
- Use `sys list` for status, `sys enable` and `sys disable` for individual items,
  and `sys refresh` for startup integration and enabled settings. The old commands
  and forced profile replacement option have been removed. Run `sys detach` from
  the owner before switching runtimes.

- **Update Shine before updating an external macOS Sys preset.** RC.1 and 2.14.2
  reject `phase = "login"` even though the preset format still says `version = 2`.
  Confirm `shine --version` reports `3.0.0-rc.2` before using the new preset.
  Older binaries also cannot recognize the new login entry in `~/.zprofile`.
- Before downgrading, run `shine state check` and finish pending recovery with
  the version that wrote the changes. For an interrupted App operation, use
  [`shine app recover`](docs/manual/guides/app-presets.md#recover-an-interrupted-app-operation).
  RC.1 cannot read the new rollback records. Restore the matching runtime,
  presets, original startup files and recovery materials together.
- When Shine uses `sudo` to update an App `copy` file that is not world-readable,
  it preserves the existing group and mode. Before moving the original, Shine
  checks that the group can read the file and that you belong to that group.
  It refuses the update if either set-user-ID or set-group-ID is set.
- On Windows, each App generator, script hook or artifact can run up to 32 processes
  at once, including the script and its descendants. Reduce parallel workers if needed.
- `shine-core` callers matching `SysProfilePhase` exhaustively must handle `Login`.
  `SYS_PROFILE_PHASES` now contains three entries. Callers constructing
  `SysRecoveryReportV1` must supply `review_profile_scripts`.
- Update `shine-core` request initializers. Drop `force_profile` from
  `SysBootstrapPlanRequest`, `SysBootstrapBatchRequest` and `SysInitPlanRequest`.
  Supply `migrate` and `attached_only` on `SysInitPlanRequest` and `skip_admin` on
  `SysManagedPlanRequest`.
- If you use the internal `shine-core` runtime, update struct literals for
  `FileMetadata::unix_gid` and `SysManifest::removed_files`. Custom hosts supporting
  App file replacement, recreation or JSON merges must implement
  `PrivilegedFileSystemHost::create_app_file_in_state`. Create the file exclusively
  and honor the requested mode and group when supplied.
- For account-wide Sys detachment, replace `detach_account_sys_loaders` with
  `CoreRuntime<RealHost>::review_sys_detach`. Review the returned plan before
  passing it to `detach_sys_approved`.
- Update exhaustive matches and strict decoders for the new App variants.
  `PlanStepKindV1` adds `AppPersonalReceiptUpdate`, `AppMatchingReceiptUpdate`,
  `AppGeneratedFileUpdate` and `AppFileRecreation`. `RollbackSupportV1` adds
  `RemoveRecreatedIfUnchanged`, `RestoreAppStrategy` and `RestoreEditedCopy`.

### Features

- `sys list` checks enabled resources and connected startup scripts. Use
  `sys info <ITEM> --diff` or `info sys/<ITEM> --diff` for a private, read-only
  comparison. Shared Shell changes appear in `update --diff`.
- `shine update --diff` checks live managed settings and attached Sys scripts.
  `shine upgrade` refreshes existing attachments. Preview explicit attachment
  with `shine sys refresh --diff`. Both upgrade and refresh accept `--skip-admin`.
- Targeted Sys updates now check for overlapping destinations across enabled settings.
  Refresh and upgrade keep local edits without counting them as failures. If a managed
  file is missing, check `sys info <ITEM>` before attempting to restore a backup.
- Software-only bootstrap leaves startup files alone. If delivery fails after
  installation, retry with `shine sys refresh` without reinstalling software.

- macOS Sys presets can use `phase = "login"` with `shells = ["zsh"]` to load
  enabled integrations at the end of `~/.zprofile`, including in non-interactive
  login shells. Disabling the last login integration removes Shine's login entry
  and preserves personal commands.
- The Homebrew integration runs `brew shellenv zsh` when `HOMEBREW_PREFIX` is
  unset or empty. Standalone interactive shells get the same fallback through
  `~/.zshrc`. If the integration is already enabled, preview the startup files
  with `shine sys refresh --dry-run`, then run `shine sys refresh` and open a new login
  shell. If you have both Homebrew installations, check `brew --prefix` because
  the base Zsh profile now preserves their inherited search order.

### Bug Fixes

- On Windows PowerShell 5.1, Shine could report failure after applying an NRPT
  split-DNS rule. If `shine state check` reports a pending Sys operation,
  review it with `shine sys recover` in the same runtime before retrying.
- `shine sys info <ITEM>` and `shine info sys/<ITEM>` now omit the domain and
  DNS servers from saved split-DNS details.
- `env run` and `env secret seal` now reject `--dry-run` without `--file-group`.
  Previously, some argument combinations could run a command or replace an environment file.
- `shine update` now reports missing installed App files even when the preset has not changed.
  Recovery commands no longer suggest migrating before recovery.
- App reinstalls, upgrades and stale-file pruning now refuse to write or remove a
  symbolic link at the destination, including broken links and JSON merge targets.
  Inspect the link before retrying. `--replace-managed` cannot override this check.

- After rolling back a shell integration change, `shine sys recover` now recommends
  previewing `shine sys refresh --dry-run`. Generated scripts can still reflect the
  interrupted change even after the startup entries have been restored.
- When the installed Surge module differs from the reviewed preset, Shine now
  explains how to resolve the mismatch. Review local edits before running
  `shine app install surge` and retrying `shine app artifact apply surge`.

## [3.0.0-rc.1] — 2026-12-29

This first 3.0 release candidate is a prerelease. The stable updater stays on
2.x. To try the RC once it appears on GitHub Releases, select **Specific version**
in the [installation guide](docs/manual/installation.md) and verify that
`shine --version` reports `3.0.0-rc.1`. The rolling preview can change daily.

### Breaking Changes

**Before upgrading from 2.x**, pause automation and follow the
[upgrade and downgrade guide](docs/manual/guides/upgrading.md). Keep the matching
program and a private backup of the full runtime, project and environment files,
workspace definitions, startup files, installed files and their original backups.
To downgrade, finish pending recovery with the newer program, save subsequent edits
separately and restore the whole set at the original paths. Restoring just the program
and runtime can re-enable credential injection in a project.

- **Installation settings now belong to the user.** Review preset sources, overlays,
  Shell mode and installation destinations in the top-level fields of your user
  `config.toml`. Project overrides for these settings are ignored. `shine preset link`
  and `shine preset unlink` now change user settings even inside a project.
  For non-sensitive inputs to shared templates, `shine env set KEY VALUE --global`
  writes to the user's `[env]` table. Projects can still supply declared execution inputs.
  Without an explicit preset source, the default runtime uses built-ins even when
  selected explicitly. A custom runtime uses its own `presets/` directory.
- **Review old command wrappers before using them.** Enabled legacy wrappers require
  rebinding. Verify the executable on PATH and supply all mappings again. Noninteractive
  rebinding requires `--expect-target`. Stop scripts using `shine env proxy install --project`.
  Removing `--project` would create a user-wide rule. Projects can restrict injection but
  cannot grant it. Shine 2.14.2 cannot read new bound user rules and ignores the new
  project disable list.
- **Refresh installed Shell commands.** Run `shine upgrade shell/<CATEGORY>` in the
  owning runtime for Bun and Live commands. Shared Live scripts render with user
  settings. Declared Bun inputs can still come from the calling project. New launcher
  formats can require Shell manifest version 3, which 2.14.2 cannot read. Proxy and
  Shell Bun mappings cannot target `SHINE_CONFIG_DIR` or `SHINE_PRESETS`, even through aliases.
- **Review identity paths and encryption scripts.** Configure age identities in user
  settings. Relative identity paths there resolve from the runtime directory. Confirm
  the intended paths before removing obsolete project overrides. Automatic proxies
  stop if review is required. `shine env secret encrypt --from KEY` reads only from
  the destination's scope. For an intentional transfer, verify the recipients and
  omit `--from` and supply the value on stdin with `--set KEY_SECRET` and an explicit destination.
- **Check Windows SSH automation.** A single command with `--remote-shell windows`
  no longer requests a terminal by default, preserving native exit codes. Request a
  terminal with `-t` only when needed. Windows OpenSSH can report success on failure
  with a terminal.
- **Check channel-switching scripts.** `shine self upgrade` refuses to install an
  older major version, even when you specify a channel. To return to 2.x, follow
  “Downgrade to 2.x” in the [upgrade guide](docs/manual/guides/upgrading.md).
- **Rust clients** need to update exhaustive matches and receipt constructors.
  See [upgrading shine-core](core/README.md) before exchanging plans or actions.

### Features

- Bind a wrapper to its verified target and mappings. `--source project` requires
  all inputs from the nearest project. The rule applies to any project that meets
  this condition. The default `inherit` policy can use the complete user set when
  the project supplies none and has no retired overlay setting. Both reject partial
  project values, so a project host cannot silently pick up a personal token.
- `shine state check` reports interrupted App, Shell and Sys operations separately.
  Read each result even on exit code 0. Recovery distinguishes rollback from cleanup
  after a completed operation and rechecks the evidence before acting.
- `shine state migrate --dry-run` flags settings that need manual review. Ordinary
  migration keeps legacy project restrictions. Only after every machine using the
  project has stopped using 2.x, add `--convert-project-disables` to both the preview
  and the subsequent `shine state migrate` command to move verified restrictions to
  `[proxy].disable`.

### Bug Fixes

- Preset management works independently of unrelated project configuration.
  Pulling an implicit source no longer updates a parent repository. A same-named
  replacement preset cannot run teardown for an unrelated App installation.
- Installation and bulk upgrades recheck approved inputs after waiting for locks.
  Configuration writes share a lock in the selected runtime. Migration stops before
  changing project or workspace files if an App, Shell or Sys operation is unfinished.
  Keep the journals and backups until recovery finishes.
- When a workspace omits GPG or age settings, sealing looks for defaults in the
  selected workspace's project before falling back to user settings.
  Changing the effective backend or recipients invalidates the ordinary environment cache.
- If phone pairing succeeds but Shine cannot reload or save your settings, the pairing
  stays active. Shine shows how to append the new identity path to the current list
  without replacing other identities. Do not pair again.
- Fish loads the rendered script for sourced Native Live commands. Windows Bun launchers
  and Windows PowerShell 5.1 startup files handle non-ASCII paths. On macOS Bash 3.2,
  rerun `shine completions install` and open a new Bash session to restore completion.
- On Unix, App secret file updates no longer fail when the installing user can traverse
  but cannot read an unchanged ancestor directory. The account still needs read access
  to directories where Shine changes entries.
- On Unix, `shine self install` and copy updates after `shine self upgrade` now stop
  before replacing a protected copy if the source lacks read or execute permission
  for either the group or other users. To keep a private executable, choose a
  [user-writable destination](docs/manual/installation.md#install-an-additional-copy-of-shine).
- On Windows, [rsync transfers](docs/manual/guides/ssh-transfer.md) no longer mistake
  drive letters for remote hosts. Use `rsync` and `ssh` from the same MSYS2 installation.
  Downloads stop if Windows path normalization changes the destination.
- On Windows, `shine ssh` no longer starts a private control connection that could
  break forwarding. Transfers may ask you to authenticate again. If rsync cannot
  accept an SSH option containing spaces, use an SSH host alias. Switching to SCP
  can overwrite files. Windows Broker clients now accept absolute POSIX paths
  for remote workspace bindings in environment policies. The path must match exactly.
- On Linux and macOS, SSH closes its private control connection and cleans up the
  remote transfer socket. Interactive Broker approval no longer needs an extra keystroke.
- Declining the administrator prompt stops an App install before it distributes files. Sys
  removal avoids elevation when preserving a modified resource or dropping only a
  missing file's record. On macOS, `shine clear serve` checks that the legacy service
  is no longer loaded before reporting removal.

### Internal

- `shine-core` adds `PlanStepKindV1::SysMissingFileReceiptRemoval`,
  `ActionKindV1::MigrateLegacyShellLauncher` and two fields on `ShellLauncherReceiptV1`.
  Update strict decoders before sending new variants or receipt fields.

### Docs

- The English and Simplified Chinese guides cover [wrapper selection](docs/manual/guides/environment.md),
  [independent age recovery](docs/manual/guides/secrets-and-workspaces.md), and
  [SSH client and Broker requirements](docs/manual/guides/ssh-secret-broker.md).

## [2.14.2] — 2026-12-15

### Bug Fixes

- `shine upgrade` keeps changes grouped by preset when it regenerates a Shell command
  from a template. Unrecognized diagnostics stay visible next to the affected step.

### Docs

- The English and Chinese quick starts now use the built-in `utils` preset and show how
  to pass a variable to a single command without setting up a proxy.

## [2.14.1] — 2026-12-13

### Bug Fixes

- App upgrades, removal and recovery preserve exact numbers in JSON and JSONC files.
- App update checks focus on installed categories, include managed secret files and suggest
  a manual refresh only when the file is eligible. Targeted Sys upgrades no longer install
  missing items or select items from another OS.
- `shine preset pull` no longer updates unrelated Git repositories.
  Unlinking preserves unrelated TOML settings and comments. Preset migration accepts structured
  environment inputs written as arrays of tables.
- Preset trust review stops on an invalid Sys manifest. Preset tests distinguish setup failures
  from failed expectations and use the selected Sys category's platform.
- SSH file policies stay tied to their original target, even when two hosts use identical files.
  The broker rejects unreadable workspace sources. SSH preserves connection sharing options,
  and upload patterns handle literal brackets in working and home directories.
- Sealing secrets now uses one lock per workspace. Dotenv import catches conflicting filenames
  before writing. Export rejects values that Bun could misread across multiple lines.
- `shine env secret identity list` derives native age recipients from the keys. An unused
  Secure Enclave identity no longer prevents age from trying a matching software key.
  State migration checks existing GPG recipient lists before writing.
- Sys bootstrap checks shell compatibility before installation, finds Homebrew outside
  `PATH` and can retry an interrupted Ubuntu eza installation without prompting.
  Conditional profile fragments preserve multiline text.
- Concurrent first launches now share the same initial configuration.
  Self-uninstall checks generated scripts across shells and preserves shared or edited files.
  Uninstall completion includes installed targets whose preset sources are gone.
- Interrupting a terminal theme query restores terminal settings. Task previews quote
  arguments beginning with `=` for Zsh.

### Built-in Presets

- `setproxy` now defaults to HTTP. Replace `setproxy auto` in scripts with `setproxy http`
  or `setproxy sock5`. Both `setproxy` and `usetproxy` report Yarn failures.
- Clash Verge checks for concurrent edits before saving. Surge preserves quoted include URLs
  and comments and assigns unique names to subscription nodes.
- `ccenv` stops waiting when input ends during provider selection. Image batches continue
  when an output filename is too long.
- `shine-theme-sync` reports failed updates. If encoding fails, `copyfile` leaves the
  clipboard untouched.

### Docs

- The installation guide separates installation options from upgrade steps and links to
  recovery instructions for interrupted uninstalls.

## [2.14.0] — 2026-12-07

### Features

- When an App preset starts managing a JSON key you already use, keep your value or adopt the
  preset value. Shine remembers the choice. Unattended upgrades keep your settings, and
  `shine upgrade app/<CATEGORY> --review-keys` lets you revisit them later.
- The upgrade preview groups routine changes by preset and distinguishes code that runs during
  the upgrade from commands or startup code that will run later.

### Compatibility

- Rust consumers of `shine-core` need to adapt direct initializers for public plan and action
  types, including `PlanStepV1` and `ManagedJsonMergeSpecV1`, and handle the new
  `PlanStepKindV1::AppPersonalReceiptRelocation` variant in exhaustive matches.
- Shine 2.14 reads earlier App installation records. Once you keep a JSON key personal,
  use 2.14 or later to manage that App. Before returning to 2.13 or earlier, use 2.14 to
  finish any pending App recovery it recorded.

### Bug Fixes

- Update `serde_json` to 1.0.157 to address RUSTSEC-2026-0649.
- App upgrades and removals check destination and backup paths before making changes. JSON
  settings outside Shine’s ownership survive relocation and recovery.
- Shell and Sys operations preserve shared startup files and user edits across configuration
  switches, recovery and self-uninstall. On Windows, changing a split-DNS domain updates the
  managed rule, and a failed DNS query preserves the installation record for a retry.
- Preset migration, catalogs and completions honor the selected source and overlay. Export
  checks for conflicting output paths before writing, and packing catches missing App resources.
- Workspace migration honors the selected workspace. Dotenv export protects its inputs,
  sealing processes shared secret sources once, and command proxies preserve arguments.
- Saved tasks resolve their registry and executable consistently. Update checks report
  incomplete evaluations, and self-upgrade checks that the staged binary reports a valid
  Shine version before replacing the installed copy.

### Internal

- Release builds verify all six platform archives before publishing crates. Retried releases
  check the published crate checksums before continuing.

## [2.13.0] — 2026-11-29

### Features

- Preview which App files or Shell command links Shine would install with
  `shine install <TARGET> --dry-run`.
- `shine self upgrade` shows download progress in the terminal, including transfer speed and
  estimated time remaining when the archive size is known. Redirected output stays concise.

### Bug Fixes

- Catalogs, status and update checks now use a consistent view of the selected preset sources
  when an overlay changes during inspection. Explicit generator checks honor the latest trust grants.
- Shine checks that an existing App secret file can be secured for rollback before replacing or
  removing it. On Windows, adopting an existing file requires ownership and a private access list.
- `shine state migrate` validates configuration and workspace files before writing changes.
  Preset discovery and validation skip Git metadata, including worktree `.git` files.
- Unix privilege checks use the effective user ID even when the `USER` environment variable is
  missing or misleading. Self-upgrades reject release archives larger than 32 MiB.

### Internal

- CI reports Rust and preset line coverage. GitHub Release notes omit test and merge commits
  and group duplicate entries while retaining their commit links.

## [2.12.0] — 2026-11-23

### Features

- In the bundled `ccenv` Codex provider, select `gpt-6.2-astra` through the Fable alias
  and `gpt-6.2-sol` through Opus. Switching providers clears any inherited Fable mapping.

### Bug Fixes

- Browse App categories and Shell commands in compact catalogs. Use `shine app info <CATEGORY>`
  to see file status and destination paths, or `shine shell info <COMMAND>` for command details.
- Use `shine sys list` to browse available items and `shine sys status` to see their latest
  recorded operation results.
- On Unix, self-uninstall detects protected executables before cleaning up user state.
  Self-uninstall also skips linked shell startup files.
- Update the `url` dependency to 2.5.9 to address RUSTSEC-2026-0592.

### Docs

- Document the installer and package manager used by each supported bootstrap platform and
  the prerequisites to check before installation.

## [2.11.0] — 2026-11-17

### Features

- Add `shine sys init` to apply shell startup configuration for first use or update it later,
  without installing software or changing enabled integrations. Preview changes with `--dry-run`; open a new shell after applying.
- Filter system catalogs, interactive bootstrap choices and named selections by the target shell.
  Use `shine sys list --all` for the full catalog or explicit item IDs for a fixed installation set.
- Add official x86_64 Arch Linux bootstrap with a default `minimal` selection: Neovim, fzf, bat,
  eza and zoxide. Complete a full Arch system update first; Shine does not refresh package databases
  or upgrade the system.
- Install Docker Engine for Ubuntu `recommended` and `all` through Docker's official APT repository,
  including CLI, containerd, Buildx and Compose. Review removal of conflicting packages before
  approving; Shine verifies installation with `hello-world` without adding users to the Docker group.
- Configure `ccenv` providers and models through `shell/agent/cc.providers.toml`, including overlays,
  while keeping credentials in Shine's encrypted environment storage.
- Manage Surge General settings through `shine-general.sgmodule`, with explicit apply/remove and
  module-state checks. Import wGetCloud nodes from Surge's downloaded cache for offline use;
  a configured subscription URL takes precedence over the cache.
- Accept JSON5 decimal-point shorthand, extended string escapes and line continuations in
  `jsonc-to-json` transforms, while rejecting non-finite and overflowing numbers.
- Show native installer download progress and colored status on terminals, highlight top-level
  CLI failures, and present compact bootstrap approval summaries. Detailed review remains available
  with `--verbose`.

### Bug Fixes

- Restore Ubuntu 22.04 compatibility for Linux release binaries by building against glibc 2.35
  and checking both Linux architectures before uploading release assets.
- Simplify Bash/Zsh PATH setup instructions and make new Bash login files load `.bashrc` in
  interactive sessions, including SSH, while preserving existing startup logic.
- Explain Arch package database prerequisites and provide targeted HTTP-404 recovery guidance
  for recognized package download failures, preserving original errors and install-only behavior.
- Invalidate bootstrap approval when affected shell startup files or generated profile inputs
  change. Preserve unrelated startup files when switching Bash/Zsh integrations.
- Allow Bash/Zsh integration repair within the same second and resume committed profile cleanup
  after interruption without discarding user edits. Review pending cleanup and forced-profile
  backup permissions before execution.
- Plan the static fallback when an App generator is disabled, instead of requiring its runtime
  inputs or execution. Keep generator-backed refresh ownership checks intact.
- Read Surge module state as JSON and import wGetCloud nodes directly from the cache's `[Proxy]`
  section, avoiding dependence on provider policy-group names.
- Update the Fastfetch preset for current configuration syntax.
- Reject out-of-range numbers during JSONC-to-JSON conversion instead of silently writing `null`.

### Docs

- Publish updated English and Simplified Chinese manuals with separate built-in preset guides,
  a preset configuration reference, and task-focused installation, migration and recovery guidance.
  Replace the 2.10 snapshot with 2.11, retaining the 1.8 manual and Next.
- Complete Bash, INI and gitignore syntax highlighting and highlight Shine commands in examples.

## [2.10.0] — 2026-11-07

### Features

- Add `shine self uninstall` to remove managed resources for the selected configuration before
  removing verified Shine binaries. Preview with `--dry-run`. Personal settings, external presets,
  encryption identities and software installed by bootstrap are preserved.
- Use Ctrl+H/J/K/L to focus adjacent splits in Ghostty and in IdeaVim Normal mode. Ghostty passes
  the shortcut through when it cannot move focus. `Ctrl+\` opens a split to the right and `Ctrl+-`
  opens one below in Ghostty.

### Bug Fixes

- Check more file, network and environment accesses in App scripts, including calls through saved
  builtins and aliases. Distinguish these from locally replaced functions and bound the work spent
  checking deeply nested declarations. Run `shine preset lint <PATH>` on external presets before using
  them with 2.10. A confirmed undeclared access blocks execution.
- Use the recorded installation strategy when uninstalling an App whose preset has changed.
  Remove the empty installation record after the last ordinary and secret receipts are cleared,
  including when uninstalling one category at a time.
- Show which generator-backed files `shine update` skipped or could not check, and which external
  or overlay sources need trust. Interactive Plan confirmation now explains when approval covers
  only the current operation.

### Docs

- Publish the English and Simplified Chinese 2.10 manuals with uninstall, upgrade and preset
  review guidance. The version selector also offers the 1.8 manual and Next.

## [2.9.0] — 2026-11-02

### Features

- Install rolling preview builds directly with the Unix and PowerShell release installers.

### Bug Fixes

- Install Ubuntu Yazi from the official stable APT repository without requiring Rust or Cargo;
  existing installations remain detected and skipped.
- Render tabs in system installer logs as four spaces to preserve readable indentation.

### Docs

- Update English and Simplified Chinese installation and system bootstrap guidance, and publish
  2.9 stable documentation snapshots, replacing 2.8 while retaining the 1.8 manual.

## [2.8.0] — 2026-11-01

### Features

- Add App metadata v3 secret-file declarations with optional automatic decryption, equal-content
  adoption, protected ownership checks, explicit replacement and interrupted-operation recovery.
- Add policy-bound SSH file release with local GPG/age authorization, bounded binary transport,
  and `env workspace export --format files --secret-broker`.
- Stream system installer output with item labels, terminal colors, and single-line progress;
  retain bounded diagnostic tails without aborting verbose installers.

### Bug Fixes

- Run Ubuntu Atuin installation non-interactively and detect its default installation directory.
- Repair Ubuntu Rust shell PATH integration and install pnpm without requiring Node.js or Corepack.
- Bound optional version probes and detach their terminal so an installed tool cannot stall detection.
- Preserve installer log alignment and progress replacement, and separate consecutive installations.
- Provide copyable, idempotent Bash and Zsh PATH setup commands in the Unix binary installer.

### Improvements

- Simplify lifecycle review and summarize ordinary built-in Shell installs, including non-sensitive
  environment requirements, while retaining detailed review for operations needing extra attention.

### Compatibility

- This minor release intentionally includes the compatibility changes below. Review the upgrade
  guide before updating clients, presets, or automation.

- SSH peers must both support protocol v4. File policies require explicit migration to policy
  format v2; existing environment policies remain readable. App writes use manifest v2, which
  older clients reject. Plan/approval/review schema v4 requires fresh review. Upgrade clients
  before installing metadata v3 presets. Do not reuse old approvals or downgrade clients against
  newly written App state. Rust integrations must adapt to the updated public types and recompile.

### Internal

- Move macOS release builds to supported runners and update CI dependencies.

### Docs

- Add English and Simplified Chinese 2.8 upgrade guidance and stable documentation snapshots,
  replacing the 2.7 snapshot and retaining the 1.8 manual.

## [2.7.2] — 2026-10-29

### Bug Fixes

- Recognize unchanged managed Windows split-DNS rules during upgrades and uninstall ownership
  checks, avoiding false user-modification warnings and unnecessary administrator requests.
- Prevent `preset new` from overwriting existing entries, including dangling symbolic links and
  files created concurrently, unless `--force` is explicitly supplied.
- Allow workspace secret file groups outside Git repositories on separate filesystems while
  continuing to reject ambiguous Git inspection failures before releasing plaintext.

### Internal

- Simplify system profile code checks and Shell profile/cache file preparation while preserving
  snapshot-bound approval, ownership checks and recovery behavior.
- Update GitHub Actions dependencies used by CI, documentation and release workflows.

### Docs

- Add English and Simplified Chinese 2.7.2 upgrade guidance and refresh the existing 2.7
  documentation snapshot with the split-DNS, template creation and file-group fixes.

## [2.7.1] — 2026-10-25

### Bug Fixes

- Invalidate environment caches when workspace input boundaries or source presence change,
  preventing stale secret release after a declaration is removed. Older ordinary and hybrid-local
  caches are rebuilt; the first run may require authorizing source decryption again. Existing
  encrypted sources do not need to be resealed.
- Bound hybrid key-decryption diagnostics for every backend. Suppress diagnostics by default while
  preserving live phone QR prompts and explicitly enabled phone messages; stop on output overflow
  without trying another backend.
- Finish fully converged upgrades without confirmation, state writes, background checks or lifecycle
  execution. Pending snapshot updates, profile repairs, stale entries, permissions and trust checks
  still follow the normal review path; explicit `--pull` still synchronizes sources.
- Recognize managed Windows Shell launchers under canonical drive and UNC paths without weakening
  foreign-launcher protection.
- Show complete Shell category snapshot differences, including helpers and metadata, once after the
  category's command details. Preserve distinct source and rendered-output changes.
- Keep text-diff lines separate around standalone carriage returns and missing final newlines.
  Explain CRLF/LF-only changes without hiding terminal controls or changing underlying file bytes.
- Preserve uniform line endings and final-newline presence during Preset metadata migration; reject
  mixed LF/CRLF rewrites with guidance. Mark managed-overlay previews as read-only and direct authors
  to migrate, commit and push the upstream checkout before pulling on consuming devices.

### Docs

- Simplify English and Simplified Chinese usage and secret-safety guidance, add 2.7.1 upgrade notes,
  and refresh the existing 2.7 documentation snapshot with the released fixes.

## [2.7.0] — 2026-10-24

### Breaking Changes

- Shell Bun and App generator, hook, and artifact `env` entries now require structured `source`,
  optional `target`, and `sensitivity` fields. Environment permissions are derived from those inputs.
  Legacy string arrays are rejected with migration guidance. Review `shine preset migrate --dry-run`
  before applying the explicit metadata conversion; commands do not automatically migrate sources.
  Installed launcher, receipt, recovery, and `env run --with` formats remain unchanged.
- Building from source now requires Rust 1.90 or later.
- App Bun scripts and local JavaScript/TypeScript dependencies now undergo declaration analysis
  before execution. Definite differences and parse failures block lifecycle operations and explicit
  generator evaluation, including with existing trust or `--yes`. Fix the declaration or script;
  coverage gaps remain advisory and do not imply runtime confinement.
- Version lifecycle Plan/approval/review and author Plan reports as schema 3, and lint/fixture
  reports as schema 2. Fixture input schema 1 remains supported; old approvals require a new review.
- Rust integrations using `shine-core` must adapt direct initializers and exhaustive patterns for
  public structs with new analysis fields, including `PlanV1` and `InspectionReportV1`. Updating
  serialized schema handling alone does not provide Rust source compatibility.

### Features

- Share bounded static analysis across App planning, explicit evaluation and `preset lint/plan/test`,
  with safe source locations, per-entry environment comparison and incomplete-report diagnostics.
- Summarize repeated advisory analysis diagnostics in ordinary text while retaining individual
  errors and full locations in detailed views. Grouping preserves full JSON diagnostics, original
  counts and warning exit behavior; it does not grant trust or approval, or reduce coverage gaps.

### Bug Fixes

- Highlight preset migration diffs with green additions, red deletions, and cyan headers on
  supported terminals, following existing terminal detection, `NO_COLOR`, and forced-color overrides.
- Preserve full diff content, including long lines, while escaping terminal controls in local and
  remote policy review. Report missing Shell scripts and snapshots during diff inspection without
  changing files, receipts or trust.

### Internal

- Modernize Rust APIs and enforce reliable test leak detection. Compile Unix-only administrator
  and test helpers only on Unix, removing unused-item warnings from Windows builds.

### Docs

- Add English and Simplified Chinese 2.7 upgrade guidance for metadata migration, App code checks
  and report consumers. Replace the 2.6 documentation snapshot with 2.7 while retaining 1.8 and Next.

## [2.6.0] — 2026-10-22

### Breaking Changes

- Remove `--purge` from top-level, App, and Shell uninstall commands. Remove the option from
  existing scripts: uninstall now includes internal cleanup in its reviewed Plan and dry-run.
  App category removal includes the entire internal category cache; whole-App and whole-Shell
  removal include their internal cache trees. Targeted Shell removal preserves extra cache files
  and sibling dependencies. External preset sources remain untouched, and protected or failed
  removals retain records and backups needed for retry.

### Features

- Export selected workspace secret file groups persistently with `env workspace export --format
  files --mode <MODE> --file-group <GROUP>`. All selected files decrypt before creation begins;
  existing targets and concurrent writes are preserved. Exported plaintext remains until you remove
  it, unlike temporary `env run` credentials. Git exclusion and private-file protections still apply.
- Support official prebuilt release binaries through `cargo binstall shine-cli`, with metadata for
  the six macOS, Linux glibc, and Windows targets. Use `--strategies crate-meta-data` to require
  official release assets.

### Fixes

- Escape terminal control characters in CLI reports, reviews, paths, labels, diffs, and failure
  notices. Preserve native path identities and whitespace; omit unsafe copyable hints instead of
  suggesting a different target. Configuration parser diagnostics no longer echo input values.
- Preserve PowerShell export values through pipelines, reject NUL-containing exports, retain
  helper failures, and propagate Unix signal exit status through environment proxies.
- Correct incomplete-install and update summaries, dry-run counts, retained-resource status, and
  receipt-based Sys status. Preserve underlying upgrade errors and report synchronization warnings.
- Include external preset overlays in completion and clarify effective source, export, and unlink
  behavior. Reject unsupported source paths and non-directory bundle-output ancestors safely.
- Preserve uninstall retry and recovery boundaries; reject invalid migration documents without
  mutation and validate App destination paths consistently.
- Align preset test fixture paths with native authoring behavior, including Windows.
- Update TLS certificate-validation dependencies for security advisories.

### Internal

- Consolidate runtime responsibilities and remove obsolete adapters and duplicate test logic while
  retaining lifecycle, approval, ownership, and recovery regression coverage.

### Docs

- Refresh English and Simplified Chinese manuals, add 2.6 upgrade guidance, and replace the 2.5
  documentation snapshot with 2.6 while retaining the 1.8 manual.

## [2.5.0] — 2026-10-16

### Features

- Add workspace version 3 secret file groups with binary-safe GPG, age, and hybrid sealing.
  Select repeatable `--file-group` mappings and `--mode` to encrypt files for Git or temporarily
  restore them around `env run`. Verified `--remove-plaintext`, metadata-only `--dry-run`, private
  creation, conflict locks, and ownership-aware cleanup protect signing and build credentials.
  Version 2 workspaces remain supported; upgrade all clients before adopting version 3, which older
  clients reject. Hardware authorization and real Android signing remain unverified.

### Fixes

- Preserve literal hashes, quotes, backslashes, and whitespace in single-line backtick-quoted
  dotenv imports. Reject malformed or multiline quotes and unsupported interpolation before writing.
  Create imported files privately and preserve existing outputs, dangling links, and concurrent writes
  unless `--force` is supplied.
- Remember absolute `self install --dest` paths so upgrades synchronize the same installation
  even when invoked from another directory.
- Resolve top-level App and Shell uninstall targets from installation receipts when their Preset
  sources are missing; report ambiguous bare names and accept explicit `app/` or `shell/` prefixes.
- Avoid duplicate PATH entries when reloading generated Sys profiles, including paths with spaces
  or shell pattern characters.
- Reject executable suffixes in new Windows environment-proxy names; existing suffixed proxies
  can still be uninstalled. Preserve launchers changed concurrently during uninstall.
- Reject Git overlay linking inside Shine projects before changing configuration or the shared
  mirror; use a local overlay path for project-specific customization.
- Refuse unmanaged or linked Git overlay checkouts and metadata. Successful synchronization removes
  stale untracked and ignored overrides, including nested repositories; failed fetches retain the
  previous checkout.
- Preserve existing dotenv export outputs without `--force`, including files created during
  decryption and concurrent exports; secret-bearing outputs retain private Unix permissions.
- Protect `preset copy` and `preset export` from linked output files or subdirectories; forced
  writes preserve other hard-link names and concurrent non-force copies preserve the winner.
- Clean up incomplete SSH sessions when listener setup or starting the SSH process fails.
- Preserve IPv6 literal addresses in file transfers, using SCP for system rsync compatibility.
- Preserve remote paths containing spaces or shell punctuation while retaining rsync wildcard matching.
- Reject case and Unicode aliases in workspace file-group mappings and tracked Git targets,
  including missing working files and nested repositories. Keep wrapped command stdout unchanged.
- Clean up unchanged temporary credentials even after the child removes read permission. Treat
  targets already removed by the child as cleaned, continue other cleanup, and retain its exit status.
- Preserve phone QR authorization during binary age decryption and terminate encryption backends
  after pipe failures or excessive output.
- Preserve image inputs when forced batch outputs collide through case, Unicode, directory, or
  hard-link aliases.
- Prevent concurrent `preset pack` commands from replacing an output without `--force`.
- Update rustls to address security advisories.

## [2.4.0] — 2026-10-11

### Breaking Changes

- Use one env precedence order for all installations: builtin defaults, overlay baseline, global
  `[env]`, global env file, project `[env]`, project env file. Defaults remain runtime-only; existing
  entries are retained as explicit configuration. Review important projects and manually remove
  unneeded historical entries to inherit again. Add `env explain KEY` for hidden-by-default source
  chains and separate value/description provenance.

- Replace env write redirection with `--global`, `--project`, `--overlay`, and `--env-file` targets.
  Explicit targets can maintain shadowed values and report saving separately from effectiveness;
  implicit targets retain shadow protection. Env set/delete/secret encrypt reject old `--force`
  without writing, and managed overlay mirrors reject direct writes. Final snapshot checks and
  per-file locks protect concurrent config saves; encryption preflights before invoking tools.
  Update old scripts and review installed template changes through `update`/`upgrade`. Downgrading
  restores old ordering but does not restore deleted entries or updated installed artifacts.

- Remove `shine serve` and the `SHINE_APP_HTTP_DIR` App script variable. Artifacts no longer
  create or request permissions for an HTTP output directory. Use local rule files for Surge
  and Clash Verge, and state/cache directories for persistent artifact output. Remove an old
  background service with `shine clear serve`, including after upgrading with an unreadable
  configuration. Cleanup is repeatable and retains existing published files.

### Features

- Add maintenance advisories with per-invocation, minute, hour, and day schedules. Heavy checks
  run in a detached process and report on a later interactive invocation. Detect retained HTTP
  service registrations and loaded services, point to `shine clear serve`, and discard old
  results after cleanup. `shine state check` performs an immediate read-only inspection without
  loading configuration. Reminders and incomplete-check warnings use bold yellow where supported
  and a blank line before command output. Superseded explicit checks ask for a retry and exit
  nonzero without reporting completion. Existing required patch-upgrade behavior is unchanged.

### Bug Fixes

- Preserve user-edited App files selected for preservation before running generators. Serialize
  App, Shell, and Sys lifecycle operations so concurrent installs, upgrades, removals, and recovery
  retain each other's receipts and recheck approval against current state.

- Preserve workspace source order across plaintext and encrypted SSH broker values: later plain
  values suppress earlier secrets, and later secrets never expose earlier plain values without
  authorization. Reject malformed legacy Surge rule blocks before modifying the profile.

- Keep Sys bootstrap file inputs and working directories bound to the reviewed snapshot, stop
  child processes after timeouts or cancellation, and restore previous proxy files and
  configuration after an incomplete installation without overwriting concurrent edits.

- Preserve concurrent trust grants, revocations and SSH broker policy changes. Reject policy
  updates when the reviewed target changed or was removed while confirmation was pending.
  Import dotenv files with owner-only Unix permissions, including pending plaintext secrets.
  Make age identity `--force` generate and validate a private replacement before replacing the
  existing identity, retaining the old file when generation or validation fails.

- Reject linked environment sources during sealing to avoid leaving plaintext in another file.
  Force GPG output through stdout and reject empty ciphertext before replacing pending secrets.
  Serialize task saves and deletions before loading the registry so concurrent updates are retained.

- Keep static App files out of code-execution consent even when their names begin with
  `generator:`, `hook:`, or `artifact:`. Make Preset validation codes reflect the failed check
  independently of category names and diagnostic wording.

- Refuse project environment deletion when a variable has no local entry instead of reporting a
  successful no-op. Preserve apostrophes in native PowerShell script paths launched from Windows
  CMD; existing launchers migrate through reviewed upgrade while retaining legacy recovery bytes.

- Launch transformed Live Bun commands through one Shine process and bind rendering and declared
  environment values to their installation directory while preserving project overrides. Existing
  commands migrate through the normal reviewed upgrade and recovery workflow.
  Reserve sufficient main-thread stack for the Windows MSVC executable to prevent stack overflow
  during startup and installation.
  Preserve empty arguments, literal `--`, quotes and trailing backslashes when refreshed Live Bun
  commands run from Windows PowerShell 5.1.

- Preserve existing receipts when atomic replacement fails on Windows, synchronize runtime
  journal and receipt writes before returning, retain Unix profile permissions during Shell
  recovery, and treat shell metacharacters in generated profile paths literally.

- Stop local SSH transfer processes when their control connection closes or the relay is
  cancelled, including descendants on Unix. Resolve sudo users through the system account
  database on macOS and Unix, and retain the installation's runtime directory in all
  environment-proxy launchers while preserving project rules.

- Prevent App scripts from inheriting uncaptured overlay paths. Use macOS-compatible rsync
  progress flags, reject recursive proxies for Shine itself, and preserve proxy configuration
  and launchers when uninstall encounters an ownership conflict.

- Make Preset lint tolerate platform-limited App categories and check Windows PowerShell
  commands. Translate SSH connection options for SCP transfers, skip non-executable Unix
  PATH entries when installing environment proxies.

- Fix absolute filesystem permission identities and show familiar paths in Security Plans,
  preserving Windows drive and network-share roots. Mention external-code consent in the
  confirmation prompt only when the Plan lists external/overlay code.

- Compact protected App/Shell uninstall output by grouping App force guidance, omitting known
  unchanged cache steps and empty permission sections from default review, and keeping backup
  paths in verbose/force previews. Already-reported incomplete results retain nonzero exits
  without a duplicate generic error; unexpected diagnostics and other errors remain visible.

- Make App and Shell uninstall protection explicit with retained-resource details and incomplete
  summaries. App guidance explains forced file deletion, backup restoration, or managed JSON-key
  removal; Shell guidance identifies ownership conflicts without suggesting an unsupported force
  option. Actual partial/protected/failed uninstall returns nonzero; successful dry-run stays zero.

- Keep installed App categories visible when their Preset sources disappear, explain retained
  category/file receipts in list, update, and upgrade, and allow targeted uninstall of missing
  external sources. Uninstall previews identify user modifications and recorded backups;
  receipt-owned JSON keys remain distinct from unrelated content.

### Docs

- Publish aligned English and Simplified Chinese 2.4 manuals with environment-layer migration,
  explicit write targets, HTTP service cleanup, and lifecycle preservation guidance. Replace the
  2.3 documentation snapshot while retaining the 1.8 manual and Next documentation.

## [2.3.1] — 2026-10-06

### Bug Fixes

- Distinguish managed Sys dry-run previews from executed changes with explicit dry-run headings
  and `would update`/`would remove` labels; successful uninstall now displays `removed`.

- Combine routine App and Shell preset cache writes into one internal maintenance summary in
  default upgrade reviews. Keep cache details in `--verbose`, with conflicts, preservation
  warnings, code boundaries, and required permissions still explicit. Place cache-only App
  permissions under maintenance and missing-source preservation notices under Warnings instead
  of presenting an App configuration update.

### Docs

- Refresh the English and Simplified Chinese 2.3 manuals with upgrade cache maintenance
  summaries, preservation warnings, and managed Sys preview and removal labels.

## [2.3.0] — 2026-10-04

### Features

- Allow explicit human lifecycle Plan confirmation to authorize its external code for one operation
  without saving a trust grant. Automation and `--yes` still require existing trust; Shell live
  requires Development trust. Author capability statements no longer determine grant identity.
  Fix trust inspection and listing so optional missing statements do not appear as blockers.

- Separate Shine-derived operations, optional unverified author capability statements, and
  automatically classified unisolated code in security Plans. Empty permission tables and repeated
  command/script declarations are no longer required; managed environment inputs and Administrator
  authorization remain explicit execution contracts.
- Require target-local trust for every external App/Shell/Sys executable entry and bind snapshot
  grants to the complete effective category. Trust schema v2 requires existing v1 grants to be
  reviewed again; the unreleased earlier v2 shape is replaced in place. Source-scoped development
  trust still permits edits from an enrolled source while target, capability, source root, and source layer remain unchanged.
- Enforce compatible external Shell deployment: snapshot trust can deliver only snapshots, while
  live deployment requires development trust. Shared category updates review every affected
  installed command; existing live launchers remain installed and status reports required review.
- Upgrade Plan/approval, frontend review, authoring, pack, and bundle reports for typed code-boundary
  presentation. Default Preset templates no longer create empty or speculative permission tables;
  the compatible `--unrestricted` option no longer changes risk classification.

### Bug Fixes

- Point blocked external Shell commands to the exact command-scoped `trust inspect` and
  `trust grant` remediation accepted by the trust CLI.
- Summarize Security Plan filesystem effects by purpose while keeping user resources, blockers,
  recovery paths, and code authorization explicit; use `--verbose` for exact details.
- Derive App, managed Sys, and Shell profile upgrade permissions from actual file changes.
  Omit unchanged scopes and results from ordinary upgrade output, including `--verbose`;
  use `upgrade --verbose --full-plan` for the complete review and execution report.
- Preserve external Shell snapshot executable flags and repair permission-only drift on upgrade.
- Require exact source ownership for App generator refresh, including when `--force` is used.
- Reject Preset bundle outputs inside their source category through symbolic links or `..` paths.
- Preserve existing Windows configuration and manifest files when replacement fails.
- Switch managed Git overlays to the configured repository when relinking, and follow the remote
  default branch when no branch is selected.
- Forward project-only environment proxies outside their project without injecting values, and
  exclude PATH aliases of Shine bin when locating the real command.
- Save configuration and environment override files with owner-only Unix permissions, including
  private temporary files during replacement and env proxy rule changes.
- Preserve foreign Windows `.cmd` and `.ps1` launchers when installing an environment proxy;
  check all launcher destinations before writing any file.
- Bind generated App relocation approval to old-file removal, backup restoration, and old-path
  administrator requirements; reject changed or incomplete backup state before execution.
- Close Core subprocess stdin after writing so children waiting for EOF can finish.
- Drain encryption output while writing plaintext so large GPG/age payloads cannot deadlock on
  full pipes; terminate and reap failed encryption processes.
- Retain external App helper executable flags in captured source and overlay copies, and bind
  those flags into Plan and snapshot-trust digests. Existing grants for executable categories
  may require renewed review.
- Execute App generators, script hooks, and artifacts from independent captured category copies,
  including helper and overlay files, so edits after review cannot replace the executed source.
  App source path variables now refer to temporary snapshots; persistent output belongs in the
  supplied state, cache, or HTTP directories.
- Enforce subprocess stdout/stderr limits while reading and terminate the child on overflow.
- Discover external Preset and overlay roots through symbolic links, and report broken root links.

### Internal

- Run Core tests and lint checks alongside CLI checks in CI and local verification hooks.
- Stabilize cross-platform test fixtures and terminal-theme timing checks.

### Docs

- Publish the bilingual 2.3 manual with capability and code-authorization guidance,
  source-scoped Development trust, upgrade review controls, App execution snapshots,
  executable-file trust, environment proxy behavior, and file ownership safeguards.
  Retain one stable documentation snapshot per major.

## [2.2.0] — 2026-09-15

### Features

- Group Sys bootstrap permissions by selected item, with separate shared-resource sections and a
  `--verbose` view for full snapshot identities and diagnostic codes.

### Bug Fixes

- Guide users through blocked external-code operations from trust inspection to explicit
  enrollment; make `trust inspect` group shared security scopes, render human-readable permissions,
  and report the appropriate next step for missing trust, invalid permission declarations, or fully
  trusted targets.
- Report safe Surge generator failure categories such as HTTP status, timeout, oversized response,
  and incompatible subscription content while continuing to redact URLs, response bodies, nodes,
  and arbitrary process stderr. Use a neutral subscription User-Agent so content-negotiating
  providers return URI data, and identify complete Surge configurations with actionable guidance.
- Point targeted refreshes of newly added generated App files to the required initial install.

### Docs

- Publish the bilingual 2.2 manual with grouped Sys bootstrap permission guidance, expanded Surge
  subscription setup and troubleshooting, and clearer external-code trust enrollment steps.

## [2.1.1] — 2026-09-13

### Bug Fixes

- Recognize executable command symlinks consistently during Sys planning and execution, so Ubuntu
  aliases such as `bat` pointing to `batcat` satisfy post-install detection.
- Allow target-scoped trust grants for external executable code whose validated Preset metadata
  explicitly declares an empty permission set, while continuing to reject missing declarations.
  This restores exported package-only Sys items such as Neovim and fzf when shared profile code is
  external.

### Docs

- Streamline the bilingual 2.x manual around user tasks and recovery guidance, highlight reversible
  App configuration, and refresh the 2.1 patch-release references.

## [2.1.0] — 2026-09-11

### Features

- Open the experimental phone identity pairing wizard on macOS, with a platform-native default
  desktop label and the same public plugin handoff used on Windows.

- Request native tagged recipients by default for phone identity setup, with explicit
  `--recipient-type phone` compatibility mode. Requires a desktop plugin and phone app with tag
  support; encryption to the resulting `age1tag` needs only age 1.3+, not the phone plugin.

- Add explicit workspace GPG/age hybrid sealing with one authenticated data ciphertext,
  local decrypt selection, isolated public recipient resolution, and encrypted per-backend caches.
- Allow personal workspace decrypt preferences in ignored `shine.config.local.toml`, with
  global fallback; keep remote SSH broker requests separate from personal project configuration.
- Bind sealing to captured workspace/source bytes with cooperating process locks and final
  comparisons; report partial multi-file completion without overwriting detected concurrent edits.

### Bug Fixes

- Diagnose hybrid age unwrap failures involving multiple phone identity stubs with actionable
  plugin upgrade and temporary isolation guidance, without retrying another backend.
- Generate native `age1tag` recipients for new Secure Enclave identities and migrate legacy
  `age1se` configuration, allowing age 1.3+ clients to seal for macOS recipients without installing
  `age-plugin-se` on the encrypting computer. Missing phone recipient plugins now fail with an
  actionable cross-platform sealing diagnostic.

### Docs

- Refresh the bilingual phone setup guide for the plugin's limited technical Beta, source
  installation, and validated platform/transport scope; retain experimental data restrictions.
- Clarify hybrid upgrade prerequisites for existing workspaces and group hybrid commands with
  the environment reference; publish the bilingual 2.1 manual and preserve the 2.0 snapshot.

## [2.0.3] — 2026-09-08

### Bug Fixes

- Handle GPG and age secret Base64 encoding internally, removing the external `base64` command
  requirement while preserving Shine ciphertext formats. Malformed Base64 now fails consistently
  across platforms.
- Report missing Shell template inputs as safe blocked authoring steps instead of generic failures,
  and select Zsh or PowerShell previews from the requested platform.

### Docs

- Clarify interrupted Shell recovery, Sys v2 Preset migration, phone pairing order, and workspace
  setup for agent secret safety.
- Refresh the bilingual 2.0 stable manual with the latest patch-release behavior.

## [2.0.2] — 2026-09-05

### Bug Fixes

- Use logical resource labels in Sys recovery Plans so private destination paths do not appear
  in resource descriptions; reviewed filesystem permissions retain their exact scope.
- Preserve foreign Shell launchers and report ownership conflicts separately from available updates.
- Keep installed Shell commands visible when their Preset is missing, preserving their files and
  records during upgrade and blocking shared snapshot replacement that would discard missing commands.

### Internal

- Centralized frontend inventory, inspection, Plan review, operation state, and safe progress events
  behind shared Core services, with one-shot human-reviewed execution and read-only adapter boundaries.

## [2.0.1] — 2026-09-05

### Bug Fixes

- Restored the reviewed secret-input versions when completing an approved generated App refresh,
  preventing the final freshness check from rejecting a valid approval.
- Kept generator-backed files with `auto = false` out of ordinary App upgrades and directed them
  to the explicit refresh workflow, with clear per-file status and completion reporting.

## [2.0.0] — 2026-09-04

This stable release promotes the 2.0 lifecycle security and recovery boundary after upgrade,
lifecycle, uninstall, and recovery validation on macOS, Ubuntu, and Windows. Read
[Upgrade from Shine 1.x](docs/manual/guides/upgrade-to-2.md) before upgrading an existing 1.x
installation. The complete 2.0 feature and breaking-change inventory is recorded in the release
candidate sections below.

### Features

- Added native/Bun script-form App lifecycle hooks that share the parent install or upgrade Plan,
  including declared environment inputs and the fixed App script contract. Clash Verge now uses
  this path to refresh current rule providers automatically after its managed files change while
  retaining the safe reselect-then-apply flow for changed subscription bindings.

### Bug Fixes

- Converged duplicate legacy App relocation receipts on the latest source record, so upgrading a
  1.8 installation consumes the reviewed action for the current destination, removes the stale
  receipt, and preserves the obsolete destination as an unowned user file.

## [2.0.0-rc.2] — 2026-09-04

This release candidate fixes issues found while reviewing and exercising 2.0.0-rc.1. It remains a
GitHub and Cargo prerelease, does not replace 1.8.x as `latest`, and is not offered by the stable
updater. Read [Upgrade from Shine 1.x](docs/manual/guides/upgrade-to-2.md) before installing it by
exact version.

### Bug Fixes

- Improved Preset validation, lint, test, plan, and migration diagnostics so actionable source
  locations, remediation, blockers, and summaries remain visible in both text and JSON workflows.
- Made authoring plans prioritize real validation and planning blockers instead of obscuring them
  behind secondary diagnostics.
- Closed reviewed lifecycle safety gaps: configuration upgrade now honors App failure counts,
  generated installs review and preserve fixed backups, Split-DNS transactions use one lock owner,
  and packing recognizes executable payloads only through typed metadata paths.
- Resolved App and Shell targets against the effective Preset snapshot, so installed overlay-only
  categories can be addressed consistently by top-level upgrade and inspection commands.

## [2.0.0-rc.1] — 2026-09-03

This is the first reproducible 2.0 release candidate. It is a GitHub and Cargo prerelease, does not
replace 1.8.x as `latest`, and is not offered by the stable updater. Read
[Upgrade from Shine 1.x](docs/manual/guides/upgrade-to-2.md) before installing it by exact version.

### Features

- Added `shine env secret identity init --phone` on Windows for guided `age-plugin-phone`
  pairing, with explicit transport selection, stable structured setup handoff, and ordered
  multi-identity configuration that preserves the existing secret backend and recovery policy.
- Added reviewed `shine preset migrate [PATH]` migration for legacy 1.x Preset metadata, with
  dry-run/text diff review, versioned content-free JSON reports, source revalidation, complete
  private backups, and conservative blockers for opaque permissions and Sys v1 dispatchers.
- Added `shine preset schema` to generate a versioned reference directly from shipped Rust report,
  fixture, and bundle types plus live Clap help, avoiding a handwritten schema copy that can drift.
- Expanded `shine.test.toml` synthetic host state with environment presence, opaque secret
  versions, files, runtime receipt documents, command detection, exact scoped trust grants, and
  administrator state. Test reports now expose the actual structured Plan sets used for comparison.
- Added fixture-tested App, Shell, and Sys authoring examples and exercise all three through schema,
  validation, strict lint, test, and deterministic pack gates in CI.
- Added `shine preset plan <CATEGORY> --platform <macos|linux|windows>` with versioned text/JSON
  authoring reports. It reuses static validation and Core lifecycle planners against deterministic
  empty in-memory state, exposing semantic steps, permissions, and blockers without loading active
  configuration, touching real HOME, executing Preset code, or producing a mutation approval.
- Added `shine preset lint [PATH]` with versioned text/JSON quality diagnostics for missing
  descriptions, legacy metadata, broad network scopes, and private-machine absolute paths.
  Validation errors always fail; `--deny-warnings` provides opt-in strict CI behavior.
- Added declarative `shine.test.toml` fixtures and `shine preset test <CATEGORY>`. Fixture cases
  assert platform-specific authoring validity, readiness, Plan sections, actions, and diagnostic
  codes against in-memory state without setup/teardown scripts or Preset code execution.
- Added deterministic `shine preset pack <CATEGORY> --output <FILE>` tar.gz bundles with a versioned
  hash/mode manifest. Packing rejects plaintext private-key candidates, private HOME paths,
  `node_modules`, symlinks, and undeclared executable files; fixture files are not distributed.
- Added snapshot-bound lifecycle Plan review and one-shot approval for App, Shell, and managed Sys
  install, upgrade, and uninstall. Protected commands now support `--yes` for automation while
  still rendering and revalidating the complete Plan before mutation.
- Added a dedicated snapshot-bound `sys-bootstrap` Plan, repeated `sys bootstrap --item <ITEM>`
  selection, and approval revalidation before detection, package/script execution, profile writes,
  or receipt mutation.
- Added specialized snapshot-bound Plans for App generator refresh, artifact apply/remove, and Sys
  profile enable/disable, with fresh state validation before executable code or profile writes.
- Added App lifecycle-hook `env` declarations so Plan fingerprints bind plain input hashes and
  opaque secret revisions without serializing environment values.
- Added versioned, target-local Preset permission declarations with strict static validation and
  migrated every built-in App, Shell, and Sys target.
- Added `shine trust inspect/grant/list/revoke` and owner-only, target-scoped external-code grants
  bound to the current code digest, trust layer, capability, and exact permission set.
- Added `shine app recover` to review and safely clean up or roll back an interrupted journaled App
  installation, including restoring an unchanged fixed backup after backup-aware creation, without
  overwriting destination or backup files changed after the interruption.
- Journaled receipt-owned, unprivileged static Copy updates during App install and upgrade, using
  same-directory transaction rollback material that is restored or removed only while unchanged.
- Journaled ordinary removal of unchanged, receipt-owned, unprivileged static Copy App files
  without persistent backups. Interrupted uninstall restores only unchanged rollback material
  while the original receipt remains, or removes it after receipt removal is durable.
- Journaled ordinary static Copy removal when the receipt owns a fixed persistent backup. Uninstall
  restores the user file through two fingerprint-bound moves; interrupted recovery restores both
  pre-uninstall paths before receipt commit or keeps the restored user file after commit.
- Journaled forced removal of user-modified, unprivileged static Copy App files. The modified file
  remains fingerprint-bound rollback material until receipt commit, and interrupted recovery also
  reverses an optional persistent-backup restoration without storing either file in the journal.
- Extended journaled ordinary, backup-restoring, and forced static Copy removal to administrator
  paths. Protected moves, cleanup, and recovery share the administrator lock and request elevation
  only when the reviewed Plan will mutate a protected path.
- Extended journaled static Copy creation, backup-aware creation, and in-place update to
  administrator paths. Protected writes, moves, mode restoration, receipt commit, and recovery hold
  one administrator lock; receipt-only recovery does not request elevation.
- Journaled App JSON merge install, in-place update, ordinary uninstall, and forced uninstall.
  Recovery restores or removes only declared top-level keys while preserving unrelated values
  changed after interruption; Action IR and journals contain hashes and key names, never JSON
  payloads.
- Journaled `upgrade --prune-stale` removal of unchanged App static Copy and JSON receipts by
  reusing the receipt-gated removal transactions. Interrupted pruning recovers through
  `shine app recover`; user-modified stale content remains preserved, and missing destinations use
  receipt-only cleanup.
- Journaled App static Copy relocation as one old-receipt/new-receipt transaction spanning the old
  destination, optional fixed backup, rollback material, and absent new destination. Interrupted
  relocation recovers through `shine app recover`, and the new receipt no longer inherits the old
  backup path.
- Journaled App JSON relocation as one key-owned old-receipt/new-receipt transaction. Recovery
  removes desired keys from the new destination and restores previous keys at the old destination
  before receipt commit while preserving unrelated current values at both paths; after commit it
  cleans only exact old rollback material.
- Journaled raw external Shell snapshot creation and replacement at the category boundary. The
  transaction binds deterministic stage/rollback trees, selected command receipt transitions, and
  a positive commit marker; recovery restores the old receipt view before dependent launcher
  rollback and blocks changed tree material.
- Journaled first-time Shell launcher creation for Unix symlinks, Unix Bun/live launchers, and
  Windows PowerShell/cmd shim pairs. `shine shell recover` reviews a separate recovery Plan and
  removes only unchanged transaction-created launcher resources, while preserving an exact
  receipt-owned launcher or any user-modified path.
- Journaled updates of unchanged, receipt-owned Shell launchers during install and upgrade. Old
  Unix or Windows launcher resources move to fingerprint-bound same-directory rollback material;
  recovery restores them before the new command receipt or keeps the replacement and cleans only
  unchanged rollback material after receipt commit.
- Journaled uninstall of unchanged, receipt-owned Shell launchers. Unix launchers and both Windows
  shims move to exact same-directory rollback material before receipt removal; a positive commit
  marker distinguishes completed removal from the crash window that reconstructs the old receipt
  and restores unchanged resources through `shine shell recover`.
- Journaled removal of the last-consumer Shell rendered file before command receipt deletion.
  Recovery reconstructs missing consumer receipts and restores only exact rollback material before
  the positive commit marker; live rendering now shares the lifecycle/recovery lock and refuses a
  pending journal.
- Journaled Shell cache and external snapshot uninstall plus Shine-owned profile sentinel
  reconciliation. `shine shell recover` restores only exact rollback material or owned blocks and
  preserves unrelated cache files, receipts, and profile edits made after interruption.
- Added `shine sys recover` for interrupted managed-file and split-DNS operations. Managed Sys
  actions now journal exact receipt transitions and recover only fingerprint-matching resource and
  rollback state.
- Journaled the shell sentinel changes made by explicit `sys profile enable/disable`. Recovery
  restores only Shine-owned blocks; generated profile composition keeps its explicit
  non-transactional three-way-merge boundary.

### Bug Fixes

- Kept `env secret decrypt` output byte-exact with no appended line ending, and suppress successful
  age progress diagnostics for default phone-plugin Developer USB and Wi-Fi unwraps. Optional
  guidance enabled by `AGE_PLUGIN_PHONE_MESSAGES=1` and explicit QR requests remain visible.
- Made `shine update` and `shine upgrade` report active Preset compatibility with logical source
  context. Update no longer turns App/Sys inspection failures into empty results, while upgrade
  blocks before any Plan or mutation when legacy metadata requires migration.
- Unified Shell Plan and execution ownership checks for receiptless 1.8 launchers. Compatible Unix
  launchers and Windows PowerShell/cmd pairs can now be uninstalled directly through the journaled
  transaction, while modified or foreign resources remain preserved.

### Known limitations

- This prerelease intentionally receives no implicit RC update channel. Install an exact RC or use
  the separately moving `preview` channel; stable checks continue to offer 1.8.x.
- Promotion to 2.0 stable remains gated on real 1.8-state upgrade, lifecycle, uninstall, and
  recovery smoke tests on Windows, macOS, and Linux. Please report compatibility failures through
  the [issue tracker](https://github.com/biulight/shine/issues).

### Breaking changes

- Protected mutation from external Presets now fails closed when a required permission declaration
  is missing or cannot be computed; non-interactive use must pass `--yes`, which conflicts with
  `--dry-run` where preview is available.
- Mutating `sys bootstrap` now requires default-No Plan approval in a terminal or explicit `--yes`
  for non-interactive use. Its existing `--dry-run` remains a separate preview.
- `app refresh`, `app artifact apply/remove`, and mutating `sys profile enable/disable` now require
  default-No Plan approval or explicit `--yes`. Generator and artifact processes now receive only
  their explicit `generator.env` or `[artifact].env` variables plus fixed `SHINE_APP_*` values
  instead of the full active `[env]` table.
- Untargeted `shine upgrade` no longer synchronizes the Sys shell profile implicitly. Use
  `shine sys profile enable/disable` to change that explicit state.
- Retired `allow_app_hooks` and `allow_sys_code`. They are ignored, removed on the next config save,
  and never converted into broad trust. Enroll reviewed external targets with `shine trust grant`.
- App list/info/update no longer executes generators by default. `app info`, top-level `info`, and
  targeted/global `update` accept `--run-generators` to evaluate automatic or manual generator
  output in memory without writing destinations or manifests. Default output warns when generated
  content was not evaluated; evaluation failures and missing external-code trust remain explicit.

## [1.8.0] — 2026-08-28

### Features

- Added Rust to Ubuntu and Neovim to Windows system bootstrap presets so all three default
  `recommended` profiles include a Rust toolchain and editor baseline.
- Added the portable `shine-preset-author` Agent Skill, `preset new sys`, and config-independent
  `preset validate` text/JSON reports for safe AI-assisted app, shell, and sys preset authoring.
- Added `shell install --dry-run` to resolve shell deployment plans without materializing files,
  links, manifests, snapshots, rendered content, or profile changes.
- Added exact `macos`, `linux`, and `windows` App/Shell preset selectors while retaining `unix` as
  the compatible macOS/Linux group.
- Added persistent `serve install/status/uninstall` support through a systemd user service on
  Linux and a limited current-user scheduled task on Windows.

### Bug Fixes

- Hidden the macOS-only Surge preset from App runtime actions on Linux and Windows while preserving
  manifest-driven cleanup of any existing installation.

### Docs

- Documented AI skill registration, static validation, and isolated authoring dry-runs in English
  and Simplified Chinese.
- Refreshed the homepage visuals and expanded both manual locales with guidance for on-demand
  encrypted credential injection and Windows Hello through external age plugins.

## [1.7.0] — 2026-08-24

### Features

- Added the cross-platform `image-tools` shell preset with safe batch compression, bounded resizing,
  and JPEG/PNG/WebP conversion powered by Bun.
- Added locked third-party dependencies for external and overlay Bun presets through a category-local
  `package.json` and `bun.lock`, shared by Shell commands, app artifacts, and generators.
- Added Bun installation and shell integration to the Ubuntu `all` system bootstrap profile.

### Breaking changes

- Bun preset launchers now disable implicit package installation unless the effective external
  script has a committed lock pair. Existing unlocked bare-package imports no longer download
  automatically and must add `package.json` plus `bun.lock`, or bundle/vendor their dependencies.

### Docs

- Replaced the manual homepage proxy example with the built-in image workflow and documented its
  commands, local defaults, batch output rules, and Bun prerequisite in English and Simplified
  Chinese.
- Highlighted the sealed workspace-secret workflow and its security boundaries for AI-assisted
  development in both manual locales.

## [1.6.0] — 2026-08-22

### Features

- Added `shine env workspace export --format dotenv` to resolve one workspace mode into a
  standalone dotenv file, with explicit secret inclusion, safe overwrite controls, and dry-run
  preview.

### Bug Fixes

- Identified the active system bootstrap item before administrator authorization or password
  prompts appear.

### Docs

- Documented workspace dotenv export and system bootstrap prompt attribution in the English and
  Simplified Chinese manuals, and clarified Shine's user-facing positioning and custom-preset
  examples.

## [1.5.0] — 2026-08-22

### Breaking changes

- System presets now require `version = 2`, with explicit `detect` and `install` metadata for
  every bootstrap item. The monolithic `init.sh` / `init.ps1` dispatcher and `shine sys update`
  have been removed; use the owning package manager or upstream tool to upgrade bootstrap software.
  Existing sys run records remain readable. See the system preset v2 migration guide.

### Features

- Added command-scoped shell installation and removal, allowing individual commands in a shell
  category to be activated, inspected, upgraded, or removed without disturbing installed siblings.
- Reworked system bootstrap around version 2 declarative presets, standard package providers, and
  composable profile integrations that can be enabled or disabled per system item.

### Bug Fixes

- Preserved command-scoped shell lifecycle receipts and completed shell-command candidates for
  dynamic completion.
- Improved system-preset permission diagnostics and made targeted updates accept verbose output.

### Docs

- Documented command-scoped shell presets, the system-preset v2 migration, standard bootstrap
  providers, and profile composition in the English and Simplified Chinese manuals.

## [1.4.0] — 2026-08-20

### Features

- Added per-file application preset destinations, including platform-aware user data directories,
  duplicate-destination validation, and safe relocation of existing managed files during upgrades.

### Bug Fixes

- Aligned `shine update` and `shine upgrade` around the same user-facing app categories and Shell
  targets, with accurate counts and detailed file or deployment output available through verbose
  modes.
- Improved the Clash Verge preset with managed local rule references, provider discovery from the
  effective merge configuration, and automatic connection rematching after a successful refresh.
- Corrected Ubuntu system-update guidance so existing software is not described as upgradeable by
  rerunning the no-op bootstrap installer.

### Docs

- Documented per-file destinations, Clash Verge local rule layouts and refresh behavior, compact
  update/upgrade reporting, and source-aware Ubuntu update guidance in English and Simplified
  Chinese.

## [1.3.0] — 2026-08-11

### Features

- Added an on-demand SSH secret broker that keeps decryption keys on the local machine, supports
  direct per-secret approval and exact workspace policies, and provides inspect and enrollment
  workflows for remote projects.
- Added `shine env workspace init --from-dotenv` to import dotenv files into mode-aware workspace
  sources while selecting which values should be sealed as secrets.
- Added multi-recipient GPG encryption for global and workspace configuration, including migration
  from the legacy single-recipient fields.

### Bug Fixes

- Made legacy workspace-recipient migration lazy so unrelated read operations do not rewrite
  project configuration.
- Preserved the authorized workspace snapshot throughout broker execution and made state migration
  consistent across dry-run and apply modes.

### Docs

- Published the searchable English and Simplified Chinese manuals as the authoritative command,
  configuration, guide, and troubleshooting reference.

## [1.2.0] — 2026-08-07

### Features

- Added transparent, allow-listed environment proxies for commands that read fixed credential
  variables. Proxies inject only their configured values into the child process and can be scoped
  or disabled per project without exposing secrets in the parent shell.

### Bug Fixes

- Restored `ccenv` decryption of encrypted provider credentials and preserved interactive GPG or
  hardware-token prompts while the credential is resolved.

## [1.1.2] — 2026-08-06

### Changed

- Corrected the minimum supported Rust version to 1.88 and made release asset builds and crates.io
  publishing wait for the reusable MSRV check.

## [1.1.1] — 2026-08-06

### Bug Fixes

- Declared Rust 1.86 as the minimum version. This was corrected to Rust 1.88 in the next release
  after the resolved `jsonc-parser` dependency proved to require it.
- Pinned `jsonc-parser` to `0.32.3`.

## [1.1.0] — 2026-08-05

### Features

- Added external shell preset deployment modes and a compact `shine list` column layout.

### Bug Fixes

- Updated the Qwen model mapping used by the built-in agent preset.

### Internal

- Published the CLI as `shine-cli` and the reusable, UI-agnostic shared library as `shine-core`.

## [1.0.0] — 2026-08-02

### Breaking Changes

- Simplified the everyday CLI around canonical `app/`, `shell/`, and `sys/` targets: top-level
  install/uninstall now share one target grammar, `list --available` provides a unified catalog,
  `info` can inspect uninstalled presets, and `upgrade [TARGET]` applies one selected resource.
- Replaced the `reinstall` flow with `install --replace-managed`, and grouped advanced operations
  under `preset new`, `app artifact`, `env secret`, and `sys bootstrap`. Superseded pre-release
  spellings are not retained as aliases.
- Standardized read commands around `list`, `info`, `status`, and `get`: `env show` is now
  `env list`, identity inspection is now `env secret identity list`, and overlay inspection is
  now `preset overlay info`.
- Grouped preset source management under `shine preset`: use `preset export`, `preset link`,
  `preset unlink`, `preset overlay ...`, and `preset pull` instead of the former top-level
  commands.
- Replaced the ambiguous `shine clear` command with `shine state migrate`, and renamed
  `update --refresh` to `update --refresh-release`.
- Removed all compatibility aliases for the superseded command names.

### Features

- Standardized `shine --version` on Cargo-style provenance output
  (`shine 1.0.0 (<commit> <date>)`) and the matching `1.0.0-preview` label for preview builds.
- Added `shine shell info <CATEGORY|COMMAND|CATEGORY/COMMAND>` with preset metadata, runtime
  requirements, declared environment names, and installation status.
- Added explicit `shine info sys/<ITEM>` routing for system item details.
- Added `shine preset copy <kind>/<name>` to copy one complete built-in preset into the current
  directory as an overlay customization starting point.
- Added optional fixed working directories for personal tasks through `shine task save --cwd`,
  while existing tasks continue to run from the caller's current directory.
- Expanded dynamic shell completion to installed and canonical targets, app artifact/refresh
  categories, recorded system-update items, and saved task names; completion path discovery is
  shared with the config module and remains read-only.

### Docs

- Reworked CLI help and documentation around the 1.0 command vocabulary and hierarchy.

## [0.40.0] — 2026-08-01

### Features

- Added generic app-file generators whose output participates in normal install, update, and
  upgrade hashing and safety checks, plus `shine app refresh <app-id> [file]` for explicitly
  refreshing manual generators without consuming short-lived provider access during routine
  update checks.
- The Surge preset can now fetch a Base64 URI subscription, convert compatible SS/VMess nodes
  into a `policy-path`-backed `Subscription` group, and retain the last-known-good generated file
  when a refresh fails.
- Moved the Surge profile include patch/unpatch artifact into the built-in Bun preset, with atomic
  writes, permission and line-ending preservation, symlink protection, and symmetric teardown.
- Reworked `ccenv` as a cross-platform Bun launcher for Claude Code. It now defaults to Codex
  through CLIProxyAPI, also supports DeepSeek and Qwen, forwards Claude arguments unchanged, and
  scopes provider credentials and model settings to the launched process.
- Added managed system configurations to `shine list` and expanded verbose update/upgrade output
  so skipped, current, and attention-needed resources are visible alongside available updates.
- Removed support for legacy project-local `config.toml` and `.env.toml` filenames; projects must
  use `shine.config.toml` and `shine.env.toml`.
- Removed automatic migration of the former global `~/.shine/env.toml`. Before upgrading, run a
  v0.39 binary once to migrate it, or move/merge its values into `~/.shine/shine.env.toml`.

### Bug Fixes

- Fixed update detection for changed or renamed embedded shell sources, including stale pre-Bun
  `ccenv` installations.
- Hardened app generators with explicit trust gates, bounded execution, HTTPS-only subscription
  URLs, environment allowlists, and credential-free diagnostics.

### Internal

- Added Bun tests and strict type-checking coverage for the cross-platform `ccenv` launcher and
  the Surge subscription/profile tooling.

### Docs

- Documented generated app files, explicit generator refresh, the built-in Surge artifact,
  process-scoped Bun `ccenv`, managed system status visibility, and the v0.40 config migration.

## [0.39.0] — 2026-07-19

### Features

- Added Git-managed preset overlays with depth-one force mirroring, so a personal overlay can be linked, pulled, inspected, and cleanly unlinked without replacing the main preset source.
- Reworked `shine ssh` / `shine local` transfers to use local-initiated `rsync` by default with `scp` fallback, SSH connection reuse, streamed native progress, glob support, overwrite protection, and dry-run previews. The local agent now supports Windows through a loopback TCP forward while Linux and macOS continue to use Unix sockets.
- Added explicit `--with KEY[=ALIAS]` and `--with-secret KEY[=ALIAS]` forwarding to `shine ssh`, including Windows session support, so selected local config values can be injected into a remote session without forwarding the whole environment.
- Added `post_install` hooks and explicit artifact teardown through `shine app unbuild`; app uninstall now runs teardown on a best-effort basis. The built-in Surge preset can manage proxy-group includes, and the new Clash Verge preset renders the active CVR 2.x subscription's Merge, proxy, proxy-group, and rule editor files.
- Added Bun-powered shell preset entries, including metadata/header descriptions and optional Shine env injection through generated managed launchers.
- Added `shine theme sync` to detect the active terminal background and export matching `SHINE_TERMINAL_THEME` / `BAT_THEME` values, with managed shell helpers for Unix and Windows.
- Added a minimal Ubuntu system-init profile for production servers, proxy-aware `shine sys init`, and read-only software update checks for Homebrew, apt, and winget, including proxy status reporting.
- `shine env show` now groups values by their configuration source.

### Bug Fixes

- Fixed Windows split-DNS reconciliation so normalized NRPT query values remain idempotent.
- Fixed Windows SSH sessions to load their PowerShell profiles before applying forwarded environment values.
- Fixed `shine sys init --proxy` so winget receives the configured proxy while update checks remain read-only.
- Fixed terminal-theme OSC 11 reads on macOS and Ghostty by using deadline-based `select(2)` reads with the correct terminal mode.
- Fixed environment writes so `env set`, `env encrypt`, and `env delete` refuse to silently write beneath a higher-priority override.
- Fixed Clash Verge subscription rendering for enhanced profiles and platform-specific installation/theme code for Windows builds.

### Internal

- Pinned Rust and Bun tooling with mise, added strict TypeScript checks for Bun presets, and refreshed dependencies.

### Docs

- Documented Git-managed overlays, the rsync/scp SSH transfer design, explicit SSH environment forwarding, Bun shell presets, Clash Verge subscription rendering, and terminal theme synchronization.

## [0.38.0] — 2026-07-12

### Features

- Added `shine app build <app-id>`, which runs an app preset's `[artifact].script` with a fixed `SHINE_APP_*` env contract plus the active `[env]` table passed as stored (no decryption). It never runs implicitly during `install`/`upgrade`, and script failures propagate as errors. The built-in `surge` preset was repurposed around this: `app install surge` copies `local-proxies.conf`/`local-rules.conf` into the Surge Profiles dir, and `app build surge` (via an overlay `build.sh`) patches the active profile's `[Proxy]`/`[Rule]` `#!include` lines.
- App categories can now declare a `post_upgrade` hook that runs after `shine upgrade` actually installs or updates at least one file in that category, plus a local HTTP server (`shine serve install/start/status/uninstall/url`) for serving app-managed resources under `~/.shine/http/`, including revalidation of previously served content.
- Added `shine task save/run/list/info/delete` and a top-level `shine run` alias for saving and directly executing personal shortcut commands (argv-based, no shell, exit code passed through verbatim).
- `shine self install`/`self upgrade` now auto-elevate via sudo when the destination isn't user-writable, instead of asking the user to manually re-run with sudo.

### Bug Fixes

- Fixed `shine sys` profile reconciliation (three-way merge and sentinel-block matching) to be CRLF/LF-agnostic, so a Windows-edited profile file no longer gets silently rewritten to LF on every run.
- Fixed `shine upgrade` section spacing (blank lines only between sections that actually printed something) and normalized checkmark-line indentation across Shell Presets/App Configs/Managed System Configs output.
- Fixed post_upgrade hook stdout to be opt-in (`show_output`) instead of an implicit "last hook in the sequence" heuristic, so unrelated hook success output no longer surfaces as a note.
- Fixed `shine info`'s app-file Source line to resolve through an active overlay, matching the shell-file equivalent.
- Fixed `shine sys`/self-install/completion to resolve the target home directory through the sudo-aware resolver instead of raw `HOME`, fixing the wrong home directory being used under sudo.
- Fixed color detection for warnings printed to stderr (e.g. during `shine update`) to check stderr support instead of stdout's.
- Fixed misaligned presets-note labels and managed system config item indentation in various status output.

### Internal

- Extracted a shared `install_core` module and a `preset_meta` core shared by app and shell metadata parsing; added a generic TOML manifest persistence module and a shared sentinel-block module used by both shell and sys profile handling.
- Split several large modules for cohesion: `update_check.rs`, `sys/commands.rs`, `sys/profile.rs`, `apps/mod.rs`, `shells/mod.rs`, and `show.rs`.
- Consolidated duplicated shell-quoting logic and test-helper setup, and documented that the ~800-line file-size guideline counts production code only (inline `#[cfg(test)]` modules are exempt).

## [0.37.0] — 2026-07-09

### Features

- Added `shine ssh` and `shine local download`/`upload`/`status` for transferring files and directories between machines over a session-scoped channel piggybacked on an interactive SSH session, with throttled progress output, directory transfers (tar-streamed, symlink-escape and traversal checks), overwrite protection, and `--dry-run` previews. The local side also runs on Windows (the remote host is always assumed Linux/macOS).
- Added an `age` secret backend for `shine env encrypt`/`decrypt`/`seal`, supporting multi-recipient encryption and Apple Touch ID (Secure Enclave) identities via `age-plugin-se`. Ciphertext is tagged so existing GPG secrets keep decrypting unmodified.
- Added `shine env identity init`/`show` to generate and inspect age identities, including `--touch-id` for Secure Enclave identities on macOS.
- `-r/--recipient` is now repeatable and `--backend gpg|age` selects the secret backend for `shine env encrypt` and `shine env seal`; `age_recipients` and `age_identity` config keys were added alongside the existing `gpg_key_id`/`secret_backend`.
- `shine update` now reports pending Git-managed preset and overlay pulls alongside pending config changes.

### Bug Fixes

- Fixed `shine sys init`/`upgrade` prompting for sudo even when nothing needed to change, by checking each admin-required item's up-to-date state before requesting authorization.
- Fixed `shine sys` split-DNS setup on Ubuntu to detect a disabled `systemd-resolved` stub listener and explain why split DNS can't take effect instead of reporting a false converge.
- Fixed `shine sys` drift detection for managed system resource environment variables.
- Fixed `shine info` shell diffs to use the same source `shine update` uses.

### Internal

- Split `secret.rs` into a `SecretBackend` trait plus GPG and age implementations, routed by ciphertext tag.
- Further split the `config`, `sys`, and top-level command-handling modules for cohesion (env commands and preset shims out of `main.rs`; sys data model and run-manifest out of `sys/mod.rs`).

### Docs

- Documented `shine ssh` / `shine local` and the age secret backend in the English and Chinese READMEs.
- Added ADR 0008 for the tagged-ciphertext secret backend routing decision.

## [0.36.0] — 2026-07-05

### Features

- Added `shine env seal` and `shine env run` for editable, layered workspace environment files with GPG-sealed secrets and transparent mode-specific caching.
- Added `shine env run --with` for injecting selected encrypted or plaintext config values into a child process without modifying the current shell.
- Added environment variable descriptions, sensitive-value redaction, preset-provided metadata, and detailed inline `{ value, description }` overrides.
- Added managed system resource drivers and expanded `shine sys list` / `shine sys info` to expose available init and managed items with their status and setup commands.
- Added overlay environment overrides and made overlays compose with embedded or external preset sources, including overlay-only categories.
- Added `shine pull` plus `update --pull` and `upgrade --pull` for safe, fast-forward-only updates of Git-managed preset and overlay sources.

### Bug Fixes

- Fixed project configuration discovery so sparse project settings inherit global values while retaining the documented source-priority behavior.
- Fixed privileged app uninstall state and serialized administrator-level filesystem operations across concurrent processes.
- Fixed filtered app category resolution when categories or metadata are supplied by an overlay.
- Fixed proxy status checks so environment changes supplied by an overlay are detected.

### Deprecations

- Legacy project `config.toml` and `.env.toml` filenames now warn that support will be removed in v0.40.0; rename them to `shine.config.toml` and `shine.env.toml`.

### Internal

- Split the CLI library, command handlers, and app, shell, system, and configuration implementations into focused modules without changing their command routing.

### Docs

- Expanded the English and Chinese READMEs for workspace environments, managed system resources, composable overlays, detailed environment values, and Git-managed preset updates.
- Added the maintainer knowledge base covering architecture, invariants, decisions, conventions, operations, and lessons learned.

## [0.35.0] — 2026-07-04

### Features

- Added the cross-shell `shine-env-export` helper for loading encrypted or plaintext Shine env values into the current shell session.
- Added `shine env export <KEY> --as <ALIAS>` to export a stored value under a different environment variable name.

### Docs

- Documented the `shine-env-export` helper and aliased env export workflow in the English and Chinese READMEs.

## [0.34.1] — 2026-06-26

### Bug Fixes

- Fixed JetBrains `.ideavimrc` `g` mappings to use consistent prefix across all configurations.
- Corrected `g/` mapping in JetBrains `.ideavimrc` that was previously mismatched.
- Upgraded `quinn-proto` dependency from 0.11.14 to 0.11.15 to resolve RUSTSEC-2026-0185 (remote memory exhaustion via unbounded out-of-order stream reassembly, severity 7.5).

## [0.34.0] — 2026-06-21

### Features

- Added OSC 11 terminal background detection to the managed Ubuntu and macOS sys profiles so interactive shells can keep bat's theme aligned with the active terminal.
- Added a bundled Shine Light theme for Ghostty and made it the default light appearance theme.

### Bug Fixes

- Fixed sys profile updates so UTF-8 BOM markers remain at the start of PowerShell profiles and profiles damaged by older versions are repaired automatically.
- Fixed sys profile installation to fall back to embedded templates when extracted external presets are stale.
- Added the pnpm global bin directory to the managed macOS sys profile PATH.
- Made release update checks tolerate transient failures and cache GitHub rate-limit responses to avoid repeated requests.

### Docs

- Documented terminal background theme synchronization and the bundled Ghostty Shine Light theme.

## [0.33.0] — 2026-06-14

### Features

- Added `shine completions install` for automatic `shine` command completion setup without installing presets, including dynamic preset category candidates.
- Added personal presets overlays so selected files can override embedded presets without switching to a full external presets directory.
- Split `shine sys init` shell integration into `pre` and `post` managed profile loaders so PATH and completion setup can run before user profile customizations while prompts and plugins stay near the end.
- Added `shine sys status` and sys init run tracking so previously initialized items can be inspected later.
- Added Rust and mise setup steps to the macOS sys init preset.
- Refreshed the bundled JetBrains IdeaVim preset with smartcase search, timeout tuning, and improved navigation mappings.

### Bug Fixes

- Fixed zsh completion setup so it initializes `compinit` when needed before registering `shine` completions.

### Docs

- Documented automatic shell completion setup, specific shell preset install refresh behavior, and the manual `shine completions <shell>` fallback.
- Documented presets overlays, `shine sys status`, updated macOS sys init items, and the `shine sys init` pre/post managed profile loader behavior.

## [0.32.0] — 2026-06-13

### Features

- Added `shine env export <KEY>` for shell-safe export code that decrypts `<KEY>_SECRET` when present and otherwise falls back to plaintext `<KEY>`.
- Added `shine env delete <KEY>` for removing stored env values from the active config.
- Improved `shine env encrypt --from <KEY>` so it stores encrypted output as `<KEY>_SECRET` by default, with `--set` still available for explicit targets.
- Added `gpg_key_id` as a default GPG recipient for `shine env encrypt`, with `-r/--recipient` available for per-command overrides.

### Docs

- Documented the new env secret export, delete, inferred encrypt target, and default GPG recipient workflows.

## [0.31.1] — 2026-06-11

### Bug Fixes

- Fixed update checks and self-upgrade requests to use the configured GitHub token and show GitHub API errors when release lookup fails.

### Docs

- Removed stale `shell/tools/test_tools` references from the English and Chinese README files and updated examples to the current `shell/utils/copyfile` preset.
- Updated the pinned `0.31.1` installer examples and version output examples in the README files.

## [0.31.0] — 2026-06-07

### Features

- Added top-level `shine install <CATEGORY>`, `shine reinstall <CATEGORY>`, and `shine uninstall <CATEGORY>` shims that resolve matching shell or app preset categories automatically.
- Added a `utils/copyfile` shell preset for copying a file's contents to the local clipboard via OSC52.
- Reworked system init profile handling so managed shell profile updates are merged from Rust while preserving user edits.

### Bug Fixes

- Fixed project-local config discovery so global `~/.shine/config.toml` settings do not override nearby `shine.config.toml` files.
- Fixed system init profile handling to preserve user customizations, accept uncommented default lines, and include Homebrew's zsh completions path.
- Clarified shell preset file counts in list output.

### Docs

- Documented the top-level install/reinstall/uninstall shims, the `copyfile` shell preset, and system init profile merge behavior.
- Updated the pinned `0.31.0` installer examples and version output examples in the README files.

## [0.30.0] — 2026-06-05

### Features

- Standardized summary and detail output across shell, app, list, and upgrade commands for more consistent CLI status rendering.
- Improved shell install and upgrade conflict reporting so blocked bin links show the existing entry, requested source, and a targeted reinstall command.

### Docs

- Removed stale fish shell support claims from the English and Chinese READMEs.
- Updated the pinned `0.30.0` installer examples and version output examples in the README files.

---

## [0.29.1] — 2026-06-04

### Bug Fixes

- Fixed shell installs from external presets so source-based commands are installed with the managed wrapper flow instead of being skipped or linked incorrectly.
- Fixed shell category uninstall so managed source wrappers are pruned along with the rest of the category.

### Docs

- Updated the pinned `0.29.1` installer examples and version output examples in the README.

---

## [0.29.0] — 2026-06-04

### Features

- Rendered `shine sys init` progress in Rust with compact per-item status rows, indented logs, summaries, and a lightweight status event protocol for sys preset scripts.

### Bug Fixes

- Fixed Ubuntu sys init Atuin profile initialization by loading the Atuin environment before running `atuin init`.
- Made sys init profile finalization report unchanged shell profiles as skipped instead of updated.
- Normalized Windows PowerShell shim paths so sourced commands such as `usetproxy` do not use `\\?\` verbatim paths.
- Improved sys init status alignment for long item names and trimmed empty version suffixes from status details.

### Docs

- Updated English and Chinese documentation for the new sys init execution model, status event protocol, and pinned `0.29.0` installer examples.

---

## [0.28.0] — 2026-06-03

### Features

- Added a Windows system init preset with selectable Rust, terminal tool, network, and JavaScript runtime setup steps.
- Added managed shell profile loaders for Windows and Ubuntu system init, including Yazi shell integration.
- Added a GitHub Light Default Ghostty theme and refreshed bundled Ghostty theme background customization.

### Bug Fixes

- Fixed Windows Atuin installation and PowerShell profile source path normalization.
- Fixed Ubuntu shell profile initialization targeting.
- Added SOCKS proxy support to GitHub release update checks.

### Docs

- Updated English and Chinese documentation for Windows system init support, managed profile setup, Ghostty themes, and the pinned `0.28.0` installer examples.

---

## [0.27.0] — 2026-06-01

### Features

- Added platform-scoped app preset metadata as a supported release feature, including platform-specific destination roots and file-level platform filtering.
- Split the bundled Docker app presets into `docker-engine` for Docker Engine daemon config and `docker-desktop` for Docker Desktop proxy settings.
- Added managed JSON key merging for app presets, with `docker-desktop` using it to update only the `proxy` and `containersProxy` keys in Docker Desktop `settings-store.json`.
- Added an implemented macOS system init preset with selectable Homebrew, terminal tool, editor, network, and JavaScript runtime setup steps.
- Expanded the Ubuntu system init preset with selectable Starship, zoxide, zsh-vi-mode, fzf, bat, eza, pnpm, mise, Homebrew, and ZeroTier setup steps.
- Moved sourced shell wrappers into the managed profile flow so helper functions are installed consistently with other shell presets.
- Refreshed the bundled Starship prompt preset with a more complete prompt layout and settings.

### Bug Fixes

- Avoided duplicate macOS zshrc setup during repeated system initialization.
- Avoided implicitly installing Homebrew when applying the Ubuntu recommended system init profile.
- Improved path display normalization and uninstall matching for app presets.

### Docs

- Documented the `docker-engine` / `docker-desktop` split, the Docker Engine vs Docker Desktop config-path distinction, and the new app-level `json-merge` install mode in the English and Chinese READMEs.
- Updated system init documentation for the implemented macOS preset and expanded Ubuntu tool set.

---

## [0.26.0] — 2026-05-30

### Features

- Added Windows PowerShell shell preset support, including native `setproxy` and `usetproxy` commands.
- Added a Windows `install.ps1` one-line installer for release assets.
- Added `shine upgrade --prune-stale` to remove managed app files whose preset source no longer exists.
- Added platform-specific proxy presets so PowerShell users get native `setproxy` and `usetproxy` scripts.
- Added a Windows PowerShell version of the `agent/ccenv` shell preset, so Claude Code provider setup now works in sourced PowerShell sessions as well as Unix shells.

### Bug Fixes

- Changed `setproxy` to keep Git, npm, and pnpm proxy behavior scoped to the current terminal session where possible; Yarn remains explicitly reported as a persistent config exception.
- Updated PowerShell PATH installation to write both supported profile locations on Windows, keeping `powershell.exe` and `pwsh.exe` in sync.

### Docs

- Documented the Windows installer, PowerShell proxy behavior, and session-scoped proxy defaults in the English and Chinese READMEs.
- Documented the Windows `ccenv` preset behavior, platform-scoped shell metadata entries, and dual PowerShell profile updates in the English and Chinese READMEs.

---

## [0.25.0] — 2026-05-20

### Features

- Added colorized status values in `shine info` output to make installed-state scans easier.
- Added expected-content diffs to `shine info` so drift is easier to inspect before reinstalling or upgrading.

### Docs

- Added a Chinese README and refreshed the `shine info` release examples in both READMEs.

---

## [0.24.0] — 2026-05-17

### Features

- Replaced forced preset installs with explicit `shine shell reinstall` and `shine app reinstall` commands.
- Added an IdeaVim keybind for the JetBrains "Find in Path" action.

---

## [0.23.1] — 2026-05-16

### Bug Fixes

- Fixed incorrect quick terminal keybind in the bundled Ghostty app preset.
- Binary installation now reports a permission error instead of silently ignoring it.

### Internal

- Various code quality improvements: stable content hashing, path-traversal validation, dead code removal, and refactoring of duplicate shell template logic.

---

## [0.23.0] — 2026-05-12

### Features

- Changed `shine info <target>` to show metadata and status by default, with `--verbose` preserving the previous full content output.

### Bug Fixes

- Collapsed the bundled Ghostty app preset to a single `ghostty` row in list and status output while still installing its config and theme files.

### Docs

- Updated README examples for the new `shine info --verbose` behavior and the aggregated Ghostty app listing.

---

## [0.22.0] — 2026-05-12

### Features

- Expanded the bundled `ghostty` app preset with paired `shine-light` and `shine-dark` themes, including optional background-image templating via `shine env`.
- Refined the default Ghostty preset styling by switching the shipped theme palette to Solarized and Alien Blood inspired variants.

### Bug Fixes

- Clarified `shine self upgrade --channel preview` status messaging when replacing a stable install with a preview build.

### Docs

- Updated the README release examples and Ghostty preset documentation for the new version and bundled theme files.

---

## [0.21.4] — 2026-05-10

### Bug Fixes

- Fixed `shine self upgrade --channel preview` so it no longer reinstalls the binary when the installed preview build already matches the current `+preview.<shortsha>` version.

### Docs

- Updated the preview self-upgrade documentation to clarify that matching preview builds are treated as up to date.

---

## [0.21.3] — 2026-05-09

### Features

- Added preset-driven `shine sys init` selection. System init presets can now define selectable items and named profiles in `presets/sys/<os>/shine.toml`, `shine sys init` offers an interactive multi-select in TTY sessions, and `shine sys init --preset <profile>` supports the same flow for scripts and automation.

### Bug Fixes

- Fixed a deadlock edge case where a failed `shine self upgrade` (e.g. GitHub API unreachable) would leave the update cache intact, causing every subsequent command to be permanently blocked by the "newer patch release required" gate until the network recovered. The cache is now cleared on upgrade failure so the next invocation either re-checks live or proceeds silently when the network is still down.

---

## [0.21.2] — 2026-05-09

### Features

- Renamed the top-level installed-content inspection command from `shine show <target>` to `shine info <target>`.

### Docs

- Updated the README examples and usage text to use `shine info`.

---

## [0.21.1] — 2026-05-09

### Fixes

- Read global `~/.shine/shine.env.toml` overrides even when no external `presets_dir` is configured, while keeping `~/.shine/config.toml` as the global config filename.

---

## [0.21.0] — 2026-05-08

### Features

- Added `shine env decrypt <KEY>`, so presets and shell helpers can decrypt base64-encoded GPG secrets from the active env config at runtime instead of duplicating decryption logic.
- Added `shine env encrypt --recipient <key-id>` to generate reusable base64-encoded GPG secrets from stdin, with `--from <KEY>` and `--set <KEY>` for encrypting and storing active `[env]` values directly.
- Added stable and preview self-upgrade channels, including `shine self upgrade --channel preview` for installing the moving `preview` prerelease and `--channel stable` for explicitly reinstalling the latest stable release.
- Marked preview binaries at build time so `shine --version` reports build metadata such as `0.21.0+preview.<shortsha>` while stable builds remain `0.21.0`.

### Internal

- Added a dedicated preview release packaging workflow that publishes fixed-name `shine-preview-{target}.tar.gz` assets from the release branch and injects `SHINE_VERSION_METADATA=preview.${GITHUB_SHA::7}` without changing stable archive names or update ordering.

### Docs

- Refreshed the pinned `install.sh` example to `0.21.0`.
- Documented that preview binaries report `+preview.<shortsha>` in `shine --version` while stable binaries keep the plain release version.
- Translated bundled preset comments and helper text from Chinese to English for the Vim, proxy, and tools presets.

---

## [0.20.0] — 2026-05-08

### Features

- Added an `agent` shell preset with `ccenv`, which configures Claude Code to use the DeepSeek provider from `shine.env.toml`.
- Added metadata for source-required shell helpers, so commands like `ccenv` can be exposed with clearer installed names and usage expectations.
- Added support for `DEEPSEEK_API_KEY_GPG_SECRET`, a base64-encoded GPG secret for `ccenv` that can be decrypted through reusable `shine env decrypt` GPG/YubiKey support at runtime.

### Fixes

- Clarified proxy helper activation by detecting direct execution and instructing users to source `setproxy` and `usetproxy` when needed.
- Updated the Claude Code helper to read `DEEPSEEK_API_KEY` from the active env config.

### Docs

- Documented the new `agent` preset, updated shell preset examples, and refreshed the pinned `install.sh` example to `0.20.0`.

---

## [0.19.0] — 2026-05-07

### Features

- Renamed project-local configuration to `shine.config.toml` and project env overrides to `shine.env.toml`, avoiding collisions with other tools' `config.toml` and `.env.toml` files.
- Made project config discovery walk up ancestor directories and resolve relative `presets_dir` values from the discovered config directory, so cloned presets repos work from the repo root or subdirectories.

### Docs

- Documented the new project config filenames, legacy compatibility behavior, and the pinned `install.sh` example for `0.19.0`.

## [0.18.0] — 2026-05-06

### Features

- Added `shine init` to initialize the current directory as a project-local presets source.
- Added current-directory config discovery and project env overrides for project-local preset repositories.

### Fixes

- Hid shell presets from `shine list` when the preset source exists but the managed bin symlink is missing, so the installed-only view only shows callable shell commands.

### Docs

- Documented project-local initialization and the refined `shine list` behavior.
- Updated the pinned `install.sh` example to `0.18.0`.

## [0.17.0] — 2026-05-05

### Features

- Changed `shine update` to show only available shell, app, and self updates by default, with `--verbose` preserving the full installed status view.
- Aligned shell preset status wording with app configs by showing installed shell presets as `up-to-date`.

### Docs

- Updated README examples for the focused `shine update` output and refreshed the pinned install example to `0.17.0`.

## [0.16.1] — 2026-05-05

### Fixes

- Fixed `shine self upgrade` so syncing a remembered `shine self install` destination copies from the newly installed binary path instead of the deleted backup path left behind by the running process.

## [0.16.0] — 2026-05-05

### Features

- Added `shine completions <shell>` for `bash`, `zsh`, and `fish`, so shell completion scripts can be generated for manual installation.
- Refreshed the bundled Ghostty preset with updated theme and background settings.

### Docs

- Documented shell completion generation and installation examples.
- Clarified that `shine` currently supports Unix-like environments with `bash`, `zsh`, and `fish`, and does not support Windows, PowerShell, or Elvish yet.
- Updated the pinned `install.sh` example to `0.16.0`.

### Fixes

- Added a top-level help description for `shine completions`, so the command is discoverable from `shine --help`.

## [0.15.1] — 2026-05-05

### Fixes

- Fixed `shine self upgrade` so the remembered `shine self install` destination is synced atomically and recreated when its parent directory is missing, avoiding a noisy warning for stale `/usr/local/bin/shine` paths.

## [0.15.0] — 2026-05-05

### Features

- Added `shine show <target>` to inspect installed app configs and shell presets, including metadata and full installed file or effective script content.

### Docs

- Documented `shine show` usage and updated the pinned install example to `0.15.0`.

### Fixes

- Fixed `shine upgrade` so external shell presets only upgrade commands that are already installed, preventing preset-only scripts such as `tools/test_tools` from being installed unexpectedly.
- Made shell template rendering fail fast when `~/.shine/rendered` cannot be written, instead of continuing and linking raw template scripts.
- Reduced default `shine upgrade` noise by hiding skipped app config rows while still counting them in the final summary.
- Reported shell template updates under **Shell Presets** and app template updates under **App Configs**, so entries such as `proxy/setproxy` and `docker/daemon.jsonc` appear in the section that owns the change.

## [0.14.5] — 2026-05-04

### Fixes

- Fixed `shine upgrade` so app configs that are already up to date, such as `app/docker/daemon.jsonc`, are skipped instead of rewritten and counted as updated.
- Preserved user-modified app config destinations during upgrade by skipping them instead of force-overwriting managed files.

## [0.14.4] — 2026-05-04

### Fixes

- Fixed `shine upgrade` for existing proxy installs so stale shell config blocks are refreshed with the `setproxy` / `usetproxy` source wrapper functions. Upgraded installs can use `setproxy` directly again without manually prefixing `source`.

## [0.14.3] — 2026-05-04

### Fixes

- Reduced `shine upgrade` output noise by printing a single external-presets note and one final summary.
- Added `shine upgrade --verbose` for expanded env-template checks while keeping the default output focused on actionable changes.
- Suppressed shell PATH status during `shine upgrade` when the shell config is already correctly configured.

## [0.14.2] — 2026-05-04

### Features

- Simplified external preset management commands: `shine export`, `shine link`, and `shine unlink` are now top-level commands, and the old `shine presets ...` entrypoints were removed.

## [0.14.1] — 2026-05-04

### Features

- Added bundled **Ghostty** app preset. `shine app install ghostty` now installs `config.ghostty` to `~/.config/ghostty/config.ghostty`.

### Docs

- Updated README app preset examples to include Ghostty and refreshed the documented preset layout.
- Added repo-local verification notes for sandboxed `shine` CLI checks, including `--target-dir target` and `SHINE_CONFIG_DIR` caveats.

## [0.14.0] — 2026-05-03

### Features

- **Command update flow refactor** — `shine self upgrade` now handles binary upgrades, while top-level `shine upgrade` force-updates installed shell and app configs.
- **`shine update` status preflight** — manual update checks now show installed config status before checking the latest release.
- **Simplified `shine list`** — the installed-only list now shows only configured items without status labels.
- **Env config moved into `config.toml`** — template variables now live under `[env]` in `~/.shine/config.toml`. Existing `env.toml` files are migrated automatically and removed after a successful migration.
- **Ubuntu `shine sys init` now installs Yazi** — the bundled Ubuntu system init preset now installs Yazi from the latest official release, pulls in the required preview/runtime dependencies, and creates an `fd` compatibility symlink for Debian-based systems that ship `fdfind`.

### Breaking Changes

- Removed the public `shine env upgrade` command. After changing env values, run `shine upgrade` to apply them to installed presets.
- Removed the public `shine env path` command because env values now live in `config.toml`.
- Removed the public `shine check` command. Use `shine update` for installed configuration status.

### Fixes

- **External shell template update detection** — `shine update` now reports updates for installed shell scripts when an external `presets_dir` template, such as `shell/proxy/set_proxy.sh`, changes and needs to be re-rendered with the current `[env]` values.
- **`shine self install` overwrite behavior** — installing from a newer binary now stages to a temporary file and atomically replaces the old destination. Running the already-installed system copy now fails with an actionable message instead of pretending to reinstall itself.

---

## [0.13.3] — 2026-05-03

### Fixes

- **`setproxy` / `usetproxy` now work without `source` prefix** — running `setproxy` directly in a terminal no longer silently drops environment variables. `shine shell install` now writes shell wrapper functions (`setproxy() { source ... }`) into the shell config sentinel block for any preset declared with `needs_source = true`, so proxy env vars are properly exported to the calling shell. The `proxy` category presets carry this flag automatically.

---

## [0.13.2] — 2026-05-03

### Features

- **`shine sys list` and `shine sys init`** — new `sys` subcommand group for system-level initialization. `shine sys list` enumerates available OS init presets and marks the current platform with a ▶ indicator. `shine sys init [--dry-run]` detects the running OS and executes the corresponding script from `presets/sys/<os>/init.sh`.

- **Ubuntu init preset** — idempotent bootstrap script that installs Neovim (from GitHub Releases tarball to guarantee v0.10+ — Ubuntu 22.04 apt only ships 0.6.x), AstroNvim, and Atuin (via the official installer). macOS has a placeholder stub.

- **Proxy host and no-proxy configurable via `env.toml`** — `PROXY_HOST` (default `127.0.0.1`) and `PROXY_NO_PROXY` (default `localhost,127.0.0.1,::1`) are now seeded into `env.toml` on first run and backfilled automatically into existing files on upgrade. Both `presets/app/docker/daemon.jsonc` and `presets/shell/proxy/set_proxy.sh` now use these variables, so changing the proxy host once in `env.toml` and running `shine env upgrade` updates all installed files.

- **`shine env upgrade` processes shell scripts** — previously only app manifest entries were re-rendered; shell scripts that declare `# shine-template: true` are now also processed. Rendered outputs are written to `~/.shine/rendered/shell/` so user-owned templates in `presets/` are never modified.

- **Rendered shell scripts isolated from presets** — shell scripts with template substitution are now rendered to `~/.shine/rendered/shell/<category>/` rather than being written back into the presets directory. This ensures external-preset users (after `shine presets export`) keep clean, editable templates. Existing bin symlinks that still point to the old presets location are migrated transparently during `shine env upgrade`.

### Fixes

- **`shine shell uninstall`** — now removes symlinks pointing to both the legacy presets location and the new rendered location, so no stale links are left after uninstall.

- **CI** — `open-main-pr` workflow job now handles PR creation permission errors gracefully instead of failing the entire workflow.

---

## [0.13.1] — 2026-05-02

### Fixes

- **`shine update` / `shine upgrade`** — update checks no longer fail just because `~/.shine/update-check.json` cannot be written. Shine now recreates the cache directory when needed, and treats cache persistence as best-effort after a successful GitHub release check.

## [0.13.0] — 2026-05-02

### Features

- **Shell preset rename support** — shell categories may now define `presets/shell/<category>/shine.toml` with `[[files]]` entries using `source` and optional `target`, so installed command names no longer have to match script filenames

- **Proxy commands renamed** — the bundled proxy preset now installs `setproxy` and `usetproxy` as the public shell commands while keeping the underlying script files as `set_proxy.sh` and `uset_proxy.sh`

### Docs

- Updated README examples and directory layout to show the new proxy command names and document shell preset `shine.toml` rename metadata

## [0.12.0] — 2026-05-01

### Features

- **`~/.shine/env.toml`** — new user-editable environment config file, seeded on first run with `HTTP_PROXY_PORT = "6152"` and `SOCKS5_PROXY_PORT = "6153"`. Values are substituted into preset files that use the new `template` transform (`@@VAR_NAME@@` placeholder syntax).

- **`shine env` subcommand** — manage env variables:
  - `shine env show` — list all variables and their values
  - `shine env set KEY VALUE` — set a variable, preserving existing comments
  - `shine env get KEY` — print a single variable value
  - `shine env path` — print the path of env.toml

- **`shine env upgrade`** — re-render all installed preset files that used the `template` transform with the current env values. Detects user-modified destinations (skips them with a warning) and supports `--dry-run`.

- **`template` transform** — new transform step for app presets (`transforms = ["template", "jsonc-to-json"]`). Replaces `@@VAR_NAME@@` placeholders from `env.toml`. Errors on undefined variables (all missing names reported at once).

- **Shell preset template support** — shell scripts may opt into substitution by adding `# shine-template: true` after the shebang. The `proxy/set_proxy.sh` preset now uses `@@HTTP_PROXY_PORT@@` and `@@SOCKS5_PROXY_PORT@@` so ports are driven by `env.toml`.

- **Docker preset updated** — `daemon.jsonc` now uses `@@HTTP_PROXY_PORT@@`; the `shine.toml` chains `["template", "jsonc-to-json"]` transforms so the installed `daemon.json` reflects the configured port automatically.

---

## [0.11.5] — 2026-05-01

### Fixes

- **`sudo shine app install` / `sudo shine presets link`** — config file and all paths containing `~` now resolve to the invoking user's home directory instead of `/root`. `sudo` resets `HOME` to `/root`; shine now detects `SUDO_USER` and looks up the real home from `/etc/passwd`. Affected: config file location, `presets_dir`, `app_default_dest_root`, `SHINE_CONFIG_DIR`, `SHINE_PRESETS`, and every destination path expanded by `shellexpand`

---

## [0.11.4] — 2026-05-01

### Fixes

- **`shine self install`** — permission-denied error now shows the full binary path in the hint (e.g. `sudo /home/felix/.local/bin/shine self install`) instead of the bare `shine` name that sudo cannot resolve

---

## [0.11.3] — 2026-05-01

### Features

- **`shine self install [--dest <PATH>]`** — copies the current binary to `/usr/local/bin/shine` (or a custom path) so `sudo shine` resolves correctly without specifying the full path

### Fixes

- **`shine check` / `shine list` / `shine presets`** — commands were silently unregistered in the debug binary due to the `Commands` enum deriving `Parser` instead of `Subcommand`; corrected to `#[derive(Subcommand)]`

---

## [0.11.2] — 2026-05-01

### Maintenance

- Upgrade **reqwest** `0.12.24 → 0.13.3` (TLS feature renamed `rustls-tls` → `rustls`)
- Upgrade **jsonc-parser** `0.26 → 0.32.3` (API: `parse_to_serde_value` now generic, returns `T` directly instead of `Option<T>`)

---

## [0.11.1] — 2026-05-01

### Fixes

- **`shine app uninstall`** no longer deletes files from a user-managed external `presets_dir`; preset cleanup is now skipped when `is_external_presets` is set
- **`shine presets export`** no longer prints the `shine presets link` tip when `presets_dir` is already configured in `config.toml` or via `SHINE_PRESETS`

---

## [0.11.0] — 2026-04-30

### Features

**File transforms in `shine.toml` — convert files during install**
- Declare a `transform` (or `transforms` pipeline) on any `[[files]]` entry to process a source file before it is written to its destination
- First supported transform: `jsonc-to-json` — strips `//` line comments, `/* */` block comments, and trailing commas from a JSONC file and writes valid JSON to the target path
- Combine with `target` to rename the file at the destination (e.g. `daemon.jsonc` → `daemon.json`)
- `shine check` compares the transformed output against the installed file, so editing a comment-only line in the source JSONC that produces identical JSON is correctly reported as **up-to-date** rather than an available update
- Install output annotates transform steps: `✓  daemon.jsonc  [jsonc-to-json]  →  /etc/docker/daemon.json`
- Invalid transform names fail at preset load time with a clear error, not mid-install
- Built-in docker preset updated to use the new mechanism (`daemon.jsonc → daemon.json`)

---

## [0.10.0] — 2026-04-30

### Features

**External presets — manage your own preset files outside the binary**
- Configure a custom `presets_dir` in `~/.shine/config.toml` (or via `SHINE_PRESETS`) to load shell scripts and app configs from the filesystem instead of the embedded binary
- `shine presets export` copies all built-in presets to `presets_dir`, giving you a starting point to customize
- `shine shell install` / `shine app install` install directly from the external directory when it is configured; the binary's embedded presets are bypassed entirely
- `shine check` and `shine list` reflect status against the external source: `UpdateAvail` is computed by comparing installed files against the filesystem copy rather than the embedded asset
- Command output annotates which preset source is active (external path shown in **bold cyan** when `is_external_presets` is set)

**Improved partial-category status in `shine check`**
- When a category has some files installed and some missing, `UpdateAvail` and `UserModified` now take priority over `Partial` so the most actionable status is surfaced; `Partial` is shown only when all installed files are otherwise up-to-date

---

## [0.9.0] — 2026-04-29

### Features

**`shine list` — show installed items at a glance**
- New top-level command that prints only installed shell presets and app configs, filtered from `shine check` output
- Displays two aligned sections (Shell Presets, App Configs) with the same status symbols as `shine check`
- Shows a compact summary footer; prints a helpful hint when nothing is installed yet

**`shine shell uninstall [CATEGORY]` — per-category shell uninstall**
- Optional positional `CATEGORY` argument scopes removal to a single preset category (e.g. `shine shell uninstall proxy`)
- Only that category's preset files and bin symlinks are removed; the PATH sentinel is preserved so other installed categories remain usable
- `--purge` with a category removes only that category's subdirectory; without a category the existing full-cleanup behaviour is unchanged
- Omitting the argument keeps the existing all-categories behaviour

**`shine app uninstall [CATEGORY]` — per-category app uninstall**
- Same optional `CATEGORY` argument for app configs (e.g. `shine app uninstall starship`)
- Uninstalls only that category's managed files and restores any `.shine.bak` backups; `--purge` removes only the category's presets subdirectory
- Omitting the argument keeps the existing all-categories behaviour

---

## [0.8.0] — 2026-04-29

### UX

**Terminal output beautification across all commands**
- `shine check`: bold section headers, aligned label columns, colored status text, dim paths with `→` arrow, Summary line uses `·` separator with per-status colors
- `shine app list`: name-aligned layout, dim file counts and hint text
- `shine app install/uninstall`: dim paths and arrows, unified **Done** summary with colored `·` separated counts
- `shine shell install/uninstall/list`: bold section headers, colored created/skipped/removed counts
- Added `bold()`, `dim()`, `cyan()`, `status_label()` helpers to `colors.rs`; all output degrades gracefully to plain text when stdout is not a TTY or `NO_COLOR` is set

---

## [0.7.0] — 2026-04-29

### Features

**`shine app info <CATEGORY>`**
- New subcommand that prints the description, destination, and file list for a single app category
- Shows `display_name`, source, target, and per-file description when available

**`shine app list` — improved output**
- Beautified layout with aligned columns
- Simplified to show only essential information

**`shine check` — per-file rows for explicit `[[files]]` categories**
- Categories that declare an explicit `[[files]]` section in `shine.toml` now emit one status row per file instead of a single aggregated category row
- Row label uses the new `display_name` field when set (e.g. `JetBrains/IdeaVim`), falling back to `{category}/{source}`
- Legacy and auto-collected categories keep the existing single-row aggregated behavior

### Presets

- Added `shine.toml` with `dest` for **archey4** and **fastfetch** categories
- **JetBrains**: migrated to explicit `[[files]]` declaration; removed `shine-dest` annotation from `.ideavimrc`; added `display_name = "JetBrains/IdeaVim"`

### Schema

- `shine.toml` `[[files]]` entries now support an optional `display_name` field to control the label shown in `shine check` output

---

## [0.6.1] — 2026-04-28

### UX

- ANSI colors are now applied consistently across all status-bearing output
- Added shared `colors` module (`✓` green, `↑` cyan, `~` yellow, `!` magenta, `✗` red)
- `shine app install` / `uninstall` — file-level status lines are now colored
- `shine update` / `upgrade` — result messages colored (success → green, warning → yellow)
- Colors degrade automatically to plain text when stdout is not a TTY or `NO_COLOR` is set

---

## [0.6.0] — 2026-04-27

### Features

**`shine check` — local config audit**
- Added `shine check` to display which app configs and shell presets are applied locally
- `shine check app` — one status line per app category with aggregated status across all files in that category
- `shine check shell` — per-script install status (preset file + bin symlink) plus PATH sentinel detection
- `shine check` with no subcommand shows both shell and app status

App status symbols:
- `✓` all files up-to-date
- `↑` shine has a newer version — run `shine app install`
- `~` user-modified or partial install
- `!` destination file missing (was installed, now deleted)
- `✗` not installed

Multi-file categories (e.g. `vim` with `dest = "~/.vim"`) are reported as a single unit

---

## [0.5.1] — 2026-04-27

### Features

- App preset categories now support a `shine.toml` manifest declaring `dest`, optional per-file `target` overrides, and `description` fields
- When `shine.toml` is absent the legacy `shine-dest:` annotation and default-root fallback are still used (backwards compatible)
- Added bundled vim preset with `shine.toml` (`presets/app/vim/`)

---

## [0.5.0] — 2026-04-25

### Features

**App preset management**
- Added `shine app list`, `shine app install`, and `shine app uninstall` for managing non-shell configuration presets
- App categories can now declare `presets/app/<category>/shine.toml` for directory-level install targets such as `vim -> ~/.vim`
- `shine.toml` supports both explicit file lists and whole-directory mapping when `files` is omitted
- App presets can declare a `shine-dest:` annotation for explicit install targets such as `~/.gitconfig`, `~/.ideavimrc`, or `~/.config/starship/starship.toml`
- Presets without an annotation now install under `app_default_dest_root/<CATEGORY>/<FILE>`, with `~/.config` used by default
- Existing unmanaged destination files are backed up to `*.shine.bak` before install, and matching backups are restored during uninstall
- Installed app files are tracked in `~/.shine/app-manifest.toml` so managed updates and removals stay deterministic

### Docs

- README now documents the new `shine app` workflow, destination resolution rules, backup behavior, and current bundled app presets
- README pinned-version install example updated to `0.5.0`

### Internal

- Added app preset fixtures for JetBrains IdeaVim, git, and starship

---

## [0.4.1] — 2026-04-25

### Fixes

- `install.sh` now resolves the actual latest GitHub release tag before building the asset download URL, so `SHINE_VERSION=latest` installs correctly
- `shine update` and version-gate failures now print clearer user-facing messages with proper exit handling

### Docs

- README pinned-version install example updated to `0.4.1`

### Internal

- Added `renovate.json` to automate dependency update management
- Added `CDLA-Permissive-2.0` to the cargo-deny license allowlist

---

## [0.4.0] — 2026-04-24

### Features

**GitHub Release self-upgrade**
- Added `shine upgrade` to download and install the latest GitHub Release asset for the current macOS/Linux platform
- Upgrade installs the matching `darwin`/`linux` and `x86_64`/`aarch64` asset, extracts the packaged binary, and replaces the current executable in place
- Successful upgrades refresh the local update-check cache so subsequent commands do not keep warning about the old version

**Update command coexistence**
- Kept `shine update` as the manual version-check command while adding `shine upgrade` as the install action
- Runtime update warnings now direct users to run `shine upgrade` when a newer release is available

**Release installer script**
- Added top-level `install.sh` for one-step installation from GitHub Releases into `~/.local/bin`
- Supports `SHINE_INSTALL_DIR`, `SHINE_VERSION`, and `SHINE_REPO` overrides for custom install locations, pinned versions, or alternate repositories
- Detects the current platform, downloads the matching `tar.gz` asset, installs `shine`, and warns when the install directory is not on `PATH`

**Release asset publishing**
- GitHub Actions now builds versioned Release assets for `darwin-x86_64`, `darwin-aarch64`, `linux-x86_64`, and `linux-aarch64`
- Tag builds upload packaged `shine-v{version}-{target}.tar.gz` archives together with `install.sh` to the GitHub Release

### Docs

- README now documents `shine update` vs `shine upgrade`, GitHub Release installation, and `install.sh` environment variables

### Internal

- Added release-asset selection and archive extraction tests for the new upgrade flow
- Stabilized config tests that mutate `SHINE_CONFIG_DIR` and `SHINE_PRESETS` under parallel test execution

---

## [0.3.2] — 2026-04-24

### Features

**Manual update check command**
- Added `shine update` command to manually trigger a version check against the latest GitHub Release
- Bypasses the 24-hour local cache, always fetches the current release from GitHub
- Prints the installed version alongside the latest; exits with an error if a required patch update is pending
- Other commands continue to use the cached check (no extra network round-trip)

### Fixes

- Added a 5-second timeout to the GitHub release HTTP request to prevent indefinite hangs on slow or unreachable networks

---

## [0.3.1] — 2026-04-24

### Features

**Suffix-free installed commands**
- Installed shell commands are now accessible without the `.sh` extension (e.g. `set_proxy` instead of `set_proxy.sh`)
- `~/.shine/bin/` symlinks now use the file stem; known extensions stripped: `.sh`, `.bash`, `.zsh`, `.fish`, `.ps1`
- Collision detection uses the stem, so `foo.sh` and `foo.zsh` in the same category correctly report a conflict

### Docs

- `shine shell list` footer now states that commands are available directly by name after installation
- Usage hints in all bundled preset scripts updated to omit `.sh` suffix

---

## [0.3.0] — 2026-04-24

### Features

**Runtime release update check**
- `shine` now checks the latest GitHub Release for `biulight/shine` before executing commands
- Latest release lookup is cached locally for 24 hours under the shine config directory
- Version comparison follows SemVer semantics
- Newer `major` or `minor` versions show an upgrade reminder and continue execution
- Newer `patch` versions require the user to upgrade before the command continues
- Network errors, API failures, and invalid cache state are ignored so normal commands still run

**Unified CLI versioning**
- The CLI version now reads from `[workspace.package].version`
- `shine --version` and the compiled package version stay aligned with the workspace release version

### Docs

- README now documents runtime update behavior
- README build output path corrected to `target/release/shine`

## [0.2.0] — 2026-04-23

### Features

**`shine shell list`** _(new command)_
- Lists all bundled preset categories grouped by subdirectory under `shell/`
- Displays per-script descriptions parsed from the leading comment block of each `.sh` file (lines starting with `# ` immediately after the shebang)
- Aligned two-column output: script name on the left, multi-line description on the right

**`shine shell install [CATEGORY]`** _(extended)_
- New optional `CATEGORY` positional argument; omitting it installs all shell presets (previous behavior)
- `shine shell install proxy` installs only `shell/proxy/` presets
- `--help` hints to run `shine shell list` to see available categories

**Auto PATH injection**
- `install` appends a sentinel-guarded PATH block to the detected shell config file (`~/.zshrc`, `~/.bashrc`, `~/.config/fish/config.fish`, etc.)
- Uses `$HOME`-relative path when `bin_dir` is under the home directory
- Bash/Zsh guard: `if [[ ":$PATH:" != *":$HOME/.shine/bin:"* ]]` prevents duplicate entries on re-source
- Fish: uses `fish_add_path` (idempotent by default)
- `uninstall` removes the sentinel block precisely; `--dry-run` leaves the config untouched
- Idempotent: a second `install` prints "already configured, skipped"

**New preset: `shell/tools/test_tools.sh`**
- Verifies that shine-installed shell tools are callable from the current environment

**Preset script comment headers**
- All bundled `.sh` scripts now carry a structured multi-line `# description` block immediately after the shebang, consumed by `shine shell list`

### Removed

- `shine shell proxy` standalone subcommand — superseded by `shine shell install proxy`

### Internal

- `cli/build.rs` added: registers `cargo:rerun-if-changed=../presets` so `rust-embed` recompiles when preset files are added or modified
- `presets::list_categories` and `presets::parse_script_description` public helpers
- `shells::path_export_snippet`, `append_path_to_shell_config`, `remove_path_from_shell_config` helpers
- Test count: 57 → 66

---

## [0.1.0] — 2026-04-23

Initial release of `shine`.

### Features

**`shine shell install`**
- Extract embedded shell preset scripts to `~/.shine/presets/shell/`
- Create `~/.shine/bin/` directory and populate it with flat symlinks to installed executable scripts
- Idempotent: existing correct symlinks and files are skipped on re-run
- Conflict detection: reports collisions without overwriting user files

**`shine shell uninstall`**
- Remove shine-managed symlinks from `~/.shine/bin/` (user-created symlinks with external targets are untouched)
- Remove embedded-asset preset files from `~/.shine/presets/shell/` (user-added files are untouched)
- `--dry-run` flag: print what would be removed without making any changes
- `--purge` flag: additionally remove empty managed directories (`bin/`, `presets/shell/`, `presets/`) after uninstall; never removes `config.toml`
- Fully idempotent: second run is a no-op

**Bundled presets: `shell/proxy`**
- `set_proxy.sh`: one-command proxy setup for system env, git, npm, yarn, pnpm
  - Auto mode: detects SOCKS5 availability, falls back to HTTP
  - Explicit modes: `auto`, `sock5`, `http`
  - Default ports: HTTP 6152, SOCKS5 6153
- `uset_proxy.sh`: one-command proxy teardown for all of the above

**Configuration**
- `~/.shine/config.toml` created automatically on first run
- TOML comment preservation on in-place updates (via `toml_edit`)
- `SHINE_CONFIG_DIR` environment variable overrides the default `~/.shine/` location
- `SHINE_PRESETS` environment variable overrides the presets directory only
- `presets_dir` key in `config.toml` as a persistent override

**Supported shells**
- bash, zsh, fish, powershell, elvish

### Internal

- Workspace: `cli` (binary) + `utils` (TOML migration library)
- 57 unit and integration tests
- Pre-commit hooks: `cargo fmt`, `cargo clippy -D warnings`, `cargo deny check`, `typos`, `cargo nextest`

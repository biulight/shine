---
title: Manage environment variables and secrets
sidebar_position: 4
---

# Manage environment variables and secrets

Shine stores variables used by preset templates and can seal sensitive project-environment values
with GPG or age. Sealed secrets can be injected into local child processes or requested for a remote
command through the SSH Secret Broker while decryption remains local. Never put real secrets in a
public repository or documentation example.

Choose the workflow you need:

- [Set a preset variable](#inspect-and-set-values), such as a proxy address.
- [Provide values to one command](#provide-values-to-one-command) without changing your terminal.
- Encrypt secrets with [GPG](#encrypt-values-with-gpg) or [age](#use-age-identities).
- [Share project environments](#use-layered-project-environments) or [import existing dotenv files](#initialize-a-workspace-from-dotenv).
- [Use encrypted files during a build](#workspace-secret-files) or [provide secrets remotely](#provide-variables-and-secrets-to-remote-commands).

## Which configuration files are involved?

| Use case | Files | Share in Git? |
| --- | --- | --- |
| Installation inputs and personal defaults | `~/.shine/config.toml` (`[env]`), `~/.shine/shine.env.toml` | No (personal machine state) |
| Project values for execution, such as declared Shell Bun inputs | `shine.config.toml` (`[env]`), `shine.env.toml` | Only non-sensitive values or ciphertext |
| Layered project environments & team secrets | `shine.workspace.toml` + `.env*.shine.toml` | Yes, after sealing sensitive values |
| Personal machine-only overrides | `shine.config.local.toml` | Never (keep gitignored) |

Keep private identities and unsealed secrets out of version control. Only approve decryption for
commands you trust; the receiving command and other processes with sufficient permissions can read
the plaintext.

## Inspect and set values

To inspect installation values, run these commands outside any project. Choose only the
operation you need. Deleting removes the saved user setting.

| Operation | Command |
| --- | --- |
| List variables and their sources | `shine env list` |
| Read the effective value | `shine env get HTTP_PROXY_PORT` |
| Inspect precedence and sources | `shine env explain HTTP_PROXY_PORT` |
| Save a user default for installation | `shine env set HTTP_PROXY_PORT 6152 --global` |
| Delete that user setting | `shine env delete HTTP_PROXY_PORT --global` |

Preset-specific defaults and usage are in [Built-in presets](../built-in-presets/index.md).

`shine env list` hides sensitive values; `shine env explain KEY` hides all values and shows which
file supplies the effective value. Use `--reveal` only in a trusted terminal; it does not decrypt
secrets. Injection prefers `KEY_SECRET` over `KEY`, so changing a plaintext value may not change
what a command receives.

The user preset catalog supplies fallback descriptions and sensitive flags even inside a
project. If `shine.config.toml` still declares `presets_dir`, `presets_overlay_dir` or
`presets_overlay_git`, `env list` hides all values by default. Before removing those
settings, check whether the old catalog marked extra keys as sensitive and preserve
those flags in your user catalog.

If `env list` reports that it cannot read the preset catalog (`env.toml`), restore access to the
reported file or its overlay directory and retry.

If Shine reports invalid TOML, correct the indicated file or field before retrying the edit.

Global `~/.shine/config.toml` and project `shine.config.toml` support either a string or a value with
a description:

```toml
[env]
HTTP_PROXY_PORT = "6152"
API_URL = { value = "https://api.example.com", description = "API endpoint" }
```

`value` behaves exactly like the short string form; `description` appears in `shine env list`.
Running `shine env set API_URL https://api.example.org` on a detailed entry updates `value` and preserves the
description.

Write targets depend on options and cwd, independently of the effective source:

| Options | Target |
| --- | --- |
| None | Active project `shine.config.toml` `[env]`, otherwise global config |
| `--global` | Global `config.toml` `[env]` |
| `--project` | Nearest project `[env]`; fails without an existing project |
| `--env-file` | Selected or default scope's `shine.env.toml` |
| `--overlay` | Active manual overlay's `shine.env.toml` |

Choose one scope: `--global`, `--project`, or `--overlay`. Add `--env-file` when you want that
scope's environment file; for `--overlay` it is optional because both forms use the same file.
In scripts, select the destination explicitly instead of depending on the working directory.

Shared templates, App generators and Sys settings use values from user layers.
Inside a project, `shine env explain KEY` can show a project override. To check
installation inputs, run it outside any project with the same runtime. Use an absolute
path for a custom runtime when changing directories. The user's `shine.env.toml`
takes precedence over the `config.toml` entry written with `--global`.

Use `--global` to edit user settings even when the current project configuration is broken.

After a global edit, check the global result first. A separate warning that project overrides
could not be verified means the edit was saved. Fix the project and run `shine env explain KEY`
to check what applies there.

If a higher-priority file overrides the key, a write without target options is refused. Use
`shine env explain KEY` to locate the effective value, then choose the intended write target.
Writing to a lower-priority file does not override the higher-priority value; check the reported
effective source afterward.

Choose the operation and storage location you need:

| Operation | Command |
| --- | --- |
| Write global configuration | `shine env set HTTP_PROXY_PORT 7890 --global` |
| Write project configuration | `shine env set HTTP_PROXY_PORT 8080 --project` |
| Write the project env file | `shine env set HTTP_PROXY_PORT 8081 --project --env-file` |
| Write the manual overlay | `shine env set HTTP_PROXY_PORT 6152 --overlay` |
| Delete from the global env file | `shine env delete HTTP_PROXY_PORT --global --env-file` |
| Encrypt the project's `MY_TOKEN` as `MY_TOKEN_SECRET` in the project env file | `shine env secret encrypt --from MY_TOKEN --project --env-file` |

`env secret encrypt --from KEY` leaves the plaintext in place and saves the ciphertext as
`KEY_SECRET` unless you choose another name with `--set`. The destination determines where Shine looks for `KEY`.

- For a project write, including the default inside a project, Shine checks the project's
  `shine.env.toml` first, then `[env]` in `shine.config.toml`. Project encryption settings can inherit user defaults.
- For `--global`, a manual `--overlay`, or the default outside a project, Shine reads the value
  and encryption settings only from user layers.

If the key exists only in the other scope, Shine stops before calling GPG or age. To copy a value
across scopes, check the destination's recipients and supply the bytes on stdin with
`--set KEY_SECRET` and an explicit target. Omit `--from`. With neither `--from` nor `--set`,
Shine encrypts stdin using user defaults and prints the ciphertext.

<details>
<summary>Storage rules and write edge cases</summary>

- Deletion removes only an existing entry in the selected file; an absent local entry is an error. It restores inheritance and never disables a variable, removes other layers, or also deletes `KEY_SECRET`. Empty strings remain valid values.
- Managed Git overlay mirrors reject direct writes: edit upstream, use a manually linked overlay, or choose local overrides.
- Avoid editing configuration while an env write is in progress. If Shine reports a concurrent change, inspect the file and retry. A message saying the file was saved but its effective state could not be verified means the write happened; query the value again before making another edit.
- Writes preserve comments and unrelated entries, and reject symbolic links and special files. Unix files use owner-only permissions, but unencrypted values remain plaintext.

</details>

Global, overlay, and project `shine.env.toml` files omit the `[env]` header and support both forms:

```toml
HTTP_PROXY_PORT = "7890"
PROXY_HOST = { value = "127.0.0.1", description = "Local proxy host" }
```

For accepted value formats, descriptions, and precedence, see the
[configuration reference](../reference/configuration.md#environment-entry-formats-and-descriptions).

For first use, install the [Shell](./shell-presets.md) or [App](./app-presets.md) preset after
setting its required values. To apply changed template values to already installed presets, run:

```bash
shine upgrade
```

## Provide values to one command

Use `--with` to provide values without changing the current terminal or creating workspace files:


| Operation | Command |
| --- | --- |
| Inject under the same name | `shine env run --with MY_TOKEN -- bun run build` |
| Rename for the child process | `shine env run --with MY_TOKEN=API_TOKEN -- bun run build` |
| Inject multiple variables | `shine env run --with TOKEN_A --with TOKEN_B=OTHER_TOKEN -- bun run build` |
| Skip workspace loading | `shine env run --no-workspace --with MY_TOKEN -- bun run build` |

Each key prefers `<KEY>_SECRET` and falls back to plaintext `<KEY>`. The name after `=` is the child
process variable. Explicit `--with` values override the current process and workspace.

Shine stops at the nearest `shine.workspace.toml`. If it is unreadable, a directory, or a broken
link, fix that entry or select the intended file with `--workspace <FILE>`. Shine will not
silently use a parent workspace.

`--no-workspace` skips `shine.workspace.toml` discovery completely and merges only the current
process and explicit `--with` values. It cannot be combined with `--workspace` or `--mode`.

## Use credentials for one command or a wrapper {#choose-one-time-injection-or-a-transparent-wrapper}

Use one-time injection for an occasional sensitive operation. For example, Cargo accepts
`CARGO_REGISTRY_TOKEN` for crates.io when its `cargo:token` credential provider is active, so a yank
can receive the token without leaving it in the shell or keeping a command wrapper enabled:

```bash
shine env run --no-workspace \
  --with CARGO_REGISTRY_TOKEN \
  -- cargo yank my-crate@1.2.3
```

`--with CARGO_REGISTRY_TOKEN` prefers encrypted `CARGO_REGISTRY_TOKEN_SECRET` and injects the
plaintext only into Cargo for this run. Cargo and any descendants it launches can still read the
value. For ordinary persistent Cargo authentication, Cargo recommends an operating-system
credential provider; use Shine injection when you intentionally keep the token encrypted in Shine.
See [Cargo registry authentication](https://doc.rust-lang.org/stable/cargo/reference/registry-authentication.html)
and [`cargo yank`](https://doc.rust-lang.org/stable/cargo/commands/cargo-yank.html).

### Install or rebind a command wrapper {#install-a-transparent-wrapper-for-fixed-credential-variables}

Use a wrapper when a trusted program should receive the same named variables
on every invocation. Anyone who can run the wrapper can use that access.
For an occasional operation, check the sources and use the real executable
directly. Replace the sample path with its absolute path.

```bash
shine env explain GH_TOKEN
shine env explain GH_TOKEN_SECRET
shine env run --no-workspace --with GH_TOKEN -- /verified/path/to/gh pr list
```

**Check compatibility first.** Postpone installation or rebinding if you still
use Shine 2.14.2 with the same user configuration. It cannot read the new
rules, so other commands may also fail. Before a planned migration, disable
affected wrappers and back up the entire Shine runtime and relevant project
settings. To return to 2.x, [restore the complete installation](./upgrading.md#downgrade-to-shine-2).

If an old script uses `shine env proxy install --project`, pause it. Removing
`--project` would authorize a user-wide wrapper. `--source project` limits where
values come from. Any project that supplies the full set can qualify.

**Choose the source before installing.** New installations and legacy rebinds default
to `inherit`. An existing bound rule keeps its policy if you omit `--source`.
For an enabled, verified wrapper, Shine checks the nearest project's
`shine.config.toml` and `shine.env.toml` together. A key and its `_SECRET` form
count as one input.

| Project inputs | `inherit` | `project` |
| --- | --- | --- |
| No project found | Use the full user set | Stop |
| All mapped keys present | Use the project set | Use the project set |
| Only some keys present | Stop | Stop |
| Project supplies none of the keys | Use the full user set unless a retired project overlay is declared | Stop |
| Project discovery fails or authorization is invalid | Stop | Stop |

A project that still declares `presets_overlay_dir` or `presets_overlay_git` blocks
fallback to user values. Missing values in the selected set or failed decryption
stop the command.

For example, if a wrapper needs `GH_HOST` and `GH_TOKEN` but the project supplies
only `GH_HOST`, neither policy adds a personal token. Within the selected scope,
`GH_TOKEN_SECRET` takes precedence over `GH_TOKEN`. A full project set can use
project plaintext even when the user has ciphertext. One-time `env run --with`
still prefers ciphertext across scopes.

Automatic wrappers cannot prompt for [identity path review](#review-identity-paths-after-upgrading).
Resolve any pending review before retrying. If both hybrid backends are available,
choose one with `hybrid_decrypt_backend` in your user `config.toml`.

Run `shine env proxy list` in the intended directory. An enabled legacy wrapper
marked `rebind required` stops before launching the program. To install or
rebind, verify the executable found on PATH and specify **all** mappings again.
No mapping may target `SHINE_CONFIG_DIR` or `SHINE_PRESETS`, even through an alias.
Windows also rejects case variants. This example requires both project values.

```bash
shine env proxy install gh --with GH_TOKEN --with GH_HOST --source project --expect-target /verified/path/to/gh
shine env proxy list
```

`--expect-target` checks the exact absolute PATH result, including the original
executable name. Pass the actual path without the extra escaping shown in the
confirmation prompt. Noninteractive rebinding requires this option. Omit it
to confirm a rebind in the terminal. Use one `--with KEY` or `--with KEY=ALIAS`
per variable. Place the runtime's `bin` directory before the real program on PATH.

New wrappers start enabled. Rebinding keeps a disabled user rule disabled.
Listing shows rules and recorded installations without decrypting values or
checking that every variable is available. Outside a project, a wrapper installed
by an older version for that project can appear as `pass-through, no user rule`.
It forwards the command without injecting values.

Use `shine env proxy disable gh` for user-wide pass-through and
`shine env proxy enable gh` to restore a verified rule. The child can still
inherit variables from your shell. If `list` reports `blocked` after you
disable an early wrapper that lacks a runtime path, rebind it before using
pass-through or uninstall it.

If you see `recursive proxy dependency`, check whether preparing values
calls a Git, GPG or age wrapper that's already waiting for values. For example,
if the Git wrapper needs Git to verify a managed overlay, run
`shine env proxy disable git`. Leave it disabled until you break the cycle.
You can also put the original Git executable first on PATH to bypass its wrapper.

For a bound rule, `shine env proxy disable gh --project` adds the command
to `[proxy].disable` in this project. `shine env proxy enable gh --project`
only removes that entry. It cannot enable a disabled user rule or clear
a legacy project restriction. Keep older wrappers disabled separately.
`shine env proxy uninstall gh` removes the wrapper and user rule, leaving project
restrictions in place.

To keep a command disabled while moving its old project rule to `[proxy].disable`,
first make the backup described above and confirm that **no machine using this project
still relies on Shine 2.x**. Older versions ignore the new list. From the project,
preview all proposed changes, then apply them with the same runtime selected.

```bash
shine state migrate --convert-project-disables --dry-run
shine state migrate --convert-project-disables
shine env proxy list
```

This converts only unambiguous disabled rules with a verified user binding, target and
wrappers. It grants no access. Review any retained rules individually, including aliases
and duplicates. If the old project overlay supplied credentials, provide those values
in the project before using the wrapper.

If an interrupted installation or a mismatched authorization already blocks
the wrapper, `disable` can also fail. Stop using that wrapper, make the same
backup and proceed directly to rebinding or uninstalling it.

If `list` reports ambiguous rules, back up the files before editing. Check the user
`config.toml` and the nearest project `shine.config.toml` separately. Keep at most
one user rule and one project restriction per command. On Windows, names differing
only in case count as duplicates. Reinstalling or uninstalling cannot resolve
duplicate user rules.

If the command should stay disabled, keep the disabled entry. If both project
formats disable it and you still use Shine 2.14.2, keep the `[[env_proxy]]` entry
with `enabled = false` and match the wrapper's command name exactly, including case.
Remove only that command from `[proxy].disable`. Shine 2.14.2 ignores this list
and could otherwise inject user credentials. Run `shine env proxy list` again in
the project to check the result.

If removal or reinstallation reports a wrapper conflict, check your Shine runtime's
`bin` directory. If it's a symbolic link or Windows junction, restore the original
directory without moving files in the linked directory. On Windows, check `gh`,
`gh.cmd` and `gh.ps1` together. Shine checks all existing wrappers before making
changes. Back up local edits and check which program owns the file before
moving it aside. Retry removal to clear the remaining managed files and record.

If Shine reports `proxy rollback incomplete`, some changes may remain. Back up
the listed files and check `shine env proxy list` and the wrappers together
before retrying. Leave any files that now belong to another program in place.
On Windows, keep any listed backup and staging files private. The backup may
contain your original configuration, and the staging file may contain other
data from that file.

## Provide variables and secrets to remote commands

Choose according to how widely plaintext may be visible remotely:

| Goal | Local command | Plaintext visibility |
| --- | --- | --- |
| Forward a normal value | `shine ssh --with API_URL dev` | Remote login shell or specified command |
| Decrypt and forward a secret directly | `shine ssh --with-secret API_TOKEN dev` | Remote login shell or specified command |
| Let an authorized remote child request local decryption | `shine ssh --secret-broker ... dev` | Only the approved remote child process |

Direct secret forwarding suits temporary work on a trusted host, but the remote login shell and
same-account processes may read the plaintext. Use the SSH Secret Broker when the decryption key
must stay local and only a selected remote child should receive the value. The remote administrator
or same-account processes can still inspect that child.

For direct broker requests, check [local terminal support](./ssh-transfer.md#broker-client) first.
For setup commands, local policies, enrollment, and the complete security boundary, see
[SSH sessions, secret brokering, and file transfer](./ssh-transfer.md#provide-secrets-to-remote-commands-on-demand).

## Encrypt values with GPG

Install the selected encryption backend (`gpg` or `age`) and any identity plugins it requires.

First make sure local `gpg` can use the recipient public key. For a private key on YubiKey, see the
Chinese guide
[在 macOS 和 Windows 使用 YubiKey OpenPGP](https://blog.biulight.top/timeline/knowledge/yubikey-openpgp).
Set one or more default recipients in `~/.shine/config.toml`:

```toml
gpg_recipients = ["user@example.com", "team-backup@example.com"]
```

To encrypt a user value and check it, run these commands outside a project.

```bash
shine env secret encrypt --from MY_TOKEN --set MY_TOKEN_SECRET
shine env secret decrypt MY_TOKEN_SECRET
```

Encryption needs only recipient public keys. Decryption needs the corresponding private key.
If that key is on a YubiKey, connect it and follow any PIN or touch prompts. `decrypt` prints
plaintext, so run it only in a trusted terminal. Encryption leaves the original plaintext variable
in place; remove it explicitly when you no longer need it.

To convert a legacy `gpg_key_id` or workspace `[env.encryption].recipient` to `gpg_recipients`,
preview with `shine state migrate --dry-run`, then repeat without `--dry-run` to apply.
If you selected a workspace with `--workspace <FILE>`, pass the same option to both commands.

Export a value into the current shell:

Choose whether to keep or rename the variable:

```bash
export_code="$(shine env secret export MY_TOKEN)" && eval "$export_code"
export_code="$(shine env secret export MY_TOKEN --as API_TOKEN)" && eval "$export_code"
```

In PowerShell, evaluate the generated code only after a successful export:

```powershell
$exportCode = shine env secret export MY_TOKEN --as API_TOKEN
if ($LASTEXITCODE -eq 0) { Invoke-Expression $exportCode }
```

The optional [shell utility shortcut](../built-in-presets/utils.md#export-a-value) wraps this operation.
Exported values remain available in the current shell;
use [one-command injection](#provide-values-to-one-command) when only one command needs them.
Values containing NUL cannot be exported as environment variables.

## Use age identities

Use age to encrypt project secrets for one or more recipients. Existing GPG ciphertext remains
readable without conversion.

Make sure age 1.3 or newer is installed and both `age` and `age-keygen` are on `PATH`.
Create a software identity and record its recipient:

```bash
shine env secret identity init
shine env secret identity list
```

A software identity defaults to `age/identity.txt` under the selected user configuration
directory (normally `~/.shine`). A relative `--output` path starts in the current directory.
To use a custom file, add its absolute UTF-8 path to `age_identity` or `age_identities` in
the user's `config.toml`. An explicitly configured missing file never selects the default.

Replacing an existing identity requires `--force`. Keep a secure backup if you still need it to
decrypt older data. Unix identity files are accessible only to their owner.

### Review identity paths after upgrading

Relative paths in `config.toml` start in its directory. For example, `age/identity.txt`
under `--config-dir /work/shine` selects `/work/shine/age/identity.txt` from any project.
Shine never tries a same-named file in the working directory.
On Windows, replace drive-relative paths such as `D:secret` and paths missing a drive
such as `\secret` with a full path such as `D:/keys/identity.txt`.

Before listing identities or decrypting with a relative identity, check the paths shown
in the terminal. Age and hybrid decryption also require review if an old project setting
would change the selection or Shine cannot verify a match, including an empty list.
Only the displayed user identities are used. Approval applies to this invocation only.
If any path is unexpected, decline and check the files before retrying.

Unattended commands stop when review is required. Automatic proxies never prompt for this
approval. To run without it, set absolute user paths, verify them with
`shine env secret identity list`, then remove obsolete `age_identity` and `age_identities`
from the project's `shine.config.toml`.

### Test a recovery recipient {#test-age-recipients}

In a separate test workspace, set `backend` to `"age"` under `[env.encryption]`
and list the exact combination you intend to use in `age_recipients`. Put a
non-sensitive test string under `[secret]` in an environment source file and run
`shine env secret seal`. A `[plain]` entry alone does not test encryption.
Verify that the recovery identity alone can read the original value from the
new ciphertext without the device or its plugin.

For example, `age-keygen` 1.4.0 can generate an `age1pq...` recipient by default.
Combining it with a classic `age1tag...` recipient can fail with
`incompatible recipients`. If sealing fails, check the source files for
plaintext before sharing or committing anything. Keep your existing identities
and test a compatible combination separately.

### Use Touch ID on macOS

To require local authorization for decryption, use a Mac with a Secure Enclave
and check the system requirements for your plugin version.
[Homebrew's `age-plugin-se`](https://formulae.brew.sh/formula/age-plugin-se)
0.3.0 requires macOS 26 or later. On a compatible Mac, install both tools:

```bash
brew install age age-plugin-se
```

Run the Touch ID form instead of the normal identity initialization above, then record its
recipient:

```bash
shine env secret identity init --touch-id
shine env secret identity list
```

Before storing real secrets, [seal a test value with a recovery recipient](#test-age-recipients).
In the terminal you plan to use, decrypt it with the Touch ID identity alone.
Then decrypt the same ciphertext with just the recovery identity, without relying
on the original Mac or plugin. Verify the value both times.

`--touch-id` is macOS-only. Decrypting with this identity requires the original Mac's Secure Enclave
and authorization under the selected access policy, using Touch ID by default. Copying the identity file to another
machine is normally insufficient to decrypt. Cancel unexpected authorization prompts and inspect the command that caused them. For the
security boundary when AI agents can run local commands, see
[Protect environment secrets when using AI agents](./agent-secret-safety.md#what-touch-id-improves).

New Touch ID identities use an `age1tag...` recipient. Age 1.3 can encrypt to that public recipient
on macOS, Linux, or Windows without installing `age-plugin-se`. You need the plugin and the original
Mac only when decrypting with the Touch ID identity. Someone who already knows the tagged
recipient can test whether a ciphertext targets it.

Configure machine-wide defaults in `~/.shine/config.toml`:

```toml
secret_backend = "age"
age_recipients = ["age1tag1qexample...", "age1qteammate..."]
age_identity = "~/.shine/age/identity.txt"
age_identities = ["C:/Users/<user>/AppData/Local/age-plugin-phone/identity-....txt"]
```

Use `age_identity` for one identity and `age_identities` for additional identities, including
hardware-backed ones. Keep these files on the machines that decrypt the secrets.

A project-team recipient list belongs in `[env.encryption]` in the project's
`shine.workspace.toml`. It can be committed and overrides global defaults without affecting other
projects. Never commit the private `age_identity`.

Select a backend and recipients for one command:

```bash
shine env secret encrypt --backend age -r age1tag1qexample... -r age1qteammate... --from MY_TOKEN
shine env secret seal --backend age -r age1tag1qexample... -r age1qteammate...
```

`-r/--recipient` is repeatable for both GPG and age.

Older Secure Enclave identities may have an `age1se...` recipient, which requires
`age-plugin-se` even on a machine that only encrypts. From the project containing the workspace,
preview and apply the public-recipient conversion:

| Operation | Command |
| --- | --- |
| Preview legacy-state migration | `shine state migrate --dry-run` |
| Apply after reviewing the preview | `shine state migrate` |

Migration converts configured `age1se...` recipients to equivalent `age1tag...` recipients without
decrypting secrets. Reseal afterward to use the new recipients. Existing ciphertext remains
unchanged and can still be decrypted.

### Add recipients to existing workspace secrets

Changing `age_recipients` alone does not update existing ciphertext.
[Test the new combination](#test-age-recipients) first. Keep the existing recipients
and append the new members' public recipients in `shine.workspace.toml`.

```toml
[env.encryption]
backend = "age"
age_recipients = ["age1existing...", "age1newmember...", "age1backup..."]
```

Replace every placeholder with an actual recipient, then run this on a machine whose configured
identity can still decrypt the old payloads:

```bash
shine env secret seal
```

`seal` decrypts the old payloads and encrypts them again for the complete current recipient list.
Even when every `[secret]` entry is `true`, its value is retained and re-encrypted; leave these
entries as `true`, without exporting plaintext or entering the values again. Only the new members'
public recipients are needed, not their private identities. Decrypting old payloads may still
require Touch ID, phone authorization, or another identity-specific prompt.

Without a file argument, `seal` processes existing sources referenced by the workspace across its
configured modes, including `default_mode`. Use `shine env secret seal <FILE>` to process only one
source. If sealing stops with an error, some files may already be updated; resolve the reported
error and rerun it before sharing the result.

Commit the updated workspace configuration together with the resealed shared source files. Each
listed recipient can independently decrypt the new ciphertext; have new members verify access on
their own machines. New recipients cannot decrypt old ciphertext in Git history. Likewise, removing
a recipient and resealing does not revoke its access to historical ciphertext or rotate the real
upstream credentials; rotate exposed credentials at their source when necessary.

### Experiment with phone authorization on Windows and macOS {#experiment-with-phone-authorization-on-windows}

:::caution Experimental (Beta)
The [`age-plugin-phone`](https://github.com/biulight/age-plugin-phone) integration is experimental.
Use synthetic or disposable data, not real or production secrets. Keep an
[independently tested recovery recipient](#test-age-recipients) that does not
depend on the same phone, computer, or plugin state.
:::

<details>
<summary>Show phone pairing, tagged-recipient, and decryption setup steps</summary>

Install age 1.3+ and matching desktop-plugin and phone-app versions that support tagged recipients.
Follow the plugin's [Windows quick start](https://github.com/biulight/age-plugin-phone/blob/main/docs/windows-beta-quickstart.md)
or [macOS quick start](https://github.com/biulight/age-plugin-phone/blob/main/docs/macos-quickstart.md)
for hardware requirements, supported transports, installation, and recovery. Do not import a
private test-signing root into your system trust store.

For Wi-Fi pairing, first open **Pair · Wi-Fi** in the phone app, then run:

```powershell
shine env secret identity init --phone --label "Work laptop" --transport auto
```

`auto` tries Wi-Fi discovery first. Without a responding phone it selects Developer USB/ADB on
Windows or QR on macOS. This guide covers Wi-Fi and Android ADB only. Keep the Wi-Fi listener
ready or select ADB explicitly; do not use the QR fallback with tagged recipients in this workflow.
For USB, run the desktop command first, wait for it to request the phone connection, then choose
**Pair · USB** on the phone:

```sh
shine env secret identity init --phone --label "Work Mac" --transport adb --adb-serial SERIAL
```

Use `--adb-serial` when more than one ADB device is connected. If pairing reports ambiguous devices
or a discovery error, resolve it before retrying. Do not start another pairing to recover an
interrupted setup; follow the plugin's `setup --resume` or `setup --cleanup` instructions.

After fingerprint confirmation, Shine adds the identity path to the user's global `age_identities`.
Pairing and `shine env secret identity list` use user settings.

If pairing succeeds but Shine cannot reload or save the configuration, the pairing remains
active. Do not pair again. Open the latest user `config.toml` and keep all existing identities.
If you rely on the implicit default `age/identity.txt`, list its absolute path first.
Append the quoted path Shine printed to the top-level `age_identities` array if missing,
then verify the recipient with `shine env secret identity list`.

The command does not change `secret_backend` or add recipients. Put the printed recipient and your
verified recovery recipient in the project's `shine.workspace.toml`:

```toml
[env.encryption]
backend = "age"
age_recipients = ["age1tag...", "age1..."]
```

The default tagged recipient allows encryption with age 1.3+ without a phone plugin or prompt on
the encrypting machine. Decryption still requires the plugin, matching phone app, and fresh biometric
authorization on the phone. Someone who knows the tagged recipient can test whether a ciphertext targets it.
If you need the plugin's `age1phone...` format, use
`shine env secret identity init --phone --recipient-type phone`; that format requires the plugin
on every encrypting machine too.

For an existing pairing, verify tag support in the desktop plugin and phone app, then export its
public tagged recipient without pairing again:

```powershell
age-plugin-phone recipients -i <IDENTITY_STUB> --recipient-type tag
```

Replace the corresponding recipient in your configuration, retain the recovery recipient, and
[reseal the workspace secrets](#add-recipients-to-existing-workspace-secrets). Exporting the
recipient alone does not update existing ciphertext; `shine state migrate` does not convert phone
recipients. Resealing may require phone authorization and does not revoke access to old ciphertext.

For later Wi-Fi decryption, enable **Wi-Fi auto-listen** and keep the phone app in the foreground.
Set `AGE_PLUGIN_PHONE_MESSAGES=1` when you need plugin guidance. If multiple configured phone
identities cause decryption to fail, check for a plugin update or temporarily select only the
matching identity; keep pairing and recovery state intact.

If AI agents can run commands on your machine, read
[Protect environment secrets when using AI agents](./agent-secret-safety.md) before use.

</details>

## Use layered project environments

At the project root, declare modes, ordered sources, and shared recipients in
`shine.workspace.toml`:

```toml
version = 2

[env]
modes = ["development", "production"]
default_mode = "development"
files = [
  ".env.shine.toml",
  ".env.local.shine.toml",
  ".env.{mode}.shine.toml",
  ".env.{mode}.local.shine.toml",
]

[env.encryption]
gpg_recipients = ["user@example.com", "team-backup@example.com"]
# For age, uncomment and add every member recipient:
# backend = "age"
# age_recipients = ["age1tag1qexample...", "age1qteammate..."]
```

Later files override earlier ones. `{mode}` expands from `--mode`, or from `default_mode` when the
flag is omitted. A source can contain plaintext and secrets pending sealing:

```toml
version = 1

[plain]
VITE_APP_NAME = "Example App"

[secret]
DATABASE_URL = false
API_TOKEN = false
```

`false` prompts for a value when you seal the file. Shine encrypts it, changes the entry to `true`,
and saves the ciphertext; do not create `[payload]` yourself. Existing `true` entries retain their
values when resealed. You can also supply a string to seal, but it remains plaintext until sealing
and must not be committed.

Seal pending values and start a command with the merged environment:

```bash
shine env secret seal
shine env run --mode production -- bun run build
```

By default, `seal` processes workspace sources. Pass a file to seal only that source, or use
`--workspace <FILE>` for another workspace. A single file still uses the selected or
automatically discovered workspace's encryption settings. If there is no workspace,
Shine looks for the nearest `shine.config.toml` starting in the file's directory, then
uses your user defaults for missing settings. For GPG or age, `-r/--recipient` overrides
the recipient list for this command.

Existing process variables override the workspace by default. With
`env.override_process_env = true`, workspace values win. Explicit `--with` always has highest
precedence.

Ignore personal overrides:

```gitignore
.env.local.shine.toml
.env.*.local.shine.toml
```

Never commit a source containing unsealed strings. Before committing, inspect `[secret]` and confirm
every sealed entry is `true`. See the [configuration reference](../reference/configuration.md) for
file formats and precedence.

## Initialize a workspace from dotenv

At a project root with Vite-style `.env` files, generate a Shine workspace and TOML sources.
Before importing, identify every sensitive key and pass it with repeatable `--secret` options.
Unmarked values go into `[plain]`; marked values go into `[secret]` but remain plaintext until sealed.

The following example marks `DATABASE_URL` as sensitive. Replace it with your keys, or omit
`--secret` only when all imported values are non-secret:

| Operation | Command |
| --- | --- |
| Preview importing dotenv files | `shine env workspace init --from-dotenv --secret DATABASE_URL --dry-run` |
| Apply the reviewed import | `shine env workspace init --from-dotenv --secret DATABASE_URL` |

The command reads `.env`, `.env.local`, `.env.<mode>`, and `.env.<mode>.local`, discovers modes, and
preserves that precedence. To import only selected modes, add repeatable `--mode` options to both
the preview and import commands, for example `--mode development --mode production`.
Match the capitalization of each mode in filenames and `--mode` options.
Existing files are preserved unless you add `--force`.

After importing, inspect the generated sources for any secrets left in `[plain]`. Configure the
backend and recipients in `shine.workspace.toml` as described under
[layered project environments](#use-layered-project-environments), then seal:

```bash
shine env secret seal
```

On Unix, generated workspace and source files are accessible only to their owner. Do not commit
unsealed secrets. Original dotenv files stay unchanged, including any plaintext credentials;
keep those files private even after sealing the Shine sources.

Resolve variable references before importing. Shine rejects values containing `$`, escaped
double-quoted values and multiline quoted values. For a literal `$`, edit the Shine source
directly. Quote values containing `#` so the rest of the line is not treated as a comment.

## Export a workspace to dotenv

Choose a separate output file for the mode you need. By default, Shine exports only the
effective `[plain]` values from the workspace. It skips values overridden by secrets and
does not include process variables or `--with` overrides.

```bash
shine env workspace export \
  --format dotenv \
  --mode production \
  --output .env.production.local
```

- Add `--include-secrets` only if the tool needs secrets. **The output will contain plaintext.**
  Exclude it from version control and restrict access to it.
- Use `--dry-run` to check the destination and the number of non-secret variables without
  decrypting secrets or writing files.
- Use `--force` only to replace an existing output file.

Test the file with your target tool. If Shine rejects a value, use `shine env run` or
prepare a file for that tool.

If you are switching away from Shine, verify every required mode before removing
`shine env run` wrappers or archiving your workspace and source files. Export leaves them intact.

## Share secrets with GPG and age users {#share-a-payload-across-gpg-and-age-members}

Make sure everyone who needs to read these secrets, including anyone running an SSH broker,
uses a version of Shine that supports `hybrid:` ciphertext. Sealing requires GnuPG 2.2–2.5
and age 1.3+. Readers need only their chosen backend.

Set both recipient lists in `shine.workspace.toml` using your team’s public keys.

```toml
[env.encryption]
backend = "hybrid"
gpg_recipients = ["<full 40-hex primary fingerprint>"]
age_recipients = ["age1..."]
```

Run `shine env secret seal --workspace shine.workspace.toml` on a machine that can decrypt the
existing secrets and has both encryption tools. Either recipient group can then decrypt the shared
secrets independently. Use full primary-key fingerprints for GPG recipients; groups and partial
names are not accepted, and implicit recipients from local GPG settings are not included.

Each use still follows the selected backend's authorization requirements. If decryption fails or
you cancel, the command stops instead of trying another backend.

For a personal project preference, create `shine.config.local.toml` alongside the
selected `shine.workspace.toml` (also when using `--workspace`):

```toml
hybrid_decrypt_backend = "age"
```

The value can be `gpg` or `age`. Add `/shine.config.local.toml` to the project's `.gitignore`.
Local run, seal, and export commands use it; otherwise they use the global preference or ask you
to choose an available backend. A program that can edit this file can change which authorization
method is used. SSH broker requests use the decrypting machine's own choice.

Seal regular source files, not symbolic links or, on Unix, files with multiple hard links.
Until sealing finishes, leave the workspace file, source files and `.shine-seal.lock` untouched,
even during hardware authorization. If sealing fails, some files may already have changed and
others may still contain plaintext. Check the reported files before retrying or committing.

## Temporary secret files {#workspace-secret-files}

Before enabling temporary secret files, upgrade all clients reading the same workspace to
Shine 2.5 or later.

Use workspace version 3 to keep signing keystores, password files, and service credentials encrypted
in Git. Organize the files into named groups: `source` is the encrypted file and `target` is where
ordinary tools will read its decrypted contents. Select one or more groups with `--file-group`.

Replace the recipient placeholder with a real public recipient. Identities stay outside the repository:

```toml
version = 3

[env]
default_mode = "staging"
modes = ["staging", "production"]

[env.encryption]
backend = "age"
age_recipients = ["<actual age recipient>"]

[[file_groups.android-signing.files]]
source = ".secrets/{mode}/release.jks.enc"
target = ".android-signing/release.jks"

[[file_groups.android-signing.files]]
source = ".secrets/{mode}/signing.properties.enc"
target = ".android-signing/signing.properties"

[[file_groups.service-account.files]]
source = ".secrets/{mode}/service-account.json.enc"
target = "app/.credentials/service-account.json"
```

Paths are relative to the workspace directory. `{mode}` uses `--mode`, or `env.default_mode` when
omitted; the mode must be declared in the workspace. Missing files stop the operation rather than
falling back to another environment. If a workspace has only file groups and no `env.files`,
`env run` requires an explicit `--file-group`.

### Prepare and seal the files

In a Git repository, add every plaintext target to `.gitignore` before use, for example
`.android-signing/` and `app/.credentials/`. Targets must be untracked and ignored in their own
repository, including nested repositories. Shine does not edit `.gitignore`; resolve Git inspection
errors before continuing. File groups also work outside Git repositories.

After preparing the plaintext target files, preview and seal them:

```bash
shine env secret seal --mode production --file-group android-signing --file-group service-account --dry-run
shine env secret seal --mode production --file-group android-signing --file-group service-account --remove-plaintext
```

Sealing reads each `target` and writes its encrypted `source` using the workspace's encryption
settings. It keeps plaintext unless you add `--remove-plaintext`. That option needs a usable
decryption identity and verifies all written ciphertext before deletion; verification failure or
cancellation before deletion preserves all original plaintext. A later write or deletion failure
can leave partial results, so inspect the reported files before retrying. Sealing file groups
requires plaintext targets, including when changing recipients.

### Run a command with temporary files

```bash
shine env run --mode production --file-group android-signing --file-group service-account -- pnpm android:build
```

Shine decrypts all selected files before starting the command and refuses to overwrite existing
targets. When the command ends or is interrupted normally, Shine attempts to remove the files it
created. Files replaced during the run are preserved and reported; inspect cleanup warnings for
plaintext left behind.

Do not start detached tasks that need the files after the command ends; remaining managed child
processes are terminated. Changes to decrypted files are not automatically encrypted back into
the repository.

### Keep decrypted files for other tools

To use ordinary tools without wrapping each command, export the selected groups:

```bash
shine env workspace export --format files --mode production --file-group android-signing --file-group service-account --dry-run
shine env workspace export --format files --mode production --file-group android-signing --file-group service-account
```

`--mode` is required. This exports files to their configured targets, not environment variables.
All selected files must decrypt before writing starts. Existing targets are preserved: inspect
and move them before retrying. The `files` format has no `--force`, `--output`, or
`--include-secrets` option. Workspace configuration and encrypted sources stay unchanged.

Successful exports remain on disk until you remove them. `env run --file-group` refuses those
existing targets and will not clean them up. If export fails or is interrupted, Shine attempts to
remove files and empty directories created by that export, preserves replacements, and reports
possible leftovers. Check these warnings before retrying. Never commit the plaintext.

### Limits and precautions

- Plaintext files are accessible only to the current user; Windows requires a filesystem that
  supports these private permissions. The command and other processes with sufficient local
  permissions can still read them.
- Paths must remain inside the workspace. Links, overlapping mappings, and mappings that conflict
  with the workspace definition are rejected. Use distinct paths for every source and target.
- A plaintext file can be at most 16 MiB, with 64 MiB total per invocation. Encrypted files are
  limited to 32 MiB each and 128 MiB total. Use Shine to read these encrypted files; they are not
  native `.age` or `.gpg` files.
- `--dry-run` checks configuration and metadata without reading plaintext, decrypting, writing,
  or starting commands. It cannot verify ciphertext integrity or private-key availability.
- Select groups explicitly. `--file-group` cannot accompany `seal <FILE>`, or `env run` with
  `--no-workspace` or `--secret-broker`. Persistent file export supports `--secret-broker` below.
- Force-killing Shine or losing power can leave plaintext behind. Inspect targets before retrying.
  Deleting files is not secure erasure, and removing a recipient does not revoke access to old
  ciphertext in Git history.

### Export through the SSH broker

Add `--secret-broker` to `env workspace export --format files` to request local authorization
and decryption from an enabled `shine ssh --secret-broker` session. This option requires explicit
file groups and a matching file policy; it is unavailable for dotenv export. Without the flag,
manual export continues to use the executing machine's backend. See
[SSH file authorization](ssh-transfer.md#file-secret-broker) and
[automatic App secret installation](app-presets.md#managed-secret-files).

## Manual upgrade and rollback for env layering

When upgrading from 2.3.x or earlier, follow [Upgrades and migration](./upgrading.md#from-23x-or-earlier-environment-layering)
to check value precedence, update scripts, and prepare for rollback.

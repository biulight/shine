---
title: Encrypt secrets and project workspaces
sidebar_position: 6
---

# Encrypt secrets and project workspaces

Use Shine's encryption backends (age or GPG) and workspace files (`shine.workspace.toml`) to keep
API keys, signing keystores, and service credentials encrypted in Git and decrypt them only when
a chosen command runs.

- Need basic preset variables, `shine env run --with`, or command wrappers? See [Manage environment variables and command wrappers](./environment.md).
- Using Claude Code, Codex, or other AI coding agents? Also read [Protect environment secrets when using AI agents](./agent-secret-safety.md).

## Choose a secret backend

Pick the backend that fits your devices, authorization workflow, and recovery needs:

| Backend | Best for | Check before use |
| --- | --- | --- |
| **age (software identity)** | Fast cross-platform setup on macOS, Linux, and Windows | Restrict identity file access (`0600`) and keep a safe backup; any same-user program that can read the file can decrypt. |
| **age + macOS Touch ID** | Requiring local biometric approval on a Mac | Needs Secure Enclave + `age-plugin-se`; always add a separate [recovery recipient](#test-age-recipients). |
| **GPG (software or YubiKey)** | Teams already using GPG or hardware OpenPGP keys | Confirm where the private key lives; test hardware PIN/touch prompts before relying on it. |
| **Hybrid (`gpg` + `age`)** | Mixed teams where some members use GPG and others use age | Requires both recipient lists in `shine.workspace.toml`; sealing needs both tools, reading needs only one. |
| **age + phone authorization (Beta)** | Experimental phone biometric approval on Windows/macOS | Use only synthetic or disposable data and configure an independent recovery recipient. |

## Encrypt values with GPG {#encrypt-values-with-gpg}

Install `gpg` and confirm local `gpg` can use the recipient public key. (For storing a private key
on a YubiKey, see the Chinese guide
[在 macOS 和 Windows 使用 YubiKey OpenPGP](https://blog.biulight.top/timeline/knowledge/yubikey-openpgp).)
Set one or more default recipients in `~/.shine/config.toml`:

```toml
gpg_recipients = ["user@example.com", "team-backup@example.com"]
```

To encrypt a user value and verify it, run these commands outside a project:

```bash
shine env secret encrypt --from MY_TOKEN --set MY_TOKEN_SECRET
shine env secret decrypt MY_TOKEN_SECRET
```

Encryption needs only recipient public keys. Decryption needs the corresponding private key.
If that key is on a YubiKey, connect it and follow any PIN or touch prompts. `decrypt` prints
plaintext, so run it only in a trusted terminal. Encryption leaves the original plaintext variable
in place; remove it explicitly when you no longer need it.

To convert a legacy `gpg_key_id` or workspace `[env.encryption].recipient` to `gpg_recipients`,
preview with `shine state migrate --dry-run`, then repeat without `--dry-run` to apply
(pass the same `--workspace <FILE>` to both commands if selecting a specific workspace).

Export a value into the current shell:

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
use [one-command injection](./environment.md#provide-values-to-one-command) when only one command needs them.
Values containing NUL cannot be exported as environment variables.

## Use age identities {#use-age-identities}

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

### Add recipients to existing workspace secrets {#add-recipients-to-existing-workspace-secrets}

Changing `age_recipients` alone does not update existing ciphertext.
[Test the new combination](#test-age-recipients) first. Keep the existing recipients
and append the new members' public recipients in `shine.workspace.toml`:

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

### Review identity paths after upgrading {#review-identity-paths-after-upgrading}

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

Unattended commands stop when review is required. Automatic command wrappers never prompt for this
approval. To run without it, set absolute user paths, verify them with
`shine env secret identity list`, then remove obsolete `age_identity` and `age_identities`
from the project's `shine.config.toml`.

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

## Use layered project environments {#use-layered-project-environments}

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

## Initialize a workspace from dotenv {#initialize-a-workspace-from-dotenv}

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

## Export a workspace to dotenv {#export-a-workspace-to-dotenv}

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

Set both recipient lists in `shine.workspace.toml` using your team’s public keys:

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

Use workspace version 3 (requires Shine 2.5 or later on all clients reading the same workspace) to
keep signing keystores, password files, and service credentials encrypted in Git. Organize the files
into named groups: `source` is the encrypted file and `target` is where ordinary tools will read its
decrypted contents. Select one or more groups with `--file-group`.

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
[SSH file authorization](./ssh-secret-broker.md#file-secret-broker) and
[automatic App secret installation](./app-presets.md#managed-secret-files).

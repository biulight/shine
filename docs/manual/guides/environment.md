---
title: Manage environment variables and command wrappers
sidebar_position: 5
---

# Manage environment variables and command wrappers

Shine stores variables used by preset templates and injects variables or decrypted secrets into
selected commands without polluting your whole shell session. Never put real secrets in a public
repository or documentation example.

**Rule of thumb:** start with `shine env set KEY VALUE --global` for personal defaults and preset
inputs; use [Encrypt secrets and project workspaces](./secrets-and-workspaces.md) (`shine.workspace.toml`)
for encrypted team secrets, layered environments, and temporary secret files.

Choose what you need:

- [Set a preset variable](#inspect-and-set-values), such as a proxy address.
- [Provide values to one command](#provide-values-to-one-command) without changing your terminal.
- [Install a command wrapper](#install-a-transparent-wrapper-for-fixed-credential-variables) for a trusted CLI that always needs the same credential variables.
- [Forward values or broker secrets over SSH](#provide-variables-and-secrets-to-remote-commands).
- [Encrypt secrets, set up GPG/age, or use project workspaces](./secrets-and-workspaces.md).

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

## Inspect and set values {#inspect-and-set-values}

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
project. If `shine.config.toml` still declares retired preset-source keys (`presets_dir`,
`presets_overlay_dir`, or `presets_overlay_git`), `env list` hides all values by default; check
whether the old catalog marked extra keys as sensitive before removing those settings.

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

Write targets depend on options and working directory, independently of the effective source:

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

Shared templates, App generators, and Sys settings read values from **user layers**.
When a project overrides a key, `shine env explain KEY` also shows the user source under
`Shared preset input`. Remember that `~/.shine/shine.env.toml` overrides `~/.shine/config.toml`
written with `--global`. Use `--global` to edit user settings even when the current project
configuration is broken.

If a higher-priority file overrides the key, a write without target options is refused. Use
`shine env explain KEY` to locate the effective value, then choose the intended write target.

| Operation | Command |
| --- | --- |
| Write global configuration | `shine env set HTTP_PROXY_PORT 7890 --global` |
| Write project configuration | `shine env set HTTP_PROXY_PORT 8080 --project` |
| Write the project env file | `shine env set HTTP_PROXY_PORT 8081 --project --env-file` |
| Write the manual overlay | `shine env set HTTP_PROXY_PORT 6152 --overlay` |
| Delete from the global env file | `shine env delete HTTP_PROXY_PORT --global --env-file` |
| Encrypt the project's `MY_TOKEN` as `MY_TOKEN_SECRET` in the project env file | `shine env secret encrypt --from MY_TOKEN --project --env-file` |

`env secret encrypt --from KEY` leaves the plaintext in place and saves the ciphertext as
`KEY_SECRET` unless you choose another name with `--set`. The destination determines where Shine
looks for `KEY` (project layers for project writes; user layers for `--global`, `--overlay`, or
outside a project). To copy a value across scopes, check the destination's recipients and pass
raw bytes on stdin with `--set KEY_SECRET` and an explicit target (omitting `--from`).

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

## Provide values to one command {#provide-values-to-one-command}

Use `--with` to provide values without changing the current terminal or creating workspace files:

| Operation | Command |
| --- | --- |
| Skip workspace loading | `shine env run --no-workspace --with MY_TOKEN -- bun run build` |
| Inject under the same name | `shine env run --with MY_TOKEN -- bun run build` |
| Rename for the child process | `shine env run --with MY_TOKEN=API_TOKEN -- bun run build` |
| Inject multiple variables | `shine env run --with TOKEN_A --with TOKEN_B=OTHER_TOKEN -- bun run build` |

Each key prefers `<KEY>_SECRET` and falls back to plaintext `<KEY>`. The name after `=` is the child
process variable. `--with` reads the configuration for your current directory, even when
`--workspace <FILE>` selects another project's workspace. It overrides matching process and
workspace variables. Other workspace values still load unless you pass `--no-workspace`.

:::tip How `--with` differs across Shine commands
- `shine env run --with KEY`: prefers `KEY_SECRET` across layers, falling back to plaintext `KEY`.
- `shine env proxy --with KEY`: resolves a complete variable set from either the project or user scope, preferring `KEY_SECRET` within that chosen scope.
- `shine ssh --with KEY`: reads **only** plaintext `KEY` (never decrypts `KEY_SECRET`; use `--with-secret KEY` to decrypt).
:::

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

Use a command wrapper (`shine env proxy`) when a trusted CLI should receive the same named
variables on every invocation. Anyone (or any AI agent) who can run the wrapper can use that
access; for occasional use, prefer one-time `shine env run --no-workspace --with ...` pointing at
the real executable path.

First verify the real executable on `PATH`, then install the wrapper with **all** required
mappings. Place your Shine `bin` directory (`~/.shine/bin`) before the real program on `PATH`:

```bash
shine env proxy install gh --with GH_TOKEN --with GH_HOST --source project --expect-target /verified/path/to/gh
shine env proxy list
```

- `--expect-target` verifies the exact absolute executable path on `PATH` (required for noninteractive rebinding; omit it to confirm interactively in the terminal).
- Use one `--with KEY` or `--with KEY=ALIAS` per variable. No mapping may target `SHINE_CONFIG_DIR` or `SHINE_PRESETS` (including aliases, and case variants on Windows).
- Choose `--source`:
  - `inherit` (default for new installs and legacy rebinds): uses the project set when the project supplies **all** mapped keys, falls back to the full user set when the project supplies **none** (unless the project still declares retired `presets_overlay_dir` or `presets_overlay_git`, which blocks fallback), and stops if the project supplies only a partial set (never mixing project and user credentials).
  - `project`: requires the project to supply all mapped keys; stops outside a project or when any key is missing.
- Within the chosen scope, `KEY_SECRET` takes precedence over plaintext `KEY`. Missing values in the selected set or failed decryption stop the command.

Manage active wrappers:

| Operation | Command |
| --- | --- |
| List wrappers and recorded bindings | `shine env proxy list` |
| Pass through without injecting (user-wide; child still inherits shell variables) | `shine env proxy disable gh` |
| Re-enable a verified wrapper | `shine env proxy enable gh` |
| Keep injection off in the current project (`[proxy].disable`) | `shine env proxy disable gh --project` |
| Remove that project disable entry (does not enable a disabled user rule or clear legacy project restrictions) | `shine env proxy enable gh --project` |
| Remove the wrapper and user rule (leaves project restrictions in place) | `shine env proxy uninstall gh` |

Automatic wrappers cannot prompt for
[identity path review](./secrets-and-workspaces.md#review-identity-paths-after-upgrading); resolve
any pending review first. If both hybrid backends are available, set `hybrid_decrypt_backend` in
`~/.shine/config.toml`.

If you see `recursive proxy dependency`, preparing the mapped values invoked another wrapped tool
(for example, a `git` wrapper calling `git` to verify a managed overlay). Disable that wrapper
with `shine env proxy disable git` until you break the cycle, or place the real executable earlier
on `PATH`.

<details>
<summary>Upgrading from Shine 2.x, rebinding legacy rules, and conflict recovery</summary>

- **2.14.2 coexistence:** Postpone installing or rebinding wrappers if any machine still uses Shine 2.14.2 with the same user configuration. Before migrating from 2.x, follow [Upgrade from 2.x to 3.0](./upgrading.md#upgrade-to-shine-3); to return to 2.x, [restore the complete backup](./upgrading.md#downgrade-to-shine-2).
- **Retired `--project` install flag:** Shine 3.0 no longer accepts `shine env proxy install --project`. Removing `--project` creates a user-wide wrapper; `--source project` only restricts where values come from.
- **Rebinding legacy wrappers:** Enabled legacy wrappers marked `rebind required` stop before running. Rebind by running `shine env proxy install` with all mappings; rebinding preserves a disabled user rule. An older project-only wrapper outside its project appears as `pass-through, no user rule` (if disabling an older wrapper reports `blocked`, rebind or uninstall it first).
- **Converting legacy project disables:** Once **no machine using the project still runs Shine 2.x**, preview and convert unambiguous disabled legacy rules to `[proxy].disable`:
  ```bash
  shine state migrate --convert-project-disables --dry-run
  shine state migrate --convert-project-disables
  shine env proxy list
  ```
  Conversion grants no access; review any retained rules individually (including aliases and duplicates), and supply project values formerly provided by a retired project overlay before using the wrapper.
- **When `disable` fails:** If an interrupted installation or mismatched authorization already blocks a wrapper, `disable` can also fail. Stop using that wrapper, make the full backup, and proceed directly to rebinding or uninstalling it.
- **Duplicate rules:** If `list` reports ambiguous rules, back up user `config.toml` and project `shine.config.toml` and keep at most one user rule and one project restriction per command (case-insensitive on Windows). If still coexisting with 2.14.2, keep the disabled `[[env_proxy]]` entry (`enabled = false`) and remove the command from `[proxy].disable`.
- **Wrapper conflicts & incomplete rollback:** Check `~/.shine/bin` (if it is a symbolic link or Windows junction, restore the original directory without moving files inside the linked target; on Windows, check `gh`, `gh.cmd`, and `gh.ps1` together). Back up local edits before moving conflicting files aside. If Shine reports `proxy rollback incomplete`, back up the listed files, leave any files belonging to another program in place, keep any backup/staging files private on Windows, and check `shine env proxy list` before retrying.

</details>

## Provide variables and secrets to remote commands {#provide-variables-and-secrets-to-remote-commands}

Choose according to how widely plaintext may be visible remotely:

| Goal | Local command | Plaintext visibility |
| --- | --- | --- |
| Forward a normal value | `shine ssh --with API_URL dev` | Remote login shell or specified command |
| Decrypt and forward a secret directly | `shine ssh --with-secret API_TOKEN dev` | Remote login shell or specified command |
| Let an authorized remote child request local decryption | `shine ssh --secret-broker ... dev` | Only the approved remote child process |

Direct secret forwarding suits temporary work on a trusted host, but the remote login shell and
same-account processes may read the plaintext. Use the [SSH Secret Broker](./ssh-secret-broker.md)
when the decryption key must stay local and only a selected remote child should receive the value
(check [local terminal support](./ssh-secret-broker.md#broker-client) first).

## Next: encrypt secrets and project workspaces

Ready to store encrypted API keys with GPG or age (including Touch ID), share layered project
environments in Git, import `.env` files, or manage temporary secret files? Continue to
[Encrypt secrets and project workspaces](./secrets-and-workspaces.md).

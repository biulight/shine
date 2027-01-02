---
title: SSH Secret Broker
sidebar_position: 9
---

# SSH Secret Broker

Use the SSH Secret Broker (`shine ssh --secret-broker`) when a remote project has sealed workspace
ciphertext but your private key, Touch ID, or YubiKey remains on your local computer. Plaintext
never enters the remote login shell: a specifically approved remote child command requests local
decryption and receives it only for that process.

For ordinary SSH sessions, file transfers, and direct `--with` / `--with-secret` forwarding, see
[SSH sessions and file transfer](./ssh-transfer.md).

## Choose a workflow

| Scenario | Workflow |
| --- | --- |
| One-off command using a local secret | [Direct local secret (`--allow-secret`)](#use-a-local-secret-for-one-command) |
| Recurring remote project command (you have a trusted local checkout) | [Create a local policy (`env broker policy add`)](#authorize-a-project-command) |
| Remote-only project (no local checkout) | [Inspect & enroll from remote (`--secret-broker-inspect` / `--secret-broker-enroll`)](#review-a-project-available-only-remotely) |
| Remote App install or export needing decrypted files | [Authorize secret files locally](#file-secret-broker) |

The broker supports **macOS/Linux (POSIX) remotes only**. It cannot protect a remote controlled by
an administrator, root, or malicious same-account process, and the target program can read plaintext
while running. Prefer short-lived credentials or workload identity for production services that can
support them.

## Check the local broker terminal {#broker-client}

Use an interactive terminal on the local macOS or Linux client for direct
`--allow-secret` requests, remote request inspection (`--secret-broker-inspect`) and
enrollment (`--secret-broker-enroll`). A Windows client cannot display the
broker review or confirm a request. Allocating a remote terminal does not help.

Workspace and file requests also need local confirmation by default. Only an
exact match to a single local policy can skip that prompt in a session already
authorized with `--trust-remote-session`. This trusts the entire remote session
and same-account processes. Keep confirmation enabled if you need to review
each request. Direct requests always require it.

## Options

Put Shine options before the SSH target. Use `--secret-broker` for a session that can release
secrets. Inspection (`--secret-broker-inspect`) and enrollment (`--secret-broker-enroll`) use
separate sessions and cannot be combined with it or with each other. All broker modes require a
macOS/Linux (POSIX) remote; they cannot be combined with `--remote-shell windows`.

Before starting a `--secret-broker` session, Shine may ask you to
[review local identity paths](./secrets-and-workspaces.md#review-identity-paths-after-upgrading),
even for workspace or file requests without named mappings. Confirming those paths
does not authorize a secret release. For unattended startup, resolve the identity
settings first.

Run `shine ssh --help` for the complete option list.

## Provide secrets to remote commands on demand {#provide-secrets-to-remote-commands-on-demand}

### Use a local secret for one command

Before allowing requests for a key, run `shine env explain API_TOKEN_SECRET` in
the client's launch directory to check which file supplies the ciphertext.

```bash
# Local: every request requires local confirmation.
shine ssh --secret-broker --allow-secret API_TOKEN dev

# Remote: request API_TOKEN only for this child.
shine env run --no-workspace --secret-broker --secret API_TOKEN -- bun run build
```

The two key mappings must match and both accept `KEY=ALIAS`. Direct requests read only local
`KEY_SECRET`, never fall back to plaintext `KEY`, and always require local confirmation even with
`--trust-remote-session`. Pass the base key, not the `_SECRET` suffix. Reconnect after changing a
local secret; existing sessions continue using the value selected when they connected.

### Authorize a project command

For a fixed project, create a policy from a **trusted local checkout**. It authorizes the selected
secrets for one SSH target, workspace version, mode, and exact command. Policies do not save plaintext:

```bash
shine env broker policy add \
  --name dev-api-build \
  --ssh-target dev \
  --workspace ~/src/acme-api/shine.workspace.toml \
  --mode development \
  --release DEPLOY_TOKEN \
  -- bun run build

shine ssh --secret-broker dev
```

`--release DEPLOY_TOKEN` allows that workspace secret to reach the approved command; creating the
policy does not send it. Repeat `--release` for multiple keys. Unlisted secrets remain unavailable.

Instead of repeated `--release`, use `--release-all-declared` to authorize all secrets declared by
the current mode. Choose one form; they cannot be combined. This selection covers only the current
keys, not secrets added later.

Run the exact command from the remote project:

```bash
shine env run --mode development --secret-broker -- bun run build
```

Workspace values follow source order, just as in local `env run`. A later plain value overrides an
earlier secret; the shadowed secret is not sent to the remote. A later secret declaration hides an
earlier plain value even when that secret is not released.

Local confirmation is the default. `--trust-remote-session` affects both workspace and
file requests in the same session. Each request must match exactly one policy of its
own type to skip confirmation. Direct requests still require confirmation every time.
Review [what trusting the session allows](#broker-client) first.

### Load or update policies

To use a temporary or team policy file in addition to the default `~/.shine/ssh-secret-broker.toml`:

```bash
shine ssh --secret-broker \
  --secret-broker-policy ~/.config/shine/staging-broker.toml \
  staging
```

Keep policy files local and private. On Unix they must belong to you and have `0600` permissions;
symlinks are rejected. You can repeat `--secret-broker-policy` for additional files. A request must
match exactly one policy across all files; no match or multiple matches are rejected.

Review a policy change before updating it. Arguments are exact, not wildcarded, so changing the
command, mode, or source requires review:

```bash
shine env broker policy diff dev-api-build \
  --workspace ~/src/acme-api/shine.workspace.toml \
  --mode development --release DEPLOY_TOKEN -- bun run build
shine env broker policy update \
  --name dev-api-build --ssh-target dev \
  --workspace ~/src/acme-api/shine.workspace.toml \
  --mode development --release DEPLOY_TOKEN -- bun run build
```

Adding an existing policy name fails without replacing it. To update it, use `--name` and supply
the policy parameters again, including any project or remote-workspace constraints; see
`shine env broker policy update --help`. Changed policies still require review and confirmation.

Use `shine env broker policy list` to browse policies and `shine env broker policy info <NAME>`
to inspect one. If a policy changes while you are reviewing it, inspect the new version and retry.

### Review a project available only remotely

Without a trusted local checkout, inspect the remote project before creating a policy. Open an
inspect session locally and run `describe` in the remote project. Review its workspace, source
files, mode, command, and proposed secret access against your local policies:

```bash
# Local
shine ssh --secret-broker-inspect dev

# Remote
cd /srv/acme-api
shine env broker describe --mode development \
  --release-all-declared -- bun run build
```

Inspect does not release secrets or change policies. `--release` on `describe` only identifies
proposed access. If you have independently verified the remote host and project, reconnect in
enrollment mode to create the policy:

```bash
# Local
shine ssh --secret-broker-enroll --trust-remote-metadata dev

# Remote: sends only a description.
shine env broker describe --mode development \
  --release-all-declared -- bun run build
```

Enroll shows the candidate locally and writes only after local confirmation. It never silently
overwrites a same-name or overlapping policy; prefer `policy diff` and `policy update` from a trusted
checkout.

When only the remote copy exists and you accept it as the source, update an existing policy explicitly:

```bash
# Local
shine ssh --secret-broker-enroll --trust-remote-metadata \
  --update-policy dev-api-build dev

# Remote: mode and command must match exactly one allowed rule in the policy.
shine env broker describe --mode development \
  --release-all-declared -- bun run build
```

The policy must match the current SSH target and any constrained workspace path. Review the
proposed changes locally before confirming. Updating from remote metadata still requires trusting
that remote; prefer a verified local checkout when available.

### Hybrid secrets through the broker

For hybrid secrets, set `hybrid_decrypt_backend` in the local broker machine's global configuration.
The remote cannot choose the decryption backend or identity. Local approval is still required
unless an exact policy match has been authorized for the session; cancellation does not try another
backend. Only approved plaintext values reach the remote, never decryption keys. After resealing
or changing recipients, review and update the affected policies.

## Authorize secret files locally {#file-secret-broker}

File policies let the local machine decrypt selected files for a macOS/Linux (POSIX) remote.
Create a separate policy for each SSH target and operation. Environment policies alone
cannot authorize files. Check the [local broker terminal requirements](#broker-client) first.

The example assumes your active preset source or overlay includes the trusted App preset
at `~/overlay/app/example`. The `--workspace` path alone does not enable it.
For upgrades, use a different policy name and `--operation upgrade`.

Keep `--migrate-file-policy` when adding your first file policy, even if
`~/.shine/ssh-secret-broker.toml` does not exist yet. You can omit the flag once the
policy file is at version 2.

> If you have a version 1 policy file, back it up privately before running the command.
> Migration preserves your environment policies. Downgrading Shine does not restore the old format.

On the local machine:

```bash
shine env broker policy add --name service-install --ssh-target server \
  --workspace ~/overlay/app/example/shine.workspace.toml \
  --remote-workspace /srv/example-service/shine.workspace.toml \
  --mode production --file-group credentials --app example --operation install \
  --migrate-file-policy
shine ssh --secret-broker server
```

In the remote shell:

```bash
shine app install example
```

When sources change, review the files, destinations and permissions with
`shine env broker policy diff` before running `shine env broker policy update`.
An update cannot change the SSH target.

Without a trusted local checkout, start an inspection session locally:

```bash
shine ssh --secret-broker-inspect server
```

In the remote shell, inspect the request without decrypting files:

```bash
shine env broker describe --app example --operation install \
  --mode production --file-group credentials
```

Use `shine ssh --secret-broker-enroll --trust-remote-metadata server` only when you trust the
remote description. Run the same describe command and confirm locally; reconnect with
`--secret-broker` afterward. `--update-policy NAME` selects an existing file policy to replace.
Inspect and enrollment sessions never return plaintext.

For manual file export, create a separate local policy for the installed workspace.
In the `policy add` example above, choose a new name, remove `--app example` and change
`--operation install` to `--operation export`. Start a new session with
`shine ssh --secret-broker server` to load the policy, then run the export on the remote.

```bash
shine env workspace export --format files --workspace /srv/example-service/shine.workspace.toml \
  --mode production --file-group credentials --secret-broker
```

Local confirmation is the default. `--trust-remote-session` may suppress it only for an exact
policy match; the private key stays local, but authorized plaintext is transferred to the remote.
Manual export refuses to overwrite existing targets. It does not make the exported files
App-managed; you remain responsible for their permissions and cleanup.

## Version compatibility {#version-compatibility}

When a Shine channel reports a protocol version mismatch, upgrade the older local or remote
Shine and reconnect. Coordinate both peers before upgrading automated workflows.
